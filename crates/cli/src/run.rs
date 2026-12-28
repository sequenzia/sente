//! One prompt for a script. The result goes to stdout as JSON, and everything for people to stderr.

use std::process::ExitCode;

use anyhow::{Result, bail};
use sente_core::api::{Interface, SessionInfo, SessionState};
use sente_daemon::client::{Client, TurnResult};
use serde_json::{Value, json};
use tokio::io::AsyncReadExt;

use crate::sessions::short;

/// Different from 2, which means that the command was typed wrongly.
const NEEDS_ANSWER: u8 = 3;
const USAGE_LIMIT: u8 = 4;

/// The prompt itself, or everything from stdin for `-`.
pub async fn read_prompt(prompt: String) -> Result<String> {
    if prompt != "-" {
        return Ok(prompt);
    }
    let mut prompt = String::new();
    tokio::io::stdin().read_to_string(&mut prompt).await?;
    Ok(prompt)
}

pub async fn run(mut client: Client, session: &SessionInfo, prompt: String) -> Result<ExitCode> {
    if session.interface == Interface::Terminal {
        bail!("This session runs in its own terminal, so only you can type there.");
    }
    let id = short(&session.id);
    eprintln!("Session {id}. To see it: sente open {id}");
    let result = match client.run(session, prompt).await? {
        Ok(result) => result,
        Err(error) => bail!(error.message),
    };
    let (report, code) = report(&result);
    println!("{report:#}");
    if code == NEEDS_ANSWER {
        eprintln!("The agent needs an answer. Give it with: sente open {id}");
    }
    Ok(ExitCode::from(code))
}

fn report(TurnResult { info, reply }: &TurnResult) -> (Value, u8) {
    let (outcome, reason, code) = match &info.state {
        SessionState::Idle => ("finished", None, 0),
        SessionState::NeedsYou => ("needs_answer", info.detail.as_ref(), NEEDS_ANSWER),
        SessionState::UsageLimit { .. } => ("usage_limit", None, USAGE_LIMIT),
        SessionState::Failed { message } => ("failed", Some(message), 1),
        SessionState::Interrupted | SessionState::Starting | SessionState::Working => {
            ("interrupted", info.detail.as_ref(), 1)
        }
    };
    let resets_at = match info.state {
        SessionState::UsageLimit { resets_at } => resets_at,
        _ => None,
    };
    let report = json!({
        "session": info.id,
        "outcome": outcome,
        "reason": reason,
        "reply": reply,
        "waiting": info.waiting,
        "resets_at": resets_at,
        "folder": info.folder.path,
        "branch": info.worktree.as_ref().map(|worktree| &worktree.branch),
    });
    (report, code)
}

#[cfg(test)]
mod tests {
    use std::path::PathBuf;

    use sente_core::adapter::{Agent, Mode};
    use sente_core::api::Place;

    use super::*;

    fn ended(state: SessionState) -> (Value, u8) {
        let folder = Place::local(PathBuf::from("/repo"));
        let info = json!({
            "id": "1a2b3c4d-0000",
            "agent": Agent::Claude,
            "capabilities": { "streams_tool_output": false },
            "mode": Mode::Auto,
            "project": folder,
            "folder": folder,
            "state": state,
            "detail": "Reads a file",
            "agent_running": true,
            "background": [],
            "last_event": 1,
            "created_at": 0,
            "changed_at": 0,
        });
        report(&TurnResult {
            info: serde_json::from_value(info).unwrap(),
            reply: Some("Done".to_owned()),
        })
    }

    #[test]
    fn every_end_has_its_exit_code() {
        let resets_at = Some(5);
        let message = "out of memory".to_owned();
        for (state, outcome, reason, code) in [
            (SessionState::Idle, "finished", None, 0),
            (
                SessionState::Failed { message },
                "failed",
                Some("out of memory"),
                1,
            ),
            (
                SessionState::Interrupted,
                "interrupted",
                Some("Reads a file"),
                1,
            ),
            (
                SessionState::NeedsYou,
                "needs_answer",
                Some("Reads a file"),
                3,
            ),
            (
                SessionState::UsageLimit { resets_at },
                "usage_limit",
                None,
                4,
            ),
        ] {
            let (report, got) = ended(state);
            assert_eq!(got, code, "{outcome}");
            assert_eq!(report["outcome"], outcome);
            assert_eq!(report["reason"].as_str(), reason);
            assert_eq!(report["reply"], "Done");
            assert_eq!(report["session"], "1a2b3c4d-0000");
            assert_eq!(report["folder"], "/repo");
            assert_eq!(report["resets_at"].is_i64(), code == 4);
        }
    }
}
