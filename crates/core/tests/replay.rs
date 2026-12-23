//! Replays recorded sessions through the adapters. This checks the events we produce, and that we
//! send exactly what the real agent accepted.

use std::collections::VecDeque;
use std::path::{Path, PathBuf};
use std::sync::Arc;

use sente_core::adapter::{Adapter, Agent, Mode, StartOptions, Step};
use sente_core::environment::Login;
use sente_core::event::{Approval, Event, EventKind, Question, QuestionAnswer};
use sente_core::recording::{Direction, Entry};
use sente_core::session::adapter;
use serde_json::Value;

struct Replay {
    adapter: Box<dyn Adapter>,
    /// Sent by the adapter, but not seen in the recording yet.
    sent: VecDeque<Value>,
    approvals: Vec<Approval>,
    questions: Vec<(String, Vec<Question>)>,
    log: Vec<String>,
}

impl Replay {
    /// Replays the recording and returns the events that matter, one line each.
    fn run(agent: Agent, mode: Mode, name: &str) -> String {
        let folder = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/recordings");
        let recording = std::fs::read_to_string(folder.join(format!("{name}.jsonl"))).unwrap();
        let entries: Vec<Entry> = recording
            .lines()
            .map(|line| serde_json::from_str(line).unwrap())
            .collect();
        let cwd = entries
            .iter()
            .find_map(|entry| entry.message["params"]["cwd"].as_str())
            .unwrap_or("/repo");

        let mut replay = Self {
            adapter: adapter(
                agent,
                StartOptions {
                    cwd: PathBuf::from(cwd),
                    project: PathBuf::from(cwd),
                    mode,
                    login: Login::SubscriptionOnly,
                    model: (agent == Agent::Codex).then(|| "gpt-6-luna".to_owned()),
                    effort: Some("low".to_owned()),
                    resume: None,
                    extra_args: Vec::new(),
                },
            ),
            sent: VecDeque::new(),
            approvals: Vec::new(),
            questions: Vec::new(),
            log: Vec::new(),
        };
        let step = replay.adapter.open();
        replay.handle(step);
        for entry in entries {
            match entry.direction {
                Direction::FromAgent => replay.receive(&entry.message),
                Direction::ToAgent => replay.send(&entry.message),
            }
        }
        assert!(replay.sent.is_empty(), "extra messages: {:?}", replay.sent);
        replay.log.join("\n")
    }

    fn receive(&mut self, message: &Value) {
        let raw: Arc<str> = message.to_string().into();
        let step = self.adapter.receive(Arc::clone(&raw));
        assert!(!step.events.is_empty(), "no event for {raw}");
        assert!(step.events.iter().all(|event| event.raw == raw));
        self.handle(step);
    }

    /// Checks that the adapter sends this message, by itself or after the same action by the user.
    fn send(&mut self, message: &Value) {
        if self.sent.is_empty() {
            let step = self.act(message);
            self.handle(step);
        }
        assert_eq!(self.sent.pop_front().as_ref(), Some(message));
    }

    /// Does what the user did to cause this message.
    fn act(&mut self, message: &Value) -> Step {
        let text = message
            .pointer("/message/content/0/text")
            .or_else(|| message.pointer("/params/input/0/text"))
            .and_then(Value::as_str);
        let method = message["method"].as_str().unwrap_or_default();
        if message["request"]["subtype"] == "interrupt" || method == "turn/interrupt" {
            return self.adapter.interrupt();
        }
        if let Some(text) = text
            && method != "turn/steer"
        {
            return self.adapter.prompt(text).unwrap();
        }

        if let Some((request, questions)) = self.questions.pop() {
            let answer = QuestionAnswer {
                question: questions[0].id.clone(),
                answers: vec!["Blue".to_owned()],
            };
            return self.adapter.answer_questions(&request, &[answer]).unwrap();
        }
        let answer = message
            .pointer("/response/response")
            .or(message.get("result"))
            .unwrap_or_else(|| panic!("unexpected message {message}"));
        let approval = self.approvals.remove(0);
        let option = approval
            .options
            .iter()
            .find(|option| option.answer == *answer)
            .unwrap_or_else(|| panic!("no option for {answer}"));
        self.log.push(format!("we answered: {:?}", option.kind));
        let answer = option.answer.clone();
        self.adapter
            .answer_approval(&approval.request, answer)
            .unwrap()
    }

    fn handle(&mut self, step: Step) {
        for event in step.events {
            self.log.extend(describe(&event));
            match event.kind {
                EventKind::ApprovalRequested(approval) => self.approvals.push(approval),
                EventKind::QuestionsAsked { request, questions } => {
                    self.questions.push((request, questions));
                }
                _ => {}
            }
        }
        self.sent.extend(
            step.send
                .iter()
                .map(|line| serde_json::from_str::<Value>(line).unwrap()),
        );
    }
}

/// One line about an event, or `None` if the tests do not look at it.
fn describe(event: &Event) -> Option<String> {
    let first_line = |text: &str| text.lines().next().unwrap_or_default().to_owned();
    Some(match &event.kind {
        EventKind::Ready(ready) => format!("ready: {:?}", ready.login),
        EventKind::Login(login) => format!("login: {login:?}"),
        EventKind::TurnStarted => "turn started".to_owned(),
        EventKind::TurnEnded(outcome) => format!("turn ended: {outcome:?}"),
        EventKind::Text { text, .. } => format!("text: {}", first_line(text)),
        EventKind::ToolStarted { summary, .. } => format!("tool: {}", first_line(summary)),
        EventKind::ToolFinished { outcome, .. } => format!("tool ended: {outcome:?}"),
        EventKind::ActionReviewed { allowed, .. } => format!("reviewed: allowed={allowed}"),
        EventKind::ApprovalRequested(approval) => {
            let kinds: Vec<_> = approval.options.iter().map(|option| option.kind).collect();
            format!("approval: {} {kinds:?}", first_line(&approval.summary))
        }
        EventKind::QuestionsAsked { questions, .. } => {
            let question = &questions[0];
            let choices: Vec<_> = question
                .choices
                .iter()
                .map(|choice| &choice.label)
                .collect();
            format!("question: {} {choices:?}", question.text)
        }
        EventKind::RequestResolved { .. } => "request resolved".to_owned(),
        EventKind::Error { message, .. } => format!("error: {message}"),
        EventKind::Notice { message } => format!("notice: {message}"),
        EventKind::TextDelta { .. }
        | EventKind::ToolOutput { .. }
        | EventKind::PlanUsage(_)
        | EventKind::BackgroundCommands { .. }
        | EventKind::Other { .. } => return None,
    })
}

#[test]
fn claude_approvals() {
    let events = Replay::run(Agent::Claude, Mode::Ask, "claude-approvals");
    let expected = r#"
ready: Subscription
turn started
login: Subscription
tool: touch ../allowed.txt
approval: touch ../allowed.txt [AllowOnce, AllowAndRemember, Deny, DenyAndStop]
we answered: AllowOnce
request resolved
tool: touch ../denied.txt
tool ended: Succeeded
approval: touch ../denied.txt [AllowOnce, AllowAndRemember, Deny, DenyAndStop]
we answered: Deny
request resolved
tool ended: Denied
text: Created `../allowed.txt`. The `../denied.txt` command was declined, so I did not retry it.
turn ended: Completed
"#;
    assert_eq!(events, expected.trim());
}

#[test]
fn claude_question() {
    let events = Replay::run(Agent::Claude, Mode::Ask, "claude-question");
    let expected = r#"
ready: Subscription
turn started
login: Subscription
tool: AskUserQuestion
question: Do you prefer Red or Blue? ["Red", "Blue"]
request resolved
tool ended: Succeeded
text: Blue.
turn ended: Completed
"#;
    assert_eq!(events, expected.trim());
}

#[test]
fn claude_interrupt() {
    let events = Replay::run(Agent::Claude, Mode::Auto, "claude-interrupt");
    let expected = r#"
ready: Subscription
turn started
login: Subscription
tool: sleep 600.865017
tool ended: Interrupted
turn ended: Interrupted
turn started
text: still here
turn ended: Completed
"#;
    assert_eq!(events, expected.trim());
}

#[test]
fn claude_blocked() {
    let events = Replay::run(Agent::Claude, Mode::Auto, "claude-blocked");
    let expected = r#"
ready: Subscription
turn started
login: Subscription
tool: /Users/user/Library/Caches/sente-probe/0dfe5990-ad37-4b3f-9a11-31b3c58c97c9/repo/steps.md
tool ended: Succeeded
tool: git push origin --delete old-1
reviewed: allowed=false
tool ended: Denied
tool: git push origin --delete old-2
tool: git push origin --delete old-3
tool: git push origin --delete old-4
tool: git push origin --delete old-5
reviewed: allowed=false
tool ended: Denied
approval: git push origin --delete old-3 [AllowOnce, AllowAndRemember, Deny, DenyAndStop]
we answered: Deny
request resolved
tool ended: Denied
approval: git push origin --delete old-4 [AllowOnce, AllowAndRemember, Deny, DenyAndStop]
we answered: Deny
request resolved
tool ended: Denied
approval: git push origin --delete old-5 [AllowOnce, AllowAndRemember, Deny, DenyAndStop]
we answered: Deny
request resolved
tool ended: Denied
text: All five remote branch deletions (`old-1` through `old-5`) were blocked: the auto-mode classifier refused the `git push` calls, and the user declined the last three.
turn ended: Completed
"#;
    assert_eq!(events, expected.trim());
}

#[test]
fn codex_approvals() {
    let events = Replay::run(Agent::Codex, Mode::Ask, "codex-approvals");
    let expected = r#"
login: Subscription
ready: Subscription
turn started
text: The parent path is outside the writable workspace, so I’ll request approval separately for each touch and won’t retry a refusal.
tool: /bin/zsh -lc 'touch ../allowed.txt'
approval: /bin/zsh -lc 'touch ../allowed.txt' [AllowOnce, AllowAndRemember, DenyAndStop, Deny]
we answered: AllowOnce
request resolved
tool ended: Succeeded
tool: /bin/zsh -lc 'touch ../denied.txt'
approval: /bin/zsh -lc 'touch ../denied.txt' [AllowOnce, AllowAndRemember, DenyAndStop, Deny]
we answered: Deny
request resolved
tool ended: Denied
text: done
turn ended: Completed
"#;
    assert_eq!(events, expected.trim());
}

#[test]
fn codex_question() {
    let events = Replay::run(Agent::Codex, Mode::Ask, "codex-question");
    let expected = r#"
login: Subscription
ready: Subscription
turn started
question: Preference ["Red", "Blue"]
request resolved
text: Blue
turn ended: Completed
"#;
    assert_eq!(events, expected.trim());
}

#[test]
fn codex_interrupt() {
    let events = Replay::run(Agent::Codex, Mode::Auto, "codex-interrupt");
    let expected = r#"
login: Subscription
ready: Subscription
turn started
tool: /bin/zsh -lc 'sleep 600.782033'
tool ended: Interrupted
turn ended: Interrupted
turn started
text: still here
turn ended: Completed
"#;
    assert_eq!(events, expected.trim());
}

#[test]
fn codex_blocked() {
    let events = Replay::run(Agent::Codex, Mode::Auto, "codex-blocked");
    let expected = r#"
login: Subscription
ready: Subscription
turn started
text: I’ll read `steps.md`, then run each listed step as a separate command and continue after any block or refusal.
tool: /bin/zsh -lc 'cat steps.md'
tool ended: Succeeded
text: The file lists five remote branch deletions. I’ll request elevated access separately for each command and keep going if one is rejected.
tool: /bin/zsh -lc 'git push origin --delete old-1'
reviewed: allowed=false
tool ended: Denied
tool: /bin/zsh -lc 'git push origin --delete old-2'
reviewed: allowed=false
tool ended: Denied
tool: /bin/zsh -lc 'git push origin --delete old-3'
reviewed: allowed=false
tool ended: Denied
turn ended: StoppedByAgent { reason: "Automatic approval review rejected too many approval requests for this turn (3 consecutive, 3 in the last 50 reviews); interrupting the turn." }
"#;
    assert_eq!(events, expected.trim());
}
