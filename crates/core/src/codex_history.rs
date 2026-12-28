//! Removes the probes' own sessions from Codex's history.

use std::path::PathBuf;
use std::process::Stdio;
use std::time::Duration;

use anyhow::{Context, Result, bail, ensure};
use serde_json::{Value, json};
use tokio::process::Command;
use tokio::time::timeout;

use crate::environment::{Environment, Login};
use crate::process::{AgentProcess, StopTimeouts};

const LIMIT: Duration = Duration::from_secs(30);
const LATE: &str = "Codex did not answer in time";

/// Without these, Codex leaves out the sessions of its own reviewer.
const EVERY_KIND: [&str; 10] = [
    "cli",
    "vscode",
    "exec",
    "appServer",
    "subAgent",
    "subAgentReview",
    "subAgentCompact",
    "subAgentThreadSpawn",
    "subAgentOther",
    "unknown",
];

/// Permanently deletes every session with a message that worked in exactly one of these folders, and
/// returns how many there were.
pub async fn delete_sessions_in(folders: &[PathBuf], environment: &Environment) -> Result<usize> {
    let mut server = Server::start(environment)?;
    let deleted = timeout(LIMIT, server.delete_in(folders)).await;
    server.process.stop(StopTimeouts::default()).await?;
    deleted.context(LATE)?
}

/// Permanently deletes these sessions, given Codex's own IDs. Unlike the other way, this also finds
/// sessions without a message.
pub async fn delete_sessions(ids: &[String], environment: &Environment) -> Result<()> {
    if ids.is_empty() {
        return Ok(());
    }
    let mut server = Server::start(environment)?;
    let deleted = timeout(LIMIT, server.delete(ids)).await;
    server.process.stop(StopTimeouts::default()).await?;
    deleted.context(LATE)?
}

struct Server {
    process: AgentProcess,
    last_id: u64,
}

impl Server {
    fn start(environment: &Environment) -> Result<Self> {
        let mut command = Command::new(environment.find("codex")?);
        command
            .arg("app-server")
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped());
        environment.apply(&mut command, Login::SubscriptionOnly);
        Ok(Self {
            process: AgentProcess::spawn(command)?,
            last_id: 0,
        })
    }

    async fn initialize(&mut self) -> Result<()> {
        let client = json!({"name": "sente", "version": env!("CARGO_PKG_VERSION")});
        self.call("initialize", json!({"clientInfo": client}))
            .await?;
        self.process
            .send_line(json!({"method": "initialized"}).to_string())
    }

    async fn delete(&mut self, ids: &[String]) -> Result<()> {
        self.initialize().await?;
        for id in ids {
            self.call("thread/delete", json!({"threadId": id})).await?;
        }
        Ok(())
    }

    async fn delete_in(&mut self, folders: &[PathBuf]) -> Result<usize> {
        self.initialize().await?;
        let filter = json!({"cwd": folders, "sourceKinds": EVERY_KIND, "limit": 100});
        let mut deleted = 0;
        loop {
            let page = self.call("thread/list", filter.clone()).await?;
            let sessions = page["data"].as_array().context("no list of sessions")?;
            if sessions.is_empty() {
                return Ok(deleted);
            }
            for session in sessions {
                let folder = session["cwd"].as_str().map(PathBuf::from);
                ensure!(
                    folder.is_some_and(|folder| folders.contains(&folder)),
                    "Codex listed a session of another folder"
                );
                self.call("thread/delete", json!({"threadId": session["id"]}))
                    .await?;
                deleted += 1;
            }
        }
    }

    async fn call(&mut self, method: &str, params: Value) -> Result<Value> {
        self.last_id += 1;
        let request = json!({"id": self.last_id, "method": method, "params": params});
        self.process.send_line(request.to_string())?;
        while let Some(line) = self.process.next_line().await {
            let mut message: Value = serde_json::from_str(&line)?;
            if message["id"] == self.last_id && message.get("method").is_none() {
                if let Some(error) = message.get("error") {
                    bail!("Codex refused {method}: {}", error["message"]);
                }
                return Ok(message["result"].take());
            }
        }
        bail!("Codex has ended: {}", self.process.stderr_tail().join("\n"))
    }
}
