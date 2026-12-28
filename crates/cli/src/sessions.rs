//! Lists sessions and finds them by the start of their ID.

use std::time::{SystemTime, UNIX_EPOCH};

use anyhow::{Result, bail};
use sente_core::adapter::Agent;
use sente_core::api::{AgentUsage, Interface, Overview, Reply, Request, SessionInfo, SessionState};
use sente_daemon::client::Client;

const SHORT_ID: usize = 8;

pub async fn overview(client: &mut Client) -> Result<Overview> {
    match client.request(Request::WatchSessions).await? {
        Ok(Reply::Overview(overview)) => Ok(overview),
        Ok(_) => bail!("unexpected answer from the daemon"),
        Err(error) => bail!(error.message),
    }
}

pub async fn find(client: &mut Client, start: &str) -> Result<SessionInfo> {
    let sessions = overview(client).await?.sessions;
    let mut found: Vec<_> = sessions
        .into_iter()
        .filter(|info| info.id.starts_with(start))
        .collect();
    match (found.pop(), found.is_empty()) {
        (Some(info), true) => Ok(info),
        (Some(_), false) => bail!("several sessions start with {start}"),
        (None, _) => bail!("no session starts with {start}. `sente ls` lists them"),
    }
}

/// Prints every session, those that need the user first.
pub fn print(mut overview: Overview) {
    if overview.sessions.is_empty() {
        println!("No sessions yet. Start one with `sente chat claude` or `sente chat codex`.");
    }
    overview
        .sessions
        .sort_by_key(|info| (order(&info.state), -info.changed_at));
    for info in &overview.sessions {
        let project = info.project.path.file_name().unwrap_or_default();
        let worktree = match &info.worktree {
            Some(worktree) => format!(" ({})", worktree.name),
            None => String::new(),
        };
        println!(
            "{}  {:<12} {:<7} {:<9} {:<24} {:>4}  {}",
            short(&info.id),
            describe(info),
            name(info.agent),
            match info.interface {
                Interface::Chat => "chat",
                Interface::Terminal => "terminal",
            },
            format!("{}{worktree}", project.to_string_lossy()),
            age(info.changed_at),
            info.title.as_deref().unwrap_or("(no prompt yet)"),
        );
    }
    for AgentUsage { agent, usage } in &overview.usage {
        let windows: Vec<_> = usage
            .windows
            .iter()
            .map(|window| format!("{} {:.0}%", window.name, window.used_percent))
            .collect();
        println!("Plan used, {}: {}", name(*agent), windows.join(", "));
    }
}

pub fn short(id: &str) -> &str {
    id.get(..SHORT_ID).unwrap_or(id)
}

pub fn describe(info: &SessionInfo) -> &'static str {
    match info.state {
        SessionState::Starting => "starting",
        SessionState::Working => "working",
        SessionState::NeedsYou => "needs you",
        SessionState::Idle if !info.agent_running => "stopped",
        SessionState::Idle => "idle",
        SessionState::UsageLimit { .. } => "usage limit",
        SessionState::Interrupted => "interrupted",
        SessionState::Failed { .. } => "failed",
    }
}

fn name(agent: Agent) -> &'static str {
    match agent {
        Agent::Claude => "claude",
        Agent::Codex => "codex",
    }
}

fn order(state: &SessionState) -> u8 {
    match state {
        SessionState::NeedsYou => 0,
        SessionState::Failed { .. } | SessionState::UsageLimit { .. } => 1,
        SessionState::Interrupted => 2,
        SessionState::Starting | SessionState::Working => 3,
        SessionState::Idle => 4,
    }
}

/// How long ago something happened, given in Unix milliseconds.
fn age(at: i64) -> String {
    let now = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_millis() as i64;
    let minutes = (now - at) / 60_000;
    match minutes {
        ..1 => "now".to_owned(),
        1..60 => format!("{minutes}m"),
        60..1440 => format!("{}h", minutes / 60),
        _ => format!("{}d", minutes / 1440),
    }
}
