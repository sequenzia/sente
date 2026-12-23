//! Everything the sessions share, and the list of sessions that clients watch.

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};

use anyhow::{Context, Result};
use sente_core::api::{
    AgentModels, AgentUsage, ApiError, DaemonMessage, ErrorCode, FolderInfo, FolderList,
    LOCAL_HOST, NewSession, Overview, Place, Reply, Sender, SessionInfo, SessionState, Workspace,
};
use sente_core::environment::Environment;
use sente_core::session::capabilities;
use tokio::sync::{Notify, OnceCell, mpsc, oneshot};
use uuid::Uuid;

use crate::folders::{self, Folder, Git};
use crate::location::Location;
use crate::server::{Answer, Client};
use crate::session::{Action, Message, Origin, SessionTask};
use crate::storage::{Record, Storage};
use crate::{Settings, now, shell};

pub struct Hub {
    pub storage: Storage,
    pub settings: Settings,
    worktrees: PathBuf,
    environment: OnceCell<Environment>,
    state: Mutex<State>,
    /// Held while a session is created, so that two of them cannot pick the same folder or name.
    creating: tokio::sync::Mutex<()>,
    connected: AtomicUsize,
    /// Tells the daemon to end.
    pub end: Notify,
}

#[derive(Default)]
struct State {
    sessions: HashMap<String, Session>,
    watchers: Vec<Client>,
    usage: Vec<AgentUsage>,
    models: Vec<AgentModels>,
}

struct Session {
    info: SessionInfo,
    root: PathBuf,
    messages: mpsc::UnboundedSender<Message>,
}

impl Hub {
    /// Loads every session and starts cleaning up after a crash, if there was one.
    pub fn open(location: &Location, settings: Settings) -> Result<Arc<Self>> {
        let storage = Storage::open(&location.database())?;
        let records = storage.records()?;
        let usage = storage.usage()?;
        let models = storage.models()?;
        let hub = Arc::new(Self {
            storage,
            settings,
            worktrees: location.worktrees.clone(),
            environment: OnceCell::new(),
            state: Mutex::new(State {
                usage,
                models,
                ..State::default()
            }),
            creating: tokio::sync::Mutex::new(()),
            connected: AtomicUsize::new(0),
            end: Notify::new(),
        });
        for mut record in records {
            let info = &mut record.info;
            let was_busy = is_busy(info);
            let crashed = was_busy || info.agent_running || !record.processes.is_empty();
            info.agent_running = false;
            info.waiting.clear();
            if was_busy {
                info.state = SessionState::Interrupted;
                info.detail = Some("The daemon ended unexpectedly".to_owned());
            }
            let origin = if crashed {
                Origin::Crashed
            } else {
                Origin::Stored
            };
            hub.add_session(record, origin);
        }
        Ok(hub)
    }

    /// The user's own environment. Reading it can take a second, so it is read once, when needed.
    pub async fn environment(&self) -> Result<&Environment> {
        self.environment
            .get_or_try_init(|| shell::environment(self.settings.shell_limit))
            .await
    }

    fn add_session(self: &Arc<Self>, record: Record, origin: Origin) {
        let (messages, received) = mpsc::unbounded_channel();
        let session = Session {
            info: record.info.clone(),
            root: record.root.clone(),
            messages,
        };
        let id = record.info.id.clone();
        self.state.lock().unwrap().sessions.insert(id, session);
        let task = SessionTask::new(Arc::clone(self), record);
        tokio::spawn(task.run(received, origin));
    }

    pub fn client_connected(&self) {
        self.connected.fetch_add(1, Ordering::Relaxed);
    }

    pub fn client_gone(&self, id: u64) {
        self.connected.fetch_sub(1, Ordering::Relaxed);
        let mut state = self.state.lock().unwrap();
        state.watchers.retain(|client| client.id() != id);
        for session in state.sessions.values() {
            session.messages.send(Message::ClientGone(id)).ok();
        }
    }

    /// Nobody would notice if the daemon ended now.
    pub fn is_unused(&self) -> bool {
        self.connected.load(Ordering::Relaxed) == 0
            && self.creating.try_lock().is_ok()
            && !self.any_session(|info| info.agent_running || is_busy(info))
    }

    pub fn is_turn_running(&self) -> bool {
        self.any_session(is_busy)
    }

    fn any_session(&self, matches: impl Fn(&SessionInfo) -> bool) -> bool {
        let state = self.state.lock().unwrap();
        state
            .sessions
            .values()
            .any(|session| matches(&session.info))
    }

    /// Answers with the current state, and sends every later change to this client.
    pub fn watch(&self, client: Client, answer: Answer) {
        let mut state = self.state.lock().unwrap();
        answer.send(Ok(Reply::Overview(Overview {
            sessions: state
                .sessions
                .values()
                .map(|session| session.info.clone())
                .collect(),
            usage: state.usage.clone(),
            models: state.models.clone(),
        })));
        state.watchers.retain(|watcher| watcher.id() != client.id());
        state.watchers.push(client);
    }

    pub fn session_changed(&self, info: SessionInfo) {
        let mut state = self.state.lock().unwrap();
        for watcher in &state.watchers {
            watcher.send(DaemonMessage::Session(Box::new(info.clone())));
        }
        if let Some(session) = state.sessions.get_mut(&info.id) {
            session.info = info;
        }
    }

    pub fn plan_usage(&self, new: AgentUsage) -> Result<()> {
        self.storage.save_usage(&new)?;
        let mut state = self.state.lock().unwrap();
        for watcher in &state.watchers {
            watcher.send(DaemonMessage::PlanUsage(new.clone()));
        }
        state.usage.retain(|usage| usage.agent != new.agent);
        state.usage.push(new);
        Ok(())
    }

    /// Remembers what an agent offers, for choosing a model before it runs.
    pub fn models(&self, new: AgentModels) -> Result<()> {
        let mut state = self.state.lock().unwrap();
        if state.models.contains(&new) {
            return Ok(());
        }
        self.storage.save_models(&new)?;
        for watcher in &state.watchers {
            watcher.send(DaemonMessage::Models(new.clone()));
        }
        state.models.retain(|models| models.agent != new.agent);
        state.models.push(new);
        Ok(())
    }

    /// Passes a request on to its session, which answers it.
    pub fn ask(&self, id: &str, action: Action, from: Sender, client: Client, answer: Answer) {
        let state = self.state.lock().unwrap();
        let Some(session) = state.sessions.get(id) else {
            let error = ApiError::new(ErrorCode::Failed, "There is no session with this ID.");
            return answer.send(Err(error));
        };
        let request = Message::Request {
            action,
            from,
            client,
            answer,
        };
        session.messages.send(request).ok();
    }

    pub async fn list_folders(&self, place: Place) -> Result<FolderList, ApiError> {
        check_host(&place)?;
        let list = tokio::task::spawn_blocking(move || folders::list(&place.path));
        Ok(list.await.context("could not list the folder")??)
    }

    pub async fn inspect(&self, place: &Place) -> Result<FolderInfo, ApiError> {
        let folder = self.folder(place).await?;
        let project = Place::local(&folder.project);
        Ok(FolderInfo {
            trusted: self.storage.is_trusted(&project)?,
            busy: self.is_folder_busy(&folder.root),
            is_repository: folder.is_repository,
            folder: Place::local(folder.path),
            project,
        })
    }

    pub async fn trust(&self, place: &Place) -> Result<(), ApiError> {
        let folder = self.folder(place).await?;
        self.storage.trust(&Place::local(folder.project))?;
        Ok(())
    }

    async fn folder(&self, place: &Place) -> Result<Folder, ApiError> {
        check_host(place)?;
        Ok(Git(self.environment().await?).inspect(&place.path).await?)
    }

    /// Whether another session's agent may be changing files in the same working tree.
    fn is_folder_busy(&self, root: &Path) -> bool {
        let state = self.state.lock().unwrap();
        state.sessions.values().any(|session| {
            session.root == root && (session.info.agent_running || is_busy(&session.info))
        })
    }

    pub async fn start_session(self: &Arc<Self>, new: NewSession) -> Result<Reply, ApiError> {
        let folder = self.folder(&new.folder).await?;
        let project = Place::local(&folder.project);
        if !self.storage.is_trusted(&project)? {
            let path = project.path.display();
            return Err(ApiError::new(
                ErrorCode::NotTrusted,
                format!("Agents can run code from {path}, so you need to trust it first."),
            ));
        }

        let _creating = self.creating.lock().await;
        let name = match &new.workspace {
            Workspace::Folder => None,
            Workspace::NewWorktree { name } => Some(name.as_deref()),
            Workspace::Automatic => {
                (folder.is_repository && self.is_folder_busy(&folder.root)).then_some(None)
            }
        };
        let (folder, worktree) = match name {
            None => (folder, None),
            Some(name) => {
                let git = Git(self.environment().await?);
                let (folder, worktree) = git
                    .add_worktree(&folder, &self.worktrees, new.agent, name)
                    .await?;
                (folder, Some(worktree))
            }
        };

        let created_at = now();
        let info = SessionInfo {
            id: Uuid::new_v4().to_string(),
            agent: new.agent,
            capabilities: capabilities(new.agent),
            mode: new.mode,
            model: new.model,
            effort: new.effort,
            project,
            folder: Place::local(folder.path),
            worktree,
            title: None,
            state: SessionState::Starting,
            detail: None,
            waiting: Vec::new(),
            agent_running: false,
            background: Vec::new(),
            last_event: 0,
            created_at,
            changed_at: created_at,
        };
        let record = Record {
            info: info.clone(),
            root: folder.root,
            native_id: None,
            agent_version: None,
            notice: None,
            processes: Vec::new(),
        };
        self.storage
            .save(&record)
            .context("could not store the session")?;
        self.add_session(record, Origin::New);
        self.session_changed(info.clone());
        Ok(Reply::Session(Box::new(info)))
    }

    /// Stops every agent.
    pub async fn end_sessions(&self) {
        let ended: Vec<_> = self
            .state
            .lock()
            .unwrap()
            .sessions
            .values()
            .map(|session| {
                let (done, ended) = oneshot::channel();
                session.messages.send(Message::End(done)).ok();
                ended
            })
            .collect();
        for ended in ended {
            ended.await.ok();
        }
    }
}

fn check_host(place: &Place) -> Result<(), ApiError> {
    if place.host == LOCAL_HOST {
        return Ok(());
    }
    let message = format!("The host {} is not known.", place.host);
    Err(ApiError::new(ErrorCode::Failed, message))
}

/// A turn is running, or an approval or question is waiting.
pub fn is_busy(info: &SessionInfo) -> bool {
    matches!(
        info.state,
        SessionState::Starting | SessionState::Working | SessionState::NeedsYou
    )
}

#[cfg(test)]
mod tests {
    use sente_core::api::OpenRequest;

    use super::*;
    use crate::storage::tests::record;

    #[tokio::test]
    async fn after_a_crash_nothing_can_be_answered_from_the_start() {
        let folder = std::env::temp_dir().join(uuid::Uuid::new_v4().to_string());
        let location = Location::in_folder(&folder);
        location.create().unwrap();
        let mut record = record();
        record.info.state = SessionState::NeedsYou;
        record.info.waiting.push(OpenRequest::Questions {
            request: "1".to_owned(),
            questions: Vec::new(),
        });
        let storage = Storage::open(&location.database()).unwrap();
        storage.save(&record).unwrap();
        drop(storage);

        // The session's own task has not run yet, and may take seconds to stop the old agent.
        let hub = Hub::open(&location, Settings::default()).unwrap();
        let info = hub.state.lock().unwrap().sessions["s"].info.clone();
        assert!(info.waiting.is_empty());
        assert_eq!(info.state, SessionState::Interrupted);
        std::fs::remove_dir_all(&folder).unwrap();
    }
}
