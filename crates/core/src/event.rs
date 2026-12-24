//! The event model shared by every agent.

use std::sync::Arc;

use serde::{Deserialize, Serialize};
use serde_json::Value;
use ts_rs::TS;

/// Something an agent reported, together with the message it came from.
#[derive(Debug, Clone)]
pub struct Event {
    pub kind: EventKind,
    /// The original message, exactly as sent. One message can produce several events.
    pub raw: Arc<str>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, TS)]
#[serde(tag = "type", content = "data", rename_all = "snake_case")]
#[ts(export, export_to = "api.ts")]
pub enum EventKind {
    /// The session accepts prompts.
    Ready(Ready),
    /// The login the agent is really using. Can arrive again if it changes.
    Login(LoginKind),
    TurnStarted,
    TurnEnded(TurnOutcome),
    /// Part of a reply. `item` matches the [`EventKind::Text`] that will replace it.
    TextDelta {
        item: String,
        text: String,
    },
    /// A finished piece of a reply.
    Text {
        item: String,
        text: String,
    },
    ToolStarted {
        id: String,
        /// A short name for the tool, such as `Bash` or `Edit`.
        name: String,
        /// One line describing the call, such as the command.
        summary: String,
    },
    /// Output from a tool that is still running. The start can be missing, because Codex does not
    /// send what was printed before it reported the tool.
    ToolOutput {
        id: String,
        text: String,
    },
    ToolFinished {
        id: String,
        outcome: ToolOutcome,
        /// The complete output, which replaces any [`EventKind::ToolOutput`].
        output: String,
    },
    /// The agent's own reviewer decided about a risky action without asking the user. Claude
    /// reports only the actions it blocked.
    ActionReviewed {
        tool: Option<String>,
        allowed: bool,
        reason: String,
    },
    ApprovalRequested(Approval),
    /// The turn may end while a question is still open. Answering it then starts a new turn.
    QuestionsAsked {
        request: String,
        questions: Vec<Question>,
    },
    /// An approval or question no longer needs an answer.
    RequestResolved {
        request: String,
    },
    PlanUsage(PlanUsage),
    Error {
        message: String,
        will_retry: bool,
    },
    /// Everything still running after the turn that started it, such as a dev server. Replaces
    /// the previous list.
    BackgroundCommands {
        running: Vec<String>,
    },
    /// Something in the user's own setup that changes how this session behaves.
    Notice {
        message: String,
    },
    /// A message with no shared meaning. `name` is the agent's name for it.
    Other {
        name: String,
        /// Part of something that will also be reported as a whole.
        partial: bool,
    },
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, TS)]
#[ts(export, export_to = "api.ts")]
pub struct Ready {
    /// The agent's own session ID, used to resume.
    pub native_id: String,
    pub version: String,
    pub login: LoginKind,
    /// The plan name, if the login is a subscription.
    pub plan: Option<String>,
    /// Older sessions have stored a `models` field, which only had names.
    #[serde(default)]
    pub available_models: Vec<Model>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[ts(export, export_to = "api.ts")]
pub struct Model {
    /// What the agent accepts as its model.
    pub id: String,
    pub name: String,
    pub description: String,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "snake_case")]
#[ts(export, export_to = "api.ts")]
pub enum LoginKind {
    Subscription,
    ApiKey,
    /// Not signed in, or a login this version does not know.
    Unknown,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(tag = "type", content = "data", rename_all = "snake_case")]
#[ts(export, export_to = "api.ts")]
pub enum TurnOutcome {
    Completed,
    /// Stopped because we asked.
    Interrupted,
    /// Stopped by the agent, for example after its reviewer blocked too many actions.
    StoppedByAgent {
        reason: String,
    },
    Failed {
        message: String,
    },
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "snake_case")]
#[ts(export, export_to = "api.ts")]
pub enum ToolOutcome {
    Succeeded,
    Failed,
    /// Refused by the user or by the agent's reviewer.
    Denied,
    Interrupted,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, TS)]
#[ts(export, export_to = "api.ts")]
pub struct Approval {
    pub request: String,
    /// One line describing the action, such as the command.
    pub summary: String,
    pub reason: Option<String>,
    /// The answers this agent accepts for this request.
    pub options: Vec<ApprovalOption>,
}

impl Approval {
    pub fn option(&self, kind: ApprovalKind) -> Option<&ApprovalOption> {
        self.options.iter().find(|option| option.kind == kind)
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, TS)]
#[ts(export, export_to = "api.ts")]
pub struct ApprovalOption {
    pub kind: ApprovalKind,
    pub label: String,
    /// The agent's own answer, sent back unchanged. Clients of the daemon never see it. They choose
    /// an option by its position.
    #[serde(skip)]
    pub answer: Value,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "snake_case")]
#[ts(export, export_to = "api.ts")]
pub enum ApprovalKind {
    AllowOnce,
    /// Allows this and similar actions later. The label says for how long.
    AllowAndRemember,
    Deny,
    DenyAndStop,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, TS)]
#[ts(export, export_to = "api.ts")]
pub struct Question {
    pub id: String,
    pub header: String,
    pub text: String,
    pub choices: Vec<Choice>,
    pub multiple: bool,
    /// Accepts an answer that is not one of the choices.
    pub free_text: bool,
    /// The answer should not be shown while typing.
    pub secret: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[ts(export, export_to = "api.ts")]
pub struct Choice {
    pub label: String,
    pub description: String,
}

/// The chosen answers to one question.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[ts(export, export_to = "api.ts")]
pub struct QuestionAnswer {
    pub question: String,
    pub answers: Vec<String>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, TS)]
#[ts(export, export_to = "api.ts")]
pub struct PlanUsage {
    /// The limit is reached, so new turns will fail.
    pub exhausted: bool,
    pub windows: Vec<UsageWindow>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, TS)]
#[ts(export, export_to = "api.ts")]
pub struct UsageWindow {
    /// How long the window is, such as `5 hours`.
    pub name: String,
    pub used_percent: f64,
    /// Unix time in seconds.
    pub resets_at: Option<i64>,
}

/// What an agent can do. The UI reads these and never the agent's name.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, TS)]
#[ts(export, export_to = "api.ts")]
pub struct Capabilities {
    /// Commands report their output while they run.
    pub streams_tool_output: bool,
}
