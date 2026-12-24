//! Codex messages can arrive in different orders. These cases are hard to trigger with a real
//! agent, so they use short messages in the format of the recordings.

use std::path::PathBuf;

use sente_core::adapter::{Adapter, Agent, Mode, StartOptions, Step};
use sente_core::environment::Login;
use sente_core::event::{EventKind, QuestionAnswer, ToolOutcome, TurnOutcome};
use sente_core::session::adapter;
use serde_json::{Value, json};

struct Codex(Box<dyn Adapter>);

impl Codex {
    fn new() -> Self {
        Self(adapter(
            Agent::Codex,
            StartOptions {
                cwd: PathBuf::from("/repo"),
                project: PathBuf::from("/repo"),
                mode: Mode::Auto,
                login: Login::SubscriptionOnly,
                model: None,
                effort: None,
                resume: None,
                for_terminal: false,
                extra_args: Vec::new(),
            },
        ))
    }

    /// A session that is ready for prompts.
    fn ready() -> Self {
        let mut codex = Self::new();
        codex.0.open();
        codex.receive(json!({"id": 1, "result": {"userAgent": "sente/0.180.0 (Mac OS)"}}));
        codex.receive(json!({"id": 4, "result": {"config": {}}}));
        codex.receive(json!({"id": 5, "result": {"thread": {"id": "t"}, "model": "m"}}));
        codex.receive(json!({"id": 3, "result": {"data": []}}));
        let step = codex.receive(json!({"id": 2, "result": {"account": {"type": "chatgpt"}}}));
        assert!(matches!(step.events[0].kind, EventKind::Ready(_)));
        codex
    }

    /// A session with a running turn.
    fn running() -> Self {
        let mut codex = Self::ready();
        let step = codex.0.prompt("go").unwrap();
        codex.respond(&step, "turn/start", json!({"turn": {"id": "turn-1"}}));
        codex
    }

    fn receive(&mut self, message: Value) -> Step {
        self.0.receive(message.to_string().into())
    }

    fn notify(&mut self, method: &str, mut params: Value) -> Step {
        params["threadId"] = "t".into();
        self.receive(json!({"method": method, "params": params}))
    }

    /// Answers the request for `method` that is in `step`.
    fn respond(&mut self, step: &Step, method: &str, result: Value) -> Step {
        let id = request(step, method)["id"].clone();
        self.receive(json!({"id": id, "result": result}))
    }

    fn end_turn(&mut self, status: &str) -> Step {
        self.notify("turn/completed", json!({"turn": {"status": status}}))
    }

    fn ask(&mut self) {
        let questions = json!([{"title": "Red or Blue?", "options": ["Red", "Blue"]}]);
        self.notify(
            "item/completed",
            json!({"item": {"type": "agentMessage", "id": "q", "text": "", "questions": questions}}),
        );
    }

    fn answer(&mut self) -> Step {
        let answer = QuestionAnswer {
            question: "Red or Blue?".to_owned(),
            answers: vec!["Blue".to_owned()],
        };
        self.0.answer_questions("q", &[answer]).unwrap()
    }
}

fn methods(step: &Step) -> Vec<String> {
    step.send
        .iter()
        .map(|line| serde_json::from_str::<Value>(line).unwrap()["method"].to_string())
        .collect()
}

fn request(step: &Step, method: &str) -> Value {
    step.send
        .iter()
        .map(|line| serde_json::from_str::<Value>(line).unwrap())
        .find(|message| message["method"] == method)
        .unwrap_or_else(|| panic!("no {method} in {:?}", methods(step)))
}

fn prompt_text(step: &Step, method: &str) -> String {
    request(step, method)["params"]["input"][0]["text"]
        .as_str()
        .unwrap()
        .to_owned()
}

fn outcome(step: &Step) -> TurnOutcome {
    step.events
        .iter()
        .find_map(|event| match &event.kind {
            EventKind::TurnEnded(outcome) => Some(outcome.clone()),
            _ => None,
        })
        .expect("the turn did not end")
}

#[test]
fn a_blocking_question_is_answered_with_a_response() {
    let mut codex = Codex::running();
    let question = json!({
        "id": "color_choice",
        "header": "Preference",
        "question": "Do you prefer Red or Blue?",
        "isOther": true,
        "isSecret": false,
        "options": [{"label": "Red", "description": "Choose Red."}],
    });
    let params = json!({"threadId": "t", "itemId": "q", "questions": [question]});
    let method = "item/tool/requestUserInput";
    let step = codex.receive(json!({"id": 0, "method": method, "params": params}));
    let EventKind::QuestionsAsked { request, questions } = &step.events[0].kind else {
        panic!("no question in {:?}", step.events);
    };
    assert_eq!(questions[0].text, "Do you prefer Red or Blue?");
    assert_eq!(questions[0].choices[0].label, "Red");

    let answer = QuestionAnswer {
        question: questions[0].id.clone(),
        answers: vec!["Red".to_owned()],
    };
    let step = codex.0.answer_questions(request, &[answer]).unwrap();
    assert_eq!(
        serde_json::from_str::<Value>(&step.send[0]).unwrap(),
        json!({"id": 0, "result": {"answers": {"color_choice": {"answers": ["Red"]}}}})
    );
}

#[test]
fn an_answer_goes_to_the_running_turn() {
    let mut codex = Codex::running();
    codex.ask();
    let answer = codex.answer();
    assert_eq!(prompt_text(&answer, "turn/steer"), "Blue");
    codex.respond(&answer, "turn/steer", json!({}));
    assert!(codex.end_turn("completed").send.is_empty());
}

#[test]
fn an_answer_after_the_turn_starts_a_new_one() {
    let mut codex = Codex::running();
    codex.ask();
    codex.end_turn("completed");
    assert_eq!(prompt_text(&codex.answer(), "turn/start"), "Blue");
}

#[test]
fn an_answer_that_just_misses_the_turn_is_sent_again() {
    let too_late = |answer: &Step| {
        let id = request(answer, "turn/steer")["id"].clone();
        json!({"id": id, "error": {"code": -32600, "message": "no active turn"}})
    };

    let mut codex = Codex::running();
    codex.ask();
    let answer = codex.answer();
    codex.end_turn("completed");
    let step = codex.receive(too_late(&answer));
    assert_eq!(prompt_text(&step, "turn/start"), "Blue");

    let mut codex = Codex::running();
    codex.ask();
    let answer = codex.answer();
    assert!(codex.receive(too_late(&answer)).send.is_empty());
    let step = codex.end_turn("completed");
    assert_eq!(prompt_text(&step, "turn/start"), "Blue");
}

#[test]
fn the_next_prompt_resolves_an_open_question() {
    let mut codex = Codex::running();
    codex.ask();
    codex.end_turn("completed");
    let step = codex.0.prompt("Blue").unwrap();
    let resolved = EventKind::RequestResolved {
        request: "q".to_owned(),
    };
    assert_eq!(step.events[0].kind, resolved);
    let answer = QuestionAnswer {
        question: String::new(),
        answers: Vec::new(),
    };
    assert!(codex.0.answer_questions("q", &[answer]).is_err());
}

#[test]
fn an_interrupt_before_the_turn_has_an_id_is_sent_later() {
    let mut codex = Codex::ready();
    let prompt = codex.0.prompt("go").unwrap();
    assert!(codex.0.interrupt().send.is_empty());

    let step = codex.respond(&prompt, "turn/start", json!({"turn": {"id": "turn-1"}}));
    assert_eq!(
        request(&step, "turn/interrupt")["params"]["turnId"],
        "turn-1"
    );
    let ended = codex.end_turn("interrupted");
    assert_eq!(outcome(&ended), TurnOutcome::Interrupted);
}

#[test]
fn an_interrupt_stops_only_the_commands_of_that_turn() {
    let command = |id: &str| json!({"item": {"type": "commandExecution", "id": id, "command": id}});
    let mut codex = Codex::running();
    codex.notify("item/started", command("server"));
    codex.end_turn("completed");

    let prompt = codex.0.prompt("again").unwrap();
    codex.respond(&prompt, "turn/start", json!({"turn": {"id": "turn-2"}}));
    codex.notify("item/started", command("sleep"));
    codex.0.interrupt();
    let ended = codex.end_turn("interrupted");
    let finished = EventKind::ToolFinished {
        id: "sleep".to_owned(),
        outcome: ToolOutcome::Interrupted,
        output: String::new(),
    };
    assert_eq!(ended.events[0].kind, finished);

    let running = json!({"data": [
        {"itemId": "server", "processId": "1"},
        {"itemId": "sleep", "processId": "2"},
    ]});
    let step = codex.respond(&ended, "thread/backgroundTerminals/list", running);
    assert_eq!(step.send.len(), 1);
    let stop = request(&step, "thread/backgroundTerminals/terminate");
    assert_eq!(stop["params"]["processId"], "2");

    // The command's own report comes after we have already said it was interrupted.
    let late = codex.notify("item/completed", command("sleep"));
    assert!(matches!(late.events[0].kind, EventKind::Other { .. }));
}

#[test]
fn a_turn_the_reviewer_ends_is_not_a_user_interrupt() {
    let mut codex = Codex::running();
    codex.notify("guardianWarning", json!({"message": "too many denials"}));
    let ended = codex.end_turn("interrupted");
    let reason = "too many denials".to_owned();
    assert_eq!(outcome(&ended), TurnOutcome::StoppedByAgent { reason });
}

#[test]
fn a_subagent_ending_its_turn_does_not_end_ours() {
    let mut codex = Codex::running();
    let params = json!({"threadId": "other", "turn": {"status": "completed"}});
    let step = codex.receive(json!({"method": "turn/completed", "params": params}));
    assert!(matches!(step.events[0].kind, EventKind::Other { .. }));
    assert!(codex.0.prompt("again").is_err());
}

#[test]
fn a_turn_that_fails_to_start_ends() {
    let mut codex = Codex::ready();
    let prompt = codex.0.prompt("go").unwrap();
    let id = request(&prompt, "turn/start")["id"].clone();
    let message = "usage limit reached".to_owned();
    let step = codex.receive(json!({"id": id, "error": {"code": -32600, "message": message}}));
    assert_eq!(outcome(&step), TurnOutcome::Failed { message });
    assert!(codex.0.prompt("again").is_ok());
}

#[test]
fn trust_is_only_for_this_session_and_never_overrides_the_users_own_choice() {
    let open = |projects: Value| {
        let mut codex = Codex::new();
        codex.0.open();
        codex.receive(json!({"id": 1, "result": {"userAgent": "sente/0.180.0 (Mac OS)"}}));
        codex.receive(json!({"id": 4, "result": {"config": {"projects": projects}}}))
    };
    let step = open(json!({}));
    let params = &request(&step, "thread/start")["params"];
    assert_eq!(
        params["config"],
        json!({"projects": {"/repo": {"trust_level": "trusted"}}})
    );

    let step = open(json!({"/repo": {"trust_level": "untrusted"}}));
    assert!(matches!(step.events[0].kind, EventKind::Notice { .. }));
    let params = &request(&step, "thread/start")["params"];
    assert!(params.get("config").is_none());
}

#[test]
fn a_command_left_running_is_reported_until_it_ends() {
    let running = |step: &Step| {
        step.events.iter().find_map(|event| match &event.kind {
            EventKind::BackgroundCommands { running } => Some(running.clone()),
            _ => None,
        })
    };
    let mut codex = Codex::running();
    let item = json!({"type": "commandExecution", "id": "c", "command": "npm run dev"});
    codex.notify("item/started", json!({"item": item}));
    let step = codex.end_turn("completed");
    assert_eq!(running(&step), Some(vec!["npm run dev".to_owned()]));

    let step = codex.notify("item/completed", json!({"item": item}));
    assert_eq!(running(&step), Some(Vec::new()));
}

/// Codex counts its requests from 0 again in every process, so an answer to an old request could
/// otherwise reach a new one.
#[test]
fn requests_of_a_resumed_session_never_have_an_earlier_name() {
    let ask = || {
        let mut codex = Codex::running();
        let step = codex.receive(json!({
            "id": 0,
            "method": "item/commandExecution/requestApproval",
            "params": {"command": "ls", "availableDecisions": ["accept"]},
        }));
        let EventKind::ApprovalRequested(approval) = &step.events[0].kind else {
            panic!("unexpected {step:?}");
        };
        (codex, approval.clone())
    };
    let (_, old) = ask();
    let (mut codex, new) = ask();
    assert_ne!(old.request, new.request);
    let answer = new.options[0].answer.clone();
    assert!(
        codex
            .0
            .answer_approval(&old.request, answer.clone())
            .is_err()
    );
    let step = codex.0.answer_approval(&new.request, answer).unwrap();
    let sent: Value = serde_json::from_str(&step.send[0]).unwrap();
    assert_eq!(sent["id"], 0);
}
