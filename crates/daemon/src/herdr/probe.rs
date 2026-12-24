//! Checks if the installed herdr-core still does what Sente relies on. Runs no turns.

use std::sync::{Arc, Mutex};
use std::time::Duration;

use anyhow::{Context, Result, bail, ensure};
use sente_core::adapter::{Agent, Mode, StartOptions};
use sente_core::codex_history::delete_sessions;
use sente_core::environment::{Environment, Login};
use sente_core::session::prepare_terminal;
use tokio::sync::mpsc;
use tokio::task::JoinSet;
use tokio::time::timeout;
use uuid::Uuid;

use super::*;
use crate::location::Location;
use crate::{Settings, shell};

pub const CHECKS: [&str; 8] = [
    "Start a program with the right size, and without variables of herdr-core",
    "Show it in two windows that can both type and change its size",
    "Say what a program reports about itself",
    "Find a running program again, as a new daemon does",
    "Keep programs running when herdr-core crashes",
    "Say why a program has ended, and start the next one at once",
    "Do not let one stuck window hold up the others, and keep up with many events",
    "Start both agents, and hear from them",
];

const LIMIT: Duration = Duration::from_secs(20);

const SIZE: TerminalSize = TerminalSize {
    columns: 90,
    rows: 25,
};

/// Repeats what is typed, and says its size whenever that changes.
const ECHO: &str = "trap 'echo size $(stty size)' WINCH; echo size $(stty size); \
    while :; do if read -r line; then echo \"got <$line>\"; fi; done";

/// Runs these checks, or all of them, and returns the results in order.
pub async fn run(only: &[usize]) -> Result<Vec<(usize, Result<String>)>> {
    let environment = shell::environment(Settings::default().shell_limit).await?;
    let mut checks = JoinSet::new();
    let codex_sessions = CodexSessions::default();
    for number in 1..=CHECKS.len() {
        if only.is_empty() || only.contains(&number) {
            let bench = Bench::new(environment.clone(), Arc::clone(&codex_sessions))?;
            checks.spawn(async move { (number, check(number, bench).await) });
        }
    }
    let results = tokio::select! {
        results = checks.join_all() => Some(results),
        // Dropping the checks stops what they have started.
        _ = tokio::signal::ctrl_c() => None,
    };
    let created = std::mem::take(&mut *codex_sessions.lock().unwrap());
    let deleted = delete_sessions(&created, &environment).await;
    let mut results = results.context("cancelled")?;
    if let Err(error) = deleted {
        let error = error.context("could not delete the test sessions from Codex's history");
        results.push((8, Err(error)));
    }
    results.sort_by_key(|(number, _)| *number);
    Ok(results)
}

async fn check(number: usize, mut bench: Bench) -> Result<String> {
    let result = match number {
        1 => bench.start().await,
        2 => bench.two_windows().await,
        3 => bench.reports().await,
        4 => bench.new_daemon().await,
        5 => bench.crash().await,
        6 => bench.end().await,
        7 => bench.stuck_window().await,
        8 => bench.agents().await,
        _ => bail!("there is no check {number}"),
    };
    for session in &bench.sessions {
        bench.terminals.end(session).await.ok();
    }
    bench.terminals.close().await;
    result
}

/// Codex's own IDs of the sessions that the checks have created.
type CodexSessions = Arc<Mutex<Vec<String>>>;

/// A herdr-core of its own, with its files in a folder that is deleted at the end.
struct Bench {
    folder: PathBuf,
    location: Location,
    environment: Environment,
    terminals: Arc<Terminals>,
    updates: mpsc::UnboundedReceiver<Update>,
    sessions: Vec<String>,
    codex_sessions: CodexSessions,
}

impl Drop for Bench {
    /// Also stops what a failed or cancelled check has left running.
    fn drop(&mut self) {
        if self.location.terminals.socket().exists()
            && let Ok(program) = self.environment.find(PROGRAM)
        {
            std::process::Command::new(program)
                .args(["server", "stop"])
                .envs(self.location.terminals.variables())
                .output()
                .ok();
        }
        std::fs::remove_dir_all(&self.folder).ok();
    }
}

impl Bench {
    fn new(environment: Environment, codex_sessions: CodexSessions) -> Result<Self> {
        // Short, because the path of a socket has a length limit.
        let name = &Uuid::new_v4().simple().to_string()[..12];
        let folder = std::env::temp_dir().canonicalize()?.join(name);
        let location = Location::in_folder(&folder);
        location.create()?;
        let (sender, updates) = mpsc::unbounded_channel();
        Ok(Self {
            terminals: Terminals::new(location.terminals.clone(), sender),
            folder,
            location,
            environment,
            updates,
            sessions: Vec::new(),
            codex_sessions,
        })
    }

    async fn run(&mut self, session: &str, program: PathBuf, args: Vec<String>) -> Result<Running> {
        let new = NewTerminal {
            program,
            args,
            cwd: self.folder.clone(),
            screen: Screen {
                size: SIZE,
                colors: None,
            },
        };
        self.sessions.push(session.to_owned());
        let environment = &self.environment;
        self.terminals.start(environment, session, new).await
    }

    /// Runs a shell script in the terminal of this session.
    async fn script(&mut self, session: &str, script: &str) -> Result<Running> {
        let args = vec!["-c".to_owned(), script.to_owned()];
        self.run(session, "/bin/sh".into(), args).await
    }

    async fn window(&self, session: &str) -> Result<Window> {
        Ok(Window {
            view: self.terminals.view(session, 0).await?,
            shown: String::new(),
            sizes: Vec::new(),
        })
    }

    /// Waits for a change that matches.
    async fn change(&mut self, what: &str, matches: impl Fn(&Change) -> bool) -> Result<Change> {
        let wait = async {
            while let Some(update) = self.updates.recv().await {
                if matches(&update.change) {
                    return Ok(update.change);
                }
            }
            bail!("the connection has ended")
        };
        let change = timeout(LIMIT, wait).await;
        change.with_context(|| format!("not reported: {what}"))?
    }

    async fn start(&mut self) -> Result<String> {
        let script = "env | cut -d= -f1 | grep -E '^(HC|XDG)_'; stty size; echo end; read -r line";
        self.script("a", script).await?;
        let mut window = self.window("a").await?;
        window.until("end").await?;
        ensure!(
            window.shown.contains("25 90"),
            "wrong size: {}",
            window.shown
        );
        let unwanted = self.terminals.unwanted();
        let left = unwanted.iter().find(|name| window.shown.contains(**name));
        ensure!(left.is_none(), "the program got {}", left.unwrap_or(&""));
        let connection = self.terminals.connection().await.context(ENDED)?;
        let status = connection.call("server.status", json!({})).await?;
        Ok(format!("herdr-core {}", text(&status, "version")))
    }

    async fn two_windows(&mut self) -> Result<String> {
        self.script("a", ECHO).await?;
        let mut first = self.window("a").await?;
        let mut second = self.window("a").await?;
        first.until("size 25 90").await?;
        self.terminals.input("a", b"hello\r").await;
        first.until("got <hello>").await?;
        second.until("got <hello>").await?;
        let new = TerminalSize {
            columns: 60,
            rows: 15,
        };
        self.terminals.resize("a", new).await;
        first.until("size 15 60").await?;
        second.until("size 15 60").await?;
        ensure!(
            first.sizes == [SIZE, new] && second.sizes == first.sizes,
            "the windows were told these sizes: {:?}",
            first.sizes
        );
        drop((first, second));
        // Nobody is looking now, which must not change the size.
        self.terminals.input("a", b"alone\r").await;
        let mut third = self.window("a").await?;
        third.until("got <alone>").await?;
        ensure!(
            third.sizes == [new],
            "the size was not kept: {:?}",
            third.sizes
        );
        Ok(String::new())
    }

    async fn reports(&mut self) -> Result<String> {
        let script = "printf '\\033]2;A title\\007'; \
            printf '\\033]7501;state=working\\033\\\\'; read -r line; \
            printf '\\033]7501;state=blocked:kind=question:msg=VGVhPw==\\033\\\\'; read -r line";
        self.script("a", script).await?;
        self.terminals.input("a", b"\r").await;
        let blocked = Status {
            state: "blocked".to_owned(),
            kind: Some("question".to_owned()),
            message: "Tea?".to_owned(),
        };
        let blocked = Change::Status(Some(blocked));
        self.change("needs an answer", |change| *change == blocked)
            .await?;
        self.terminals.find_again(self.sessions.clone()).await;
        let found = self
            .change("found", |change| matches!(change, Change::Found(_)))
            .await?;
        let Change::Found(running) = found else {
            bail!("not found");
        };
        ensure!(
            running.turns == 1 && running.title == "A title",
            "{running:?}"
        );
        Ok(String::new())
    }

    async fn new_daemon(&mut self) -> Result<String> {
        self.script("a", ECHO).await?;
        self.window("a").await?.until("size 25 90").await?;
        let (sender, updates) = mpsc::unbounded_channel();
        self.terminals = Terminals::new(self.location.terminals.clone(), sender);
        self.updates = updates;
        self.terminals
            .find_again(vec!["a".to_owned(), "unknown".to_owned()])
            .await;
        let lost = Change::Ended(End::Lost);
        self.change("unknown", |change| *change == lost).await?;
        self.change("found", |change| matches!(change, Change::Found(_)))
            .await?;
        self.terminals.input("a", b"still here\r").await;
        let mut window = self.window("a").await?;
        window.until("got <still here>").await?;
        Ok(String::new())
    }

    async fn crash(&mut self) -> Result<String> {
        let before = self.script("a", ECHO).await?;
        let mut window = self.window("a").await?;
        window.until("size 25 90").await?;
        let connection = self.terminals.connection().await.context(ENDED)?;
        let status = connection.call("server.status", json!({})).await?;
        let pid = status["pid"].as_u64().context("no process ID")?;
        let mut kill = Command::new("kill");
        kill.args(["-9", &pid.to_string()]).status().await?;
        let lost = Instant::now();
        while timeout(LIMIT, window.view.next()).await?.is_some() {}
        ensure!(window.view.is_lost(), "the program seems to have ended");
        let found = self
            .change("found", |change| !matches!(change, Change::Status(_)))
            .await?;
        ensure!(
            matches!(&found, Change::Found(after) if after.pid == before.pid),
            "{found:?}"
        );
        let mut window = self.window("a").await?;
        self.terminals.input("a", b"still here\r").await;
        window.until("got <still here>").await?;
        Ok(format!("back after {:.1} s", lost.elapsed().as_secs_f32()))
    }

    async fn end(&mut self) -> Result<String> {
        self.script("a", "echo No credit left; sleep 0.2; exit 3")
            .await?;
        let ended = Change::Ended(End::Exited {
            code: Some(3),
            text: "No credit left".to_owned(),
        });
        let change = self
            .change("end", |change| matches!(change, Change::Ended(_)))
            .await?;
        ensure!(change == ended, "{change:?}");
        // herdr-core ends with its last program, and this one needs it again.
        self.script("b", ECHO).await?;
        self.window("b").await?.until("size 25 90").await?;
        self.terminals.end("b").await?;
        let change = self
            .change("end", |change| matches!(change, Change::Ended(_)))
            .await?;
        ensure!(
            matches!(change, Change::Ended(End::Exited { .. })),
            "{change:?}"
        );
        self.terminals.close().await;
        ensure!(
            !self.terminals.is_available().await,
            "herdr-core is still running"
        );
        Ok(String::new())
    }

    async fn stuck_window(&mut self) -> Result<String> {
        let script = "read -r line; yes 0123456789 | head -c 6000000; echo the end; read -r line; \
            i=0; while [ $i -lt 3000 ]; do i=$((i + 1)); printf '\\033]2;Title %d\\007' $i; \
            [ $((i % 20)) = 0 ] && sleep 0.01; done; read -r line";
        self.script("a", script).await?;
        // This one never confirms anything.
        let _stuck = self.window("a").await?;
        let mut window = self.window("a").await?;
        let started = Instant::now();
        self.terminals.input("a", b"\r").await;
        window.until("the end").await?;
        let shown = started.elapsed();
        self.terminals.input("a", b"\r").await;
        let last = Change::Title("Title 3000".to_owned());
        self.change("the last title", |change| *change == last)
            .await?;
        Ok(format!("6 MB in {:.1} s", shown.as_secs_f32()))
    }

    async fn agents(&mut self) -> Result<String> {
        let mut heard = Vec::new();
        for (agent, name) in [(Agent::Claude, "claude"), (Agent::Codex, "codex")] {
            let options = StartOptions {
                cwd: self.folder.clone(),
                project: self.folder.clone(),
                mode: Mode::Plan,
                login: Login::SubscriptionOnly,
                model: None,
                effort: Some("low".to_owned()),
                resume: None,
                for_terminal: true,
                extra_args: Vec::new(),
            };
            let prepared = prepare_terminal(agent, options, &self.environment).await?;
            if agent == Agent::Codex {
                let mut created = self.codex_sessions.lock().unwrap();
                created.push(prepared.native_id.clone());
            }
            let running = self.run(name, prepared.program, prepared.args).await?;
            let status = match running.status {
                Some(status) => status,
                None => {
                    let change = self
                        .change(name, |change| {
                            matches!(change, Change::Status(Some(_)) | Change::Ended(_))
                        })
                        .await?;
                    match change {
                        Change::Status(Some(status)) => status,
                        Change::Ended(end) => bail!("{name} has ended: {}", end.message()),
                        _ => bail!("{name} says nothing about itself"),
                    }
                }
            };
            heard.push(format!("{name}: {} {}", status.state, status.message));
            self.terminals.end(name).await?;
            self.change("end", |change| matches!(change, Change::Ended(_)))
                .await?;
        }
        Ok(heard.join("\n"))
    }
}

struct Window {
    view: View,
    shown: String,
    sizes: Vec<TerminalSize>,
}

impl Window {
    async fn until(&mut self, text: &str) -> Result<()> {
        let credit = self.view.credit();
        let wait = async {
            while !self.shown.contains(text) {
                match self.view.next().await.context(ENDED)? {
                    ViewEvent::Size(size) => self.sizes.push(size),
                    ViewEvent::Output(bytes) => {
                        credit.confirm(bytes.len() as u32).await;
                        // Enough to find a text that arrives in pieces.
                        let keep = self.shown.len().saturating_sub(10_000);
                        let keep = self.shown.ceil_char_boundary(keep);
                        self.shown.drain(..keep);
                        self.shown += &String::from_utf8_lossy(&bytes);
                    }
                }
            }
            Ok(())
        };
        timeout(LIMIT, wait)
            .await
            .with_context(|| format!("not shown: {text}"))?
    }
}
