//! Plays recorded sessions of the real herdr-core, and checks that Sente says the same to it as
//! when they were recorded.

use std::path::Path;

use serde::Deserialize;
use tokio::net::UnixListener;
use tokio::net::unix::{OwnedReadHalf, OwnedWriteHalf};
use tokio::task::JoinHandle;

use super::*;
use crate::location::Location;

const LIMIT: Duration = Duration::from_secs(5);

/// In every recording, the events and the stream that the daemon keeps for itself.
const OWN_CHANNELS: [u32; 2] = [1, 2];

#[derive(Deserialize)]
struct Entry {
    to: String,
    /// Missing in the first message of both sides, which are not in frames yet.
    channel: Option<u32>,
    kind: Option<u8>,
    #[serde(default)]
    text: String,
    #[serde(default)]
    hex: String,
}

impl Entry {
    fn payload(&self) -> Vec<u8> {
        if self.hex.is_empty() {
            return self.text.clone().into_bytes();
        }
        let digits = |at| u8::from_str_radix(&self.hex[at..at + 2], 16).unwrap();
        (0..self.hex.len()).step_by(2).map(digits).collect()
    }
}

struct Replay {
    folder: PathBuf,
    terminals: Arc<Terminals>,
    updates: mpsc::UnboundedReceiver<Update>,
    core: JoinHandle<()>,
}

impl Replay {
    async fn new(recording: &str) -> Self {
        let folder = std::env::temp_dir().join(&uuid::Uuid::new_v4().simple().to_string()[..12]);
        let location = Location::in_folder(&folder);
        location.create().unwrap();
        let path = Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("tests/recordings")
            .join(recording);
        let entries = std::fs::read_to_string(path).unwrap();
        let entries = entries
            .lines()
            .map(|line| serde_json::from_str(line).unwrap());
        let listener = UnixListener::bind(location.terminals.socket()).unwrap();
        let core = tokio::spawn(play(listener, entries.collect()));
        let (sender, updates) = mpsc::unbounded_channel();
        let terminals = Terminals::new(location.terminals, sender);
        // There is no herdr-core in this environment, so nothing else could answer.
        terminals.set_environment(&Environment::new([])).await;
        Self {
            folder,
            terminals,
            updates,
            core,
        }
    }

    async fn next(&mut self) -> Update {
        let update = timeout(LIMIT, self.updates.recv()).await;
        update.expect("no update").unwrap()
    }

    /// Waits until the recording was played to its end.
    async fn finish(self) {
        timeout(LIMIT, self.core).await.unwrap().unwrap();
        std::fs::remove_dir_all(&self.folder).unwrap();
    }
}

async fn play(listener: UnixListener, entries: Vec<Entry>) {
    let (mut read, mut write) = connection(&listener).await;
    // What was sent on each channel, less what the daemon has confirmed.
    let mut unconfirmed = HashMap::new();
    for entry in entries {
        let payload = entry.payload();
        match (entry.to.as_str(), entry.channel.zip(entry.kind)) {
            ("daemon", None) => {
                write.write_all(&payload).await.unwrap();
                write.write_all(b"\n").await.unwrap();
            }
            ("daemon", Some((channel, kind))) => {
                if kind == DATA && OWN_CHANNELS.contains(&channel) {
                    *unconfirmed.entry(channel).or_insert(0) += payload.len() as i64;
                }
                let frame = frame(channel, kind, &payload);
                write.write_all(&frame).await.unwrap();
            }
            (_, None) => {
                let mut line = String::new();
                read.read_line(&mut line).await.unwrap();
                assert_eq!(json(line.as_bytes()), json(&payload));
            }
            // These depend on when a viewer gets to them.
            (_, Some((_, CREDIT | CLOSE))) => {}
            (_, Some((channel, kind))) => {
                let sent = loop {
                    let frame = timeout(LIMIT, read_frame(&mut read)).await;
                    let frame = frame.unwrap_or_else(|_| panic!("missing: {}", entry.text));
                    let frame = frame.unwrap().expect("the daemon has left");
                    confirm(&mut unconfirmed, &frame);
                    if !matches!(frame.kind, CREDIT | CLOSE) {
                        break frame;
                    }
                };
                assert_eq!((sent.channel, sent.kind), (channel, kind), "{}", entry.text);
                if channel == 0 || kind == FACTS {
                    assert_eq!(json(&sent.payload), json(&payload));
                } else {
                    assert_eq!(sent.payload, payload);
                }
            }
        }
    }
    // herdr-core stops sending on a channel with 256 KB unconfirmed.
    while unconfirmed.values().any(|bytes| *bytes != 0) {
        let frame = timeout(LIMIT, read_frame(&mut read)).await;
        let frame = frame.unwrap_or_else(|_| panic!("not confirmed: {unconfirmed:?}"));
        confirm(
            &mut unconfirmed,
            &frame.unwrap().expect("the daemon has left"),
        );
    }
}

fn confirm(unconfirmed: &mut HashMap<u32, i64>, frame: &Frame) {
    if frame.kind == CREDIT
        && let Some(bytes) = unconfirmed.get_mut(&frame.channel)
    {
        *bytes -= i64::from(u32::from_le_bytes(frame.payload[..].try_into().unwrap()));
    }
}

/// Skips connections that only look if someone is there.
async fn connection(listener: &UnixListener) -> (BufReader<OwnedReadHalf>, OwnedWriteHalf) {
    loop {
        let (stream, _) = listener.accept().await.unwrap();
        let (read, write) = stream.into_split();
        let mut read = BufReader::new(read);
        if read.fill_buf().await.is_ok_and(|bytes| !bytes.is_empty()) {
            return (read, write);
        }
    }
}

fn json(bytes: &[u8]) -> Value {
    serde_json::from_slice(bytes).unwrap()
}

const SESSION: &str = "6650040b-0000-0000-0000-000000000000";

fn size(columns: u16, rows: u16) -> TerminalSize {
    TerminalSize { columns, rows }
}

fn blocked(kind: &str, message: &str) -> Change {
    Change::Status(Some(Status {
        state: "blocked".to_owned(),
        kind: Some(kind.to_owned()),
        message: message.to_owned(),
    }))
}

#[tokio::test]
async fn a_terminal_from_its_start_to_its_end() {
    let mut replay = Replay::new("terminal-started.jsonl").await;
    let terminals = Arc::clone(&replay.terminals);
    let colors = Colors {
        foreground: "#eeeeee".to_owned(),
        background: "#102030".to_owned(),
    };
    let new = NewTerminal {
        program: "/work/bin/claude".into(),
        args: ["--session-id", "conversation", "--permission-mode", "auto"]
            .map(str::to_owned)
            .into(),
        cwd: "/work/repo".into(),
        screen: Screen {
            size: size(100, 30),
            colors: Some(colors.clone()),
        },
    };
    let environment = Environment::new([]);
    let running = terminals.start(&environment, SESSION, new).await.unwrap();
    assert_eq!(running.address, "t2");
    assert!(running.pid.is_some());
    assert_eq!((running.status, running.turns), (None, 0));

    let mut view = terminals.view(SESSION, 1000).await.unwrap();
    let mut shown = String::new();
    let mut sizes = Vec::new();
    terminals.colors(SESSION, &colors).await;
    // It already has this size, so nothing is sent.
    terminals.resize(SESSION, size(100, 30)).await;
    terminals.focus(SESSION, 1, true).await;
    terminals.input(SESSION, b"hello\r").await;
    terminals.input(SESSION, b"status state=working\r").await;
    let update = replay.next().await;
    assert_eq!(update.session, SESSION);
    assert_eq!(update.address.as_deref(), Some("t2"));
    let working = Status {
        state: "working".to_owned(),
        ..Status::default()
    };
    assert_eq!(update.change, Change::Status(Some(working)));

    terminals
        .input(SESSION, "title ✳ Fix the tests\r".as_bytes())
        .await;
    let title = Change::Title("✳ Fix the tests".to_owned());
    assert_eq!(replay.next().await.change, title);
    let status = b"status state=blocked:kind=permission:msg=YXBwcm92ZSBCYXNoOiBscw==\r";
    terminals.input(SESSION, status).await;
    let approval = blocked("permission", "approve Bash: ls");
    assert_eq!(replay.next().await.change, approval);

    terminals.resize(SESSION, size(80, 20)).await;
    terminals.input(SESSION, b"exit 3\r").await;
    assert_eq!(replay.next().await.change, Change::Status(None));
    let Change::Ended(End::Exited { code, text }) = replay.next().await.change else {
        panic!("not ended");
    };
    assert_eq!(code, Some(3));
    assert!(text.ends_with("exit 3"), "{text}");

    while let Some(event) = view.next().await {
        match event {
            ViewEvent::Output(bytes) => shown += &String::from_utf8(bytes).unwrap(),
            ViewEvent::Size(size) => sizes.push(size),
        }
    }
    assert!(!view.is_lost());
    assert!(shown.contains("got <hello>"), "{shown}");
    assert_eq!(sizes, [size(100, 30), size(80, 20)]);
    replay.finish().await;
    assert!(terminals.view(SESSION, 0).await.is_err());
}

#[tokio::test]
async fn a_new_daemon_finds_what_the_last_one_left_running() {
    let session = "2a7dea87-2052-4fcc-a82d-eea3ba66757f";
    let mut replay = Replay::new("terminal-found.jsonl").await;
    let terminals = Arc::clone(&replay.terminals);
    let unknown = "started-just-before-the-crash";
    terminals
        .find_again(vec![session.to_owned(), unknown.to_owned()])
        .await;
    let update = replay.next().await;
    assert_eq!((update.session.as_str(), update.address), (unknown, None));
    assert_eq!(update.change, Change::Ended(End::Lost));
    let update = replay.next().await;
    assert_eq!(update.session, session);
    let Change::Found(running) = update.change else {
        panic!("not found");
    };
    assert_eq!(
        Change::Status(running.status),
        blocked("question", "Tea or coffee?")
    );
    assert_eq!((running.title.as_str(), running.turns), ("Drinks", 1));

    terminals.end(session).await.unwrap();
    assert_eq!(replay.next().await.change, Change::Status(None));
    let ended = replay.next().await.change;
    let killed = |end: &End| matches!(end, End::Exited { code: None, .. });
    assert!(
        matches!(&ended, Change::Ended(end) if killed(end)),
        "{ended:?}"
    );
    replay.finish().await;
}

#[test]
fn an_old_version_says_what_to_do() {
    let hello = |features: &[&str]| json!({"result": {"version": "0.1.9", "features": features}});
    assert!(check_version(&hello(FEATURES)).is_ok());
    let error = check_version(&hello(&FEATURES[1..]))
        .unwrap_err()
        .to_string();
    assert!(error.contains("0.1.9 is too old"), "{error}");
    assert!(error.contains("hc update"), "{error}");
}

#[test]
fn the_reason_for_an_end_is_the_last_thing_on_the_screen() {
    let exited = |code, text: &str| {
        End::Exited {
            code,
            text: text.to_owned(),
        }
        .message()
    };
    assert_eq!(exited(Some(1), "\n No credit  \n\n"), " No credit");
    assert_eq!(exited(Some(1), "\n"), "The agent ended with exit code 1.");
    assert_eq!(exited(None, ""), "The agent was ended from outside.");
    let long: Vec<_> = (1..=12).map(|line| line.to_string()).collect();
    assert!(exited(None, &long.join("\n")).starts_with("3\n4"));
}

#[test]
fn events_can_arrive_in_pieces() {
    let mut unfinished = b"{\"a\":".to_vec();
    assert!(take_lines(&mut unfinished).is_empty());
    unfinished.extend(b"1}\n{}\n{\"b");
    assert_eq!(take_lines(&mut unfinished), [&b"{\"a\":1}"[..], b"{}"]);
    assert_eq!(unfinished, b"{\"b");
}

/// The user goes from one window to another, and the old one reports it last.
#[tokio::test]
async fn the_focus_follows_the_user_between_windows() {
    let (sender, _events) = mpsc::unbounded_channel();
    let (frames, _queued) = mpsc::channel(1);
    let (_closing, closed) = watch::channel(false);
    let connection = Connection {
        events: sender,
        frames,
        state: Mutex::default(),
        closed,
    };
    let kept = Kept {
        address: "t1".to_owned(),
        size: size(80, 24),
        focused: None,
    };
    let mut state = connection.state.lock().unwrap();
    state.kept.insert("s".to_owned(), (1, kept));
    drop(state);
    assert!(connection.set_focus("s", 1, true));
    assert!(!connection.set_focus("s", 2, true));
    assert!(!connection.set_focus("s", 1, false));
    assert!(connection.set_focus("s", 2, false));
    assert!(!connection.set_focus("unknown", 1, true));
}
