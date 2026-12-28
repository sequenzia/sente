//! The user's own Claude rules apply in every mode, so a broad one has to be pointed out.

use std::path::PathBuf;

use sente_core::adapter::{Agent, Mode, StartOptions};
use sente_core::environment::Login;
use sente_core::event::EventKind;
use sente_core::session::adapter;
use serde_json::json;

/// What the user is told when their settings allow `rule`.
fn notice(mode: Mode, rule: &str) -> Option<String> {
    let mut claude = adapter(
        Agent::Claude,
        StartOptions {
            cwd: PathBuf::from("/repo"),
            project: PathBuf::from("/repo"),
            mode,
            login: Login::SubscriptionOnly,
            model: None,
            effort: None,
            resume: None,
            for_terminal: false,
            extra_args: Vec::new(),
        },
    );
    claude.open();
    let ready = json!({"type": "control_response", "response": {
        "request_id": "initialize",
        "response": {"models": [], "account": {}},
    }});
    let step = claude.receive(ready.to_string().into());
    assert!(step.send[0].contains("get_settings"));

    let settings = json!({"type": "control_response", "response": {
        "request_id": "settings",
        "response": {"effective": {"permissions": {"allow": ["Read", rule]}}},
    }});
    let step = claude.receive(settings.to_string().into());
    step.events.into_iter().find_map(|event| match event.kind {
        EventKind::Notice { message } => Some(message),
        _ => None,
    })
}

#[test]
fn a_rule_for_every_command_is_pointed_out() {
    for rule in ["Bash", "Bash(*)", "Bash(:*)"] {
        let notice = notice(Mode::Ask, rule).unwrap();
        assert!(
            notice.contains("all commands, so Claude will not ask"),
            "{notice}"
        );
    }
    assert!(notice(Mode::Auto, "Bash").unwrap().contains("reviewed"));
    assert!(
        notice(Mode::Ask, "Write")
            .unwrap()
            .contains("all file changes")
    );
}

#[test]
fn narrow_rules_are_not() {
    for rule in ["Bash(git status)", "Edit(/docs/**)", "BashOutput"] {
        assert_eq!(notice(Mode::Ask, rule), None);
    }
}
