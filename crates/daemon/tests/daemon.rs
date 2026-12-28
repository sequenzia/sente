//! Runs the real daemon as its own process, with stand-in agents that play recorded sessions.
#![cfg(target_os = "macos")]

#[path = "daemon/changes.rs"]
mod changes;
#[path = "daemon/publishing.rs"]
mod publishing;
#[path = "daemon/runs.rs"]
mod runs;
#[path = "daemon/terminals.rs"]
mod terminals;

use std::collections::HashMap;
use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::time::Duration;

use sente_core::adapter::{Agent, Mode};
use sente_core::api::{
    ActsFor, AgentModels, ApiError, DaemonMessage, Entry, ErrorCode, FolderInfo, FolderList,
    NewSession, OpenRequest, Place, Reply, Request, Sender, SessionEvent, SessionInfo,
    SessionState, StopReason, Workspace,
};
use sente_core::event::{
    Approval, ApprovalKind, ApprovalOption, EventKind, ToolOutcome, TurnOutcome,
};
use sente_daemon::client::Client;
use sente_daemon::location::Location;
use tokio::time::{sleep, timeout};

const HELPER: &str = env!("CARGO_BIN_EXE_test-helper");
/// Generous, because a busy computer can need a long time to start many programs.
const LIMIT: Duration = Duration::from_secs(60);
const BOTH: [Agent; 2] = [Agent::Claude, Agent::Codex];
const COUNTING: &str = "one two three four five six seven eight nine ten eleven twelve thirteen \
                        fourteen fifteen sixteen seventeen eighteen nineteen twenty";

/// A folder with repositories, stand-in agents and a daemon.
struct World {
    folder: PathBuf,
    location: Location,
    variables: Vec<(&'static str, String)>,
    daemon: Option<Child>,
}

impl World {
    async fn new() -> Self {
        Self::with(&[]).await
    }

    async fn with(variables: &[(&'static str, &str)]) -> Self {
        let mut world = Self::without_daemon(variables);
        world.start_daemon().await;
        world
    }

    fn without_daemon(variables: &[(&'static str, &str)]) -> Self {
        // Short, because the path of a socket has a length limit.
        let name = &uuid::Uuid::new_v4().simple().to_string()[..12];
        let folder = std::env::temp_dir().canonicalize().unwrap().join(name);
        std::fs::create_dir_all(folder.join("bin")).unwrap();
        for program in ["claude", "codex", "hc"] {
            std::os::unix::fs::symlink(HELPER, folder.join("bin").join(program)).unwrap();
        }
        let world = Self {
            location: Location::in_folder(&folder.join("data")),
            folder,
            variables: variables
                .iter()
                .map(|(name, value)| (*name, (*value).to_owned()))
                .collect(),
            daemon: None,
        };
        world.write_shell("exec /bin/sh -c \"$4\"");
        world
    }

    /// The user's login shell, which is the only thing that knows where the agents are.
    fn write_shell(&self, end: &str) {
        let bin = self.folder.join("bin");
        let script = format!(
            "#!/bin/sh\necho 'Welcome back!'\nexport PATH='{}:/usr/bin:/bin'\n{end}\n",
            bin.display()
        );
        write_script(&bin.join("shell"), &script);
    }

    fn daemon_command(&self) -> Command {
        let mut command = Command::new(HELPER);
        command
            .args(["daemon", "run"])
            .env("SENTE_DATA_DIR", self.folder.join("data"))
            .env("SHELL", self.folder.join("bin/shell"))
            // The real agents must never be found from here.
            .env("PATH", "/usr/bin:/bin")
            .envs(self.variables.iter().map(|(name, value)| (name, value)))
            .stdin(Stdio::null());
        command
    }

    async fn start_daemon(&mut self) {
        self.daemon = Some(self.daemon_command().spawn().unwrap());
        self.client("waiting").await;
    }

    async fn client(&self, name: &str) -> Viewer {
        let sender = Sender {
            client: name.to_owned(),
            acts_for: ActsFor::Person,
        };
        let connect = async {
            loop {
                if let Some((client, _)) = Client::connect(&self.location, &sender).await.unwrap() {
                    return client;
                }
                sleep(Duration::from_millis(10)).await;
            }
        };
        let client = timeout(LIMIT, connect).await.expect("no daemon");
        let mut viewer = Viewer::new(client);
        viewer.watch().await;
        viewer
    }

    /// Ends the daemon in a way that it cannot react to.
    fn kill_daemon(&mut self) {
        let mut daemon = self.daemon.take().unwrap();
        daemon.kill().unwrap();
        daemon.wait().unwrap();
    }

    /// Creates a repository whose stand-in agent follows `script`.
    fn repository(&self, name: &str, script: &str) -> PathBuf {
        let folder = self.folder.join(name);
        std::fs::create_dir(&folder).unwrap();
        std::fs::write(folder.join("notes.txt"), "hello\n").unwrap();
        std::fs::write(folder.join(".stand-in"), script).unwrap();
        git(&folder, &["init", "--quiet", "--initial-branch=main"]);
        let ignored = ".stand-in\n.variables\n.launches\n.received\n.children\n.release\n";
        std::fs::write(folder.join(".git/info/exclude"), ignored).unwrap();
        git(&folder, &["add", "."]);
        let author = ["-c", "user.name=T", "-c", "user.email=t@example.invalid"];
        let commit = [
            "-c",
            "commit.gpgsign=false",
            "commit",
            "--quiet",
            "-m",
            "Start",
        ];
        git(&folder, &[&author[..], &commit[..]].concat());
        folder
    }
}

impl Drop for World {
    fn drop(&mut self) {
        if let Some(mut daemon) = self.daemon.take() {
            Command::new("kill")
                .arg(daemon.id().to_string())
                .status()
                .ok();
            daemon.wait().ok();
        }
        std::fs::remove_dir_all(&self.folder).ok();
    }
}

fn write_script(path: &Path, source: &str) {
    std::fs::write(path, source).unwrap();
    std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o700)).unwrap();
}

fn git(folder: &Path, args: &[&str]) -> String {
    let output = Command::new("git")
        .args(args)
        .current_dir(folder)
        .output()
        .unwrap();
    let errors = String::from_utf8_lossy(&output.stderr);
    assert!(output.status.success(), "git {args:?}: {errors}");
    String::from_utf8_lossy(&output.stdout).trim().to_owned()
}

fn lines(path: PathBuf) -> Vec<String> {
    let text = std::fs::read_to_string(path).unwrap_or_default();
    text.lines().map(str::to_owned).collect()
}

fn is_running(pid: &str) -> bool {
    let output = Command::new("ps")
        .args(["-o", "stat=", "-p", pid])
        .output()
        .unwrap();
    let state = String::from_utf8_lossy(&output.stdout);
    !state.trim().is_empty() && !state.starts_with('Z')
}

/// Stand-in agents that were started in `folder` and are still running.
fn agents_in(folder: &Path) -> usize {
    let output = Command::new("/usr/sbin/lsof")
        .args([
            "-a",
            "-d",
            "cwd",
            "-c",
            "test-help",
            "-c",
            "claude",
            "-c",
            "codex",
            "-Fn",
        ])
        .output()
        .unwrap();
    let folder = format!("n{}", folder.display());
    String::from_utf8_lossy(&output.stdout)
        .lines()
        .filter(|line| *line == folder)
        .count()
}

/// A client that shows what it is sent, like the real ones.
struct Viewer {
    client: Client,
    sessions: HashMap<String, SessionInfo>,
    models: Vec<AgentModels>,
    events: Vec<SessionEvent>,
}

impl Viewer {
    fn new(client: Client) -> Self {
        Self {
            client,
            sessions: HashMap::new(),
            models: Vec::new(),
            events: Vec::new(),
        }
    }

    async fn request(&mut self, request: Request) -> Result<Reply, ApiError> {
        let name = format!("{request:?}");
        timeout(LIMIT, self.client.request(request))
            .await
            .unwrap_or_else(|_| panic!("no answer to {name}"))
            .unwrap()
    }

    async fn ok(&mut self, request: Request) -> Reply {
        self.request(request).await.unwrap()
    }

    async fn refused(&mut self, request: Request) -> ErrorCode {
        self.request(request).await.unwrap_err().code
    }

    async fn watch(&mut self) {
        let Reply::Overview(overview) = self.ok(Request::WatchSessions).await else {
            panic!("no overview");
        };
        self.models = overview.models;
        let sessions = overview.sessions.into_iter();
        self.sessions = sessions.map(|info| (info.id.clone(), info)).collect();
    }

    async fn trust(&mut self, folder: &Path) {
        self.ok(Request::TrustFolder(Place::local(folder))).await;
    }

    async fn inspect(&mut self, folder: &Path) -> FolderInfo {
        match self.ok(Request::InspectFolder(Place::local(folder))).await {
            Reply::Folder(folder) => folder,
            reply => panic!("unexpected {reply:?}"),
        }
    }

    async fn list(&mut self, path: impl Into<PathBuf>) -> Result<FolderList, ApiError> {
        match self
            .request(Request::ListFolders(Place::local(path)))
            .await?
        {
            Reply::Folders(folders) => Ok(folders),
            reply => panic!("unexpected {reply:?}"),
        }
    }

    /// The names of the models that this agent offers.
    fn model_names(&self, agent: Agent) -> Vec<&str> {
        let of_agent = self.models.iter().filter(|models| models.agent == agent);
        of_agent
            .flat_map(|models| &models.models)
            .map(|model| model.name.as_str())
            .collect()
    }

    async fn start(&mut self, agent: Agent, folder: &Path, workspace: Workspace) -> SessionInfo {
        self.trust(folder).await;
        match self.ok(new_session(agent, folder, workspace)).await {
            Reply::Session(info) => *info,
            reply => panic!("unexpected {reply:?}"),
        }
    }

    /// Starts a session, opens it and sends a prompt.
    async fn chat(&mut self, agent: Agent, folder: &Path) -> String {
        let id = self.start(agent, folder, Workspace::Folder).await.id;
        self.open(&id, 0).await;
        self.prompt(&id).await;
        id
    }

    async fn open(&mut self, session: &str, after: u64) {
        let session = session.to_owned();
        self.ok(Request::OpenSession { session, after }).await;
    }

    /// Also waits for the turn to start. Otherwise the next `until_state` could stop at a state
    /// from before the prompt that this client has not read yet.
    async fn prompt(&mut self, session: &str) {
        self.ok(prompt(session)).await;
        self.until("turn", |viewer| {
            viewer.sessions.get(session).is_some_and(|info| {
                !matches!(info.state, SessionState::Starting | SessionState::Idle)
            })
        })
        .await;
    }

    async fn next(&mut self) {
        let message = self.client.next().await.unwrap().expect("the daemon ended");
        match message {
            DaemonMessage::Session(info) => {
                self.sessions.insert(info.id.clone(), *info);
            }
            DaemonMessage::Events { events, .. } => self.events.extend(events),
            DaemonMessage::Models(models) => self.models.push(models),
            _ => {}
        }
    }

    async fn until(&mut self, what: &str, done: impl Fn(&Self) -> bool) {
        let wait = async {
            while !done(self) {
                self.next().await;
            }
        };
        if timeout(LIMIT, wait).await.is_err() {
            panic!("no {what}: {:#?}\n{:#?}", self.sessions, self.story());
        }
    }

    async fn until_state(&mut self, session: &str, state: SessionState) {
        self.until(&format!("{state:?}"), |viewer| {
            viewer
                .sessions
                .get(session)
                .is_some_and(|info| info.state == state)
        })
        .await;
    }

    async fn until_entry(&mut self, what: &str, matches: impl Fn(&Entry) -> bool) {
        self.until(what, |viewer| {
            viewer.events.iter().any(|event| matches(&event.entry))
        })
        .await;
    }

    fn approval(&self) -> Option<&Approval> {
        self.events
            .iter()
            .rev()
            .find_map(|event| match &event.entry {
                Entry::Agent(EventKind::ApprovalRequested(approval)) => Some(approval),
                _ => None,
            })
    }

    /// The replies as they look on screen: finished ones, then what is still arriving.
    fn replies(&self) -> Vec<String> {
        let mut replies: Vec<(String, String)> = Vec::new();
        for event in &self.events {
            match &event.entry {
                Entry::Agent(EventKind::Text { item, text }) => {
                    replies.retain(|(id, _)| id != item);
                    replies.push((item.clone(), text.clone()));
                }
                Entry::Agent(EventKind::TextDelta { item, text }) => {
                    match replies.iter_mut().find(|(id, _)| id == item) {
                        Some((_, reply)) => reply.push_str(text),
                        None => replies.push((item.clone(), text.clone())),
                    }
                }
                _ => {}
            }
        }
        replies.into_iter().map(|(_, text)| text).collect()
    }

    fn has_text(&self, text: &str) -> bool {
        self.replies().iter().any(|reply| reply.contains(text))
    }

    /// The numbered events that matter to a user.
    fn story(&self) -> Vec<String> {
        self.events
            .iter()
            .filter(|event| event.number.is_some())
            .filter_map(|event| match &event.entry {
                Entry::Agent(EventKind::Other { .. }) => None,
                entry => Some(format!("{entry:?}").chars().take(160).collect()),
            })
            .collect()
    }

    fn numbers(&self) -> Vec<u64> {
        self.events
            .iter()
            .filter_map(|event| event.number)
            .collect()
    }
}

fn new_session(agent: Agent, folder: &Path, workspace: Workspace) -> Request {
    Request::StartSession(NewSession {
        agent,
        mode: Mode::Ask,
        model: None,
        effort: None,
        folder: Place::local(folder),
        workspace,
        terminal: None,
    })
}

fn prompt(session: &str) -> Request {
    Request::Prompt {
        session: session.to_owned(),
        text: "Count to twenty".to_owned(),
    }
}

fn script(agent: Agent, recording: &str) -> String {
    let agent = match agent {
        Agent::Claude => "claude",
        Agent::Codex => "codex",
    };
    format!("recording {agent}-{recording}\n")
}

fn ended(outcome: TurnOutcome) -> impl Fn(&Entry) -> bool {
    move |entry| *entry == Entry::Agent(EventKind::TurnEnded(outcome.clone()))
}

#[tokio::test]
async fn a_chat_with_each_agent() {
    let world = World::new().await;
    for agent in BOTH {
        let folder = world.repository(&format!("{agent:?}"), &script(agent, "stream"));
        let mut viewer = world.client("first").await;
        // The prompt is sent before the agent is ready.
        let id = viewer.chat(agent, &folder).await;
        viewer
            .until_entry("end", ended(TurnOutcome::Completed))
            .await;
        viewer.until_state(&id, SessionState::Idle).await;

        assert_eq!(viewer.replies(), [COUNTING]);
        let info = &viewer.sessions[&id];
        assert_eq!(info.title.as_deref(), Some("Count to twenty"));
        assert!(info.agent_running);
        assert_eq!(info.last_event, *viewer.numbers().last().unwrap());
        let from_first = |event: &SessionEvent| match &event.entry {
            Entry::Prompt { from, .. } => from.client == "first",
            _ => false,
        };
        assert!(viewer.events.iter().any(from_first));
    }
}

#[tokio::test]
async fn an_untrusted_project_cannot_be_used() {
    let world = World::new().await;
    let folder = world.repository("repo", "");
    std::fs::create_dir(folder.join("inner")).unwrap();
    let mut viewer = world.client("test").await;

    let info = viewer.inspect(&folder.join("inner")).await;
    assert!(info.is_repository && !info.trusted && !info.busy);
    assert_eq!(info.project, Place::local(&folder));
    let request = new_session(Agent::Claude, &folder, Workspace::Folder);
    assert_eq!(viewer.refused(request.clone()).await, ErrorCode::NotTrusted);
    assert!(lines(folder.join(".launches")).is_empty());

    // Trusting one folder covers its whole project.
    viewer.trust(&folder.join("inner")).await;
    assert!(viewer.inspect(&folder).await.trusted);
    viewer.ok(request).await;
}

#[tokio::test]
async fn a_folder_can_be_found_step_by_step() {
    let mut world = World::without_daemon(&[]);
    let home = world.folder.join("home");
    for folder in [
        "Zoo",
        "dev/ferry/.git",
        "dev/ferry/src",
        ".hidden",
        "Desktop/.git",
    ] {
        std::fs::create_dir_all(home.join(folder)).unwrap();
    }
    // The `.git` of a linked worktree is a file.
    std::fs::create_dir(home.join("dev/linked")).unwrap();
    std::fs::write(home.join("dev/linked/.git"), "gitdir: elsewhere\n").unwrap();
    std::fs::write(home.join("file.txt"), "").unwrap();
    std::os::unix::fs::symlink(home.join("dev/ferry"), home.join("link")).unwrap();
    let variable = ("HOME", home.to_string_lossy().into_owned());
    world.variables.push(variable);
    world.start_daemon().await;
    let mut viewer = world.client("test").await;

    let names = |list: &FolderList| -> Vec<_> {
        let folders = list.subfolders.iter();
        folders
            .map(|folder| (folder.name.clone(), folder.is_repository))
            .collect()
    };
    let named = |name: &str, is_repository| (name.to_owned(), is_repository);
    let list = viewer.list("~").await.unwrap();
    assert_eq!(list.folder, Place::local(&home));
    assert_eq!(list.parent, Some(Place::local(&world.folder)));
    // Looking for a repository inside the desktop would make macOS ask the user for permission.
    let expected = [
        named("Desktop", false),
        named("dev", false),
        named("link", true),
        named("Zoo", false),
    ];
    assert_eq!(names(&list), expected);
    assert_eq!(list.subfolders[1].folder, Place::local(home.join("dev")));

    let list = viewer.list("~/dev").await.unwrap();
    assert_eq!(names(&list), [named("ferry", true), named("linked", true)]);
    assert_eq!(viewer.list("/").await.unwrap().parent, None);
    // The last one exists, but only as seen from where the daemon happened to start.
    for path in ["~/missing", "~/file.txt", "src"] {
        let error = viewer.list(path).await.unwrap_err();
        assert!(error.message.contains(path), "{}", error.message);
    }
}

#[tokio::test]
async fn an_agents_models_are_known_once_it_has_run() {
    let mut world = World::new().await;
    let mut viewer = world.client("watching").await;
    assert_eq!(viewer.models, []);
    for agent in BOTH {
        let folder = world.repository(&format!("{agent:?}"), &script(agent, "stream"));
        viewer.start(agent, &folder, Workspace::Folder).await;
        viewer
            .until("models", |viewer| !viewer.model_names(agent).is_empty())
            .await;
    }
    assert_eq!(
        viewer.model_names(Agent::Claude)[..2],
        ["Opus 5.6", "Fable 5.2"]
    );
    assert_eq!(viewer.model_names(Agent::Codex)[0], "GPT-6.3-Astra");

    // The same list again is no news.
    let folder = world.folder.join("Claude");
    let again = viewer
        .start(Agent::Claude, &folder, Workspace::Folder)
        .await;
    viewer.until_state(&again.id, SessionState::Idle).await;
    assert_eq!(viewer.models.len(), 2);

    world.kill_daemon();
    world.start_daemon().await;
    let restarted = world.client("new").await;
    for agent in BOTH {
        assert_eq!(restarted.model_names(agent), viewer.model_names(agent));
    }
}

#[tokio::test]
async fn a_client_that_joins_in_the_middle_of_a_reply_misses_nothing() {
    let world = World::new().await;
    for agent in BOTH {
        let hold = script(agent, "stream") + "hold 4\n";
        let folder = world.repository(&format!("{agent:?}"), &hold);
        let mut first = world.client("first").await;
        let id = first.chat(agent, &folder).await;
        let parts = |viewer: &Viewer| viewer.events.iter().filter(|e| e.number.is_none()).count();
        first
            .until("three parts", |viewer| parts(viewer) == 3)
            .await;

        let mut second = world.client("second").await;
        second.open(&id, 0).await;
        second
            .until("the start of the reply", |viewer| parts(viewer) == 1)
            .await;
        assert_eq!(second.replies(), first.replies());
        assert!(!second.has_text("twenty"));

        // This one saw the beginning, lost its connection, and continues from there.
        let mut third = world.client("third").await;
        let seen = first.numbers()[1];
        third.open(&id, seen).await;

        std::fs::write(folder.join(".release"), "").unwrap();
        for viewer in [&mut first, &mut second, &mut third] {
            viewer
                .until_entry("end", ended(TurnOutcome::Completed))
                .await;
            assert_eq!(viewer.replies(), [COUNTING]);
        }
        assert_eq!(second.story(), first.story());
        assert_eq!(second.numbers(), first.numbers());
        assert_eq!(third.numbers(), first.numbers()[2..]);
    }
}

#[tokio::test]
async fn the_first_answer_to_an_approval_wins() {
    let world = World::new().await;
    for agent in BOTH {
        let folder = world.repository(&format!("{agent:?}"), &script(agent, "approvals"));
        let mut first = world.client("first").await;
        let id = first.chat(agent, &folder).await;
        first.until_state(&id, SessionState::NeedsYou).await;

        // It is still there for a client that comes later.
        let mut second = world.client("second").await;
        second.open(&id, 0).await;
        second.until_state(&id, SessionState::NeedsYou).await;
        second
            .until("approval", |viewer| viewer.approval().is_some())
            .await;

        let approval = second.approval().unwrap().clone();
        // Clients that only watch the list see it too.
        let watching = world.client("watching").await;
        assert_eq!(
            watching.sessions[&id].waiting,
            [OpenRequest::Approval(approval.clone())]
        );
        let choose = |kind| Request::ChooseOption {
            session: id.clone(),
            request: approval.request.clone(),
            option: approval
                .options
                .iter()
                .position(|option| option.kind == kind)
                .unwrap(),
        };
        // Sent together, so the agent cannot react to the first answer in between.
        let wins = second
            .client
            .send(choose(ApprovalKind::AllowOnce))
            .await
            .unwrap();
        let loses = second
            .client
            .send(choose(ApprovalKind::Deny))
            .await
            .unwrap();
        let mut answered = Vec::new();
        while answered.len() < 2 {
            match timeout(LIMIT, second.client.next())
                .await
                .unwrap()
                .unwrap()
                .unwrap()
            {
                DaemonMessage::Reply { id, .. } => answered.push((id, None)),
                DaemonMessage::Refused { id, error } => answered.push((id, Some(error.code))),
                _ => {}
            }
        }
        assert_eq!(
            answered,
            [(wins, None), (loses, Some(ErrorCode::AlreadyResolved))]
        );
        let late = first.refused(choose(ApprovalKind::Deny)).await;
        assert_eq!(late, ErrorCode::AlreadyResolved);
        first
            .until("no open approval", |viewer| {
                viewer.sessions[&id].waiting.is_empty()
            })
            .await;
        first
            .until_entry("the other answer", |entry| match entry {
                Entry::OptionChosen { label, from, .. } => {
                    label == "Allow once" && from.client == "second"
                }
                _ => false,
            })
            .await;

        // The agent got exactly what the real agent had accepted.
        let recording = Path::new(env!("CARGO_MANIFEST_DIR")).join(format!(
            "../core/tests/recordings/{}-approvals.jsonl",
            format!("{agent:?}").to_lowercase()
        ));
        let received = lines(folder.join(".received"));
        let answer: serde_json::Value = serde_json::from_str(received.last().unwrap()).unwrap();
        let recorded = lines(recording)
            .iter()
            .map(|line| serde_json::from_str::<serde_json::Value>(line).unwrap())
            .any(|entry| entry["direction"] == "to_agent" && entry["message"] == answer);
        assert!(recorded, "{answer}");

        first
            .until("the next approval", |viewer| {
                !viewer.sessions[&id].waiting.is_empty()
            })
            .await;
        let info = &first.sessions[&id];
        assert_eq!(info.detail.as_deref(), Some("touch ../denied.txt"));
        let OpenRequest::Approval(next) = info.waiting[0].clone() else {
            panic!("not an approval");
        };
        let deny = |option: &ApprovalOption| option.kind == ApprovalKind::Deny;
        let choice = Request::ChooseOption {
            session: id.clone(),
            request: next.request,
            option: next.options.iter().position(deny).unwrap(),
        };
        first.ok(choice).await;
        first.until_state(&id, SessionState::Idle).await;
        assert_eq!(first.sessions[&id].detail, None);
    }
}

#[tokio::test]
async fn a_turn_that_the_agent_gave_up_says_why() {
    let world = World::new().await;
    let folder = world.repository("blocked", &script(Agent::Codex, "blocked"));
    let mut viewer = world.client("test").await;
    let id = viewer.chat(Agent::Codex, &folder).await;
    viewer
        .until("the reason", |viewer| {
            viewer
                .sessions
                .get(&id)
                .and_then(|info| info.detail.as_ref())
                .is_some_and(|detail| detail.contains("rejected too many approval requests"))
        })
        .await;
    assert_eq!(viewer.sessions[&id].state, SessionState::Interrupted);
}

#[tokio::test]
async fn an_interrupted_turn_can_be_continued() {
    let world = World::new().await;
    for agent in BOTH {
        let folder = world.repository(&format!("{agent:?}"), &script(agent, "interrupt"));
        let mut viewer = world.client("test").await;
        let id = viewer.chat(agent, &folder).await;
        let is_tool = |entry: &Entry| matches!(entry, Entry::Agent(EventKind::ToolStarted { .. }));
        viewer.until_entry("a command", is_tool).await;
        assert_eq!(viewer.refused(prompt(&id)).await, ErrorCode::TurnRunning);
        let detail = |viewer: &Viewer| viewer.sessions[&id].detail.clone().unwrap_or_default();
        viewer
            .until("the command in the list", |viewer| {
                detail(viewer).starts_with("sleep 600")
            })
            .await;

        let session = id.clone();
        viewer.ok(Request::Interrupt { session }).await;
        viewer.until_state(&id, SessionState::Interrupted).await;
        assert_eq!(detail(&viewer), "The turn was stopped");
        viewer.prompt(&id).await;
        viewer.until_state(&id, SessionState::Idle).await;
        assert_eq!(viewer.sessions[&id].detail, None);
        assert!(viewer.has_text("still here"));
        assert_eq!(lines(folder.join(".launches")).len(), 1);
    }
}

/// How a resumed conversation reaches each agent.
fn resumes(agent: Agent, folder: &Path) -> bool {
    match agent {
        Agent::Claude => lines(folder.join(".launches"))
            .last()
            .unwrap()
            .contains("--resume"),
        Agent::Codex => lines(folder.join(".received"))
            .iter()
            .any(|line| line.contains("thread/resume")),
    }
}

#[tokio::test]
async fn killing_the_daemon_during_a_turn_leaves_no_agent_running() {
    let mut world = World::new().await;
    for agent in BOTH {
        let busy = script(agent, "stream") + "hold 4\nstubborn\nchild\n";
        let folder = world.repository(&format!("{agent:?}"), &busy);
        let mut viewer = world.client("test").await;
        let id = viewer.chat(agent, &folder).await;
        viewer
            .until("text", |viewer| viewer.has_text("one two"))
            .await;
        // The list of processes is updated regularly, and not at every moment.
        sleep(Duration::from_millis(300)).await;
        world.kill_daemon();

        let child = lines(folder.join(".children")).remove(0);
        assert_eq!(
            agents_in(&folder),
            1,
            "the agent should survive the daemon at first"
        );
        assert!(is_running(&child));

        world.start_daemon().await;
        let mut viewer = world.client("test").await;
        // Known at once, although stopping the old agent can take a while.
        assert_eq!(viewer.sessions[&id].state, SessionState::Interrupted);
        viewer.open(&id, 0).await;
        viewer
            .until_entry("the reason", |entry| {
                *entry == Entry::AgentStopped(StopReason::DaemonLost)
            })
            .await;
        assert_eq!(agents_in(&folder), 0);
        assert!(!is_running(&child));

        std::fs::write(folder.join(".release"), "").unwrap();
        viewer.prompt(&id).await;
        viewer
            .until_entry("end", ended(TurnOutcome::Completed))
            .await;
        assert!(resumes(agent, &folder), "the conversation was not resumed");
        let numbers = viewer.numbers();
        assert!(numbers.iter().copied().eq(1..=numbers.len() as u64));
    }
}

#[tokio::test]
async fn killing_the_daemon_while_an_agent_starts_or_waits_leaves_nothing() {
    let mut world = World::new().await;
    let starting = world.repository("starting", "stubborn\n");
    let waiting = world.repository(
        "waiting",
        &(script(Agent::Codex, "approvals") + "stubborn\n"),
    );
    let mut viewer = world.client("test").await;
    let waits = viewer.chat(Agent::Codex, &waiting).await;
    viewer.until_state(&waits, SessionState::NeedsYou).await;
    let starts = viewer
        .start(Agent::Claude, &starting, Workspace::Folder)
        .await
        .id;
    viewer
        .until("a running agent", |viewer| {
            viewer
                .sessions
                .get(&starts)
                .is_some_and(|info| info.agent_running)
        })
        .await;
    world.kill_daemon();

    world.start_daemon().await;
    let mut viewer = world.client("test").await;
    let info = &viewer.sessions[&waits];
    assert_eq!(info.state, SessionState::Interrupted);
    assert_eq!(
        info.detail.as_deref(),
        Some("The daemon ended unexpectedly")
    );
    assert!(info.waiting.is_empty());
    viewer
        .until("a stopped agent", |viewer| {
            viewer
                .sessions
                .get(&starts)
                .is_some_and(|info| !info.agent_running && info.state != SessionState::Starting)
        })
        .await;
    assert_eq!(agents_in(&starting) + agents_in(&waiting), 0);

    // Nobody can answer an approval of an agent that is gone.
    viewer.open(&waits, 0).await;
    viewer
        .until("approval", |viewer| viewer.approval().is_some())
        .await;
    let choose = Request::ChooseOption {
        session: waits,
        request: viewer.approval().unwrap().request.clone(),
        option: 0,
    };
    assert_eq!(viewer.refused(choose).await, ErrorCode::AlreadyResolved);
}

#[tokio::test]
async fn an_agent_that_crashes_does_not_affect_other_sessions() {
    let world = World::new().await;
    let crashing = world.repository("crashing", &(script(Agent::Codex, "stream") + "crash 4\n"));
    let working = world.repository("working", &script(Agent::Claude, "stream"));
    let mut viewer = world.client("test").await;
    let crashes = viewer.chat(Agent::Codex, &crashing).await;
    let message = "out of memory".to_owned();
    viewer
        .until_state(&crashes, SessionState::Failed { message })
        .await;
    // What the user saw of the reply is kept.
    assert_eq!(viewer.replies(), ["one two three"]);
    let mut later = world.client("later").await;
    later.open(&crashes, 0).await;
    later
        .until("events", |viewer| !viewer.events.is_empty())
        .await;
    assert_eq!(later.replies(), ["one two three"]);

    let works = later.chat(Agent::Claude, &working).await;
    later.until_state(&works, SessionState::Idle).await;
}

#[tokio::test]
async fn an_idle_agent_is_stopped_and_the_next_prompt_resumes_it() {
    let world = World::with(&[("TEST_IDLE_LIMIT", "400")]).await;
    let busy = r#"then {"type":"system","subtype":"background_tasks_changed","tasks":[{"description":"dev server"}]}"#;
    let with_server = script(Agent::Claude, "stream") + busy;
    let with_server = world.repository("server", &with_server);
    let mut viewer = world.client("test").await;
    let serves = viewer.chat(Agent::Claude, &with_server).await;
    viewer
        .until("a background command", |viewer| {
            viewer
                .sessions
                .get(&serves)
                .is_some_and(|info| info.background == ["dev server"])
        })
        .await;

    for agent in BOTH {
        let folder = world.repository(&format!("{agent:?}"), &script(agent, "stream"));
        let mut viewer = world.client("test").await;
        let id = viewer.chat(agent, &folder).await;
        viewer
            .until_entry("end", ended(TurnOutcome::Completed))
            .await;
        // On a slow computer, it can also have been idle before the prompt.
        viewer.events.clear();
        let is_idle = |entry: &Entry| *entry == Entry::AgentStopped(StopReason::Idle);
        viewer.until_entry("the idle stop", is_idle).await;
        viewer
            .until("a stopped agent", |viewer| {
                !viewer.sessions[&id].agent_running
            })
            .await;
        assert_eq!(viewer.sessions[&id].state, SessionState::Idle);
        assert_eq!(agents_in(&folder), 0);

        viewer.events.clear();
        viewer.prompt(&id).await;
        viewer
            .until_entry("end", ended(TurnOutcome::Completed))
            .await;
        assert!(resumes(agent, &folder), "the conversation was not resumed");
    }
    assert_eq!(
        agents_in(&with_server),
        1,
        "the dev server's agent was stopped"
    );
}

#[tokio::test]
async fn a_second_session_in_a_busy_folder_gets_its_own_worktree() {
    let world = World::new().await;
    let folder = world.repository("repo", "");
    std::fs::create_dir(folder.join("inner")).unwrap();
    std::fs::write(folder.join("inner/file.txt"), "text\n").unwrap();
    git(&folder, &["add", "."]);
    let author = ["-c", "user.name=T", "-c", "user.email=t@example.invalid"];
    let commit = [
        "-c",
        "commit.gpgsign=false",
        "commit",
        "--quiet",
        "-m",
        "Inner",
    ];
    git(&folder, &[&author[..], &commit[..]].concat());

    let mut viewer = world.client("test").await;
    let first = viewer
        .start(Agent::Claude, &folder, Workspace::Automatic)
        .await;
    assert_eq!(first.worktree, None);
    assert_eq!(first.folder, Place::local(&folder));
    viewer.until_state(&first.id, SessionState::Idle).await;

    // Another folder of the same working tree counts as busy too.
    assert!(viewer.inspect(&folder.join("inner")).await.busy);
    let second = viewer
        .start(Agent::Claude, &folder.join("inner"), Workspace::Automatic)
        .await;
    let root = world.location.worktrees.join("repo/claude-1");
    let worktree = second.worktree.clone().unwrap();
    assert_eq!(
        (worktree.name.as_str(), worktree.branch.as_str()),
        ("claude-1", "sente/claude-1")
    );
    assert_eq!(second.folder, Place::local(root.join("inner")));
    assert_eq!(second.project, Place::local(&folder));
    assert_eq!(git(&root, &["branch", "--show-current"]), "sente/claude-1");
    let third = viewer
        .start(Agent::Claude, &folder, Workspace::Automatic)
        .await;
    assert_eq!(third.worktree.unwrap().name, "claude-2");

    viewer.until_state(&second.id, SessionState::Idle).await;
    std::fs::write(root.join("new.txt"), "not committed\n").unwrap();
    let remove = |discard_changes| Request::RemoveWorktree {
        session: second.id.clone(),
        discard_changes,
    };
    assert_eq!(
        viewer.refused(remove(false)).await,
        ErrorCode::UncommittedChanges
    );
    assert!(root.join("new.txt").exists());
    viewer.ok(remove(true)).await;
    assert!(!root.exists());
    assert!(git(&folder, &["branch", "--list", "sente/*"]).contains("sente/claude-1"));
    assert_eq!(viewer.refused(prompt(&second.id)).await, ErrorCode::Failed);

    // A session in the user's own folder has no worktree to remove.
    let session = first.id;
    let discard_changes = true;
    let request = Request::RemoveWorktree {
        session,
        discard_changes,
    };
    assert_eq!(viewer.refused(request).await, ErrorCode::Failed);
    assert!(folder.join("notes.txt").exists());
}

#[tokio::test]
async fn a_worktree_name_is_optional_and_cannot_leave_its_folder() {
    let world = World::new().await;
    let folder = world.repository("repo", "");
    let plain = world.folder.join("plain");
    std::fs::create_dir(&plain).unwrap();
    let mut viewer = world.client("test").await;
    viewer.trust(&folder).await;
    viewer.trust(&plain).await;
    for name in ["", "../up", "a/b", "-x", ".hidden", "a..b", "a.lock", "a b"] {
        let name = Some(name.to_owned());
        let request = new_session(Agent::Claude, &folder, Workspace::NewWorktree { name });
        assert_eq!(viewer.refused(request).await, ErrorCode::Failed);
    }
    // Nothing else is active in the folder, but a worktree was asked for.
    let name = None;
    let request = new_session(Agent::Codex, &folder, Workspace::NewWorktree { name });
    let Reply::Session(info) = viewer.ok(request).await else {
        panic!("no session");
    };
    assert_eq!(info.worktree.unwrap().name, "codex-1");
    let name = Some("fix-1".to_owned());
    let request = new_session(Agent::Claude, &folder, Workspace::NewWorktree { name });
    viewer.ok(request.clone()).await;
    assert_eq!(viewer.refused(request).await, ErrorCode::Failed);
    let name = Some("fix-2".to_owned());
    let request = new_session(Agent::Claude, &plain, Workspace::NewWorktree { name });
    assert_eq!(viewer.refused(request).await, ErrorCode::Failed);
}

#[tokio::test]
async fn ending_the_daemon_stops_every_agent() {
    let mut world = World::new().await;
    let busy = script(Agent::Codex, "stream") + "hold 4\nchild\n";
    let folder = world.repository("repo", &busy);
    let mut viewer = world.client("test").await;
    let id = viewer.chat(Agent::Codex, &folder).await;
    viewer
        .until("text", |viewer| viewer.has_text("one two"))
        .await;
    let force = false;
    assert_eq!(
        viewer
            .refused(Request::Shutdown {
                force,
                keep_terminals: false
            })
            .await,
        ErrorCode::TurnRunning
    );

    viewer
        .ok(Request::Shutdown {
            force: true,
            keep_terminals: false,
        })
        .await;
    let status = world.daemon.take().unwrap().wait().unwrap();
    assert!(status.success());
    assert!(!world.location.socket().exists());
    assert_eq!(agents_in(&folder), 0);
    assert!(!is_running(&lines(folder.join(".children"))[0]));

    world.start_daemon().await;
    let mut viewer = world.client("test").await;
    viewer.until_state(&id, SessionState::Interrupted).await;
    viewer.open(&id, 0).await;
    viewer
        .until_entry("the reason", |entry| {
            *entry == Entry::AgentStopped(StopReason::Asked)
        })
        .await;
}

#[tokio::test]
async fn the_daemon_ends_by_itself_only_when_nobody_needs_it() {
    let mut world = World::with(&[("TEST_LINGER", "1500"), ("TEST_IDLE_LIMIT", "5000")]).await;
    let folder = world.repository("repo", &script(Agent::Claude, "stream"));
    let mut viewer = world.client("test").await;
    let id = viewer.chat(Agent::Claude, &folder).await;
    viewer.until_state(&id, SessionState::Idle).await;
    drop(viewer);

    sleep(Duration::from_millis(3000)).await;
    let mut daemon = world.daemon.take().unwrap();
    assert!(
        daemon.try_wait().unwrap().is_none(),
        "it ended while an agent was running"
    );
    let ended = async {
        while daemon.try_wait().unwrap().is_none() {
            sleep(Duration::from_millis(20)).await;
        }
    };
    timeout(LIMIT, ended).await.expect("it did not end");
    assert_eq!(agents_in(&folder), 0);
}

#[tokio::test]
async fn clients_start_one_daemon_together() {
    let world = World::without_daemon(&[]);
    // Clients start the daemon with their own environment, so a script sets the one for the test.
    let program = world.folder.join("bin/sente");
    let source = format!(
        "#!/bin/sh\necho start >> '{0}/starts'\nexport SENTE_DATA_DIR='{0}/data' \
         PATH=/usr/bin:/bin SHELL='{0}/bin/shell' TEST_LINGER=300\nexec '{HELPER}' \"$@\"\n",
        world.folder.display()
    );
    write_script(&program, &source);
    let sender = Sender {
        client: "test".to_owned(),
        acts_for: ActsFor::Person,
    };
    let connect = || Client::connect_or_start(&world.location, &sender, &program);
    let (first, second, third) = tokio::join!(connect(), connect(), connect());
    let mut viewer = Viewer::new(first.unwrap());
    let mut other = Viewer::new(second.unwrap());
    third.unwrap();
    assert!(!lines(world.folder.join("starts")).is_empty());

    // Both see the same session, so they reached the same daemon.
    viewer.watch().await;
    other.watch().await;
    let folder = world.repository("repo", "");
    let id = viewer
        .start(Agent::Claude, &folder, Workspace::Folder)
        .await
        .id;
    other.until_state(&id, SessionState::Idle).await;
    viewer
        .ok(Request::Shutdown {
            force: true,
            keep_terminals: false,
        })
        .await;
}

#[tokio::test]
async fn only_the_user_can_read_the_daemons_files() {
    let world = World::new().await;
    let folder = world.repository("repo", &script(Agent::Claude, "stream"));
    let mut viewer = world.client("test").await;
    let id = viewer.chat(Agent::Claude, &folder).await;
    viewer.until_state(&id, SessionState::Idle).await;

    let mode = |path: &Path| std::fs::metadata(path).unwrap().permissions().mode() & 0o777;
    let data = world.folder.join("data");
    assert_eq!(mode(&data), 0o700);
    assert_eq!(mode(&world.location.socket()), 0o600);
    for name in ["sente.db", "sente.db-wal", "sente.db-shm"] {
        assert_eq!(mode(&data.join(name)), 0o600, "{name}");
    }
}

#[tokio::test]
async fn a_login_shell_that_fails_is_reported() {
    for (end, limit, expected) in [
        ("exit 1", "15000", "exited too early"),
        ("sleep 30", "3000", "within 3 seconds"),
    ] {
        let mut world = World::without_daemon(&[("TEST_SHELL_LIMIT", limit)]);
        world.write_shell(end);
        let folder = world.repository("repo", "");
        world.start_daemon().await;
        let mut viewer = world.client("test").await;
        let request = Request::InspectFolder(Place::local(&folder));
        let error = viewer.request(request.clone()).await.unwrap_err();
        assert!(error.message.contains(expected), "{}", error.message);

        // It is asked again next time, so fixing the setup is enough.
        world.write_shell("exec /bin/sh -c \"$4\"");
        viewer.ok(request).await;
    }
}

#[tokio::test]
async fn a_missing_agent_is_reported_in_its_session() {
    let world = World::new().await;
    std::fs::remove_file(world.folder.join("bin/codex")).unwrap();
    let folder = world.repository("repo", "");
    let mut viewer = world.client("test").await;
    let id = viewer
        .start(Agent::Codex, &folder, Workspace::Folder)
        .await
        .id;
    viewer
        .until("a failure", |viewer| {
            let state = viewer.sessions.get(&id).map(|info| &info.state);
            matches!(state, Some(SessionState::Failed { message }) if !message.is_empty())
        })
        .await;
}

#[tokio::test]
async fn unfinished_tools_are_closed_when_the_agent_is_stopped() {
    let world = World::new().await;
    let folder = world.repository("repo", &script(Agent::Codex, "interrupt"));
    let mut viewer = world.client("test").await;
    let id = viewer.chat(Agent::Codex, &folder).await;
    let is_tool = |entry: &Entry| matches!(entry, Entry::Agent(EventKind::ToolStarted { .. }));
    viewer.until_entry("a command", is_tool).await;
    let session = id.clone();
    viewer.ok(Request::StopAgent { session }).await;
    viewer.until_state(&id, SessionState::Interrupted).await;
    let is_closed = |entry: &Entry| {
        let interrupted = ToolOutcome::Interrupted;
        matches!(entry, Entry::Agent(EventKind::ToolFinished { outcome, .. }) if *outcome == interrupted)
    };
    viewer
        .until_entry("the end of the command", is_closed)
        .await;
    assert_eq!(agents_in(&folder), 0);
}
