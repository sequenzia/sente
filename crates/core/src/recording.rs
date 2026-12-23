//! Records sessions as JSON lines, without account details, for use as test fixtures.

use std::fs::File;
use std::io::Write;
use std::path::Path;
use std::time::Instant;

use anyhow::{Context, Result};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Direction {
    ToAgent,
    FromAgent,
}

#[derive(Debug, Serialize, Deserialize)]
pub struct Entry {
    /// Milliseconds since the recording started.
    pub ms: u64,
    pub direction: Direction,
    pub message: Value,
}

/// Parts of field names, in lower case without underscores, whose text identifies the user, their
/// account or their machine.
const PRIVATE: &[&str] = &[
    "accountid",
    "authorization",
    "credential",
    "email",
    "installationid",
    "organization",
    "origin",
    "secret",
    "servername",
    "token",
    "userid",
    "workspacename",
];

/// Long lists of the user's own setup, the provider's own prompts, and data only the provider can
/// read. The adapters use none of it.
const BULKY: &[&str] = &[
    "agents",
    "commands",
    "developer_instructions",
    "mcp_servers",
    "memory_paths",
    "plugins",
    "signature",
    "skills",
    "slash_commands",
    "terminal_slash_commands",
    "tools",
    "usageScopes",
];

/// Messages about the user's own setup, by type or method.
const SKIPPED: &[&str] = &[
    "app/list/updated",
    "hook/completed",
    "hook/started",
    "hook_response",
    "hook_started",
    "mcpServer/startupStatus/updated",
    "remoteControl/status/changed",
    "turn/moderationMetadata",
];

pub struct Recorder {
    file: File,
    started: Instant,
    user: String,
}

impl Recorder {
    pub fn create(path: &Path) -> Result<Self> {
        let file = File::create(path)
            .with_context(|| format!("could not create the recording {}", path.display()))?;
        Ok(Self {
            file,
            started: Instant::now(),
            user: user_name(),
        })
    }

    pub(crate) fn write(&mut self, direction: Direction, line: &str) {
        let Ok(mut message) = serde_json::from_str::<Value>(line) else {
            return;
        };
        let name = message["method"].as_str().or(message["subtype"].as_str());
        // A partial input can split a private value across messages, where it is not recognized.
        let partial_input = message.pointer("/event/delta/partial_json").is_some();
        if partial_input || name.is_some_and(|name| SKIPPED.contains(&name)) {
            return;
        }
        remove_private(&mut message, &self.user);
        let entry = Entry {
            ms: self.started.elapsed().as_millis() as u64,
            direction,
            message,
        };
        // Losing a recording must not end the session it is recording.
        writeln!(self.file, "{}", json!(entry)).ok();
    }
}

/// Removes account details from one message. Anything that is not JSON is dropped.
pub fn clean(line: &str) -> String {
    let mut message = serde_json::from_str(line).unwrap_or_default();
    remove_private(&mut message, "");
    message.to_string()
}

/// The name of the home folder, which appears in most paths.
fn user_name() -> String {
    std::env::home_dir()
        .and_then(|home| Some(home.file_name()?.to_string_lossy().into_owned()))
        .unwrap_or_default()
}

/// Running this again on its own result changes nothing.
fn remove_private(message: &mut Value, user: &str) {
    // The user's whole settings, which can hold secrets for their tools.
    for (settings, empty) in [
        ("/result/config", json!({})),
        ("/response/response/effective", json!({})),
        ("/response/response/sources", json!([])),
    ] {
        if let Some(settings) = message.pointer_mut(settings) {
            *settings = empty;
        }
    }
    clean_value(message, user);
}

fn clean_value(value: &mut Value, user: &str) {
    match value {
        Value::Object(fields) => {
            if !user.is_empty() && fields.keys().any(|name| name.contains(user)) {
                *fields = std::mem::take(fields)
                    .into_iter()
                    .map(|(name, value)| (name.replace(user, "user"), value))
                    .collect();
            }
            for (name, value) in fields {
                if BULKY.contains(&name.as_str()) {
                    *value = match value {
                        Value::Array(_) => json!([]),
                        Value::Object(_) => json!({}),
                        Value::Null => Value::Null,
                        _ => "removed".into(),
                    };
                } else if value.is_string() && is_private(name) {
                    *value = "removed".into();
                } else {
                    clean_value(value, user);
                }
            }
        }
        Value::Array(items) => items.iter_mut().for_each(|item| clean_value(item, user)),
        Value::String(text) => {
            if !user.is_empty() && text.contains(user) {
                *text = text.replace(user, "user");
            }
            if text.contains('@') {
                *text = remove_emails(text);
            }
        }
        _ => {}
    }
}

fn is_private(name: &str) -> bool {
    let name = name.replace('_', "").to_lowercase();
    PRIVATE.iter().any(|part| name.contains(part))
}

fn remove_emails(text: &str) -> String {
    text.split_inclusive(|c: char| c.is_whitespace() || "\"'<>(),;".contains(c))
        .map(|word| {
            let trimmed =
                word.trim_end_matches(|c: char| c.is_whitespace() || "\"'<>(),;".contains(c));
            let is_email = trimmed
                .split_once('@')
                .is_some_and(|(name, domain)| !name.is_empty() && domain.contains('.'));
            if is_email {
                format!("removed{}", &word[trimmed.len()..])
            } else {
                word.to_owned()
            }
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn removes_account_details_and_keeps_the_rest() {
        let mut message = json!({
            "account": {"email": "me@example.com", "planType": "max"},
            "workspaceRouting": {"chatgptAccountId": "123"},
            "stored_login_organization_uuid": "456",
            "userId": "user-789",
            "workspaceName": null,
            "usage": {"input_tokens": 5},
            "text": "Mail <me@example.com>, in /Users/jane/code with a@b",
            "tools": ["one", "two"],
        });
        remove_private(&mut message, "jane");
        assert_eq!(
            message,
            json!({
                "account": {"email": "removed", "planType": "max"},
                "workspaceRouting": {"chatgptAccountId": "removed"},
                "stored_login_organization_uuid": "removed",
                "userId": "removed",
                "workspaceName": null,
                "usage": {"input_tokens": 5},
                "text": "Mail <removed>, in /Users/user/code with a@b",
                "tools": [],
            })
        );
    }

    #[test]
    fn the_users_settings_are_never_kept() {
        let codex = json!({"id": 4, "result": {
            "config": {"mcp_servers": {"mail": {"env": {"KEY": "hunter2"}}}, "notes": "hunter2"},
            "origins": {},
        }});
        let claude = json!({"type": "control_response", "response": {
            "request_id": "settings",
            "response": {
                "effective": {"env": {"KEY": "hunter2"}},
                "sources": [{"source": "userSettings", "settings": {"env": {"KEY": "hunter2"}}}],
            },
        }});
        for message in [codex, claude] {
            let cleaned = clean(&message.to_string());
            assert!(!cleaned.contains("hunter2"), "{cleaned}");
        }
    }

    #[test]
    fn the_user_name_is_removed_from_names_too() {
        let mut message = json!({"projects": {"/Users/jane/code": {"trust_level": "trusted"}}});
        remove_private(&mut message, "jane");
        assert_eq!(
            message,
            json!({"projects": {"/Users/user/code": {"trust_level": "trusted"}}})
        );
    }

    #[test]
    fn saved_recordings_contain_no_account_details() {
        let folder = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/recordings");
        let mut checked = 0;
        for file in folder.read_dir().unwrap() {
            let path = file.unwrap().path();
            for line in std::fs::read_to_string(&path).unwrap().lines() {
                let entry: Entry = serde_json::from_str(line).unwrap();
                let mut cleaned = entry.message.clone();
                remove_private(&mut cleaned, "");
                assert_eq!(cleaned, entry.message, "{}", path.display());
                checked += 1;
            }
        }
        assert!(checked > 0);
    }
}
