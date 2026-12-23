//! Two programs for the daemon's tests. Called `claude` or `codex`, it stands in for that agent and
//! plays a recorded session. Otherwise, it is the daemon with short waiting times.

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
        Some(agent @ ("claude" | "codex")) => play(agent),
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

/// Plays the recording named in `.stand-in`. It sends each message only after it has received
/// everything that the real agent had received by then. Other lines in `.stand-in` change that:
///
/// - `child`: runs a command in the background, in its own process group.
/// - `stubborn`: keeps running after its input is closed.
/// - `hold N`: stops before text part N until the file `.release` exists.
/// - `crash N`: exits before text part N.
/// - `then <message>`: sends this message at the end.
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
