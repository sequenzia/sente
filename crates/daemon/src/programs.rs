//! Runs programs that end by themselves, such as Git.

use std::process::Output;
use std::process::Stdio;
use std::time::Duration;

use anyhow::{Context, Result, bail};
use sente_core::process::{Followed, StopTimeouts, stop_leftovers};
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::process::Command;
use tokio::time::timeout;

/// The user's hooks may run all of their tests.
pub const HOOK_LIMIT: Duration = Duration::from_secs(15 * 60);

/// How long to read on after a program has ended.
const REST_LIMIT: Duration = Duration::from_millis(500);

/// Runs a program to its end and returns what it printed.
///
/// Something it started, such as a server from a hook, can go on and keep the output open. This
/// does not wait for that. After `limit`, the program and everything it started are asked to stop,
/// because a killed Git would leave its lock behind.
pub async fn finish(mut command: Command, limit: Duration, input: &[u8]) -> Result<Output> {
    let mut child = command
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .context("could not start the program")?;
    let started = child.id().map(Followed::new);
    let streams = (child.stdin.take(), child.stdout.take(), child.stderr.take());
    let (Some(mut stdin), Some(mut from_stdout), Some(mut from_stderr)) = streams else {
        bail!("the program has no input or output");
    };
    let (mut stdout, mut stderr) = (Vec::new(), Vec::new());
    // Together, because a program can print before it has read everything.
    let mut exchange = Box::pin(async {
        let write = async {
            // If the program does not read it, its own message says why.
            stdin.write_all(input).await.ok();
            drop(stdin);
        };
        let read = from_stdout.read_to_end(&mut stdout);
        let ((), stdout, stderr) = tokio::join!(write, read, from_stderr.read_to_end(&mut stderr));
        stdout.and(stderr)
    });
    let work = async {
        tokio::select! {
            read = &mut exchange => {
                read?;
                child.wait().await
            }
            status = child.wait() => {
                let status = status?;
                timeout(REST_LIMIT, &mut exchange).await.unwrap_or(Ok(0))?;
                Ok(status)
            }
        }
    };
    let Ok(status) = timeout(limit, work).await else {
        if let Some(mut started) = started {
            stop_leftovers(&started.processes(), StopTimeouts::default()).await;
        }
        bail!("this took longer than {} s", limit.as_secs());
    };
    drop(exchange);
    Ok(Output {
        status: status.context("could not run the program")?,
        stdout,
        stderr,
    })
}

#[cfg(all(test, unix))]
mod tests {
    use tokio::time::Instant;

    use super::*;

    fn shell(script: &str) -> Command {
        let mut command = Command::new("/bin/sh");
        command.args(["-c", script]);
        command
    }

    #[tokio::test]
    async fn what_a_program_leaves_running_is_not_waited_for() {
        let start = Instant::now();
        let script = "sleep 20 & echo out; echo error >&2; exit 3";
        let output = finish(shell(script), HOOK_LIMIT, &[]).await.unwrap();
        assert!(start.elapsed() < Duration::from_secs(10));
        assert_eq!(output.stdout, b"out\n");
        assert_eq!(output.stderr, b"error\n");
        assert_eq!(output.status.code(), Some(3));
    }

    #[tokio::test]
    async fn long_input_and_output_do_not_block_each_other() {
        let input = vec![b'x'; 3_000_000];
        let limit = Duration::from_secs(10);
        let output = finish(shell("cat"), limit, &input).await.unwrap();
        assert_eq!(output.stdout.len(), input.len());
        // A program that reads nothing.
        let output = finish(shell("exit 1"), limit, &input).await.unwrap();
        assert_eq!(output.status.code(), Some(1));
    }

    #[tokio::test]
    async fn a_program_that_takes_too_long_can_still_clean_up() {
        let file = std::env::temp_dir().join(uuid::Uuid::new_v4().to_string());
        let path = file.display();
        let script = format!("trap 'echo cleaned > {path}; exit' TERM; sleep 20 & wait");
        let limit = Duration::from_millis(300);
        let error = finish(shell(&script), limit, &[]).await.unwrap_err();
        assert!(error.to_string().contains("took longer"), "{error}");
        assert_eq!(std::fs::read_to_string(&file).unwrap(), "cleaned\n");
        std::fs::remove_file(file).unwrap();
    }
}
