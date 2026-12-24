//! Claude Code, through `claude --print` with JSON lines on stdin and stdout.

use std::collections::{HashMap, HashSet};
use std::path::Path;
use std::sync::Arc;

use anyhow::{Context, Result, ensure};
use claude_codes::{ClaudeCliBuilder, ClaudeInput, ControlResponse, PermissionResult};
use serde_json::{Map, Value, json};
use tokio::process::Command;
use uuid::Uuid;

use crate::adapter::{Adapter, Mode, StartOptions, Step, list, new_run, text};
use crate::event::{
    Approval, ApprovalKind, ApprovalOption, Capabilities, Choice, EventKind, LoginKind, Model,
    PlanUsage, Question, QuestionAnswer, Ready, ToolOutcome, TurnOutcome, UsageWindow,
};

const INITIALIZE: &str = "initialize";
const SETTINGS: &str = "settings";
const QUESTION_TOOL: &str = "AskUserQuestion";
const DENIED: &str = "The user declined this action.";

pub struct Claude {
    options: StartOptions,
    session_id: String,
    running: bool,
    requests_sent: usize,
    /// Finished text blocks, used to number them. Claude gives them no ID of their own.
    text_blocks: usize,
    /// Keeps those numbers unique when a session is resumed.
    run: String,
    login: Option<LoginKind>,
    /// Approvals and questions waiting for an answer, with the tool input they are about.
    pending: HashMap<String, Value>,
    /// Calls of the question tool. They are reported as questions, and not as tools too.
    question_calls: HashSet<String>,
}

impl Claude {
    pub const CAPABILITIES: Capabilities = Capabilities {
        streams_tool_output: false,
    };

    pub fn new(options: StartOptions) -> Self {
        let session_id = options
            .resume
            .clone()
            .unwrap_or_else(|| Uuid::new_v4().to_string());
        Self {
            options,
            session_id,
            running: false,
            requests_sent: 0,
            text_blocks: 0,
            run: new_run(),
            login: None,
            pending: HashMap::new(),
            question_calls: HashSet::new(),
        }
    }

    pub fn session_id(&self) -> &str {
        &self.session_id
    }

    /// The options that the crate cannot set. It has no value for `auto` and still uses the old name
    /// for `manual`.
    fn settings(&self) -> Vec<String> {
        let mode = match self.options.mode {
            Mode::Auto => "auto",
            Mode::Ask => "manual",
            Mode::Plan => "plan",
        };
        let mut args = vec!["--permission-mode".to_owned(), mode.to_owned()];
        if let Some(effort) = &self.options.effort {
            args.extend(["--effort".to_owned(), effort.clone()]);
        }
        args.extend_from_slice(&self.options.extra_args);
        args
    }

    fn receive_control_response(&mut self, raw: &Arc<str>, message: &Value) -> Step {
        let request = text(message, "/response/request_id");
        if request == SETTINGS {
            return self.receive_settings(raw, message);
        }
        if text(message, "/response/subtype") == "error" {
            return Step::event(
                raw,
                EventKind::Error {
                    message: format!("{request}: {}", text(message, "/response/error")),
                    will_retry: false,
                },
            );
        }
        if request != INITIALIZE {
            return other(raw, "control_response");
        }
        let response = &message["response"]["response"];
        let plan = response
            .pointer("/account/subscriptionType")
            .and_then(Value::as_str);
        let login = match response
            .pointer("/account/apiKeySource")
            .and_then(Value::as_str)
        {
            Some(source) if source != "none" => LoginKind::ApiKey,
            _ if plan.is_some() => LoginKind::Subscription,
            _ => LoginKind::Unknown,
        };
        let mut step = Step::event(
            raw,
            EventKind::Ready(Ready {
                native_id: self.session_id.clone(),
                version: text(response, "/claude_code_version").to_owned(),
                login,
                plan: plan.map(str::to_owned),
                available_models: list(response, "/models")
                    .iter()
                    // The same as not choosing one.
                    .filter(|model| text(model, "/value") != "default")
                    .map(|model| Model {
                        id: text(model, "/value").to_owned(),
                        name: text(model, "/displayName").to_owned(),
                        description: text(model, "/description").to_owned(),
                    })
                    .collect(),
            }),
        );
        step.reply(&json!({
            "type": "control_request",
            "request_id": SETTINGS,
            "request": {"subtype": "get_settings"},
        }));
        step
    }

    /// The user's own rules apply in every mode, so a broad one changes what the mode does.
    fn receive_settings(&self, raw: &Arc<str>, message: &Value) -> Step {
        let rules = list(message, "/response/response/effective/permissions/allow");
        // A rule with nothing, or only a wildcard, in its brackets covers everything.
        let allows_all = |tool: &str| {
            rules
                .iter()
                .filter_map(|rule| rule.as_str()?.strip_prefix(tool))
                .any(|limit| matches!(limit, "" | "(*)" | "(:*)" | "(**)"))
        };
        let commands = allows_all("Bash").then_some("commands");
        let changes = (allows_all("Edit") || allows_all("Write")).then_some("file changes");
        let allowed: Vec<_> = commands.into_iter().chain(changes).collect();
        if allowed.is_empty() {
            return other(raw, "control_response");
        }
        let effect = match self.options.mode {
            Mode::Ask | Mode::Plan => "Claude will not ask about them",
            Mode::Auto => "some may not be reviewed",
        };
        let allowed = allowed.join(" and ");
        let message = format!("Your Claude settings allow all {allowed}, so {effect}.");
        Step::event(raw, EventKind::Notice { message })
    }

    fn receive_control_request(&mut self, raw: &Arc<str>, message: &Value) -> Step {
        let request = text(message, "/request_id").to_owned();
        let body = &message["request"];
        let subtype = text(body, "/subtype");
        if subtype != "can_use_tool" {
            let mut step = Step::event(
                raw,
                EventKind::Error {
                    message: format!("Claude sent an unsupported request: {subtype}"),
                    will_retry: false,
                },
            );
            step.reply(&to_value(ClaudeInput::ControlResponse(
                ControlResponse::error(&request, "not supported"),
            )));
            return step;
        }

        let input = &body["input"];
        self.pending.insert(request.clone(), input.clone());
        let tool = text(body, "/tool_name");
        let kind = if tool == QUESTION_TOOL {
            EventKind::QuestionsAsked {
                request,
                questions: list(input, "/questions").iter().map(question).collect(),
            }
        } else {
            EventKind::ApprovalRequested(Approval {
                request,
                summary: summary(tool, input),
                reason: body
                    .get("decision_reason")
                    .or_else(|| body.get("description"))
                    .and_then(Value::as_str)
                    .map(str::to_owned),
                options: approval_options(input, list(body, "/permission_suggestions")),
            })
        };
        Step::event(raw, kind)
    }

    fn receive_system(&mut self, raw: &Arc<str>, message: &Value) -> Step {
        match text(message, "/subtype") {
            // Sent at the start of every turn, not only the first.
            "init" => {}
            "background_tasks_changed" => {
                let running = list(message, "/tasks")
                    .iter()
                    .map(|task| text(task, "/description").to_owned())
                    .collect();
                return Step::event(raw, EventKind::BackgroundCommands { running });
            }
            "permission_denied" => {
                return Step::event(
                    raw,
                    EventKind::ActionReviewed {
                        tool: message["tool_use_id"].as_str().map(str::to_owned),
                        allowed: false,
                        reason: text(message, "/decision_reason").to_owned(),
                    },
                );
            }
            subtype => return other(raw, &format!("system/{subtype}")),
        }
        let mut step = Step::event(raw, EventKind::TurnStarted);
        let login = match text(message, "/apiKeySource") {
            "none" => LoginKind::Subscription,
            "" => LoginKind::Unknown,
            _ => LoginKind::ApiKey,
        };
        if self.login.replace(login) != Some(login) {
            step.push(raw, EventKind::Login(login));
        }
        step
    }

    fn receive_stream_event(&self, raw: &Arc<str>, message: &Value) -> Step {
        if text(message, "/event/delta/type") != "text_delta" {
            return Step::event(
                raw,
                EventKind::Other {
                    name: "stream_event".to_owned(),
                    partial: true,
                },
            );
        }
        Step::event(
            raw,
            EventKind::TextDelta {
                item: self.text_item(),
                text: text(message, "/event/delta/text").to_owned(),
            },
        )
    }

    fn receive_assistant(&mut self, raw: &Arc<str>, message: &Value) -> Step {
        let mut step = Step::default();
        for block in list(message, "/message/content") {
            match text(block, "/type") {
                "text" => {
                    let item = self.text_item();
                    self.text_blocks += 1;
                    let text = text(block, "/text").to_owned();
                    step.push(raw, EventKind::Text { item, text });
                }
                "tool_use" if text(block, "/name") == QUESTION_TOOL => {
                    self.question_calls.insert(text(block, "/id").to_owned());
                    step.events.extend(other(raw, QUESTION_TOOL).events);
                }
                "tool_use" => {
                    let name = text(block, "/name");
                    step.push(
                        raw,
                        EventKind::ToolStarted {
                            id: text(block, "/id").to_owned(),
                            name: name.to_owned(),
                            summary: summary(name, &block["input"]),
                        },
                    );
                }
                kind => step.events.extend(other(raw, kind).events),
            }
        }
        step
    }

    fn receive_result(&mut self, raw: &Arc<str>, message: &Value) -> Step {
        self.running = false;
        // A reply that was cut off has used this number without being counted.
        self.text_blocks += 1;
        let outcome = if text(message, "/terminal_reason").starts_with("aborted") {
            TurnOutcome::Interrupted
        } else if message["is_error"] == true {
            let errors: Vec<_> = list(message, "/errors")
                .iter()
                .filter_map(Value::as_str)
                .chain([text(message, "/result")])
                .filter(|error| !error.is_empty())
                .collect();
            TurnOutcome::Failed {
                message: errors.join("\n"),
            }
        } else {
            TurnOutcome::Completed
        };
        Step::event(raw, EventKind::TurnEnded(outcome))
    }

    fn text_item(&self) -> String {
        format!("{}-{}", self.run, self.text_blocks)
    }

    fn answer(&mut self, request: &str, answer: Value) -> Step {
        let reply = to_value(ClaudeInput::ControlResponse(ControlResponse::success(
            request, answer,
        )));
        // Claude does not confirm an answer, so our own reply is the message this event is about.
        let raw = Arc::from(reply.to_string());
        let mut step = Step::event(
            &raw,
            EventKind::RequestResolved {
                request: request.to_owned(),
            },
        );
        step.reply(&reply);
        step
    }
}

impl Adapter for Claude {
    fn command(&self, program: &Path) -> Result<Command> {
        let mut builder = ClaudeCliBuilder::new()
            .command(program)
            .working_directory(&self.options.cwd)
            .include_partial_messages(true)
            .permission_prompt_tool("stdio");
        builder = match &self.options.resume {
            Some(id) => builder.resume(Some(id.clone())),
            None => builder.session_id(self.session_id.parse()?),
        };
        if let Some(model) = &self.options.model {
            builder = builder.model(model);
        }
        let mut command = builder.build_command()?;
        command.args(self.settings());
        Ok(command)
    }

    fn terminal_args(&self) -> Vec<String> {
        let id = match self.options.resume {
            Some(_) => "--resume",
            None => "--session-id",
        };
        let mut args = vec![id.to_owned(), self.session_id.clone()];
        if let Some(model) = &self.options.model {
            args.extend(["--model".to_owned(), model.clone()]);
        }
        args.extend(self.settings());
        args
    }

    fn open(&mut self) -> Step {
        let mut step = Step::default();
        step.reply(&json!({
            "type": "control_request",
            "request_id": INITIALIZE,
            "request": {"subtype": "initialize"},
        }));
        step
    }

    fn receive(&mut self, raw: Arc<str>) -> Step {
        let Ok(message) = serde_json::from_str::<Value>(&raw) else {
            return other(&raw, "not JSON");
        };
        // A subagent's messages are not part of this conversation. Its approvals still are.
        if message["parent_tool_use_id"].is_string() {
            return other(&raw, "subagent");
        }
        match text(&message, "/type") {
            "control_response" => self.receive_control_response(&raw, &message),
            "control_request" => self.receive_control_request(&raw, &message),
            "control_cancel_request" => {
                let request = text(&message, "/request_id").to_owned();
                self.pending.remove(&request);
                Step::event(&raw, EventKind::RequestResolved { request })
            }
            "system" => self.receive_system(&raw, &message),
            "stream_event" => self.receive_stream_event(&raw, &message),
            "assistant" => self.receive_assistant(&raw, &message),
            "user" => tool_results(&raw, &message, &mut self.question_calls),
            "rate_limit_event" => Step::event(&raw, plan_usage(&message["rate_limit_info"])),
            "result" => self.receive_result(&raw, &message),
            name => other(&raw, name),
        }
    }

    fn prompt(&mut self, text: &str) -> Result<Step> {
        ensure!(!self.running, "a turn is already running");
        self.running = true;
        let mut step = Step::default();
        step.reply(&to_value(ClaudeInput::user_message_without_session(text)));
        Ok(step)
    }

    fn interrupt(&mut self) -> Step {
        let mut step = Step::default();
        if self.running {
            self.requests_sent += 1;
            let request = format!("interrupt-{}", self.requests_sent);
            step.reply(&to_value(ClaudeInput::interrupt(request)));
        }
        step
    }

    fn answer_approval(&mut self, request: &str, answer: Value) -> Result<Step> {
        self.pending
            .remove(request)
            .context("this approval is already resolved")?;
        Ok(self.answer(request, answer))
    }

    fn answer_questions(&mut self, request: &str, answers: &[QuestionAnswer]) -> Result<Step> {
        let mut input = self
            .pending
            .remove(request)
            .context("this question is already resolved")?;
        let answers: Map<String, Value> = answers
            .iter()
            .map(|answer| (answer.question.clone(), answer.answers.join(", ").into()))
            .collect();
        input["answers"] = answers.into();
        Ok(self.answer(request, to_value(PermissionResult::allow(input))))
    }
}

fn approval_options(input: &Value, suggestions: &[Value]) -> Vec<ApprovalOption> {
    let mut options = vec![ApprovalOption {
        kind: ApprovalKind::AllowOnce,
        label: "Allow once".to_owned(),
        answer: to_value(PermissionResult::allow(input.clone())),
    }];
    if !suggestions.is_empty() {
        let changes: Vec<_> = suggestions.iter().map(describe_suggestion).collect();
        options.push(ApprovalOption {
            kind: ApprovalKind::AllowAndRemember,
            label: format!("Allow, and {}", changes.join(", ")),
            answer: to_value(PermissionResult::allow_with_permissions(
                input.clone(),
                suggestions.to_vec(),
            )),
        });
    }
    options.push(ApprovalOption {
        kind: ApprovalKind::Deny,
        label: "Deny".to_owned(),
        answer: to_value(PermissionResult::deny(DENIED)),
    });
    options.push(ApprovalOption {
        kind: ApprovalKind::DenyAndStop,
        label: "Deny and stop".to_owned(),
        answer: to_value(PermissionResult::deny_and_interrupt(DENIED)),
    });
    options
}

fn describe_suggestion(suggestion: &Value) -> String {
    let change = match text(suggestion, "/type") {
        "addRules" => {
            let rules: Vec<_> = list(suggestion, "/rules")
                .iter()
                .map(|rule| match text(rule, "/ruleContent") {
                    "" => text(rule, "/toolName").to_owned(),
                    content => format!("{}({content})", text(rule, "/toolName")),
                })
                .collect();
            format!("always allow {}", rules.join(", "))
        }
        "setMode" => format!("switch to {}", text(suggestion, "/mode")),
        "addDirectories" => {
            let directories: Vec<_> = list(suggestion, "/directories")
                .iter()
                .filter_map(Value::as_str)
                .collect();
            format!("allow access to {}", directories.join(", "))
        }
        other => other.to_owned(),
    };
    let how_long = match text(suggestion, "/destination") {
        "session" => "for this session",
        "localSettings" | "projectSettings" => "permanently in this project",
        "userSettings" => "permanently in every project",
        _ => return change,
    };
    format!("{change} {how_long}")
}

/// Claude matches answers by the text of the question, so that is its ID.
fn question(question: &Value) -> Question {
    Question {
        id: text(question, "/question").to_owned(),
        header: text(question, "/header").to_owned(),
        text: text(question, "/question").to_owned(),
        choices: choices(question),
        multiple: question["multiSelect"] == true,
        free_text: true,
        secret: false,
    }
}

pub(crate) fn choices(question: &Value) -> Vec<Choice> {
    list(question, "/options")
        .iter()
        .map(|option| Choice {
            label: text(option, "/label").to_owned(),
            description: text(option, "/description").to_owned(),
        })
        .collect()
}

fn tool_results(raw: &Arc<str>, message: &Value, question_calls: &mut HashSet<String>) -> Step {
    let mut step = Step::default();
    for block in list(message, "/message/content") {
        let id = text(block, "/tool_use_id");
        if text(block, "/type") != "tool_result" || question_calls.remove(id) {
            continue;
        }
        let details = list(message, "/tool_result_meta")
            .iter()
            .find(|details| text(details, "/id") == id)
            .unwrap_or(&Value::Null);
        let outcome = if text(details, "/call_ended") == "stopped_during_run" {
            ToolOutcome::Interrupted
        } else if details["non_execution_kind"].is_string() {
            ToolOutcome::Denied
        } else if block["is_error"] == true {
            ToolOutcome::Failed
        } else {
            ToolOutcome::Succeeded
        };
        let output = match &block["content"] {
            Value::String(output) => output.clone(),
            _ => list(block, "/content")
                .iter()
                .map(|part| text(part, "/text"))
                .collect::<Vec<_>>()
                .join("\n"),
        };
        step.push(
            raw,
            EventKind::ToolFinished {
                id: id.to_owned(),
                outcome,
                output,
            },
        );
    }
    if step.events.is_empty() {
        return other(raw, "user");
    }
    step
}

fn plan_usage(info: &Value) -> EventKind {
    let windows = info["unifiedWindows"].as_object();
    EventKind::PlanUsage(PlanUsage {
        exhausted: text(info, "/status") == "rejected",
        windows: windows
            .into_iter()
            .flatten()
            .map(|(name, window)| UsageWindow {
                name: match name.as_str() {
                    "five_hour" => "5 hours".to_owned(),
                    "seven_day" => "7 days".to_owned(),
                    other => other.replace('_', " "),
                },
                used_percent: window["utilization"].as_f64().unwrap_or_default() * 100.0,
                resets_at: window["resetsAt"].as_i64(),
            })
            .collect(),
    })
}

fn summary(tool: &str, input: &Value) -> String {
    ["command", "file_path", "path", "pattern", "url", "query"]
        .iter()
        .find_map(|key| input[*key].as_str())
        .unwrap_or(tool)
        .to_owned()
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

fn to_value(message: impl serde::Serialize) -> Value {
    serde_json::to_value(message).expect("protocol messages always convert to JSON")
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;
    use crate::adapter::Mode;

    #[test]
    fn the_reply_after_one_that_was_cut_off_has_its_own_id() {
        let mut claude = Claude::new(StartOptions {
            cwd: "/repo".into(),
            project: "/repo".into(),
            mode: Mode::Ask,
            login: crate::environment::Login::SubscriptionOnly,
            model: None,
            effort: None,
            resume: None,
            for_terminal: false,
            extra_args: Vec::new(),
        });
        let mut item = |message: Value| {
            let step = claude.receive(message.to_string().into());
            match &step.events[0].kind {
                EventKind::TextDelta { item, .. } | EventKind::Text { item, .. } => item.clone(),
                other => format!("{other:?}"),
            }
        };
        let piece = json!({
            "type": "stream_event",
            "event": {"delta": {"type": "text_delta", "text": "One"}},
        });
        let whole = json!({
            "type": "assistant",
            "message": {"content": [{"type": "text", "text": "One"}]},
        });
        let cut_off = item(piece.clone());
        item(json!({"type": "result", "terminal_reason": "aborted_streaming"}));
        let next = item(piece);
        assert_ne!(cut_off, next);
        assert_eq!(next, item(whole));
    }
}
