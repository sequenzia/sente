//! Stands in for herdr-core. Programs get pipes instead of a real terminal, and the picture is
//! everything that was printed. Lines in `hc-mode`, next to the program, change what it does:
//!
//! - `broken`: does not start.
//! - `old`: does not know everything that Sente needs.
//! - `slow`: takes a second to answer after starting a program.
//! - `late`: takes a second to say which terminals it has.

use std::collections::BTreeMap;
use std::path::PathBuf;
use std::process::Stdio;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use anyhow::{Context, Result, bail};
use serde_json::{Value, json};
use tokio::io::{AsyncBufReadExt, AsyncReadExt, AsyncWriteExt, BufReader};
use tokio::net::{UnixListener, UnixStream};
use tokio::process::{ChildStdin, Command};
use tokio::sync::mpsc;
use tokio::time::sleep;

/// The real one also answers for a moment while it is stopping.
const STOP_TIME: Duration = Duration::from_millis(200);

const DATA: u8 = 0;
const CLOSE: u8 = 2;
const RESIZE: u8 = 3;

type Frames = mpsc::UnboundedSender<Vec<u8>>;

#[derive(Default)]
struct Core {
    terminals: BTreeMap<u32, Terminal>,
    last_channel: u32,
    /// Where events go.
    followers: Vec<(Frames, u32)>,
    is_stopping: bool,
}

struct Terminal {
    record: Value,
    input: Option<ChildStdin>,
    printed: Vec<u8>,
    viewers: Vec<Viewer>,
    is_killed: bool,
}

struct Viewer {
    frames: Frames,
    channel: u32,
    observes: bool,
}

pub fn run() -> Result<()> {
    let args: Vec<_> = std::env::args().skip(1).collect();
    let args: Vec<_> = args.iter().map(String::as_str).collect();
    let socket = PathBuf::from(std::env::var_os("HC_SOCKET").context("no HC_SOCKET")?);
    match args.as_slice() {
        ["server", "start", "--json"] => start(&socket),
        ["server", "run"] => tokio::runtime::Runtime::new()?.block_on(serve(&socket)),
        _ => bail!("unexpected arguments: {args:?}"),
    }
}

fn mode() -> String {
    let program = PathBuf::from(std::env::args_os().next().unwrap_or_default());
    std::fs::read_to_string(program.with_file_name("hc-mode")).unwrap_or_default()
}

fn start(socket: &PathBuf) -> Result<()> {
    if mode().contains("broken") {
        eprintln!("the state folder is not private");
        std::process::exit(1);
    }
    let is_running = || std::os::unix::net::UnixStream::connect(socket).is_ok();
    if !is_running() {
        let program = std::env::args_os().next().context("no program name")?;
        let mut command = std::process::Command::new(program);
        std::os::unix::process::CommandExt::process_group(&mut command, 0);
        command
            .args(["server", "run"])
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .spawn()?;
        while !is_running() {
            std::thread::sleep(Duration::from_millis(5));
        }
    }
    println!("{{}}");
    Ok(())
}

async fn serve(socket: &PathBuf) -> Result<()> {
    std::fs::remove_file(socket).ok();
    let listener = UnixListener::bind(socket)?;
    let core = Arc::new(Mutex::new(Core::default()));
    loop {
        tokio::select! {
            accepted = listener.accept() => {
                let core = Arc::clone(&core);
                let (stream, _) = accepted?;
                tokio::spawn(async move { client(stream, core).await });
            }
            // The test is over. Programs end with their input.
            () = sleep(Duration::from_millis(100)), if !socket.exists() => return Ok(()),
            () = sleep(Duration::from_millis(100)) => {}
        }
    }
}

async fn client(stream: UnixStream, core: Arc<Mutex<Core>>) -> Result<()> {
    let (read, mut write) = stream.into_split();
    let mut read = BufReader::new(read);
    let mut line = String::new();
    read.read_line(&mut line).await?;
    let hello: Value = serde_json::from_str(&line)?;
    let mut features = vec!["framed", "attach", "events", "status"];
    if !mode().contains("old") {
        features.push("resize_notifications");
    }
    let result = json!({"generation": 1, "version": "0.1.23", "features": features});
    let answer = json!({"jsonrpc": "2.0", "id": hello["id"], "result": result});
    write.write_all(format!("{answer}\n").as_bytes()).await?;

    let (frames, mut queued) = mpsc::unbounded_channel::<Vec<u8>>();
    tokio::spawn(async move {
        while let Some(frame) = queued.recv().await {
            if write.write_all(&frame).await.is_err() {
                return;
            }
        }
    });
    while let Ok(channel) = read.read_u32_le().await {
        let kind = read.read_u8().await?;
        let mut payload = vec![0; read.read_u32_le().await? as usize];
        read.read_exact(&mut payload).await?;
        if channel == 0 {
            let call: Value = serde_json::from_slice(&payload)?;
            answer_call(&core, &frames, &call);
        } else {
            control(&core, channel, kind, &payload).await;
        }
    }
    let mut core = core.lock().unwrap();
    core.followers
        .retain(|(follower, _)| !follower.same_channel(&frames));
    for terminal in core.terminals.values_mut() {
        terminal
            .viewers
            .retain(|viewer| !viewer.frames.same_channel(&frames));
    }
    Ok(())
}

fn answer_call(shared: &Arc<Mutex<Core>>, frames: &Frames, call: &Value) {
    let params = &call["params"];
    let mut core = shared.lock().unwrap();
    // What directly follows the answer.
    let mut after = Vec::new();
    let result = match call["method"].as_str().unwrap_or_default() {
        "events.subscribe" => {
            let channel = core.new_channel();
            core.followers.push((frames.clone(), channel));
            Ok(json!({"channel": channel, "seq": 1, "terminals": core.records(true)}))
        }
        "terminal.list" => {
            let all = params["all"] == true;
            Ok(json!({"terminals": core.records(all)}))
        }
        "terminal.run" if core.is_stopping => Err("the core is stopping"),
        "terminal.run" => launch(shared, &mut core, params).map_err(|_| "could not start this"),
        "server.stop" => {
            core.is_stopping = true;
            tokio::spawn(async {
                sleep(STOP_TIME).await;
                std::process::exit(0);
            });
            Ok(json!({"stopped": true}))
        }
        method => {
            let id = params["terminal"]
                .as_str()
                .and_then(|t| t[1..].parse().ok());
            let channel = core.new_channel();
            match id.and_then(|id| core.terminals.get_mut(&id).map(|found| (id, found))) {
                None => Err("no such terminal"),
                Some((id, terminal)) => match method {
                    "terminal.get" => Ok(terminal.record.clone()),
                    "terminal.read" => {
                        let text = String::from_utf8_lossy(&terminal.printed);
                        Ok(json!({"text": text, "complete": true, "how": "screen"}))
                    }
                    "terminal.rm" => {
                        core.terminals.remove(&id);
                        Ok(json!({}))
                    }
                    _ if terminal.record["state"] != "live" => Err("the terminal has finished"),
                    "terminal.kill" => {
                        terminal.is_killed = true;
                        // The program and everything in its process group.
                        let group = format!("-{}", terminal.record["pid"]);
                        std::process::Command::new("kill")
                            .args(["-HUP", "--", &group])
                            .status()
                            .ok();
                        Ok(json!({}))
                    }
                    "terminal.attach" => {
                        let observes = params["observe"] == true;
                        if observes {
                            let size = size_of(&terminal.record);
                            after.push(frame(channel, RESIZE, &size));
                        } else {
                            terminal.record["cols"] = params["cols"].clone();
                            terminal.record["rows"] = params["rows"].clone();
                        }
                        after.push(frame(channel, DATA, &terminal.printed));
                        terminal.viewers.push(Viewer {
                            frames: frames.clone(),
                            channel,
                            observes,
                        });
                        Ok(json!({
                            "channel": channel,
                            "terminal": terminal.record,
                            "resize_notifications": observes,
                            "automatic_input": true,
                        }))
                    }
                    _ => Err("unknown method"),
                },
            }
        }
    };
    let answer = match result {
        Ok(result) => json!({"jsonrpc": "2.0", "id": call["id"], "result": result}),
        Err(message) => json!({
            "jsonrpc": "2.0",
            "id": call["id"],
            "error": {"code": -32000, "message": message, "data": {"kind": "conflict"}},
        }),
    };
    after.insert(0, frame(0, DATA, answer.to_string().as_bytes()));
    let is_late = match call["method"].as_str() {
        Some("terminal.run") => mode().contains("slow"),
        Some("terminal.list") => mode().contains("late"),
        _ => false,
    };
    let frames = frames.clone();
    let send = move || after.into_iter().for_each(|frame| drop(frames.send(frame)));
    if is_late {
        tokio::spawn(async move {
            sleep(Duration::from_secs(1)).await;
            send();
        });
    } else {
        send();
    }
}

fn launch(shared: &Arc<Mutex<Core>>, core: &mut Core, params: &Value) -> Result<Value> {
    let argv: Vec<String> = serde_json::from_value(params["argv"].clone())?;
    let mut child = Command::new(&argv[0])
        .args(&argv[1..])
        .current_dir(params["cwd"].as_str().context("no folder")?)
        .env("HC_TERMINAL_ID", "t1")
        .process_group(0)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()?;
    let id = core.terminals.keys().last().map_or(1, |last| last + 1);
    let record = json!({
        "address": format!("t{id}"),
        "argv": argv,
        "cwd": params["cwd"],
        "labels": params["labels"],
        "state": "live",
        "pid": child.id(),
        "cols": params["size"]["cols"],
        "rows": params["size"]["rows"],
        "created_ms": id,
        "exit_code": null,
        "reason": null,
        "status": null,
        "title": "",
        "turn": 0,
    });
    let terminal = Terminal {
        record: record.clone(),
        input: child.stdin.take(),
        printed: Vec::new(),
        viewers: Vec::new(),
        is_killed: false,
    };
    core.terminals.insert(id, terminal);

    let mut output = child.stdout.take().context("no output")?;
    let shared = Arc::clone(shared);
    tokio::spawn(async move {
        let mut bytes = vec![0; 4096];
        while let Ok(count @ 1..) = output.read(&mut bytes).await {
            shared.lock().unwrap().print(id, &bytes[..count]);
        }
        let code = child.wait().await.ok().and_then(|status| status.code());
        shared.lock().unwrap().finish(id, code);
    });
    Ok(record)
}

/// Handles a frame of a viewer.
async fn control(shared: &Arc<Mutex<Core>>, channel: u32, kind: u8, payload: &[u8]) {
    let mut input = None;
    {
        let mut core = shared.lock().unwrap();
        let viewed = core.terminals.values_mut().find_map(|terminal| {
            let position = terminal.viewers.iter().position(|v| v.channel == channel)?;
            Some((terminal, position))
        });
        let Some((terminal, position)) = viewed else {
            return;
        };
        let observes = terminal.viewers[position].observes;
        match kind {
            CLOSE => {
                terminal.viewers.remove(position);
            }
            DATA if !observes => input = terminal.input.take(),
            RESIZE if !observes => {
                let [a, b, c, d] = payload[..] else { return };
                terminal.record["cols"] = u16::from_le_bytes([a, b]).into();
                terminal.record["rows"] = u16::from_le_bytes([c, d]).into();
                for viewer in terminal.viewers.iter().filter(|viewer| viewer.observes) {
                    viewer.send(RESIZE, payload);
                    viewer.send(DATA, &terminal.printed);
                }
            }
            _ => {}
        }
    }
    if let Some(mut input) = input {
        input.write_all(payload).await.ok();
        let mut core = shared.lock().unwrap();
        let owner = core.terminals.values_mut().find(|terminal| {
            let mut viewers = terminal.viewers.iter();
            viewers.any(|viewer| viewer.channel == channel)
        });
        if let Some(terminal) = owner {
            terminal.input = Some(input);
        }
    }
}

impl Core {
    fn new_channel(&mut self) -> u32 {
        self.last_channel += 1;
        self.last_channel
    }

    fn records(&self, all: bool) -> Vec<&Value> {
        let records = self.terminals.values().map(|terminal| &terminal.record);
        records
            .filter(|record| all || record["state"] == "live")
            .collect()
    }

    fn event(&self, id: u32, name: &str, data: &Value) {
        let params = json!({"seq": 2, "terminal": format!("t{id}"), "type": name, "data": data});
        let event = json!({"jsonrpc": "2.0", "method": "event", "params": params});
        for (frames, channel) in &self.followers {
            let line = format!("{event}\n");
            frames.send(frame(*channel, DATA, line.as_bytes())).ok();
        }
    }

    fn print(&mut self, id: u32, bytes: &[u8]) {
        let Some(terminal) = self.terminals.get_mut(&id) else {
            return;
        };
        terminal.printed.extend_from_slice(bytes);
        for viewer in &terminal.viewers {
            viewer.send(DATA, bytes);
        }
        let mut events = Vec::new();
        for report in String::from_utf8_lossy(bytes).split("\x1b]").skip(1) {
            let report = report.split("\x1b\\").next().unwrap_or_default();
            if let Some(title) = report.strip_prefix("2;") {
                terminal.record["title"] = title.into();
                events.push(("title", json!({"title": title})));
            } else if let Some(fields) = report.strip_prefix("7501;") {
                let mut status = json!({});
                for (name, value) in fields.split(':').filter_map(|field| field.split_once('=')) {
                    status[name] = value.into();
                }
                if terminal.record["status"]["state"] == "working" && status["state"] != "working" {
                    let turn = terminal.record["turn"].as_u64().unwrap_or(0);
                    terminal.record["turn"] = (turn + 1).into();
                }
                terminal.record["status"] = status.clone();
                events.push(("status", json!({"status": status, "reported": true})));
            }
        }
        for (name, data) in events {
            self.event(id, name, &data);
        }
    }

    fn finish(&mut self, id: u32, code: Option<i32>) {
        let Some(terminal) = self.terminals.get_mut(&id) else {
            return;
        };
        let reason = if terminal.is_killed {
            "killed"
        } else {
            "exited"
        };
        let end = json!({"reason": reason, "exit_code": code, "signal": null});
        terminal.record["state"] = "finished".into();
        terminal.record["reason"] = reason.into();
        terminal.record["exit_code"] = code.into();
        for viewer in std::mem::take(&mut terminal.viewers) {
            viewer.send(CLOSE, end.to_string().as_bytes());
        }
        self.event(id, "finished", &end);
    }
}

impl Viewer {
    fn send(&self, kind: u8, payload: &[u8]) {
        self.frames.send(frame(self.channel, kind, payload)).ok();
    }
}

fn size_of(record: &Value) -> [u8; 4] {
    let cells = |name: &str| (record[name].as_u64().unwrap_or(0) as u16).to_le_bytes();
    let ([a, b], [c, d]) = (cells("cols"), cells("rows"));
    [a, b, c, d]
}

fn frame(channel: u32, kind: u8, payload: &[u8]) -> Vec<u8> {
    let length = (payload.len() as u32).to_le_bytes();
    [&channel.to_le_bytes()[..], &[kind], &length, payload].concat()
}
