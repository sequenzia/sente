//! The client side of the daemon protocol, for Sente's own programs.

use std::collections::VecDeque;
use std::fs::File;
use std::path::Path;
use std::process::{Child, Command, Stdio};
use std::time::Duration;

use anyhow::{Context, Result, bail, ensure};
use sente_core::api::{
    ApiError, ClientMessage, DaemonMessage, Entry, Hello, PROTOCOL_VERSION, Reply, Request, Screen,
    Sender, SessionInfo, SessionState, Welcome,
};
use sente_core::event::EventKind;
use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader, Lines, ReadHalf, WriteHalf};
use tokio::time::{Instant, sleep};

use crate::location::Location;
use crate::socket::{self, Stream};

/// Longer than a new daemon waits for an old one that is still ending.
const START_LIMIT: Duration = Duration::from_secs(15);

pub struct Client {
    lines: Lines<BufReader<ReadHalf<Stream>>>,
    stream: WriteHalf<Stream>,
    next_id: u64,
    /// Received while waiting for an answer.
    updates: VecDeque<DaemonMessage>,
}

/// A connection that carries only [`sente_core::frames`].
pub struct Terminal {
    pub output: BufReader<ReadHalf<Stream>>,
    pub input: WriteHalf<Stream>,
}

/// What came of a prompt.
pub struct TurnResult {
    /// Its state says how the turn ended. If the agent needs an answer, the turn can go on.
    pub info: SessionInfo,
    /// The last thing the agent said.
    pub reply: Option<String>,
}

impl Client {
    /// Connects to the daemon, and starts `program` as the daemon if there is none. An older
    /// daemon is replaced if no agent is working.
    pub async fn connect_or_start(
        location: &Location,
        sender: &Sender,
        program: &Path,
    ) -> Result<Self> {
        let deadline = Instant::now() + START_LIMIT;
        let mut started: Option<Child> = None;
        loop {
            if let Some((mut client, welcome)) = Self::connect(location, sender).await? {
                if !is_older(&welcome) && welcome.protocol == PROTOCOL_VERSION {
                    return Ok(client);
                }
                let replaced = !welcome.turn_running
                    && is_older(&welcome)
                    && client
                        .request(Request::Shutdown {
                            force: false,
                            keep_terminals: true,
                        })
                        .await?
                        .is_ok();
                if !replaced {
                    ensure!(
                        welcome.protocol == PROTOCOL_VERSION,
                        "Another version of the Sente daemon ({}) is running. Let its agents \
                         finish, or end it with `sente daemon stop`.",
                        welcome.version
                    );
                    return Ok(client);
                }
            } else if started.is_none() {
                started = Some(start(location, program)?);
            }
            let failed = match &mut started {
                Some(daemon) => daemon.try_wait()?.is_some_and(|status| !status.success()),
                None => false,
            };
            if failed || Instant::now() >= deadline {
                let log = location.log();
                bail!("the daemon did not start. Its log is {}", log.display());
            }
            sleep(Duration::from_millis(50)).await;
        }
    }

    /// Returns `None` if no daemon is running.
    pub async fn connect(location: &Location, sender: &Sender) -> Result<Option<(Self, Welcome)>> {
        let Some(stream) = socket::connect(&location.socket()).await else {
            return Ok(None);
        };
        let (read, write) = tokio::io::split(stream);
        let mut client = Self {
            lines: BufReader::new(read).lines(),
            stream: write,
            next_id: 0,
            updates: VecDeque::new(),
        };
        let hello = Request::Hello(Hello {
            protocol: PROTOCOL_VERSION,
            sender: sender.clone(),
        });
        match client.request(hello).await {
            Ok(Ok(Reply::Welcome(welcome))) => Ok(Some((client, welcome))),
            Ok(other) => bail!("unexpected answer from the daemon: {other:?}"),
            // It was just ending.
            Err(_) => Ok(None),
        }
    }

    /// Sends a request and waits for its answer.
    pub async fn request(&mut self, request: Request) -> Result<Result<Reply, ApiError>> {
        let sent = self.send(request).await?;
        loop {
            match self.read().await?.context("the daemon has ended")? {
                DaemonMessage::Reply { id, reply } if id == sent => return Ok(Ok(reply)),
                DaemonMessage::Refused { id, error } if id == sent => return Ok(Err(error)),
                update => self.updates.push_back(update),
            }
        }
    }

    /// Sends a prompt and waits until the agent is done or needs an answer.
    pub async fn run(
        &mut self,
        session: &SessionInfo,
        prompt: String,
    ) -> Result<Result<TurnResult, ApiError>> {
        let id = &session.id;
        let open = Request::OpenSession {
            session: id.clone(),
            after: session.last_event,
        };
        for request in [Request::WatchSessions, open] {
            if let Err(error) = self.request(request).await? {
                return Ok(Err(error));
            }
        }
        let prompt = Request::Prompt {
            session: id.clone(),
            text: prompt,
        };
        let sent = self.send(prompt).await?;
        let mut result = TurnResult {
            info: session.clone(),
            reply: None,
        };
        // The daemon sends the state after a prompt before it answers the prompt, so that a state
        // from before cannot look like the end.
        let mut accepted = false;
        loop {
            match self.next().await?.context("the daemon has ended")? {
                DaemonMessage::Reply { id, .. } if id == sent => accepted = true,
                DaemonMessage::Refused { id, error } if id == sent => return Ok(Err(error)),
                DaemonMessage::Session(info) if info.id == *id => result.info = *info,
                DaemonMessage::Events { events, .. } => {
                    for event in events {
                        match event.entry {
                            Entry::Prompt { .. } => result.reply = None,
                            Entry::Agent(EventKind::Text { text, .. }) => result.reply = Some(text),
                            _ => {}
                        }
                    }
                }
                _ => {}
            }
            let state = &result.info.state;
            if accepted && !matches!(state, SessionState::Starting | SessionState::Working) {
                return Ok(Ok(result));
            }
        }
    }

    /// Turns this connection into the terminal of a session. Nothing else may have used it before.
    pub async fn attach(
        mut self,
        session: &str,
        screen: Screen,
        history: u32,
    ) -> Result<Result<Terminal, ApiError>> {
        let attach = Request::AttachTerminal {
            session: session.to_owned(),
            screen,
            history,
        };
        Ok(self.request(attach).await?.map(|_| Terminal {
            output: self.lines.into_inner(),
            input: self.stream,
        }))
    }

    /// Sends a request and returns its ID. The answer arrives through [`Client::next`].
    pub async fn send(&mut self, request: Request) -> Result<u64> {
        self.next_id += 1;
        let id = self.next_id;
        self.forward(&ClientMessage { id, request }).await?;
        Ok(id)
    }

    /// Passes on a message from someone who chooses the IDs. Do not mix this with the other ways
    /// to send.
    pub async fn forward(&mut self, message: &ClientMessage) -> Result<()> {
        let mut line = serde_json::to_vec(message)?;
        line.push(b'\n');
        self.stream
            .write_all(&line)
            .await
            .context("the daemon has ended")
    }

    /// The next message, or `None` once the daemon has ended. Safe to cancel.
    pub async fn next(&mut self) -> Result<Option<DaemonMessage>> {
        match self.updates.pop_front() {
            Some(update) => Ok(Some(update)),
            None => self.read().await,
        }
    }

    async fn read(&mut self) -> Result<Option<DaemonMessage>> {
        // Losing the connection and closing it properly mean the same to a client.
        let Ok(Some(line)) = self.lines.next_line().await else {
            return Ok(None);
        };
        Ok(Some(serde_json::from_str(&line)?))
    }
}

fn is_older(daemon: &Welcome) -> bool {
    let parts = |version: &str| -> Vec<u32> {
        version
            .split('.')
            .map(|part| part.parse().unwrap_or(0))
            .collect()
    };
    daemon.protocol < PROTOCOL_VERSION || parts(&daemon.version) < parts(env!("CARGO_PKG_VERSION"))
}

/// Starts the daemon in its own session, so that it outlives this program and its terminal.
fn start(location: &Location, program: &Path) -> Result<Child> {
    location.create()?;
    let log = File::options()
        .create(true)
        .append(true)
        .open(location.log())
        .context("could not open the daemon's log")?;
    let mut command = Command::new(program);
    command
        .args(["daemon", "run"])
        .current_dir(std::env::home_dir().context("the home folder is unknown")?)
        .stdin(Stdio::null())
        .stdout(log.try_clone()?)
        .stderr(log);
    #[cfg(unix)]
    {
        use std::os::unix::process::CommandExt;
        // SAFETY: `setsid` is safe to call between fork and exec.
        unsafe {
            command.pre_exec(|| {
                libc::setsid();
                Ok(())
            });
        }
    }
    command
        .spawn()
        .with_context(|| format!("could not start {}", program.display()))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_an_older_daemon_is_replaced() {
        let daemon = |protocol, version: &str| Welcome {
            protocol,
            version: version.to_owned(),
            turn_running: false,
        };
        let current = env!("CARGO_PKG_VERSION");
        assert!(is_older(&daemon(PROTOCOL_VERSION - 1, current)));
        assert!(is_older(&daemon(PROTOCOL_VERSION, "0.0.9")));
        assert!(!is_older(&daemon(PROTOCOL_VERSION, current)));
        assert!(!is_older(&daemon(PROTOCOL_VERSION, "10.0.0")));
    }
}
