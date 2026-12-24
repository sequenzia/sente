//! Codex, through `codex app-server` with JSON-RPC lines on stdin and stdout.

use std::collections::{HashMap, HashSet};
use std::path::Path;
use std::sync::Arc;

use anyhow::{Context, Result, bail, ensure};
use codex_codes::{AppServerBuilder, JsonRpcMessage, RequestId};
use serde_json::{Map, Value, json};
use tokio::process::Command;

use crate::adapter::{Adapter, Mode, StartOptions, Step, list, new_run, text};
use crate::claude::choices;
use crate::environment::Login;
use crate::event::{
    Approval, ApprovalKind, ApprovalOption, Capabilities, Choice, EventKind, LoginKind, Model,
    PlanUsage, Question, QuestionAnswer, Ready, ToolOutcome, TurnOutcome, UsageWindow,
};

/// JSON-RPC's code for a method the receiver does not have.
const METHOD_NOT_FOUND: i64 = -32601;

/// Requests we send whose response matters.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Call {
    Initialize,
    ReadAccount,
    ListModels,
    ReadConfig,
    OpenThread,
    NameThread,
    StoreSettings,
    StartTurn,
    Steer,
    Interrupt,
    ListTerminals,
    TerminateTerminal,
}

/// A request waiting for an answer from the user.
enum Pending {
    /// Codex waits for a response with this ID.
    Request(RequestId),
    /// Codex asked in a message, with these questions, and may have carried on or ended the turn.
    Message(Vec<Question>),
}

#[derive(Default)]
enum Turn {
    #[default]
    None,
    /// Requested, but Codex has not given it an ID yet.
    Starting {
        interrupt: bool,
    },
    Running {
        id: String,
    },
}

pub struct Codex {
    options: StartOptions,
    calls: HashMap<i64, Call>,
    next_id: i64,
    version: String,
    account: Option<Value>,
    models: Option<Vec<Model>>,
    /// The user's own settings say whether to trust this folder.
    has_trust_level: bool,
    /// Empty until Codex has opened the thread.
    thread: String,
    /// The agent's own terminal can continue the thread as it is.
    settings_stored: bool,
    /// The model Codex chose, which Plan mode has to repeat.
    model: String,
    turn: Turn,
    /// Makes the names of requests unique, because Codex counts them from 0 in every process.
    run: String,
    /// Whether we asked for the current turn to stop.
    stop_requested: bool,
    /// The latest message from Codex's reviewer. It is the only place that says why Codex stopped
    /// a turn by itself.
    reviewer_message: String,
    /// Tools started in the current turn that have not finished, with their type and summary.
    open_tools: HashMap<String, (String, String)>,
    /// Commands still running after the turn that started them, in the order they were left.
    background: Vec<(String, String)>,
    /// Commands left running by an interrupted turn.
    abandoned: HashSet<String>,
    pending: HashMap<String, Pending>,
    /// An answer sent to the running turn, kept until Codex confirms it arrived in time.
    steering: Option<String>,
    /// An answer that arrived too late, to be sent as the next prompt.
    late_answer: Option<String>,
}

impl Codex {
    pub const CAPABILITIES: Capabilities = Capabilities {
        streams_tool_output: true,
    };

    pub fn new(options: StartOptions) -> Self {
        Self {
            calls: HashMap::new(),
            next_id: 0,
            version: String::new(),
            account: None,
            models: None,
            has_trust_level: false,
            settings_stored: !options.for_terminal,
            options,
            thread: String::new(),
            model: String::new(),
            turn: Turn::None,
            run: new_run(),
            stop_requested: false,
            reviewer_message: String::new(),
            open_tools: HashMap::new(),
            background: Vec::new(),
            abandoned: HashSet::new(),
            pending: HashMap::new(),
            steering: None,
            late_answer: None,
        }
    }

    fn call(&mut self, step: &mut Step, call: Call, params: Value) {
        self.next_id += 1;
        self.calls.insert(self.next_id, call);
        let method = match call {
            Call::Initialize => "initialize",
            Call::ReadAccount => "account/read",
            Call::ListModels => "model/list",
            Call::ReadConfig => "config/read",
            Call::OpenThread if self.options.resume.is_some() => "thread/resume",
            Call::OpenThread => "thread/start",
            Call::NameThread => "thread/name/set",
            Call::StoreSettings => "thread/settings/update",
            Call::StartTurn => "turn/start",
            Call::Steer => "turn/steer",
            Call::Interrupt => "turn/interrupt",
            Call::ListTerminals => "thread/backgroundTerminals/list",
            Call::TerminateTerminal => "thread/backgroundTerminals/terminate",
        };
        step.reply(&json!({"id": self.next_id, "method": method, "params": params}));
    }

    /// What the user's own settings say about this folder.
    fn trust_level<'a>(&self, projects: &'a Value) -> Option<&'a str> {
        [&self.options.cwd, &self.options.project]
            .iter()
            .find_map(|folder| projects[folder.to_string_lossy().as_ref()]["trust_level"].as_str())
    }

    /// Who decides about risky actions.
    fn reviewer(&self) -> &'static str {
        match self.options.mode {
            Mode::Auto => "auto_review",
            Mode::Ask | Mode::Plan => "user",
        }
    }

    fn plan_mode(&self) -> Value {
        json!({
            "mode": "plan",
            "settings": {
                "model": self.model,
                "reasoning_effort": self.options.effort,
                "developer_instructions": null,
            },
        })
    }

    /// Codex's terminal takes the reviewer, the effort and Plan mode only from the thread.
    fn store_settings(&mut self, step: &mut Step) {
        // Codex does not save a thread without a turn, unless it has a name.
        if self.options.resume.is_none() {
            let folder = self.options.cwd.file_name().unwrap_or_default();
            let name = match folder.to_string_lossy() {
                name if name.is_empty() => "Sente".into(),
                name => name,
            };
            let params = json!({"threadId": self.thread, "name": name});
            self.call(step, Call::NameThread, params);
        }
        let mut params = json!({
            "threadId": self.thread,
            "approvalPolicy": "on-request",
            "approvalsReviewer": self.reviewer(),
        });
        if let Some(model) = &self.options.model {
            params["model"] = model.as_str().into();
        }
        if let Some(effort) = &self.options.effort {
            params["effort"] = effort.as_str().into();
        }
        if self.options.mode == Mode::Plan {
            params["collaborationMode"] = self.plan_mode();
        }
        self.call(step, Call::StoreSettings, params);
    }

    fn thread_params(&self) -> Value {
        let mut params = json!({
            "cwd": self.options.cwd,
            "sandbox": "workspace-write",
            "approvalPolicy": "on-request",
            "approvalsReviewer": self.reviewer(),
        });
        if let Some(model) = &self.options.model {
            params["model"] = model.as_str().into();
        }
        if let Some(id) = &self.options.resume {
            params["threadId"] = id.as_str().into();
            params["excludeTurns"] = true.into();
        }
        // Without a trust level, Codex permanently marks the folder as trusted in the user's
        // settings. Giving one here keeps it to this session.
        if !self.has_trust_level {
            let project = self.options.project.to_string_lossy();
            params["config"] = json!({"projects": {project: {"trust_level": "trusted"}}});
        }
        params
    }

    fn receive_response(&mut self, raw: &Arc<str>, id: &RequestId, result: &Value) -> Step {
        let RequestId::Integer(id) = id else {
            return other(raw, "response");
        };
        let mut step = Step::default();
        match self.calls.remove(id) {
            Some(Call::Initialize) => {
                self.version = version(text(result, "/userAgent"));
                step.reply(&json!({"method": "initialized"}));
                self.call(&mut step, Call::ReadAccount, json!({}));
                self.call(&mut step, Call::ListModels, json!({}));
                let params = json!({"cwd": self.options.cwd, "excludeOrigins": true});
                self.call(&mut step, Call::ReadConfig, params);
            }
            Some(Call::ReadAccount) => {
                self.account = Some(result["account"].clone());
                self.ready(&mut step, raw);
            }
            Some(Call::ListModels) => {
                let models = list(result, "/data")
                    .iter()
                    .filter(|model| model["hidden"] != true)
                    .map(|model| Model {
                        id: text(model, "/id").to_owned(),
                        name: text(model, "/displayName").to_owned(),
                        description: text(model, "/description").to_owned(),
                    });
                self.models = Some(models.collect());
                self.ready(&mut step, raw);
            }
            Some(Call::ReadConfig) => {
                let trust = self.trust_level(&result["config"]["projects"]);
                if trust == Some("untrusted") {
                    let message = "Your Codex settings mark this folder as untrusted, so Codex \
                                   ignores the project's own settings.";
                    let message = message.to_owned();
                    step.push(raw, EventKind::Notice { message });
                }
                self.has_trust_level = trust.is_some();
                let params = self.thread_params();
                self.call(&mut step, Call::OpenThread, params);
            }
            Some(Call::OpenThread) => {
                self.thread = text(result, "/thread/id").to_owned();
                self.model = text(result, "/model").to_owned();
                if self.options.for_terminal {
                    self.store_settings(&mut step);
                }
                self.ready(&mut step, raw);
            }
            Some(Call::StoreSettings) => {
                self.settings_stored = true;
                self.ready(&mut step, raw);
            }
            Some(Call::StartTurn) => {
                let id = text(result, "/turn/id").to_owned();
                self.turn_has_id(&mut step, id);
            }
            Some(Call::ListTerminals) => {
                for terminal in list(result, "/data") {
                    if self.abandoned.contains(text(terminal, "/itemId")) {
                        let params =
                            json!({"threadId": self.thread, "processId": terminal["processId"]});
                        self.call(&mut step, Call::TerminateTerminal, params);
                    }
                }
            }
            Some(Call::Steer) => self.steering = None,
            Some(Call::NameThread | Call::Interrupt | Call::TerminateTerminal) | None => {}
        }
        if step.events.is_empty() {
            step.events = other(raw, "response").events;
        }
        step
    }

    /// Reports that the session is ready once every answer it needs is in. They arrive in any order.
    fn ready(&self, step: &mut Step, raw: &Arc<str>) {
        let (Some(account), Some(models)) = (&self.account, &self.models) else {
            return;
        };
        if self.thread.is_empty() || !self.settings_stored {
            return;
        }
        step.push(
            raw,
            EventKind::Ready(Ready {
                native_id: self.thread.clone(),
                version: self.version.clone(),
                login: login(text(account, "/type")),
                plan: account["planType"].as_str().map(str::to_owned),
                available_models: models.clone(),
            }),
        );
    }

    fn receive_error(&mut self, raw: &Arc<str>, id: &RequestId, message: &str) -> Step {
        let call = match id {
            RequestId::Integer(id) => self.calls.remove(id),
            RequestId::String(_) => None,
        };
        let message = message.to_owned();
        if call == Some(Call::StartTurn) {
            self.turn = Turn::None;
            return Step::event(raw, EventKind::TurnEnded(TurnOutcome::Failed { message }));
        }
        if call == Some(Call::Steer) {
            self.late_answer = self.steering.take();
            let mut step = other(raw, "error");
            self.send_late_answer(&mut step);
            return step;
        }
        // The turn or command had already ended by itself.
        if matches!(call, Some(Call::Interrupt | Call::TerminateTerminal)) {
            return other(raw, "error");
        }
        Step::event(
            raw,
            EventKind::Error {
                message,
                will_retry: false,
            },
        )
    }

    /// Starts a turn with an answer that missed the previous one, once that turn is over.
    fn send_late_answer(&mut self, step: &mut Step) {
        if matches!(self.turn, Turn::None)
            && let Some(answer) = self.late_answer.take()
        {
            self.start_turn(step, &answer);
        }
    }

    fn start_turn(&mut self, step: &mut Step, text: &str) {
        self.turn = Turn::Starting { interrupt: false };
        self.stop_requested = false;
        self.reviewer_message.clear();

        let mut params = json!({
            "threadId": self.thread,
            "input": [{"type": "text", "text": text}],
        });
        if let Some(effort) = &self.options.effort {
            params["effort"] = effort.as_str().into();
        }
        if self.options.mode == Mode::Plan {
            params["collaborationMode"] = self.plan_mode();
        }
        self.call(step, Call::StartTurn, params);
    }

    fn turn_has_id(&mut self, step: &mut Step, id: String) {
        if let Turn::Starting { interrupt } = self.turn {
            self.turn = Turn::Running { id: id.clone() };
            if interrupt {
                self.interrupt_turn(step, &id);
            }
        }
    }

    fn interrupt_turn(&mut self, step: &mut Step, id: &str) {
        let params = json!({"threadId": self.thread, "turnId": id});
        self.call(step, Call::Interrupt, params);
    }

    fn request_name(&self, id: &str) -> String {
        format!("{}-{id}", self.run)
    }

    fn receive_request(
        &mut self,
        raw: &Arc<str>,
        id: RequestId,
        method: &str,
        params: &Value,
    ) -> Step {
        let request = self.request_name(&id.to_string());
        let options = match method {
            "item/commandExecution/requestApproval" => {
                command_options(list(params, "/availableDecisions"))
            }
            "item/fileChange/requestApproval" => file_change_options(),
            "item/permissions/requestApproval" => permission_options(&params["permissions"]),
            "item/tool/requestUserInput" => {
                self.pending.insert(request.clone(), Pending::Request(id));
                return Step::event(
                    raw,
                    EventKind::QuestionsAsked {
                        request,
                        questions: list(params, "/questions").iter().map(question).collect(),
                    },
                );
            }
            _ => {
                let mut step = Step::event(
                    raw,
                    EventKind::Error {
                        message: format!("Codex sent an unsupported request: {method}"),
                        will_retry: false,
                    },
                );
                step.reply(&json!({
                    "id": id,
                    "error": {"code": METHOD_NOT_FOUND, "message": "not supported"},
                }));
                return step;
            }
        };
        self.pending.insert(request.clone(), Pending::Request(id));
        Step::event(
            raw,
            EventKind::ApprovalRequested(Approval {
                request,
                summary: match (text(params, "/command"), method) {
                    ("", "item/permissions/requestApproval") => "Get more permissions".to_owned(),
                    ("", _) => match self.open_tools.get(text(params, "/itemId")) {
                        Some((_, files)) => files.clone(),
                        None => "Change files".to_owned(),
                    },
                    (command, _) => without_shell(command).to_owned(),
                },
                reason: params["reason"].as_str().map(str::to_owned),
                options,
            }),
        )
    }

    fn receive_notification(&mut self, raw: &Arc<str>, method: &str, params: &Value) -> Step {
        // One app-server also reports the threads of its subagents.
        let thread = text(params, "/threadId");
        if !thread.is_empty() && thread != self.thread {
            return other(raw, "subagent");
        }
        let kind = match method {
            "turn/started" => {
                let mut step = Step::event(raw, EventKind::TurnStarted);
                self.turn_has_id(&mut step, text(params, "/turn/id").to_owned());
                return step;
            }
            "turn/completed" => return self.receive_turn_completed(raw, params),
            "item/started" => return self.receive_item_started(raw, &params["item"]),
            "item/completed" => return self.receive_item_completed(raw, &params["item"]),
            "guardianWarning" => {
                text(params, "/message").clone_into(&mut self.reviewer_message);
                return other(raw, method);
            }
            "item/agentMessage/delta" => EventKind::TextDelta {
                item: text(params, "/itemId").to_owned(),
                text: text(params, "/delta").to_owned(),
            },
            "item/commandExecution/outputDelta" => EventKind::ToolOutput {
                id: text(params, "/itemId").to_owned(),
                text: text(params, "/delta").to_owned(),
            },
            "item/autoApprovalReview/completed" => EventKind::ActionReviewed {
                tool: params["targetItemId"].as_str().map(str::to_owned),
                allowed: text(params, "/review/status") == "approved",
                reason: text(params, "/review/rationale").to_owned(),
            },
            "serverRequest/resolved" => {
                let request = match &params["requestId"] {
                    Value::String(id) => self.request_name(id),
                    id => self.request_name(&id.to_string()),
                };
                self.pending.remove(&request);
                EventKind::RequestResolved { request }
            }
            "account/updated" => EventKind::Login(login(text(params, "/authMode"))),
            "account/rateLimits/updated" => plan_usage(&params["rateLimits"]),
            "error" => EventKind::Error {
                message: text(params, "/error/message").to_owned(),
                will_retry: params["willRetry"] == true,
            },
            name => EventKind::Other {
                name: name.to_owned(),
                partial: name.ends_with("elta"),
            },
        };
        Step::event(raw, kind)
    }

    fn receive_turn_completed(&mut self, raw: &Arc<str>, params: &Value) -> Step {
        self.turn = Turn::None;
        let open_tools = std::mem::take(&mut self.open_tools);
        let mut step = Step::default();
        let outcome = match text(params, "/turn/status") {
            "completed" => {
                let commands: Vec<_> = open_tools
                    .into_iter()
                    .filter(|(_, (kind, _))| kind == "commandExecution")
                    .map(|(id, (_, summary))| (id, summary))
                    .collect();
                if !commands.is_empty() {
                    self.background.extend(commands);
                    step.push(raw, self.background_commands());
                }
                TurnOutcome::Completed
            }
            "interrupted" => {
                // Codex leaves the commands it has reported running, and sends nothing about them.
                for id in open_tools.keys() {
                    step.push(
                        raw,
                        EventKind::ToolFinished {
                            id: id.clone(),
                            outcome: ToolOutcome::Interrupted,
                            output: String::new(),
                        },
                    );
                }
                if !open_tools.is_empty() {
                    self.abandoned.extend(open_tools.into_keys());
                    let params = json!({"threadId": self.thread});
                    self.call(&mut step, Call::ListTerminals, params);
                }
                if self.stop_requested {
                    TurnOutcome::Interrupted
                } else {
                    TurnOutcome::StoppedByAgent {
                        reason: std::mem::take(&mut self.reviewer_message),
                    }
                }
            }
            status => TurnOutcome::Failed {
                message: match text(params, "/turn/error/message") {
                    "" => status.to_owned(),
                    message => message.to_owned(),
                },
            },
        };
        step.push(raw, EventKind::TurnEnded(outcome));
        if self.stop_requested {
            self.late_answer = None;
        }
        self.send_late_answer(&mut step);
        step
    }

    fn background_commands(&self) -> EventKind {
        EventKind::BackgroundCommands {
            running: self
                .background
                .iter()
                .map(|(_, summary)| summary.clone())
                .collect(),
        }
    }

    fn receive_agent_message(&mut self, raw: &Arc<str>, item: &Value) -> Step {
        let id = text(item, "/id").to_owned();
        let questions = list(item, "/questions");
        if questions.is_empty() {
            let text = text(item, "/text").to_owned();
            return Step::event(raw, EventKind::Text { item: id, text });
        }
        let questions: Vec<_> = questions.iter().map(message_question).collect();
        self.pending
            .insert(id.clone(), Pending::Message(questions.clone()));
        Step::event(
            raw,
            EventKind::QuestionsAsked {
                request: id,
                questions,
            },
        )
    }

    fn receive_item_started(&mut self, raw: &Arc<str>, item: &Value) -> Step {
        let Some(summary) = tool_summary(item) else {
            return other(raw, "item/started");
        };
        let id = text(item, "/id").to_owned();
        let kind = text(item, "/type");
        let name = tool_name(kind).to_owned();
        self.open_tools
            .insert(id.clone(), (kind.to_owned(), summary.clone()));
        Step::event(raw, EventKind::ToolStarted { id, name, summary })
    }

    fn receive_item_completed(&mut self, raw: &Arc<str>, item: &Value) -> Step {
        if text(item, "/type") == "agentMessage" {
            return self.receive_agent_message(raw, item);
        }
        let id = text(item, "/id").to_owned();
        // The end of an interrupted command has already been reported.
        if tool_summary(item).is_none() || self.abandoned.remove(&id) {
            return other(raw, "item/completed");
        }
        self.open_tools.remove(&id);
        let left_running = self.background.len();
        self.background.retain(|(command, _)| *command != id);
        let mut step = Step::event(
            raw,
            EventKind::ToolFinished {
                id,
                outcome: match text(item, "/status") {
                    "declined" => ToolOutcome::Denied,
                    "failed" => ToolOutcome::Failed,
                    _ => ToolOutcome::Succeeded,
                },
                output: text(item, "/aggregatedOutput").to_owned(),
            },
        );
        if self.background.len() != left_running {
            step.push(raw, self.background_commands());
        }
        step
    }

    /// Answers questions that came in a message. The agent only sees text, so with several
    /// questions each answer repeats its question.
    fn answer_message(&mut self, questions: &[Question], answers: &[QuestionAnswer]) -> Step {
        let answer = match answers {
            [answer] if questions.len() == 1 => answer.answers.join(", "),
            _ => answers
                .iter()
                .map(|answer| format!("{} {}", answer.question, answer.answers.join(", ")))
                .collect::<Vec<_>>()
                .join("\n"),
        };
        let mut step = Step::default();
        if let Turn::Running { id } = &self.turn {
            let params = json!({
                "threadId": self.thread,
                "expectedTurnId": id,
                "input": [{"type": "text", "text": answer}],
            });
            self.steering = Some(answer);
            self.call(&mut step, Call::Steer, params);
        } else {
            self.late_answer = Some(answer);
            self.send_late_answer(&mut step);
        }
        step
    }
}

impl Adapter for Codex {
    fn command(&self, program: &Path) -> Result<Command> {
        let mut args = self.options.extra_args.clone();
        if self.options.login == Login::SubscriptionOnly {
            args.extend(["--forced-login-method".to_owned(), "chatgpt".to_owned()]);
        }
        let command = AppServerBuilder::new()
            .command(program)
            .working_directory(&self.options.cwd)
            .extra_args(args)
            .build_command()?;
        Ok(command)
    }

    /// `--model` would replace the thread's effort with the user's default, and Codex warns that
    /// setting the effort or the reviewer with `-c` is deprecated.
    fn terminal_args(&self) -> Vec<String> {
        let mut args: Vec<_> = [
            "resume",
            &self.thread,
            "--no-daemon",
            "--sandbox",
            "workspace-write",
            "--ask-for-approval",
            "on-request",
        ]
        .map(str::to_owned)
        .into();
        if !self.has_trust_level {
            let project = json!(self.options.project.to_string_lossy());
            let trust = format!("projects={{{project}={{trust_level=\"trusted\"}}}}");
            args.extend(["-c".to_owned(), trust]);
        }
        args.extend_from_slice(&self.options.extra_args);
        args
    }

    fn open(&mut self) -> Step {
        let mut step = Step::default();
        let params = json!({
            "clientInfo": {
                "name": "sente",
                "title": "Sente",
                "version": env!("CARGO_PKG_VERSION"),
            },
            // Needed for Plan mode and for stopping leftover commands.
            "capabilities": {"experimentalApi": true},
        });
        self.call(&mut step, Call::Initialize, params);
        step
    }

    fn receive(&mut self, raw: Arc<str>) -> Step {
        match serde_json::from_str(&raw) {
            Ok(JsonRpcMessage::Request(request)) => {
                let params = request.params.unwrap_or_default();
                self.receive_request(&raw, request.id, &request.method, &params)
            }
            Ok(JsonRpcMessage::Response(response)) => {
                self.receive_response(&raw, &response.id, &response.result)
            }
            Ok(JsonRpcMessage::Error(error)) => {
                self.receive_error(&raw, &error.id, &error.error.message)
            }
            Ok(JsonRpcMessage::Notification(notification)) => {
                let params = notification.params.unwrap_or_default();
                self.receive_notification(&raw, &notification.method, &params)
            }
            Err(_) => other(&raw, "not JSON-RPC"),
        }
    }

    fn prompt(&mut self, text: &str) -> Result<Step> {
        ensure!(!self.thread.is_empty(), "the session is not ready");
        ensure!(matches!(self.turn, Turn::None), "a turn is already running");
        let mut step = Step::default();
        self.start_turn(&mut step, text);

        // Codex reads the next prompt as the answer to anything it asked in a message.
        let raw = Arc::from(step.send[0].as_str());
        self.pending.retain(|request, pending| {
            let answered = matches!(pending, Pending::Message(_));
            if answered {
                let request = request.clone();
                step.push(&raw, EventKind::RequestResolved { request });
            }
            !answered
        });
        Ok(step)
    }

    fn interrupt(&mut self) -> Step {
        self.stop_requested = true;
        let mut step = Step::default();
        match &mut self.turn {
            Turn::None => {}
            Turn::Starting { interrupt } => *interrupt = true,
            Turn::Running { id } => {
                let id = id.clone();
                self.interrupt_turn(&mut step, &id);
            }
        }
        step
    }

    fn answer_approval(&mut self, request: &str, answer: Value) -> Result<Step> {
        let Some(Pending::Request(id)) = self.pending.remove(request) else {
            bail!("this approval is already resolved");
        };
        // This decision also ends the turn.
        self.stop_requested |= answer["decision"] == "cancel";
        let mut step = Step::default();
        step.reply(&json!({"id": id, "result": answer}));
        Ok(step)
    }

    fn answer_questions(&mut self, request: &str, answers: &[QuestionAnswer]) -> Result<Step> {
        let pending = self
            .pending
            .remove(request)
            .context("this question is already resolved")?;
        let mut step = Step::default();
        match pending {
            Pending::Request(id) => {
                let answers: Map<String, Value> = answers
                    .iter()
                    .map(|answer| (answer.question.clone(), json!({"answers": answer.answers})))
                    .collect();
                step.reply(&json!({"id": id, "result": {"answers": answers}}));
            }
            Pending::Message(questions) => {
                step = self.answer_message(&questions, answers);
                // Codex confirms answers only to requests.
                if let Some(raw) = step.send.first().map(|line| Arc::from(line.as_str())) {
                    let request = request.to_owned();
                    step.push(&raw, EventKind::RequestResolved { request });
                }
            }
        }
        Ok(step)
    }
}

/// Codex lists the decisions that make sense for this command, but leaves out `decline` even
/// though it accepts it.
fn command_options(available: &[Value]) -> Vec<ApprovalOption> {
    let mut options: Vec<_> = available.iter().map(decision_option).collect();
    if !options
        .iter()
        .any(|option| option.kind == ApprovalKind::Deny)
    {
        options.push(decision_option(&json!("decline")));
    }
    options
}

fn file_change_options() -> Vec<ApprovalOption> {
    ["accept", "acceptForSession", "decline", "cancel"]
        .map(|decision| decision_option(&json!(decision)))
        .into()
}

fn decision_option(decision: &Value) -> ApprovalOption {
    let name = decision
        .as_str()
        .or_else(|| decision.as_object()?.keys().next().map(String::as_str))
        .unwrap_or_default();
    let (kind, label) = match name {
        "accept" => (ApprovalKind::AllowOnce, "Allow once".to_owned()),
        "acceptForSession" => (
            ApprovalKind::AllowAndRemember,
            "Allow for this session".to_owned(),
        ),
        "acceptWithExecpolicyAmendment" => {
            let rule: Vec<_> = list(
                decision,
                "/acceptWithExecpolicyAmendment/execpolicy_amendment",
            )
            .iter()
            .filter_map(Value::as_str)
            .collect();
            (
                ApprovalKind::AllowAndRemember,
                format!(
                    "Allow, and always allow `{}` permanently in every project",
                    rule.join(" ")
                ),
            )
        }
        "applyNetworkPolicyAmendment" => {
            let rule = &decision["applyNetworkPolicyAmendment"]["network_policy_amendment"];
            let host = text(rule, "/host");
            if text(rule, "/action") == "allow" {
                let label = format!("Allow, and always allow {host} permanently in every project");
                (ApprovalKind::AllowAndRemember, label)
            } else {
                (
                    ApprovalKind::Deny,
                    format!("Always block {host} permanently in every project"),
                )
            }
        }
        "cancel" => (ApprovalKind::DenyAndStop, "Deny and stop".to_owned()),
        _ => (ApprovalKind::Deny, "Deny".to_owned()),
    };
    ApprovalOption {
        kind,
        label,
        answer: json!({"decision": decision}),
    }
}

fn permission_options(requested: &Value) -> Vec<ApprovalOption> {
    vec![
        ApprovalOption {
            kind: ApprovalKind::AllowOnce,
            label: "Allow for this turn".to_owned(),
            answer: json!({"permissions": requested, "scope": "turn"}),
        },
        ApprovalOption {
            kind: ApprovalKind::AllowAndRemember,
            label: "Allow for this session".to_owned(),
            answer: json!({"permissions": requested, "scope": "session"}),
        },
        ApprovalOption {
            kind: ApprovalKind::Deny,
            label: "Deny".to_owned(),
            answer: json!({"permissions": {}, "scope": "turn"}),
        },
    ]
}

fn question(question: &Value) -> Question {
    Question {
        id: text(question, "/id").to_owned(),
        header: text(question, "/header").to_owned(),
        text: text(question, "/question").to_owned(),
        choices: choices(question),
        multiple: false,
        free_text: question["isOther"] == true || list(question, "/options").is_empty(),
        secret: question["isSecret"] == true,
    }
}

/// A question that came in a message. It has no ID, so its text is its ID.
fn message_question(question: &Value) -> Question {
    let title = text(question, "/title");
    Question {
        id: title.to_owned(),
        header: String::new(),
        text: title.to_owned(),
        choices: list(question, "/options")
            .iter()
            .filter_map(Value::as_str)
            .map(|label| Choice {
                label: label.to_owned(),
                description: String::new(),
            })
            .collect(),
        multiple: false,
        free_text: true,
        secret: false,
    }
}

/// One line describing a tool call, or `None` if the item is not a tool call.
fn tool_summary(item: &Value) -> Option<String> {
    let summary = match text(item, "/type") {
        "commandExecution" => without_shell(text(item, "/command")).to_owned(),
        "fileChange" => list(item, "/changes")
            .iter()
            .map(|change| text(change, "/path"))
            .collect::<Vec<_>>()
            .join(", "),
        "mcpToolCall" => format!("{}/{}", text(item, "/server"), text(item, "/tool")),
        "dynamicToolCall" | "collabAgentToolCall" => text(item, "/tool").to_owned(),
        "webSearch" => text(item, "/query").to_owned(),
        "imageView" => text(item, "/path").to_owned(),
        "imageGeneration" => "generate an image".to_owned(),
        _ => return None,
    };
    Some(summary)
}

fn tool_name(kind: &str) -> &str {
    match kind {
        "commandExecution" => "Command",
        "fileChange" => "Edit",
        "mcpToolCall" | "dynamicToolCall" => "Tool",
        "collabAgentToolCall" => "Agent",
        "webSearch" => "Search",
        "imageView" | "imageGeneration" => "Image",
        other => other,
    }
}

/// Codex runs every command through the user's shell, as in `/bin/zsh -lc 'cargo test'`. Returns
/// the command itself, or all of it if that takes more than removing the outer quotes.
fn without_shell(command: &str) -> &str {
    ["/bin/zsh", "/bin/bash", "/bin/sh"]
        .iter()
        .find_map(|shell| command.strip_prefix(shell)?.strip_prefix(" -lc '"))
        .and_then(|rest| rest.strip_suffix('\''))
        .filter(|inner| !inner.contains('\''))
        .unwrap_or(command)
}

fn login(kind: &str) -> LoginKind {
    match kind {
        "chatgpt" | "chatgptAuthTokens" => LoginKind::Subscription,
        "apiKey" | "apikey" => LoginKind::ApiKey,
        _ => LoginKind::Unknown,
    }
}

fn plan_usage(limits: &Value) -> EventKind {
    EventKind::PlanUsage(PlanUsage {
        exhausted: limits["rateLimitReachedType"].is_string(),
        windows: ["primary", "secondary"]
            .iter()
            .filter(|name| limits[**name].is_object())
            .map(|name| UsageWindow {
                name: match limits[*name]["windowDurationMins"].as_u64() {
                    Some(minutes) if minutes >= 2880 => format!("{} days", minutes / 1440),
                    Some(minutes) if minutes >= 120 => format!("{} hours", minutes / 60),
                    Some(minutes) => format!("{minutes} minutes"),
                    None => (*name).to_owned(),
                },
                used_percent: limits[*name]["usedPercent"].as_f64().unwrap_or_default(),
                resets_at: limits[*name]["resetsAt"].as_i64(),
            })
            .collect(),
    })
}

/// Takes the version from a user agent such as `sente/0.180.0 (Mac OS ...)`.
fn version(user_agent: &str) -> String {
    user_agent
        .split_whitespace()
        .next()
        .and_then(|product| product.split_once('/'))
        .map(|(_, version)| version.to_owned())
        .unwrap_or_default()
}

fn other(raw: &Arc<str>, name: &str) -> Step {
    Step::event(
        raw,
        EventKind::Other {
            name: name.to_owned(),
            partial: false,
        },
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_command_is_shown_without_the_shell_around_it() {
        assert_eq!(without_shell("/bin/zsh -lc 'cargo test'"), "cargo test");
        // Taking these apart would need a real shell parser.
        for command in [
            r#"/bin/zsh -lc 'echo '"'"'hi'"'"''"#,
            r#"/bin/zsh -lc "echo 'hi'""#,
            "/bin/zsh -c 'cargo test'",
            "cargo test",
        ] {
            assert_eq!(without_shell(command), command);
        }
    }

    #[test]
    fn usage_windows_are_named_after_their_length() {
        let limits = json!({
            "primary": {"usedPercent": 2, "windowDurationMins": 300, "resetsAt": 1},
            "secondary": {"usedPercent": 3, "windowDurationMins": 10080, "resetsAt": 2},
        });
        let EventKind::PlanUsage(usage) = plan_usage(&limits) else {
            panic!("not a plan usage");
        };
        let names: Vec<_> = usage.windows.iter().map(|w| w.name.as_str()).collect();
        assert_eq!(names, ["5 hours", "7 days"]);
    }
}
