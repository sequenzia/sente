//! Programs for the daemon's tests. Called `claude`, `codex` or `hc`, it stands in for that one.
//! Otherwise, it is the daemon with short waiting times.

#[cfg(unix)]
mod core;

use std::io::{BufRead, Write};
use std::path::Path;
use std::time::Duration;

use anyhow::{Context, Result};
use sente_core::recording::{Direction, Entry};
use sente_daemon::Settings;
use sente_daemon::location::Location;

fn main() -> Result<()> {
    let program = std::env::args_os().next().context("no program name")?;
    let name = Path::new(&program).file_name().context("no program name")?;
    match name.to_str() {
        Some("claude" | "codex") if is_in_terminal() => run_in_terminal(),
        Some(agent @ ("claude" | "codex")) => play(agent),
        #[cfg(unix)]
        Some("hc") => core::run(),
        _ => run_daemon(),
    }
}

fn run_daemon() -> Result<()> {
    let milliseconds = |name: &str, default: u64| {
        let value = std::env::var(name)
            .ok()
            .and_then(|value| value.parse().ok());
        Duration::from_millis(value.unwrap_or(default))
    };
    let settings = Settings {
        idle_limit: milliseconds("TEST_IDLE_LIMIT", 60_000),
        check_every: Duration::from_millis(50),
        linger: milliseconds("TEST_LINGER", 60_000),
        shell_limit: milliseconds("TEST_SHELL_LIMIT", 15_000),
    };
    tokio::runtime::Runtime::new()?.block_on(sente_daemon::run(&Location::of_user()?, settings))
}

fn is_in_terminal() -> bool {
    let args: Vec<_> = std::env::args().skip(1).collect();
    let is_chat = args
        .iter()
        .any(|arg| arg == "app-server" || arg == "stream-json");
    !is_chat
}

/// Stands in for an agent in its own terminal. It does what the user types: `status` and `title`
/// report something, and `exit` ends it. It repeats everything else. With `fails` in `.stand-in`,
/// it ends at once.
fn run_in_terminal() -> Result<()> {
    let args = std::env::args().skip(1).collect::<Vec<_>>().join(" ");
    append(".launches", &args)?;
    let names: Vec<_> = std::env::vars().map(|(name, _)| name).collect();
    append(".variables", &names.join(" "))?;
    let script = std::fs::read_to_string(".stand-in").unwrap_or_default();
    let mut output = std::io::stdout();
    if script.lines().any(|line| line == "fails") {
        write!(output, "Loading\r\nThis model does not exist.\r\n")?;
        std::process::exit(1);
    }
    write!(output, "ready\r\n")?;
    output.flush()?;
    for line in std::io::stdin().lock().lines() {
        let line = line?;
        match line.trim().split_once(' ') {
            Some(("status", fields)) => write!(output, "\x1b]7501;{fields}\x1b\\")?,
            Some(("title", title)) => write!(output, "\x1b]2;{title}\x1b\\")?,
            Some(("exit", code)) => std::process::exit(code.parse()?),
            _ => write!(output, "got <{}>\r\n", line.trim())?,
        }
        output.flush()?;
    }
    Ok(())
}

/// Plays the recording named in `.stand-in`. It sends each message only after it has received
/// everything that the real agent had received by then. Other lines in `.stand-in` change that:
///
/// - `child`: runs a command in the background, in its own process group.
/// - `stubborn`: keeps running after its input is closed.
/// - `hold N`: stops before text part N until the file `.release` exists.
/// - `crash N`: exits before text part N.
/// - `then <message>`: sends this message at the end.
/// - `without <method>`: does not wait for this request.
fn play(agent: &str) -> Result<()> {
    let script = std::fs::read_to_string(".stand-in").unwrap_or_default();
    let option = |name: &str| {
        script
            .lines()
            .find_map(|line| line.strip_prefix(name))
            .map(str::trim)
    };
    let number = |name: &str| option(name).and_then(|value| value.parse::<usize>().ok());
    append(
        ".launches",
        &std::env::args().skip(1).collect::<Vec<_>>().join(" "),
    )?;
    if option("child").is_some() {
        let mut command = std::process::Command::new("sleep");
        #[cfg(unix)]
        std::os::unix::process::CommandExt::process_group(&mut command, 0);
        let child = command.arg("300").spawn()?;
        append(".children", &child.id().to_string())?;
    }

    let name = option("recording").map_or(format!("{agent}-stream"), str::to_owned);
    let recording = Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../core/tests/recordings")
        .join(format!("{name}.jsonl"));
    let recording = std::fs::read_to_string(&recording)
        .with_context(|| format!("could not read {}", recording.display()))?;
    let mut input = std::io::stdin().lock().lines();
    let mut receive = || -> Result<bool> {
        match input.next() {
            Some(line) => append(".received", &line?).map(|()| true),
            None if option("stubborn").is_some() => loop {
                std::thread::sleep(Duration::from_secs(60));
            },
            None => Ok(false),
        }
    };
    let mut output = std::io::stdout();
    let mut parts = 0;
    for line in recording.lines() {
        let entry: Entry = serde_json::from_str(line)?;
        if entry.direction == Direction::ToAgent {
            if option("without").is_some_and(|method| entry.message["method"] == method) {
                continue;
            }
            if !receive()? {
                return Ok(());
            }
            continue;
        }
        if line.contains("item/agentMessage/delta") || line.contains("text_delta") {
            parts += 1;
            if number("crash") == Some(parts) {
                eprintln!("out of memory");
                std::process::exit(1);
            }
            while number("hold") == Some(parts) && !Path::new(".release").exists() {
                std::thread::sleep(Duration::from_millis(5));
            }
        }
        writeln!(output, "{}", entry.message)?;
    }
    if let Some(message) = option("then") {
        writeln!(output, "{message}")?;
    }
    while receive()? {}
    Ok(())
}

fn append(path: &str, line: &str) -> Result<()> {
    let mut file = std::fs::File::options()
        .create(true)
        .append(true)
        .open(path)?;
    writeln!(file, "{line}")?;
    Ok(())
}
