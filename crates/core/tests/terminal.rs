//! How a session gets into the agent's own terminal, with all of its settings.

use std::collections::VecDeque;
use std::path::PathBuf;

use sente_core::adapter::{Adapter, Agent, Mode, StartOptions, Step};
use sente_core::environment::Login;
use sente_core::event::EventKind;
use sente_core::recording::{Direction, Entry};
use sente_core::session::adapter;
use serde_json::{Value, json};

const THREAD: &str = "01a2a4cc-7391-79c3-ad75-af66ab9e7e8b";

fn options(mode: Mode, resume: Option<&str>) -> StartOptions {
    StartOptions {
        cwd: PathBuf::from("/work/rb"),
        project: PathBuf::from("/work"),
        mode,
        login: Login::SubscriptionOnly,
        model: Some("small".to_owned()),
        effort: Some("low".to_owned()),
        resume: resume.map(str::to_owned),
        for_terminal: true,
        extra_args: Vec::new(),
    }
}

fn is_ready(step: &Step) -> bool {
    step.events
        .iter()
        .any(|event| matches!(event.kind, EventKind::Ready(_)))
}

/// The parameters of the request for `method`, if there is one.
fn params(step: &Step, method: &str) -> Option<Value> {
    step.send
        .iter()
        .map(|line| serde_json::from_str::<Value>(line).unwrap())
        .find(|message| message["method"] == method)
        .map(|message| message["params"].clone())
}

/// Codex with an open thread, and what it is sent then.
fn opened(options: StartOptions, config: Value) -> (Box<dyn Adapter>, Step) {
    let mut codex = adapter(Agent::Codex, options);
    codex.open();
    let mut receive = |message: Value| codex.receive(message.to_string().into());
    receive(json!({"id": 1, "result": {"userAgent": "sente/0.180.0 (Mac OS)"}}));
    receive(json!({"id": 3, "result": {"data": []}}));
    receive(json!({"id": 2, "result": {"account": {"type": "chatgpt"}}}));
    receive(json!({"id": 4, "result": {"config": config}}));
    let thread = json!({"thread": {"id": THREAD}, "model": "small"});
    let step = receive(json!({"id": 5, "result": thread}));
    (codex, step)
}

#[test]
fn claude_gets_every_setting_as_an_option() {
    let new = adapter(Agent::Claude, options(Mode::Auto, None)).terminal_args();
    let resumed = adapter(Agent::Claude, options(Mode::Ask, Some("abc"))).terminal_args();
    let settings = |mode| {
        [
            "--model",
            "small",
            "--permission-mode",
            mode,
            "--effort",
            "low",
        ]
    };
    assert_eq!(new[0], "--session-id");
    assert_eq!(new[1].len(), 36, "{new:?}");
    assert_eq!(new[2..], settings("auto"));
    assert_eq!(resumed[..2], ["--resume", "abc"]);
    assert_eq!(resumed[2..], settings("manual"));
}

#[test]
fn codex_is_ready_for_its_terminal_once_the_settings_are_stored() {
    for (mode, reviewer) in [
        (Mode::Auto, "auto_review"),
        (Mode::Ask, "user"),
        (Mode::Plan, "user"),
    ] {
        let (mut codex, step) = opened(options(mode, None), json!({}));
        assert!(!is_ready(&step));
        // Without a name, Codex would not save a thread that had no turn.
        assert_eq!(params(&step, "thread/name/set").unwrap()["name"], "rb");
        let settings = params(&step, "thread/settings/update").unwrap();
        assert_eq!(settings["threadId"], THREAD);
        assert_eq!(settings["approvalPolicy"], "on-request");
        assert_eq!(settings["approvalsReviewer"], reviewer);
        assert_eq!(settings["effort"], "low");
        let plan = settings["collaborationMode"]["mode"] == "plan";
        assert_eq!(plan, mode == Mode::Plan);

        let named = codex.receive(json!({"id": 6, "result": {}}).to_string().into());
        assert!(!is_ready(&named));
        let stored = codex.receive(json!({"id": 7, "result": {}}).to_string().into());
        assert!(is_ready(&stored));
    }
}

#[test]
fn a_moved_codex_chat_keeps_its_name() {
    let (_, step) = opened(options(Mode::Ask, Some(THREAD)), json!({}));
    assert!(params(&step, "thread/name/set").is_none());
    assert!(params(&step, "thread/settings/update").is_some());
}

#[test]
fn a_codex_chat_does_not_store_settings_for_a_terminal() {
    let chat = StartOptions {
        for_terminal: false,
        ..options(Mode::Ask, None)
    };
    let (_, step) = opened(chat, json!({}));
    assert!(is_ready(&step));
    assert!(step.send.is_empty());
}

#[test]
fn codex_opens_its_terminal_without_changing_what_is_stored() {
    let (codex, _) = opened(options(Mode::Ask, None), json!({}));
    let args = codex.terminal_args();
    assert_eq!(args[..3], ["resume", THREAD, "--no-daemon"]);
    // This would set the effort back to the user's default.
    assert!(!args.contains(&"--model".to_owned()) && !args.contains(&"-m".to_owned()));
    // Only for this session. Codex would otherwise ask, and store the answer.
    let trust = "projects={\"/work\"={trust_level=\"trusted\"}}";
    assert_eq!(args[args.len() - 2..], ["-c", trust]);

    // The user has already decided about this project.
    let config = json!({"projects": {"/work": {"trust_level": "untrusted"}}});
    let (codex, _) = opened(options(Mode::Ask, None), config);
    assert!(!codex.terminal_args().contains(&"-c".to_owned()));
}

/// Plays the recording of a real session, and checks that Sente still sends the same.
#[test]
fn codex_accepts_what_is_stored_for_its_terminal() {
    let recording = include_str!("recordings/codex-terminal.jsonl");
    let folder = PathBuf::from("/repo");
    let mut codex = adapter(
        Agent::Codex,
        StartOptions {
            cwd: folder.clone(),
            project: folder,
            model: Some("gpt-6-luna".to_owned()),
            ..options(Mode::Plan, None)
        },
    );
    let mut sent: VecDeque<String> = codex.open().send.into();
    let mut ready_after = None;
    for (index, line) in recording.lines().enumerate() {
        let entry: Entry = serde_json::from_str(line).unwrap();
        if entry.direction == Direction::ToAgent {
            let message: Value = serde_json::from_str(&sent.pop_front().unwrap()).unwrap();
            if message["method"] == "thread/name/set" {
                assert_eq!(message["params"]["threadId"], THREAD);
            } else if message["method"] != "initialize" {
                assert_eq!(message, entry.message);
            }
            continue;
        }
        assert!(entry.message.get("error").is_none(), "{}", entry.message);
        let step = codex.receive(entry.message.to_string().into());
        if is_ready(&step) {
            ready_after = Some(index + 1);
        }
        sent.extend(step.send);
    }
    assert_eq!(ready_after, Some(recording.lines().count()));
    assert!(sent.is_empty());
    assert_eq!(codex.terminal_args()[1], THREAD);
}
