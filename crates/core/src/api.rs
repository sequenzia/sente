//! The daemon protocol, the same for every client.
//!
//! Each side sends one JSON message per line. A client sends [`ClientMessage`]s, starting with
//! [`Request::Hello`]. The daemon answers each one and also sends updates that nobody asked for.
//!
//! A terminal needs a connection of its own, because it carries bytes instead of messages. See
//! [`Request::AttachTerminal`].

use std::path::PathBuf;

use serde::{Deserialize, Serialize};
use ts_rs::TS;

use crate::adapter::{Agent, Mode};
use crate::event::{Approval, Capabilities, EventKind, Model, PlanUsage, Question, QuestionAnswer};

/// Raised when an older client or daemon could misunderstand a message.
pub const PROTOCOL_VERSION: u32 = 5;

/// The only host until agents can run on other machines.
pub const LOCAL_HOST: &str = "local";

#[derive(Debug, Clone, Serialize, Deserialize, TS)]
#[ts(export, export_to = "api.ts")]
pub struct ClientMessage {
    /// Chosen by the client and repeated in the answer.
    pub id: u64,
    pub request: Request,
}

#[derive(Debug, Clone, Serialize, Deserialize, TS)]
#[serde(tag = "type", content = "data", rename_all = "snake_case")]
#[ts(export, export_to = "api.ts")]
pub enum Request {
    /// Answered with [`Reply::Welcome`].
    Hello(Hello),
    /// Answered with [`Reply::Overview`]. After that, the daemon sends each change.
    WatchSessions,
    /// Sends the events after number `after`, then new ones as they happen. Anything unfinished,
    /// such as half a reply, is sent again from its start, so a client drops what it had of it.
    OpenSession {
        session: String,
        after: u64,
    },
    CloseSession {
        session: String,
    },
    /// Answered with [`Reply::Folders`].
    ListFolders(Place),
    /// Answered with [`Reply::Folder`].
    InspectFolder(Place),
    /// The user agrees that agents may run code from this folder's project.
    TrustFolder(Place),
    /// Answered with [`Reply::Session`] before the agent is ready. Prompts can be sent right away.
    StartSession(NewSession),
    /// Starts the agent again first if its process was stopped.
    Prompt {
        session: String,
        text: String,
    },
    /// Stops the running turn and keeps the agent.
    Interrupt {
        session: String,
    },
    /// Answers an approval. `option` is a position in its list of options.
    ChooseOption {
        session: String,
        request: String,
        option: usize,
    },
    AnswerQuestions {
        session: String,
        request: String,
        answers: Vec<QuestionAnswer>,
    },
    /// Stops the agent and everything it started. The next prompt continues the conversation.
    StopAgent {
        session: String,
    },
    /// Removes the session's worktree and keeps its branch.
    RemoveWorktree {
        session: String,
        discard_changes: bool,
    },
    /// Everything the session changed since it started. Answered with [`Reply::Changes`].
    ListChanges {
        session: String,
    },
    /// What changed in one file. Answered with [`Reply::Change`].
    ShowChange {
        session: String,
        /// From [`Changes::snapshot`].
        snapshot: String,
        since: Since,
        path: String,
    },
    /// Commits some of the uncommitted files as they were in the snapshot, with the user's own
    /// hooks and signature. Refused while the agent is working. Answered with [`Reply::Changes`].
    Commit {
        session: String,
        snapshot: String,
        message: String,
        /// From [`Changes::uncommitted`].
        paths: Vec<String>,
    },
    /// Where the session's branch goes. This asks the server, so it can take a moment. Answered
    /// with [`Reply::Remote`].
    InspectRemote {
        session: String,
    },
    /// Pushes the session's branch to the same name, and never to the default branch. Answered with
    /// [`Reply::Remote`].
    Push {
        session: String,
    },
    /// Answered with [`Reply::PullRequest`].
    OpenPullRequest {
        session: String,
        new: NewPullRequest,
    },
    /// Continues a chat in the agent's own terminal, which cannot be undone. Without `stop_work`,
    /// this is refused while a turn or a command is running, because both would end.
    MoveToTerminal {
        session: String,
        screen: Screen,
        stop_work: bool,
    },
    /// Starts the program of a terminal session again after it has ended.
    StartTerminal {
        session: String,
        screen: Screen,
    },
    /// Must directly follow [`Request::Hello`] on a connection of its own. Once this is accepted,
    /// the connection carries only [`frames`](crate::frames).
    AttachTerminal {
        session: String,
        screen: Screen,
        /// How many lines to send from above the picture.
        history: u32,
    },
    /// Stops every agent and the daemon. Without `force`, this is refused while a turn is running
    /// that would end. Accepted from any protocol version, so that a new client can replace an old
    /// daemon.
    Shutdown {
        force: bool,
        /// Terminals run on without the daemon, and the next one finds them again.
        #[serde(default)]
        keep_terminals: bool,
    },
}

#[derive(Debug, Clone, Serialize, Deserialize, TS)]
#[ts(export, export_to = "api.ts")]
pub struct Hello {
    pub protocol: u32,
    pub sender: Sender,
}

/// Who sent a prompt or an answer.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[ts(export, export_to = "api.ts")]
pub struct Sender {
    /// The client's name, such as `cli`.
    pub client: String,
    pub acts_for: ActsFor,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "snake_case")]
#[ts(export, export_to = "api.ts")]
pub enum ActsFor {
    Person,
    Automation,
}

/// A folder on one host.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[ts(export, export_to = "api.ts")]
pub struct Place {
    pub host: String,
    /// In a request, this can start with `~` for the user's home folder.
    pub path: PathBuf,
}

impl Place {
    pub fn local(path: impl Into<PathBuf>) -> Self {
        Self {
            host: LOCAL_HOST.to_owned(),
            path: path.into(),
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize, TS)]
#[ts(export, export_to = "api.ts")]
pub struct NewSession {
    pub agent: Agent,
    pub mode: Mode,
    pub model: Option<String>,
    pub effort: Option<String>,
    pub folder: Place,
    pub workspace: Workspace,
    /// Starts the agent in its own terminal, with this screen, instead of in a chat.
    #[serde(default)]
    pub terminal: Option<Screen>,
}

/// What a terminal's program has to know about the window that shows it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[ts(export, export_to = "api.ts")]
pub struct Screen {
    pub size: TerminalSize,
    pub colors: Option<Colors>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, TS)]
#[ts(export, export_to = "api.ts")]
pub struct TerminalSize {
    pub columns: u16,
    pub rows: u16,
}

impl TerminalSize {
    /// A window that is just opening can have no size yet, and a huge one would only cost memory.
    pub fn is_usable(self) -> bool {
        let usable = 1..=1000;
        usable.contains(&self.columns) && usable.contains(&self.rows)
    }
}

/// Colors as `#rrggbb`. Agents choose a light or dark design by them.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[ts(export, export_to = "api.ts")]
pub struct Colors {
    pub foreground: String,
    pub background: String,
}

/// Where a new session works.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(tag = "type", content = "data", rename_all = "snake_case")]
#[ts(export, export_to = "api.ts")]
pub enum Workspace {
    /// The folder itself, or a new worktree if another session is active there.
    Automatic,
    Folder,
    /// Without a name, the daemon chooses one.
    NewWorktree {
        name: Option<String>,
    },
}

#[derive(Debug, Clone, Serialize, Deserialize, TS)]
#[serde(tag = "type", content = "data", rename_all = "snake_case")]
#[ts(export, export_to = "api.ts")]
pub enum DaemonMessage {
    /// The request with this ID was accepted.
    Reply {
        id: u64,
        reply: Reply,
    },
    /// The request with this ID was refused and changed nothing.
    Refused {
        id: u64,
        error: ApiError,
    },
    /// A session is new or has changed.
    Session(Box<SessionInfo>),
    PlanUsage(AgentUsage),
    Models(AgentModels),
    /// What happened in an open session, oldest first.
    Events {
        session: String,
        events: Vec<SessionEvent>,
    },
}

#[derive(Debug, Clone, Serialize, Deserialize, TS)]
#[serde(tag = "type", content = "data", rename_all = "snake_case")]
#[ts(export, export_to = "api.ts")]
pub enum Reply {
    Done,
    Welcome(Welcome),
    Overview(Overview),
    Folders(FolderList),
    Folder(FolderInfo),
    Session(Box<SessionInfo>),
    Changes(Changes),
    Change(Change),
    Remote(Remote),
    PullRequest(PullRequest),
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[ts(export, export_to = "api.ts")]
pub struct Welcome {
    pub protocol: u32,
    /// The version of the daemon program. A newer client may want to replace it.
    pub version: String,
    /// Replacing the daemon would cut off a turn. Terminals do not count, because they run on.
    pub turn_running: bool,
}

/// Every session on every host, and what is left of the user's plans.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, TS)]
#[ts(export, export_to = "api.ts")]
pub struct Overview {
    pub sessions: Vec<SessionInfo>,
    pub usage: Vec<AgentUsage>,
    pub models: Vec<AgentModels>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, TS)]
#[ts(export, export_to = "api.ts")]
pub struct AgentUsage {
    pub agent: Agent,
    pub usage: PlanUsage,
}

/// What an agent offered when it last started. Agents that never ran are not known yet.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[ts(export, export_to = "api.ts")]
pub struct AgentModels {
    pub agent: Agent,
    pub models: Vec<Model>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[ts(export, export_to = "api.ts")]
pub struct ApiError {
    pub code: ErrorCode,
    /// A sentence for the user.
    pub message: String,
}

impl ApiError {
    pub fn new(code: ErrorCode, message: impl Into<String>) -> Self {
        Self {
            code,
            message: message.into(),
        }
    }
}

impl From<anyhow::Error> for ApiError {
    fn from(error: anyhow::Error) -> Self {
        Self::new(ErrorCode::Failed, format!("{error:#}"))
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "snake_case")]
#[ts(export, export_to = "api.ts")]
pub enum ErrorCode {
    /// The user has not agreed to trust this folder's project yet.
    NotTrusted,
    /// Someone else answered first, or the agent no longer needs an answer.
    AlreadyResolved,
    TurnRunning,
    UncommittedChanges,
    /// The session does not work in a Git repository.
    NoRepository,
    /// The files are no longer as the client saw them. It has to list the changes again.
    ChangedSince,
    /// The program of this terminal has ended.
    TerminalEnded,
    WrongVersion,
    Failed,
}

/// What is in a folder, for choosing where a session works.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[ts(export, export_to = "api.ts")]
pub struct FolderList {
    pub folder: Place,
    pub parent: Option<Place>,
    /// By name, without hidden ones.
    pub subfolders: Vec<Subfolder>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[ts(export, export_to = "api.ts")]
pub struct Subfolder {
    pub name: String,
    pub folder: Place,
    /// False for a few folders in the user's home, which are not checked.
    pub is_repository: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[ts(export, export_to = "api.ts")]
pub struct FolderInfo {
    pub folder: Place,
    /// The main repository of the folder, or the folder itself outside Git. Trust covers all of it.
    pub project: Place,
    pub is_repository: bool,
    pub trusted: bool,
    /// Another session is active in this folder.
    pub busy: bool,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, TS)]
#[ts(export, export_to = "api.ts")]
pub struct SessionInfo {
    pub id: String,
    pub agent: Agent,
    pub capabilities: Capabilities,
    #[serde(default)]
    pub interface: Interface,
    pub mode: Mode,
    pub model: Option<String>,
    pub effort: Option<String>,
    pub project: Place,
    pub folder: Place,
    pub worktree: Option<Worktree>,
    /// The start of the first prompt, or what the agent calls its terminal.
    pub title: Option<String>,
    pub state: SessionState,
    /// One line: the last thing the agent started in this turn, why it needs the user, or why the
    /// turn was cut off.
    pub detail: Option<String>,
    /// What the agent needs an answer to, oldest first. Always empty for a terminal, where the user
    /// answers the agent directly.
    #[serde(default)]
    pub waiting: Vec<OpenRequest>,
    /// False if the agent's process has ended. The next prompt starts it again, or
    /// [`Request::StartTerminal`] in a terminal.
    pub agent_running: bool,
    /// Commands still running after the turn that started them.
    pub background: Vec<String>,
    pub last_event: u64,
    /// Unix time in milliseconds.
    pub created_at: i64,
    pub changed_at: i64,
}

/// How the user works with an agent. A chat can become a terminal, but not the other way around.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "snake_case")]
#[ts(export, export_to = "api.ts")]
pub enum Interface {
    #[default]
    Chat,
    Terminal,
}

/// An approval or question that nobody has answered yet.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, TS)]
#[serde(tag = "type", content = "data", rename_all = "snake_case")]
#[ts(export, export_to = "api.ts")]
pub enum OpenRequest {
    Approval(Approval),
    Questions {
        request: String,
        questions: Vec<Question>,
    },
}

impl OpenRequest {
    pub fn request(&self) -> &str {
        match self {
            Self::Approval(approval) => &approval.request,
            Self::Questions { request, .. } => request,
        }
    }
}

/// A worktree that Sente created for one session.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[ts(export, export_to = "api.ts")]
pub struct Worktree {
    pub name: String,
    pub branch: String,
    pub removed: bool,
}

/// What a session changed, as it was at one moment.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[ts(export, export_to = "api.ts")]
pub struct Changes {
    /// Names exactly this state of the files, and stays the same until something changes. Older
    /// ones are forgotten after a while.
    pub snapshot: String,
    /// Missing if no branch is checked out.
    pub branch: Option<String>,
    /// The session works in a folder of the user, so others may have made some of the changes.
    pub shared: bool,
    /// Made since the session started, newest first. Only the last ones, if there are many.
    pub commits: Vec<Commit>,
    /// Everything since the session started, committed or not.
    pub since_start: Vec<ChangedFile>,
    pub uncommitted: Vec<ChangedFile>,
    /// What is missing above because Git could not read it, in its own words.
    pub problems: Vec<String>,
}

/// What to compare the files with.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "snake_case")]
#[ts(export, export_to = "api.ts")]
pub enum Since {
    Start,
    LastCommit,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[ts(export, export_to = "api.ts")]
pub struct Commit {
    pub id: String,
    /// The first line of its message.
    pub title: String,
    /// Unix time in seconds.
    pub at: i64,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[ts(export, export_to = "api.ts")]
pub struct ChangedFile {
    /// From the top folder of the working tree.
    pub path: String,
    pub kind: ChangeKind,
    /// Missing for files that are not text.
    pub lines: Option<ChangedLines>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(tag = "type", content = "data", rename_all = "snake_case")]
#[ts(export, export_to = "api.ts")]
pub enum ChangeKind {
    Added,
    Changed,
    Deleted,
    /// Its content can have changed too.
    Renamed {
        from: String,
    },
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, TS)]
#[ts(export, export_to = "api.ts")]
pub struct ChangedLines {
    pub added: u32,
    pub removed: u32,
}

/// Where a session's branch goes when it is pushed.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[ts(export, export_to = "api.ts")]
pub struct Remote {
    /// Without a login.
    pub address: String,
    pub branch: String,
    /// As the server says now. Missing if it does not say.
    pub default_branch: Option<String>,
    pub unpushed: Unpushed,
    /// Why this branch cannot be pushed, if so.
    pub refusal: Option<String>,
    pub pull_requests: PullRequests,
}

/// What the server does not have yet.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(tag = "type", content = "data", rename_all = "snake_case")]
#[ts(export, export_to = "api.ts")]
pub enum Unpushed {
    Nothing,
    NewBranch {
        commits: u32,
    },
    Commits {
        commits: u32,
    },
    /// The server has commits of this branch that are missing here.
    Diverged,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(tag = "type", content = "data", rename_all = "snake_case")]
#[ts(export, export_to = "api.ts")]
pub enum PullRequests {
    Available {
        /// The owner and the name.
        repository: String,
        /// The one that this branch already has.
        open: Option<PullRequest>,
    },
    Unavailable {
        reason: String,
    },
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[ts(export, export_to = "api.ts")]
pub struct PullRequest {
    pub number: u64,
    pub url: String,
    pub title: String,
    pub draft: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[ts(export, export_to = "api.ts")]
pub struct NewPullRequest {
    pub title: String,
    pub body: String,
    pub draft: bool,
    /// Where the user saw that it goes. It is refused if that is no longer the case.
    pub repository: String,
    pub into: String,
}

/// What changed in one file.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(tag = "type", content = "data", rename_all = "snake_case")]
#[ts(export, export_to = "api.ts")]
pub enum Change {
    /// In Git's own format, from the first `@@` on. Empty if the content is the same.
    Text { patch: String },
    /// With the size in bytes before and after.
    Binary {
        before: Option<u64>,
        after: Option<u64>,
    },
    /// More than a client can show.
    TooLarge,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(tag = "type", content = "data", rename_all = "snake_case")]
#[ts(export, export_to = "api.ts")]
pub enum SessionState {
    /// The agent is not ready yet.
    Starting,
    Working,
    /// An approval or question is waiting, even if the turn has ended.
    NeedsYou,
    /// Ready for a prompt.
    Idle,
    UsageLimit {
        /// Unix time in seconds.
        resets_at: Option<i64>,
    },
    /// The last turn was cut off by the user, a crash or a restart.
    Interrupted,
    Failed {
        message: String,
    },
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, TS)]
#[ts(export, export_to = "api.ts")]
pub struct SessionEvent {
    /// Counts up from 1 in each session. Missing for a piece of something unfinished, which is
    /// not stored.
    pub number: Option<u64>,
    /// Unix time in milliseconds.
    pub at: i64,
    pub entry: Entry,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, TS)]
#[serde(tag = "type", content = "data", rename_all = "snake_case")]
#[ts(export, export_to = "api.ts")]
pub enum Entry {
    Agent(EventKind),
    Prompt {
        text: String,
        from: Sender,
    },
    OptionChosen {
        request: String,
        label: String,
        from: Sender,
    },
    /// Answers to secret questions are left out.
    QuestionsAnswered {
        request: String,
        answers: Vec<QuestionAnswer>,
        from: Sender,
    },
    InterruptAsked {
        from: Sender,
    },
    /// The agent runs in its own terminal from here on. What happens there is not in this log.
    TerminalStarted {
        from: Sender,
    },
    /// The agent's process has ended. Nothing it had started or asked is open any more.
    AgentStopped(StopReason),
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(tag = "type", content = "data", rename_all = "snake_case")]
#[ts(export, export_to = "api.ts")]
pub enum StopReason {
    /// It had nothing to do for a while.
    Idle,
    Asked,
    /// To continue in a terminal. If that cannot be started, the session stays a chat.
    Moved,
    /// The daemon ended without stopping it first.
    DaemonLost,
    /// What ran the terminal has ended, for example because the computer was restarted.
    TerminalLost,
    /// It ended by itself.
    Exited {
        message: String,
    },
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;
    use crate::event::{ApprovalKind, ApprovalOption};

    #[test]
    fn a_request_without_data_is_just_its_type() {
        let message = json!({"id": 1, "request": {"type": "watch_sessions"}});
        let parsed: ClientMessage = serde_json::from_value(message.clone()).unwrap();
        assert!(matches!(parsed.request, Request::WatchSessions));
        assert_eq!(json!(parsed), message);
    }

    #[test]
    fn clients_never_see_the_agents_own_answer() {
        let entry = Entry::Agent(EventKind::ApprovalRequested(Approval {
            request: "1".to_owned(),
            summary: "rm -rf build".to_owned(),
            reason: None,
            options: vec![ApprovalOption {
                kind: ApprovalKind::AllowOnce,
                label: "Allow once".to_owned(),
                answer: json!({"decision": "accept"}),
            }],
        }));
        let sent = json!(entry).to_string();
        assert!(
            sent.contains("Allow once") && !sent.contains("accept"),
            "{sent}"
        );
        serde_json::from_str::<Entry>(&sent).unwrap();
    }
}
