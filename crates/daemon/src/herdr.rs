//! Runs terminals in herdr-core, which keeps them alive when the daemon ends. Nothing outside this
//! file knows about it, so that it can be replaced.
//!
//! The daemon is the only one that types in a terminal or sets its size, through one stream that it
//! keeps for as long as the program runs. Everyone who looks at the terminal gets a stream that can
//! only observe. herdr-core would otherwise change the size whenever the last viewer leaves.

pub mod probe;

use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use anyhow::{Context, Result, anyhow, bail, ensure};
use sente_core::api::{Colors, Screen, TerminalSize};
use sente_core::environment::{Environment, Login};
use serde_json::{Value, json};
use tokio::io::{AsyncBufReadExt, AsyncRead, AsyncReadExt, AsyncWrite, AsyncWriteExt, BufReader};
use tokio::process::Command;
use tokio::sync::{mpsc, oneshot, watch};
use tokio::time::{Instant, sleep, timeout};

use crate::location::TerminalPlace;
use crate::socket;

const PROGRAM: &str = "hc";

/// The oldest version that Sente was tested with.
const TESTED: &str = "0.1.23";

const FEATURES: &[&str] = &[
    "framed",
    "attach",
    "events",
    "status",
    "resize_notifications",
];

/// Marks a terminal with the ID of its session.
const LABEL: &str = "sente";

/// herdr-core sets these in every terminal. Without them, an agent that uses `hc` itself reaches
/// the user's own session and not Sente's.
const OWN_VARIABLES: &[&str] = &["HC_SCOPE", "HC_TERMINAL_ID", "HC_TERMINAL_SOCKET"];

const START_LIMIT: Duration = Duration::from_secs(10);
const ANSWER_LIMIT: Duration = Duration::from_secs(10);

/// How long programs may take to end when the daemon ends, and herdr-core after them.
const CLOSE_LIMIT: Duration = Duration::from_secs(2);

/// How often to look for terminals again after losing herdr-core, and how long to wait in between.
const RETRIES: u32 = 5;
const RETRY_AFTER: Duration = Duration::from_millis(300);

/// How much of the screen explains why a program has ended.
const LAST_LINES: usize = 10;

const FRAME_LIMIT: usize = 16 * 1024 * 1024;
const QUEUED_FRAMES: usize = 1024;

const DATA: u8 = 0;
const CREDIT: u8 = 1;
const CLOSE: u8 = 2;
const RESIZE: u8 = 3;
const FOCUS: u8 = 4;
const FACTS: u8 = 5;

/// What to run in a new terminal.
pub struct NewTerminal {
    pub program: PathBuf,
    pub args: Vec<String>,
    pub cwd: PathBuf,
    pub screen: Screen,
}

/// What an agent says about itself. The words are its own.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Status {
    pub state: String,
    pub kind: Option<String>,
    pub message: String,
}

/// A running terminal.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Running {
    /// Tells it from others of the same session, which have ended.
    pub address: String,
    pub pid: Option<u32>,
    pub status: Option<Status>,
    pub title: String,
    /// How often the agent has stopped working.
    pub turns: u64,
}

/// Something happened in a session's terminal.
#[derive(Debug)]
pub struct Update {
    pub session: String,
    /// Missing if there is no trace of the terminal.
    pub address: Option<String>,
    pub change: Change,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Change {
    /// The daemon or herdr-core was gone for a moment.
    Found(Running),
    Status(Option<Status>),
    Title(String),
    Ended(End),
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum End {
    Exited {
        code: Option<i64>,
        /// The last thing on the screen.
        text: String,
    },
    /// The program was cut off by something other than Sente, for example a restart.
    Lost,
}

pub enum ViewEvent {
    Output(Vec<u8>),
    Size(TerminalSize),
}

pub struct Terminals {
    place: TerminalPlace,
    updates: mpsc::UnboundedSender<Update>,
    events: mpsc::UnboundedSender<Event>,
    /// Locked while terminals are started or herdr-core is stopped, so that these never overlap.
    core: tokio::sync::Mutex<Core>,
}

#[derive(Default)]
struct Core {
    connection: Option<Arc<Connection>>,
    /// Needed to start herdr-core again if it crashes.
    environment: Option<Environment>,
}

impl Terminals {
    pub fn new(place: TerminalPlace, updates: mpsc::UnboundedSender<Update>) -> Arc<Self> {
        let (events, received) = mpsc::unbounded_channel();
        let terminals = Arc::new(Self {
            place,
            updates,
            events,
            core: tokio::sync::Mutex::default(),
        });
        tokio::spawn(Arc::clone(&terminals).follow(received));
        terminals
    }

    async fn follow(self: Arc<Self>, mut events: mpsc::UnboundedReceiver<Event>) {
        while let Some(event) = events.recv().await {
            match event {
                Event::Changed {
                    session,
                    address,
                    change,
                } => self.update(session, Some(address), change),
                Event::Ended { session, record } => self.ended(session, record).await,
                Event::Unsure(sessions) => self.find_again(sessions).await,
            }
        }
    }

    fn update(&self, session: String, address: Option<String>, change: Change) {
        let update = Update {
            session,
            address,
            change,
        };
        self.updates.send(update).ok();
    }

    pub async fn start(
        &self,
        environment: &Environment,
        session: &str,
        new: NewTerminal,
    ) -> Result<Running> {
        ensure!(
            new.screen.size.is_usable(),
            "a terminal cannot have this size"
        );
        let mut core = self.core.lock().await;
        core.environment = Some(environment.clone());
        let connection = self.connect(&mut core).await?;
        let record = connection.run(session, &new, self.unwanted()).await?;
        let error = match connection.keep(session, &record, Some(&new.screen)).await {
            Ok(record) => return Ok(running(&record)),
            Err(error) => error,
        };
        let terminal = json!({"terminal": record["address"]});
        let record = connection.call("terminal.get", terminal.clone()).await?;
        if record["state"] == "live" {
            connection.call("terminal.kill", terminal).await.ok();
            return Err(error);
        }
        let end = connection.end_of(&record).await;
        self.stop_if_unused(&mut core).await;
        bail!(end.message());
    }

    /// Sets what herdr-core is started with if it has to be started again.
    pub async fn set_environment(&self, environment: &Environment) {
        self.core.lock().await.environment = Some(environment.clone());
    }

    /// Whether herdr-core is running.
    pub async fn is_available(&self) -> bool {
        socket::connect(&self.place.socket()).await.is_some()
    }

    /// Stops herdr-core once the terminals that are being ended are gone.
    pub async fn close(&self) {
        let deadline = Instant::now() + CLOSE_LIMIT;
        loop {
            let mut core = self.core.lock().await;
            self.stop_if_unused(&mut core).await;
            if core.connection.is_none() || Instant::now() >= deadline {
                return;
            }
            drop(core);
            sleep(Duration::from_millis(50)).await;
        }
    }

    /// Finds the terminals of these sessions, and reports each one as found or ended.
    pub async fn find_again(&self, mut sessions: Vec<String>) {
        for attempt in 0..RETRIES {
            sleep(RETRY_AFTER * attempt).await;
            match self.find(&mut sessions).await {
                Ok(()) => return,
                Err(error) => eprintln!("could not find the terminals again: {error:#}"),
            }
        }
        for session in sessions {
            self.update(session, None, Change::Ended(End::Lost));
        }
    }

    /// Removes each session that it has found an answer for.
    async fn find(&self, sessions: &mut Vec<String>) -> Result<()> {
        let mut core = self.core.lock().await;
        let connection = self.connect(&mut core).await?;
        let answer = connection
            .call("terminal.list", json!({"all": true}))
            .await?;
        let records = answer["terminals"].as_array().cloned().unwrap_or_default();
        for record in &records {
            // The daemon crashed while it started this one, so its session does not know about it.
            let is_unknown = record["labels"][LABEL].as_str().is_some_and(|session| {
                connection.address(session).is_none() && !sessions.iter().any(|id| id == session)
            });
            if is_unknown && record["state"] == "live" {
                let terminal = json!({"terminal": record["address"]});
                connection.call("terminal.kill", terminal).await.ok();
            }
        }
        while let Some(session) = sessions.last() {
            // A session that was started again also has an older terminal, which has ended.
            let record = records
                .iter()
                .filter(|record| record["labels"][LABEL] == session.as_str())
                .max_by_key(|record| (record["state"] == "live", record["created_ms"].as_u64()));
            let change = match record {
                Some(record) if record["state"] == "live" => {
                    Change::Found(match connection.address(session) {
                        Some(_) => running(record),
                        None => running(&connection.keep(session, record, None).await?),
                    })
                }
                Some(record) => Change::Ended(connection.end_of(record).await),
                None => Change::Ended(End::Lost),
            };
            let address = record.map(|record| text(record, "address"));
            self.update(session.clone(), address, change);
            sessions.pop();
        }
        self.stop_if_unused(&mut core).await;
        Ok(())
    }

    /// Ends the program. Returns before it is gone, and does nothing if it has already ended.
    pub async fn end(&self, session: &str) -> Result<()> {
        let Some(connection) = self.connection().await else {
            return Ok(());
        };
        let Some(address) = connection.address(session) else {
            return Ok(());
        };
        let killed = connection
            .call("terminal.kill", json!({"terminal": address}))
            .await;
        // It may have ended by itself in the meantime.
        match killed {
            Err(error) if connection.address(session).is_some() => Err(error),
            _ => Ok(()),
        }
    }

    async fn connection(&self) -> Option<Arc<Connection>> {
        self.core.lock().await.connection.clone()
    }

    /// Shows a terminal, starting with the current picture and `history` lines from above it.
    pub async fn view(&self, session: &str, history: u32) -> Result<View> {
        let connection = self.connection().await.context(ENDED)?;
        let address = connection.address(session).context(ENDED)?;
        let (sender, events) = mpsc::unbounded_channel();
        let params = json!({
            "terminal": address,
            "observe": true,
            "resize_notifications": true,
            "history": history,
            "cols": 1,
            "rows": 1,
        });
        let answer = connection
            .open_stream("terminal.attach", params, Stream::View(sender))
            .await?;
        ensure!(
            answer["resize_notifications"] == true,
            "herdr-core cannot show this terminal"
        );
        Ok(View {
            channel: channel(&answer)?,
            events,
            connection,
        })
    }

    pub async fn input(&self, session: &str, bytes: &[u8]) {
        self.write(session, DATA, bytes).await;
    }

    /// The viewers of a terminal can report this in any order when the user goes from one to the
    /// other.
    pub async fn focus(&self, session: &str, viewer: u64, focused: bool) {
        if let Some(connection) = self.connection().await
            && connection.set_focus(session, viewer, focused)
        {
            connection.write(session, FOCUS, &[u8::from(focused)]).await;
        }
    }

    pub async fn colors(&self, session: &str, colors: &Colors) {
        let facts = display(Some(colors)).to_string();
        self.write(session, FACTS, facts.as_bytes()).await;
    }

    /// Does nothing if the terminal already has this size, or if nothing could be shown in it.
    pub async fn resize(&self, session: &str, size: TerminalSize) {
        if size.is_usable()
            && let Some(connection) = self.connection().await
            && connection.set_size(session, size)
        {
            let [a, b] = size.columns.to_le_bytes();
            let [c, d] = size.rows.to_le_bytes();
            connection.write(session, RESIZE, &[a, b, c, d]).await;
        }
    }

    async fn write(&self, session: &str, kind: u8, payload: &[u8]) {
        if let Some(connection) = self.connection().await {
            connection.write(session, kind, payload).await;
        }
    }

    /// Variables that programs in a terminal must not get.
    fn unwanted(&self) -> Vec<&'static str> {
        let place = self.place.variables();
        let place = place.iter().map(|(name, _)| *name);
        place.chain(OWN_VARIABLES.iter().copied()).collect()
    }

    /// Uses the current connection, or makes a new one and starts herdr-core if it does not run.
    async fn connect(&self, core: &mut Core) -> Result<Arc<Connection>> {
        if let Some(connection) = &core.connection
            && !connection.is_closed()
        {
            return Ok(Arc::clone(connection));
        }
        core.connection = None;
        let path = self.place.socket();
        let stream = match socket::connect(&path).await {
            Some(stream) => stream,
            None => {
                let environment = core.environment.as_ref().context("no environment")?;
                self.start_core(environment).await?;
                socket::connect(&path)
                    .await
                    .context("herdr-core has started, but does not answer")?
            }
        };
        let (read, write) = tokio::io::split(stream);
        let connection = Connection::open(read, write, self.events.clone()).await?;
        core.connection = Some(Arc::clone(&connection));
        Ok(connection)
    }

    /// Every terminal gets the variables that herdr-core was started with. So it must never start
    /// by itself, or with the daemon's own variables.
    async fn start_core(&self, environment: &Environment) -> Result<()> {
        let program = environment.find(PROGRAM).map_err(|_| {
            anyhow!(
                "Terminals need herdr-core, and `{PROGRAM}` was not found. Install it from \
                 https://github.com/herdrdev/herdr-core, and check that `{PROGRAM}` works in a \
                 new terminal."
            )
        })?;
        let mut command = Command::new(program);
        command
            .args(["server", "start", "--json"])
            .stdin(std::process::Stdio::null())
            .kill_on_drop(true);
        environment.apply(&mut command, Login::SubscriptionOnly);
        command.envs(self.place.variables());
        let output = timeout(START_LIMIT, command.output())
            .await
            .context("herdr-core did not start in time")?
            .context("could not start herdr-core")?;
        ensure!(
            output.status.success(),
            "herdr-core did not start: {}",
            String::from_utf8_lossy(&output.stderr).trim()
        );
        Ok(())
    }

    async fn ended(&self, session: String, record: Value) {
        let mut core = self.core.lock().await;
        let end = match &core.connection {
            Some(connection) => connection.end_of(&record).await,
            None => End::Lost,
        };
        if let Some(connection) = &core.connection {
            connection.end_handled();
        }
        let address = Some(text(&record, "address"));
        self.update(session, address, Change::Ended(end));
        self.stop_if_unused(&mut core).await;
    }

    async fn stop_if_unused(&self, core: &mut Core) {
        let Some(connection) = &core.connection else {
            return;
        };
        if connection.is_used() {
            return;
        }
        // An agent may have started terminals of its own there.
        let live = connection.call("terminal.list", json!({})).await;
        let is_unused = live.is_ok_and(|live| live["terminals"] == json!([]));
        if is_unused && let Some(connection) = core.connection.take() {
            connection.call("server.stop", json!({})).await.ok();
            // It answers before it is gone, and starts no more terminals.
            let deadline = Instant::now() + CLOSE_LIMIT;
            while self.is_available().await && Instant::now() < deadline {
                sleep(Duration::from_millis(20)).await;
            }
        }
    }
}

impl End {
    /// A sentence for the user.
    pub fn message(&self) -> String {
        match self {
            Self::Lost => "The terminal was lost.".to_owned(),
            Self::Exited { code, text } => {
                let lines: Vec<_> = text
                    .lines()
                    .map(str::trim_end)
                    .filter(|line| !line.is_empty())
                    .collect();
                match (lines.as_slice(), code) {
                    ([], Some(code)) => format!("The agent ended with exit code {code}."),
                    ([], None) => "The agent was ended from outside.".to_owned(),
                    (lines, _) => lines[lines.len().saturating_sub(LAST_LINES)..].join("\n"),
                }
            }
        }
    }
}

const ENDED: &str = "this terminal has ended";

/// A stream of what a terminal shows.
pub struct View {
    channel: u32,
    events: mpsc::UnboundedReceiver<ViewEvent>,
    connection: Arc<Connection>,
}

impl View {
    /// Returns `None` when the program has ended or herdr-core is gone.
    pub async fn next(&mut self) -> Option<ViewEvent> {
        self.events.recv().await
    }

    /// Whether herdr-core is gone, and not the program.
    pub fn is_lost(&self) -> bool {
        self.connection.is_closed()
    }

    pub fn credit(&self) -> Credit {
        Credit {
            channel: self.channel,
            connection: Arc::clone(&self.connection),
        }
    }
}

impl Drop for View {
    fn drop(&mut self) {
        self.connection.forget(self.channel);
        let frame = frame(self.channel, CLOSE, &[]);
        self.connection.frames.try_send(frame).ok();
    }
}

/// Confirms that output of one [`View`] was shown. After 256 KiB without that, it pauses.
#[derive(Clone)]
pub struct Credit {
    channel: u32,
    connection: Arc<Connection>,
}

impl Credit {
    pub async fn confirm(&self, bytes: u32) {
        let frame = frame(self.channel, CREDIT, &bytes.to_le_bytes());
        self.connection.frames.send(frame).await.ok();
    }
}

/// What a connection reports.
#[derive(Debug)]
enum Event {
    Changed {
        session: String,
        address: String,
        change: Change,
    },
    Ended {
        session: String,
        /// Its address and why it has ended.
        record: Value,
    },
    /// The connection is gone, or has missed something about these sessions.
    Unsure(Vec<String>),
}

struct Connection {
    events: mpsc::UnboundedSender<Event>,
    frames: mpsc::Sender<Vec<u8>>,
    state: Mutex<State>,
    closed: watch::Receiver<bool>,
}

#[derive(Default)]
struct State {
    last_call: u64,
    calls: HashMap<u64, Call>,
    streams: HashMap<u32, Stream>,
    /// By session.
    kept: HashMap<String, (u32, Kept)>,
    /// How many terminals have ended without anyone having asked why.
    ending: usize,
}

struct Call {
    answer: oneshot::Sender<Result<Value>>,
    /// Belongs to the channel in the answer. Its first bytes can directly follow the answer, so
    /// whoever reads the answer has to register it.
    stream: Option<Stream>,
}

enum Stream {
    /// JSON lines, with the start of one that has not fully arrived.
    Events(Vec<u8>),
    /// The daemon's own stream of a session's terminal. What it shows is not needed.
    Kept(String, Kept),
    View(mpsc::UnboundedSender<ViewEvent>),
}

/// A terminal that the daemon controls.
#[derive(Clone)]
struct Kept {
    address: String,
    size: TerminalSize,
    /// The viewer that the user is in.
    focused: Option<u64>,
}

impl Connection {
    async fn open(
        read: impl AsyncRead + Send + Unpin + 'static,
        mut write: impl AsyncWrite + Send + Unpin + 'static,
        events: mpsc::UnboundedSender<Event>,
    ) -> Result<Arc<Self>> {
        let mut read = BufReader::new(read);
        let hello = json!({
            "jsonrpc": "2.0",
            "id": 0,
            "method": "hello",
            "params": {"generation": 1, "framed": true},
        });
        write.write_all(format!("{hello}\n").as_bytes()).await?;
        let mut line = String::new();
        timeout(ANSWER_LIMIT, read.read_line(&mut line))
            .await
            .context("herdr-core does not answer")??;
        let answer: Value = serde_json::from_str(&line).context("herdr-core gave no answer")?;
        check_version(&answer)?;

        let (frames, queued) = mpsc::channel(QUEUED_FRAMES);
        let (closing, closed) = watch::channel(false);
        let connection = Arc::new(Self {
            events,
            frames,
            state: Mutex::default(),
            closed,
        });
        tokio::spawn(write_frames(write, queued));
        let reader = Arc::clone(&connection);
        tokio::spawn(async move {
            while let Ok(Some(frame)) = read_frame(&mut read).await {
                reader.receive(frame).await;
            }
            closing.send(true).ok();
            // If herdr-core has crashed, its terminals usually survive.
            let sessions = reader.close();
            if !sessions.is_empty() {
                reader.events.send(Event::Unsure(sessions)).ok();
            }
        });
        connection
            .open_stream("events.subscribe", json!({}), Stream::Events(Vec::new()))
            .await?;
        Ok(connection)
    }

    fn is_closed(&self) -> bool {
        *self.closed.borrow()
    }

    /// Ends everything that waits for this connection, and returns the sessions it had.
    fn close(&self) -> Vec<String> {
        let mut state = self.state.lock().unwrap();
        state.calls.clear();
        state.streams.clear();
        state.kept.drain().map(|(session, _)| session).collect()
    }

    async fn call(&self, method: &str, params: Value) -> Result<Value> {
        self.send_call(method, params, None).await
    }

    async fn open_stream(&self, method: &str, params: Value, stream: Stream) -> Result<Value> {
        self.send_call(method, params, Some(stream)).await
    }

    async fn send_call(
        &self,
        method: &str,
        params: Value,
        stream: Option<Stream>,
    ) -> Result<Value> {
        let (answer, received) = oneshot::channel();
        let id = {
            let mut state = self.state.lock().unwrap();
            state.last_call += 1;
            let id = state.last_call;
            state.calls.insert(id, Call { answer, stream });
            id
        };
        let message = json!({"jsonrpc": "2.0", "id": id, "method": method, "params": params});
        let message = message.to_string();
        self.frames
            .send(frame(0, DATA, message.as_bytes()))
            .await
            .context("herdr-core has ended")?;
        // It closes the connection instead of answering when it stops.
        timeout(ANSWER_LIMIT, received)
            .await
            .with_context(|| format!("herdr-core did not answer {method}"))?
            .context("herdr-core has ended")?
    }

    async fn run(
        &self,
        session: &str,
        new: &NewTerminal,
        unwanted: Vec<&'static str>,
    ) -> Result<Value> {
        // herdr-core can replace a variable, but not remove one.
        let mut argv = vec!["/usr/bin/env".to_owned()];
        for name in unwanted {
            argv.extend(["-u".to_owned(), name.to_owned()]);
        }
        argv.push(new.program.to_string_lossy().into_owned());
        argv.extend_from_slice(&new.args);
        let params = json!({
            "argv": argv,
            "cwd": new.cwd,
            "size": {"cols": new.screen.size.columns, "rows": new.screen.size.rows},
            "display": display(new.screen.colors.as_ref()),
            "labels": {LABEL: session},
            "no_parent": true,
        });
        self.call("terminal.run", params).await
    }

    /// Opens the daemon's own stream of a terminal, and returns the terminal's current record.
    async fn keep(&self, session: &str, record: &Value, screen: Option<&Screen>) -> Result<Value> {
        let address = text(record, "address");
        let cell = |name: &str| {
            record[name]
                .as_u64()
                .and_then(|count| count.try_into().ok())
        };
        let size = match screen {
            Some(screen) => screen.size,
            None => TerminalSize {
                columns: cell("cols").context("a terminal without a size")?,
                rows: cell("rows").context("a terminal without a size")?,
            },
        };
        let mut params = json!({
            "terminal": address,
            "cols": size.columns,
            "rows": size.rows,
        });
        if let Some(screen) = screen {
            params["display"] = display(screen.colors.as_ref());
        }
        let kept = Kept {
            address,
            size,
            focused: None,
        };
        let stream = Stream::Kept(session.to_owned(), kept);
        let mut answer = self.open_stream("terminal.attach", params, stream).await?;
        Ok(answer["terminal"].take())
    }

    fn is_used(&self) -> bool {
        let state = self.state.lock().unwrap();
        !state.kept.is_empty() || state.ending > 0
    }

    fn end_handled(&self) {
        let mut state = self.state.lock().unwrap();
        state.ending = state.ending.saturating_sub(1);
    }

    fn address(&self, session: &str) -> Option<String> {
        let state = self.state.lock().unwrap();
        let (_, kept) = state.kept.get(session)?;
        Some(kept.address.clone())
    }

    /// Returns whether this changes the size.
    fn set_size(&self, session: &str, size: TerminalSize) -> bool {
        let mut state = self.state.lock().unwrap();
        state
            .kept
            .get_mut(session)
            .is_some_and(|(_, kept)| std::mem::replace(&mut kept.size, size) != size)
    }

    /// Returns whether this changes if the terminal has the focus.
    fn set_focus(&self, session: &str, viewer: u64, focused: bool) -> bool {
        let mut state = self.state.lock().unwrap();
        let Some((_, kept)) = state.kept.get_mut(session) else {
            return false;
        };
        if focused {
            return kept.focused.replace(viewer).is_none();
        }
        kept.focused.take_if(|current| *current == viewer).is_some()
    }

    fn forget(&self, channel: u32) {
        self.state.lock().unwrap().streams.remove(&channel);
    }

    async fn write(&self, session: &str, kind: u8, payload: &[u8]) {
        let channel = {
            let state = self.state.lock().unwrap();
            state.kept.get(session).map(|(channel, _)| *channel)
        };
        if let Some(channel) = channel {
            self.frames.send(frame(channel, kind, payload)).await.ok();
        }
    }

    /// Why a finished terminal has ended. Removes it from herdr-core's list.
    async fn end_of(&self, record: &Value) -> End {
        let terminal = json!({"terminal": record["address"]});
        let end = match text(record, "reason").as_str() {
            "exited" | "killed" => {
                let read = self.call("terminal.read", terminal.clone()).await;
                End::Exited {
                    code: record["exit_code"].as_i64(),
                    text: read.map(|read| text(&read, "text")).unwrap_or_default(),
                }
            }
            _ => End::Lost,
        };
        self.call("terminal.rm", terminal).await.ok();
        end
    }

    async fn receive(&self, frame: Frame) {
        let Frame {
            channel,
            kind,
            payload,
        } = frame;
        if channel == 0 {
            if kind == DATA {
                self.receive_answer(&payload);
            }
            return;
        }
        let length = payload.len() as u32;
        let mut lines = Vec::new();
        let is_ours = {
            let mut state = self.state.lock().unwrap();
            match (state.streams.get_mut(&channel), kind) {
                (Some(Stream::Events(unfinished)), DATA) => {
                    unfinished.extend_from_slice(&payload);
                    lines = take_lines(unfinished);
                    true
                }
                (Some(Stream::Kept(..)), DATA) => true,
                (Some(Stream::View(view)), DATA) => {
                    view.send(ViewEvent::Output(payload)).ok();
                    false
                }
                (Some(Stream::View(view)), RESIZE) => {
                    if let [a, b, c, d] = payload[..] {
                        let size = TerminalSize {
                            columns: u16::from_le_bytes([a, b]),
                            rows: u16::from_le_bytes([c, d]),
                        };
                        view.send(ViewEvent::Size(size)).ok();
                    }
                    false
                }
                (Some(_), CLOSE) => {
                    if let Some(Stream::Kept(session, kept)) = state.streams.remove(&channel) {
                        self.ended(&mut state, channel, session, &kept.address, &payload);
                    }
                    false
                }
                _ => false,
            }
        };
        if is_ours {
            let credit = self::frame(channel, CREDIT, &length.to_le_bytes());
            self.frames.send(credit).await.ok();
        }
        for line in lines {
            self.receive_event(&line);
        }
    }

    fn ended(
        &self,
        state: &mut State,
        channel: u32,
        session: String,
        address: &str,
        reason: &[u8],
    ) {
        // The session may already have a new terminal.
        if state
            .kept
            .get(&session)
            .is_some_and(|(kept, _)| *kept == channel)
        {
            state.kept.remove(&session);
        }
        let mut record: Value = serde_json::from_slice(reason).unwrap_or_else(|_| json!({}));
        record["address"] = address.into();
        state.ending += 1;
        self.events.send(Event::Ended { session, record }).ok();
    }

    fn receive_answer(&self, payload: &[u8]) {
        let Ok(message) = serde_json::from_slice::<Value>(payload) else {
            return;
        };
        let mut state = self.state.lock().unwrap();
        let Some(call) = message["id"]
            .as_u64()
            .and_then(|id| state.calls.remove(&id))
        else {
            return;
        };
        let answer = match message.get("error") {
            Some(error) => Err(anyhow!("herdr-core: {}", text(error, "message"))),
            None => Ok(message["result"].clone()),
        };
        if let (Some(stream), Ok(answer)) = (call.stream, &answer)
            && let Ok(channel) = channel(answer)
        {
            if let Stream::Kept(session, kept) = &stream {
                state.kept.insert(session.clone(), (channel, kept.clone()));
            }
            state.streams.insert(channel, stream);
        }
        call.answer.send(answer).ok();
    }

    fn receive_event(&self, line: &[u8]) {
        let Ok(message) = serde_json::from_slice::<Value>(line) else {
            return;
        };
        let state = self.state.lock().unwrap();
        if message["method"] == "missed" {
            let sessions = state.kept.keys().cloned().collect();
            self.events.send(Event::Unsure(sessions)).ok();
            return;
        }
        let params = &message["params"];
        let kept = state
            .kept
            .iter()
            .find(|(_, (_, kept))| params["terminal"] == kept.address.as_str());
        let Some((session, (_, kept))) = kept else {
            return;
        };
        let data = &params["data"];
        let change = match params["type"].as_str() {
            Some("status") => Change::Status(status(&data["status"])),
            Some("title") => Change::Title(text(data, "title")),
            _ => return,
        };
        let changed = Event::Changed {
            session: session.clone(),
            address: kept.address.clone(),
            change,
        };
        self.events.send(changed).ok();
    }
}

fn check_version(answer: &Value) -> Result<()> {
    if let Some(error) = answer.get("error") {
        bail!(
            "herdr-core refused the connection: {}",
            text(error, "message")
        );
    }
    let hello = &answer["result"];
    let features = hello["features"].as_array().cloned().unwrap_or_default();
    let missing: Vec<_> = FEATURES
        .iter()
        .filter(|feature| !features.iter().any(|known| known == *feature))
        .copied()
        .collect();
    ensure!(
        missing.is_empty(),
        "herdr-core {} is too old for Sente, which needs at least {TESTED}. Update it with `hc \
         update`. (Missing: {})",
        text(hello, "version"),
        missing.join(", ")
    );
    Ok(())
}

fn running(record: &Value) -> Running {
    Running {
        address: text(record, "address"),
        pid: record["pid"].as_u64().and_then(|pid| pid.try_into().ok()),
        status: status(&record["status"]),
        title: text(record, "title"),
        turns: record["turn"].as_u64().unwrap_or(0),
    }
}

fn status(status: &Value) -> Option<Status> {
    Some(Status {
        state: status["state"].as_str()?.to_owned(),
        kind: status["kind"].as_str().map(str::to_owned),
        message: text(status, "msg"),
    })
}

fn display(colors: Option<&Colors>) -> Value {
    match colors {
        Some(colors) => json!({"fg": colors.foreground, "bg": colors.background}),
        None => json!({}),
    }
}

fn channel(answer: &Value) -> Result<u32> {
    let channel = answer["channel"].as_u64();
    channel
        .and_then(|channel| channel.try_into().ok())
        .context("herdr-core opened no stream")
}

fn text(value: &Value, name: &str) -> String {
    value[name].as_str().unwrap_or_default().to_owned()
}

fn take_lines(unfinished: &mut Vec<u8>) -> Vec<Vec<u8>> {
    let Some(end) = unfinished.iter().rposition(|byte| *byte == b'\n') else {
        return Vec::new();
    };
    let rest = unfinished.split_off(end + 1);
    let lines = std::mem::replace(unfinished, rest);
    let lines = lines.split(|byte| *byte == b'\n');
    lines
        .filter(|line| !line.is_empty())
        .map(<[u8]>::to_vec)
        .collect()
}

struct Frame {
    channel: u32,
    kind: u8,
    payload: Vec<u8>,
}

fn frame(channel: u32, kind: u8, payload: &[u8]) -> Vec<u8> {
    let mut frame = Vec::with_capacity(payload.len() + 9);
    frame.extend(channel.to_le_bytes());
    frame.push(kind);
    frame.extend((payload.len() as u32).to_le_bytes());
    frame.extend_from_slice(payload);
    frame
}

/// Returns `None` at the end of the stream.
async fn read_frame(stream: &mut (impl AsyncRead + Unpin)) -> Result<Option<Frame>> {
    let Ok(channel) = stream.read_u32_le().await else {
        return Ok(None);
    };
    let kind = stream.read_u8().await?;
    let length = stream.read_u32_le().await? as usize;
    ensure!(length <= FRAME_LIMIT, "a frame of {length} bytes");
    let mut payload = vec![0; length];
    stream.read_exact(&mut payload).await?;
    Ok(Some(Frame {
        channel,
        kind,
        payload,
    }))
}

async fn write_frames(mut stream: impl AsyncWrite + Unpin, mut frames: mpsc::Receiver<Vec<u8>>) {
    while let Some(frame) = frames.recv().await {
        if stream.write_all(&frame).await.is_err() {
            return;
        }
    }
}

#[cfg(all(test, unix))]
mod tests;
