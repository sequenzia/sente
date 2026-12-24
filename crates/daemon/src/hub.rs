//! Everything the sessions share, and the list of sessions that clients watch.

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};

use anyhow::{Context, Result};
use sente_core::api::{
    AgentModels, AgentUsage, ApiError, Change, Changes, DaemonMessage, ErrorCode, FolderInfo,
    FolderList, Interface, LOCAL_HOST, NewSession, Overview, Place, Remote, Reply, Sender,
    SessionInfo, SessionState, Since, Workspace,
};
use sente_core::environment::Environment;
use sente_core::session::capabilities;
use tokio::sync::{Notify, OnceCell, mpsc, oneshot};
use uuid::Uuid;

use crate::changes::WorkingTree;
use crate::folders::{self, Folder, Git};
use crate::herdr::{Terminals, Update};
use crate::location::Location;
use crate::server::{Answer, Client};
use crate::session::{Action, Commit, Message, Origin, SessionTask, Step};
use crate::storage::{Record, Storage};
use crate::{Settings, now, shell};

pub struct Hub {
    pub storage: Storage,
    pub settings: Settings,
    pub terminals: Arc<Terminals>,
    worktrees: PathBuf,
    changes: PathBuf,
    environment: OnceCell<Environment>,
    state: Mutex<State>,
    /// Held while a session is created, so that two of them cannot pick the same folder or name.
    creating: tokio::sync::Mutex<()>,
    connected: AtomicUsize,
    pub end: End,
}

/// Tells the daemon to end.
#[derive(Default)]
pub struct End {
    asked: Notify,
    keep_terminals: AtomicBool,
}

impl End {
    pub fn notify(&self, keep_terminals: bool) {
        self.keep_terminals.store(keep_terminals, Ordering::Relaxed);
        self.asked.notify_one();
    }

    /// Returns whether to leave the terminals running.
    pub async fn notified(&self) -> bool {
        self.asked.notified().await;
        self.keep_terminals.load(Ordering::Relaxed)
    }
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
    start: Option<String>,
    messages: mpsc::UnboundedSender<Message>,
}

impl Hub {
    /// Loads every session and starts cleaning up after a crash, if there was one.
    pub fn open(location: &Location, settings: Settings) -> Result<Arc<Self>> {
        // Left over from the previous daemon.
        std::fs::remove_dir_all(location.changes()).ok();
        let storage = Storage::open(&location.database())?;
        let records = storage.records()?;
        let usage = storage.usage()?;
        let models = storage.models()?;
        let (updates, received) = mpsc::unbounded_channel();
        let hub = Arc::new(Self {
            storage,
            settings,
            terminals: Terminals::new(location.terminals.clone(), updates),
            worktrees: location.worktrees.clone(),
            changes: location.changes(),
            environment: OnceCell::new(),
            state: Mutex::new(State {
                usage,
                models,
                ..State::default()
            }),
            creating: tokio::sync::Mutex::new(()),
            connected: AtomicUsize::new(0),
            end: End::default(),
        });
        tokio::spawn(Arc::clone(&hub).pass_on(received));
        let mut in_terminals = Vec::new();
        for mut record in records {
            let info = &mut record.info;
            if info.interface == Interface::Terminal && info.agent_running {
                in_terminals.push(info.id.clone());
                hub.add_session(record, Origin::InTerminal);
                continue;
            }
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
        tokio::spawn(Arc::clone(&hub).find_terminals(in_terminals));
        Ok(hub)
    }

    /// Finds what the previous daemon left running.
    async fn find_terminals(self: Arc<Self>, sessions: Vec<String>) {
        let is_available = self.terminals.is_available().await;
        if sessions.is_empty() && !is_available {
            return;
        }
        // Reading the environment can take a while, and is only needed to start herdr-core.
        if !is_available {
            self.prepare_terminals().await;
        }
        self.terminals.find_again(sessions).await;
        if is_available {
            self.prepare_terminals().await;
        }
    }

    async fn prepare_terminals(&self) {
        match self.environment().await {
            Ok(environment) => self.terminals.set_environment(environment).await,
            Err(error) => eprintln!("could not read the environment: {error:#}"),
        }
    }

    async fn pass_on(self: Arc<Self>, mut updates: mpsc::UnboundedReceiver<Update>) {
        while let Some(update) = updates.recv().await {
            let state = self.state.lock().unwrap();
            if let Some(session) = state.sessions.get(&update.session) {
                session.messages.send(Message::Terminal(update)).ok();
            }
        }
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
            start: record.start.clone(),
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

    /// Whether ending the daemon would cut off a turn.
    pub fn is_turn_running(&self, keep_terminals: bool) -> bool {
        self.any_session(|info| {
            is_busy(info) && !(keep_terminals && info.interface == Interface::Terminal)
        })
    }

    /// Whether the session has a terminal, or will have one in a moment.
    pub fn is_in_terminal(&self, id: &str) -> bool {
        let state = self.state.lock().unwrap();
        state.sessions.get(id).is_some_and(|session| {
            let info = &session.info;
            info.interface == Interface::Terminal
                && (info.agent_running || info.state == SessionState::Starting)
        })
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
            return answer.send(Err(unknown_session()));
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

    pub async fn list_changes(&self, session: &str) -> Result<Changes, ApiError> {
        self.working_tree(session).await?.list().await
    }

    pub async fn show_change(
        &self,
        session: &str,
        snapshot: &str,
        since: Since,
        path: &str,
    ) -> Result<Change, ApiError> {
        let snapshot = snapshot.parse()?;
        let work = self.working_tree(session).await?;
        work.show(&snapshot, since, path).await
    }

    pub async fn inspect_remote(&self, session: &str) -> Result<Remote, ApiError> {
        self.working_tree(session).await?.inspect_remote().await
    }

    pub async fn publish(&self, session: &str, step: Step) -> Result<Reply, ApiError> {
        let work = self.working_tree(session).await?;
        Ok(match step {
            Step::Commit(Commit {
                snapshot,
                message,
                paths,
            }) => Reply::Changes(work.commit(&snapshot.parse()?, &message, &paths).await?),
            Step::Push => Reply::Remote(work.push().await?),
            Step::OpenPullRequest(new) => Reply::PullRequest(work.open_pull_request(&new).await?),
        })
    }

    async fn working_tree(&self, session: &str) -> Result<WorkingTree<'_>, ApiError> {
        let git = Git(self.environment().await?);
        let state = self.state.lock().unwrap();
        let session = state.sessions.get(session).ok_or_else(unknown_session)?;
        check_worktree(&session.info)?;
        Ok(WorkingTree {
            git,
            root: session.root.clone(),
            start: session.start.clone(),
            shared: session.info.worktree.is_none(),
            folder: self.changes.join(&session.info.id),
        })
    }

    pub async fn start_session(
        self: &Arc<Self>,
        new: NewSession,
        from: Sender,
    ) -> Result<Reply, ApiError> {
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

        let start = match folder.is_repository {
            true => Some(Git(self.environment().await?).start(&folder.root).await?),
            false => None,
        };

        let created_at = now();
        let info = SessionInfo {
            id: Uuid::new_v4().to_string(),
            agent: new.agent,
            capabilities: capabilities(new.agent),
            interface: match new.terminal {
                Some(_) => Interface::Terminal,
                None => Interface::Chat,
            },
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
            start,
            native_id: None,
            planned_id: None,
            agent_version: None,
            notice: None,
            processes: Vec::new(),
        };
        self.storage
            .save(&record)
            .context("could not store the session")?;
        let terminal = new.terminal.map(|screen| (screen, from));
        self.add_session(record, Origin::New(terminal));
        self.session_changed(info.clone());
        Ok(Reply::Session(Box::new(info)))
    }

    /// Stops every agent, or only the ones in chats.
    pub async fn end_sessions(&self, keep_terminals: bool) {
        let ended: Vec<_> = self
            .state
            .lock()
            .unwrap()
            .sessions
            .values()
            .map(|session| {
                let (done, ended) = oneshot::channel();
                let end = Message::End {
                    keep_terminal: keep_terminals,
                    done,
                };
                session.messages.send(end).ok();
                ended
            })
            .collect();
        for ended in ended {
            ended.await.ok();
        }
        if !keep_terminals {
            self.terminals.close().await;
        }
    }
}

fn unknown_session() -> ApiError {
    ApiError::new(ErrorCode::Failed, "There is no session with this ID.")
}

pub fn check_worktree(info: &SessionInfo) -> Result<(), ApiError> {
    if info
        .worktree
        .as_ref()
        .is_some_and(|worktree| worktree.removed)
    {
        let message = "This session's worktree has been removed.";
        return Err(ApiError::new(ErrorCode::Failed, message));
    }
    Ok(())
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
