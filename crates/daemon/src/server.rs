//! Accepts clients and passes their requests on.

use std::fs::{File, TryLockError};
use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::Duration;

use anyhow::{Context, Result, bail};
use sente_core::api::{
    ApiError, ClientMessage, DaemonMessage, ErrorCode, Hello, PROTOCOL_VERSION, Reply, Request,
    Sender, Welcome,
};
use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader, ReadHalf, WriteHalf};
use tokio::sync::{Notify, mpsc};
use tokio::task::JoinSet;
use tokio::time::{Instant, interval, sleep};

use crate::Settings;
use crate::hub::Hub;
use crate::location::Location;
use crate::session::Action;
use crate::socket::{Listener, Stream};

/// A client with more unread messages than this is disconnected. It can connect again and continue
/// from the last event it has. Otherwise one stuck client could use up all memory.
const UNREAD_LIMIT: usize = 10_000;

/// How long a new daemon waits for an old one that is still ending.
const LOCK_LIMIT: Duration = Duration::from_secs(12);

/// Runs the daemon until a client or the system ends it, or until nobody needs it any more.
pub async fn run(location: &Location, settings: Settings) -> Result<()> {
    location.create()?;
    let Some(_lock) = lock(location).await? else {
        return Ok(());
    };
    let hub = Hub::open(location, settings)?;
    let listener = Listener::bind(&location.socket())?;

    let mut clients = JoinSet::new();
    let mut check = interval(settings.linger / 5);
    let mut used_at = Instant::now();
    let signal = end_signal()?;
    tokio::pin!(signal);
    loop {
        tokio::select! {
            stream = listener.accept() => {
                hub.client_connected();
                clients.spawn(serve(stream?, Arc::clone(&hub)));
            }
            Some(_) = clients.join_next() => {}
            _ = check.tick() => {
                if !hub.is_unused() {
                    used_at = Instant::now();
                } else if used_at.elapsed() >= settings.linger {
                    break;
                }
            }
            () = hub.end.notified() => break,
            () = &mut signal => break,
        }
    }
    // New clients must not find a daemon that is ending.
    std::fs::remove_file(location.socket()).ok();
    drop(listener);
    hub.end_sessions().await;
    Ok(())
}

/// Makes sure there is only one daemon. Returns `None` if another one keeps running.
async fn lock(location: &Location) -> Result<Option<File>> {
    let file = File::create(location.lock()).context("could not create the lock file")?;
    let deadline = Instant::now() + LOCK_LIMIT;
    loop {
        match file.try_lock() {
            Ok(()) => return Ok(Some(file)),
            Err(TryLockError::WouldBlock) if Instant::now() >= deadline => return Ok(None),
            Err(TryLockError::WouldBlock) => sleep(Duration::from_millis(50)).await,
            Err(TryLockError::Error(error)) => bail!("could not lock: {error}"),
        }
    }
}

#[cfg(unix)]
fn end_signal() -> Result<impl Future<Output = ()>> {
    use tokio::signal::unix::{SignalKind, signal};
    let mut terminate = signal(SignalKind::terminate())?;
    let mut interrupt = signal(SignalKind::interrupt())?;
    let mut hangup = signal(SignalKind::hangup())?;
    Ok(async move {
        tokio::select! {
            _ = terminate.recv() => {}
            _ = interrupt.recv() => {}
            _ = hangup.recv() => {}
        }
    })
}

#[cfg(windows)]
fn end_signal() -> Result<impl Future<Output = ()>> {
    Ok(async {
        tokio::signal::ctrl_c().await.ok();
    })
}

/// The sending side of one connection.
#[derive(Clone)]
pub struct Client {
    id: u64,
    messages: mpsc::Sender<DaemonMessage>,
    too_slow: Arc<Notify>,
}

impl Client {
    fn new() -> (Self, mpsc::Receiver<DaemonMessage>) {
        static NEXT_ID: AtomicU64 = AtomicU64::new(0);
        let (messages, unread) = mpsc::channel(UNREAD_LIMIT);
        let client = Self {
            id: NEXT_ID.fetch_add(1, Ordering::Relaxed),
            messages,
            too_slow: Arc::new(Notify::new()),
        };
        (client, unread)
    }

    pub fn id(&self) -> u64 {
        self.id
    }

    pub fn send(&self, message: DaemonMessage) {
        if self.messages.try_send(message).is_err() {
            self.too_slow.notify_one();
        }
    }
}

/// Sends the answer to one request.
pub struct Answer {
    client: Client,
    id: u64,
}

impl Answer {
    pub fn send(self, result: Result<Reply, ApiError>) {
        let id = self.id;
        self.client.send(match result {
            Ok(reply) => DaemonMessage::Reply { id, reply },
            Err(error) => DaemonMessage::Refused { id, error },
        });
    }
}

async fn serve(stream: Stream, hub: Arc<Hub>) {
    let (read, write) = tokio::io::split(stream);
    let (client, unread) = Client::new();
    let id = client.id();
    let too_slow = Arc::clone(&client.too_slow);
    tokio::select! {
        () = write_messages(write, unread) => {}
        () = read_requests(read, client, &hub) => {}
        () = too_slow.notified() => {}
    }
    hub.client_gone(id);
}

async fn write_messages(
    mut stream: WriteHalf<Stream>,
    mut messages: mpsc::Receiver<DaemonMessage>,
) {
    while let Some(message) = messages.recv().await {
        let Ok(mut line) = serde_json::to_vec(&message) else {
            return;
        };
        line.push(b'\n');
        if stream.write_all(&line).await.is_err() {
            return;
        }
    }
}

async fn read_requests(stream: ReadHalf<Stream>, client: Client, hub: &Arc<Hub>) {
    let mut lines = BufReader::new(stream).lines();
    let mut sender = None;
    while let Ok(Some(line)) = lines.next_line().await {
        // Without a valid message there is no ID to answer.
        let Ok(message) = serde_json::from_str::<ClientMessage>(&line) else {
            return;
        };
        let answer = Answer {
            client: client.clone(),
            id: message.id,
        };
        handle(message.request, &mut sender, &client, answer, hub);
    }
}

/// Handles one request. Slow ones run in their own task, so that they never hold up the next.
fn handle(
    request: Request,
    sender: &mut Option<Sender>,
    client: &Client,
    answer: Answer,
    hub: &Arc<Hub>,
) {
    let hub = Arc::clone(hub);
    let from = match (&request, &sender) {
        (Request::Hello(hello), _) => {
            *sender = known_version(hello);
            return answer.send(Ok(Reply::Welcome(Welcome {
                protocol: PROTOCOL_VERSION,
                version: env!("CARGO_PKG_VERSION").to_owned(),
                turn_running: hub.is_turn_running(),
            })));
        }
        (Request::Shutdown { force }, _) => {
            if !force && hub.is_turn_running() {
                let message = "An agent is still working.";
                return answer.send(Err(ApiError::new(ErrorCode::TurnRunning, message)));
            }
            answer.send(Ok(Reply::Done));
            return hub.end.notify_one();
        }
        (_, Some(sender)) => sender.clone(),
        (_, None) => {
            let message = "This client and the Sente daemon have different versions.";
            return answer.send(Err(ApiError::new(ErrorCode::WrongVersion, message)));
        }
    };
    let (session, action) = match request {
        Request::Hello(_) | Request::Shutdown { .. } => return,
        Request::WatchSessions => return hub.watch(client.clone(), answer),
        Request::ListFolders(place) => {
            tokio::spawn(async move {
                answer.send(hub.list_folders(place).await.map(Reply::Folders));
            });
            return;
        }
        Request::InspectFolder(place) => {
            tokio::spawn(async move {
                answer.send(hub.inspect(&place).await.map(Reply::Folder));
            });
            return;
        }
        Request::TrustFolder(place) => {
            tokio::spawn(async move {
                answer.send(hub.trust(&place).await.map(|()| Reply::Done));
            });
            return;
        }
        Request::StartSession(new) => {
            tokio::spawn(async move { answer.send(hub.start_session(new).await) });
            return;
        }
        Request::OpenSession { session, after } => (session, Action::Open { after }),
        Request::CloseSession { session } => (session, Action::Close),
        Request::Prompt { session, text } => (session, Action::Prompt(text)),
        Request::Interrupt { session } => (session, Action::Interrupt),
        Request::ChooseOption {
            session,
            request,
            option,
        } => (session, Action::ChooseOption { request, option }),
        Request::AnswerQuestions {
            session,
            request,
            answers,
        } => (session, Action::AnswerQuestions { request, answers }),
        Request::StopAgent { session } => (session, Action::StopAgent),
        Request::RemoveWorktree {
            session,
            discard_changes,
        } => (session, Action::RemoveWorktree { discard_changes }),
    };
    hub.ask(&session, action, from, client.clone(), answer);
}

fn known_version(hello: &Hello) -> Option<Sender> {
    (hello.protocol == PROTOCOL_VERSION).then(|| hello.sender.clone())
}
