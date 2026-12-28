//! Decides which variables an agent gets.

use std::ffi::OsString;
use std::path::{Path, PathBuf};

use anyhow::{Context, Result};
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

/// The variables an agent starts with, before the ones it must not see are removed.
#[derive(Clone)]
pub struct Environment(Vec<(OsString, OsString)>);

impl Environment {
    pub fn new(variables: impl IntoIterator<Item = (OsString, OsString)>) -> Self {
        Self(variables.into_iter().collect())
    }

    /// The environment of this program.
    pub fn inherited() -> Self {
        Self::new(std::env::vars_os())
    }

    /// Finds a program in this environment's own `PATH`, which can differ from this program's.
    pub fn find(&self, program: &str) -> Result<PathBuf> {
        let path = self.0.iter().find(|(name, _)| name == "PATH");
        let folders = path.map(|(_, path)| std::env::split_paths(path));
        let endings: &[&str] = if cfg!(windows) {
            &[".exe", ".cmd"]
        } else {
            &[""]
        };
        folders
            .into_iter()
            .flatten()
            .flat_map(|folder| {
                endings
                    .iter()
                    .map(move |ending| folder.join(format!("{program}{ending}")))
            })
            .find(|file| is_program(file))
            .with_context(|| {
                format!("`{program}` was not found. Check that it works in a new terminal")
            })
    }

    /// Makes `command` run with this environment. Variables already set on it are kept.
    pub fn apply(&self, command: &mut Command, login: Login) {
        let names: Vec<String> = self
            .0
            .iter()
            .filter_map(|(name, _)| name.clone().into_string().ok())
            .collect();
        let leaked = leaked(&names, login);
        let set: Vec<_> = command
            .as_std()
            .get_envs()
            .filter_map(|(name, value)| Some((name.to_owned(), value?.to_owned())))
            .collect();
        let allowed = self
            .0
            .iter()
            .filter(|(name, _)| !leaked.iter().any(|leaked| name == leaked))
            .map(|(name, value)| (name, value));
        command.env_clear().envs(allowed).envs(set);
    }
}

fn is_program(file: &Path) -> bool {
    let Ok(metadata) = file.metadata() else {
        return false;
    };
    #[cfg(unix)]
    if std::os::unix::fs::PermissionsExt::mode(&metadata.permissions()) & 0o111 == 0 {
        return false;
    }
    metadata.is_file()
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
    fn fails_on_purpose() {
        assert_eq!(1, 2);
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
    fn a_command_gets_only_this_environment_and_its_own_variables() {
        let environment = Environment::new(
            [("PATH", "/bin"), ("ORCA_PANE_KEY", "1"), ("LANG", "C")]
                .map(|(name, value)| (name.into(), value.into())),
        );
        let mut command = Command::new("agent");
        command.env("LANG", "en");
        environment.apply(&mut command, Login::AgentDefault);

        let mut variables: Vec<_> = command.as_std().get_envs().collect();
        variables.sort();
        let expected = [("LANG", "en"), ("PATH", "/bin")];
        assert_eq!(
            variables,
            expected.map(|(name, value)| (name.as_ref(), Some(value.as_ref())))
        );
    }

    #[test]
    #[cfg(unix)]
    fn a_program_is_found_only_in_the_environments_own_path() {
        let find = |path: &str| {
            Environment::new([("PATH".into(), path.into())])
                .find("sh")
                .ok()
        };
        assert_eq!(find("/nowhere:/bin"), Some("/bin/sh".into()));
        assert_eq!(find("/nowhere"), None);
        assert!(Environment::new([]).find("sh").is_err());
    }

    #[test]
    fn api_credentials_are_removed_only_for_subscription_logins() {
        let inherited = names(&["OPENAI_API_KEY", "OPENAI_BASE_URL", "ANTHROPIC_API_KEY"]);
        assert!(leaked(&inherited, Login::AgentDefault).is_empty());
        assert_eq!(leaked(&inherited, Login::SubscriptionOnly).len(), 3);
    }
}
