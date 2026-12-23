//! Decides which inherited variables an agent must not see.

use tokio::process::Command;

/// Set by Claude Code in everything it launches.
const NESTED_MARKER: &str = "CLAUDECODE";

/// `CLAUDE_CODE_*` variables that people set themselves. Everything else with that prefix is
/// treated as belonging to the parent session, because new ones appear with most releases.
const CLAUDE_USER_SETTINGS: &[&str] = &[
    "CLAUDE_CODE_ENABLE_TASKS",
    "CLAUDE_CODE_EXPERIMENTAL_AGENT_TEAMS",
    "CLAUDE_CODE_OAUTH_TOKEN",
];

/// Variables that make an agent use an API key, or a different server, instead of the user's plan.
const API_LOGIN: &[&str] = &[
    "ANTHROPIC_API_KEY",
    "ANTHROPIC_AUTH_TOKEN",
    "ANTHROPIC_BASE_URL",
    "CODEX_API_KEY",
    "OPENAI_API_KEY",
    "OPENAI_BASE_URL",
];

/// Which login an agent may use.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Login {
    /// Remove API credentials, so the agent can only use the user's plan.
    SubscriptionOnly,
    /// Leave API credentials alone and let the agent choose.
    AgentDefault,
}

/// Removes leaked variables from the environment `command` will inherit.
pub fn clean(command: &mut Command, login: Login) {
    let names: Vec<String> = std::env::vars_os()
        .filter_map(|(name, _)| name.into_string().ok())
        .collect();
    for name in leaked(&names, login) {
        command.env_remove(name);
    }
}

fn leaked(names: &[String], login: Login) -> Vec<&str> {
    let nested = names.iter().any(|name| name == NESTED_MARKER);
    names
        .iter()
        .map(String::as_str)
        .filter(|name| {
            name.starts_with("ORCA_")
                || (nested && is_claude_session_variable(name))
                || (login == Login::SubscriptionOnly && API_LOGIN.contains(name))
        })
        .collect()
}

fn is_claude_session_variable(name: &str) -> bool {
    matches!(name, NESTED_MARKER | "CLAUDE_PID" | "CLAUDE_EFFORT")
        || (name.starts_with("CLAUDE_CODE_") && !CLAUDE_USER_SETTINGS.contains(&name))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn names(names: &[&str]) -> Vec<String> {
        names.iter().map(|name| name.to_string()).collect()
    }

    #[test]
    fn removes_the_parent_session_but_keeps_user_settings() {
        let inherited = names(&[
            "PATH",
            "CLAUDECODE",
            "CLAUDE_PID",
            "CLAUDE_CONFIG_DIR",
            "CLAUDE_CODE_SESSION_ID",
            "CLAUDE_CODE_ADDED_NEXT_WEEK",
            "CLAUDE_CODE_EXPERIMENTAL_AGENT_TEAMS",
            "ORCA_PANE_KEY",
        ]);
        assert_eq!(
            leaked(&inherited, Login::AgentDefault),
            [
                "CLAUDECODE",
                "CLAUDE_PID",
                "CLAUDE_CODE_SESSION_ID",
                "CLAUDE_CODE_ADDED_NEXT_WEEK",
                "ORCA_PANE_KEY",
            ]
        );
    }

    #[test]
    fn keeps_every_claude_variable_outside_a_claude_session() {
        let inherited = names(&["CLAUDE_CODE_USE_BEDROCK", "CLAUDE_CODE_SESSION_ID"]);
        assert!(leaked(&inherited, Login::AgentDefault).is_empty());
    }

    #[test]
    fn api_credentials_are_removed_only_for_subscription_logins() {
        let inherited = names(&["OPENAI_API_KEY", "OPENAI_BASE_URL", "ANTHROPIC_API_KEY"]);
        assert!(leaked(&inherited, Login::AgentDefault).is_empty());
        assert_eq!(leaked(&inherited, Login::SubscriptionOnly).len(), 3);
    }
}
