//! What an adapter has to provide.
//!
//! Adapters only translate. They never do any I/O, so recorded sessions can be replayed through
//! them in tests.

use std::path::{Path, PathBuf};
use std::sync::Arc;

use anyhow::Result;
use serde::{Deserialize, Serialize};
use serde_json::Value;
use tokio::process::Command;
use ts_rs::TS;
use uuid::Uuid;

use crate::environment::Login;
use crate::event::{Event, EventKind, QuestionAnswer};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize, TS)]
#[serde(rename_all = "snake_case")]
#[ts(export, export_to = "api.ts")]
pub enum Agent {
    Claude,
    Codex,
}

/// How much the agent may do before asking.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "snake_case")]
#[ts(export, export_to = "api.ts")]
pub enum Mode {
    /// The agent's own reviewer decides about risky actions.
    Auto,
    /// The user decides about risky actions.
    Ask,
    /// The agent plans and does not make changes.
    Plan,
}

#[derive(Debug, Clone)]
pub struct StartOptions {
    pub cwd: PathBuf,
    /// The main repository of `cwd`, or `cwd` itself. The user must have agreed to trust it,
    /// because agents run code from it without asking.
    pub project: PathBuf,
    pub mode: Mode,
    pub login: Login,
    pub model: Option<String>,
    pub effort: Option<String>,
    /// The agent's own ID of a session to continue.
    pub resume: Option<String>,
    /// The agent's own terminal continues this session, so it has to find these settings there.
    pub for_terminal: bool,
    /// Added to the end of the launch command.
    pub extra_args: Vec<String>,
}

/// The result of handling one message or request.
#[derive(Debug, Default)]
pub struct Step {
    pub events: Vec<Event>,
    /// Messages to send to the agent, in order.
    pub send: Vec<String>,
}

impl Step {
    pub(crate) fn event(raw: &Arc<str>, kind: EventKind) -> Self {
        let mut step = Self::default();
        step.push(raw, kind);
        step
    }

    pub(crate) fn push(&mut self, raw: &Arc<str>, kind: EventKind) {
        self.events.push(Event {
            kind,
            raw: Arc::clone(raw),
        });
    }

    pub(crate) fn reply(&mut self, message: &Value) {
        self.send.push(message.to_string());
    }
}

/// Translates between one agent's messages and the shared event model.
pub trait Adapter: Send {
    /// The command that launches `program`, without changes to the environment.
    fn command(&self, program: &Path) -> Result<Command>;

    /// The arguments that open this session in the agent's own terminal.
    fn terminal_args(&self) -> Vec<String>;

    /// Messages to send as soon as the agent has started.
    fn open(&mut self) -> Step;

    fn receive(&mut self, line: Arc<str>) -> Step;

    /// Starts a turn. Fails if one is running.
    fn prompt(&mut self, text: &str) -> Result<Step>;

    /// Stops the running turn. Does nothing if there is none, because the turn may have just ended.
    fn interrupt(&mut self) -> Step;

    /// Answers an approval with the `answer` of one of its options.
    fn answer_approval(&mut self, request: &str, answer: Value) -> Result<Step>;

    fn answer_questions(&mut self, request: &str, answers: &[QuestionAnswer]) -> Result<Step>;
}

/// Tells the IDs of one agent process from those of the next. Agents count from the start again when
/// a session is resumed, and an old answer must never reach a new request.
pub(crate) fn new_run() -> String {
    let mut run = Uuid::new_v4().simple().to_string();
    run.truncate(8);
    run
}

/// The text at `pointer`, or an empty string.
pub(crate) fn text<'a>(value: &'a Value, pointer: &str) -> &'a str {
    value
        .pointer(pointer)
        .and_then(Value::as_str)
        .unwrap_or_default()
}

pub(crate) fn list<'a>(value: &'a Value, pointer: &str) -> &'a [Value] {
    value
        .pointer(pointer)
        .and_then(Value::as_array)
        .map(Vec::as_slice)
        .unwrap_or_default()
}
