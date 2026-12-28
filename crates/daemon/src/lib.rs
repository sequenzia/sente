//! The daemon. It owns every agent and session, and clients only talk to it.

mod changes;
pub mod client;
mod folders;
mod herdr;
mod hub;
pub mod location;
mod programs;
mod publishing;
mod server;
mod session;
#[cfg(unix)]
mod shell;
mod socket;
mod storage;

use std::time::{Duration, SystemTime, UNIX_EPOCH};

pub use herdr::probe as probe_terminals;
pub use server::run;

/// Windows apps already start with the user's own environment.
#[cfg(windows)]
mod shell {
    use std::time::Duration;

    use anyhow::Result;
    use sente_core::environment::Environment;

    pub async fn environment(_limit: Duration) -> Result<Environment> {
        Ok(Environment::inherited())
    }
}

/// How long the daemon waits for things.
#[derive(Debug, Clone, Copy)]
pub struct Settings {
    /// An agent with nothing to do is stopped after this time, to save memory.
    pub idle_limit: Duration,
    /// How often a session looks at its agent's processes.
    pub check_every: Duration,
    /// The daemon ends after this time without clients or running agents.
    pub linger: Duration,
    /// The user's login shell has this long to start.
    pub shell_limit: Duration,
}

impl Default for Settings {
    fn default() -> Self {
        Self {
            idle_limit: Duration::from_secs(15 * 60),
            check_every: Duration::from_secs(5),
            linger: Duration::from_secs(10),
            shell_limit: Duration::from_secs(10),
        }
    }
}

/// Unix time in milliseconds.
fn now() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_millis() as i64
}
