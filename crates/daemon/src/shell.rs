//! Reads the environment that the user has in a new terminal.
//!
//! An app opened from Finder has a short `PATH` without the agents. A daemon started from a
//! terminal has whatever that one terminal had set. Asking the login shell gives every agent the
//! same environment in both cases.

use std::ffi::OsString;
use std::os::unix::ffi::OsStringExt;
use std::process::Stdio;
use std::time::Duration;

use anyhow::{Context, Result, bail};
use sente_core::environment::Environment;
use tokio::io::{AsyncReadExt, BufReader};
use tokio::process::Command;
use tokio::time::timeout;

/// Printed around the variables, because shell setups often print text of their own.
const MARKER: &str = "sente-environment-e5b1c9";

/// All that the shell gets from this process.
const INHERITED: &[&str] = &[
    "HOME",
    "LANG",
    "LOGNAME",
    "SHELL",
    "SSH_AUTH_SOCK",
    "TMPDIR",
    "USER",
    "__CF_USER_TEXT_ENCODING",
];

/// Describe the shell itself, and not the user's setup.
const SHELL_ONLY: &[&str] = &["OLDPWD", "PWD", "SHLVL", "TERM", "_"];

pub async fn environment(limit: Duration) -> Result<Environment> {
    let shell = std::env::var_os("SHELL").unwrap_or_else(|| "/bin/zsh".into());
    let name = shell.to_string_lossy().into_owned();
    let mut command = Command::new(&shell);
    command
        .args(["-l", "-i", "-c"])
        .arg(format!("echo {MARKER}; /usr/bin/env -0; echo {MARKER}"))
        .env_clear()
        .envs(
            INHERITED
                .iter()
                .filter_map(|name| Some((name, std::env::var_os(name)?))),
        )
        .env("PATH", "/usr/bin:/bin:/usr/sbin:/sbin")
        .env("TERM", "dumb")
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .kill_on_drop(true);
    // An interactive shell would otherwise take over the terminal this process was started from.
    // SAFETY: `setsid` is safe to call between fork and exec.
    unsafe {
        command.pre_exec(|| {
            libc::setsid();
            Ok(())
        });
    }
    let mut child = command
        .spawn()
        .with_context(|| format!("could not start your shell, {name}"))?;
    let stdout = child.stdout.take().context("stdout is not piped")?;
    let output = timeout(limit, read_between_markers(BufReader::new(stdout)))
        .await
        .with_context(|| {
            let seconds = limit.as_secs();
            format!("your shell, {name}, did not start within {seconds} seconds")
        })?
        .with_context(|| format!("could not read the environment from your shell, {name}"))?;
    Ok(Environment::new(parse(&output)))
}

/// Stops at the second marker and not at the end of the output, because something that the shell
/// started in the background can keep the output open.
async fn read_between_markers(mut output: BufReader<impl AsyncReadExt + Unpin>) -> Result<Vec<u8>> {
    let marker = format!("{MARKER}\n").into_bytes();
    let mut read = Vec::new();
    let mut start = None;
    loop {
        if output.read_buf(&mut read).await? == 0 {
            bail!("it exited too early");
        }
        let from = start.unwrap_or(0);
        if let Some(found) = find(&read[from..], &marker) {
            match start {
                Some(start) => return Ok(read[start..start + found].to_vec()),
                None => {
                    let after = from + found + marker.len();
                    start = Some(after);
                    if let Some(end) = find(&read[after..], &marker) {
                        return Ok(read[after..after + end].to_vec());
                    }
                }
            }
        }
    }
}

fn find(text: &[u8], pattern: &[u8]) -> Option<usize> {
    text.windows(pattern.len()).position(|part| part == pattern)
}

fn parse(output: &[u8]) -> Vec<(OsString, OsString)> {
    output
        .split(|byte| *byte == 0)
        .filter_map(|variable| {
            let equals = variable.iter().position(|byte| *byte == b'=')?;
            let (name, value) = variable.split_at(equals);
            Some((
                OsString::from_vec(name.to_vec()),
                OsString::from_vec(value[1..].to_vec()),
            ))
        })
        .filter(|(name, _)| !SHELL_ONLY.iter().any(|skipped| name == skipped))
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    async fn read(output: &str) -> Result<Vec<(OsString, OsString)>> {
        Ok(parse(
            &read_between_markers(BufReader::new(output.as_bytes())).await?,
        ))
    }

    #[tokio::test]
    async fn ignores_text_that_the_shell_setup_prints() {
        let output = format!(
            "Welcome!\nFAKE=1\n{MARKER}\nPATH=/bin:/opt\0MULTI=a\nb=c\0PWD=/\0EMPTY=\0{MARKER}\nBye"
        );
        let expected = [("PATH", "/bin:/opt"), ("MULTI", "a\nb=c"), ("EMPTY", "")];
        assert_eq!(
            read(&output).await.unwrap(),
            expected.map(|(name, value)| (name.into(), value.into()))
        );
    }

    #[tokio::test]
    async fn a_shell_that_stops_halfway_is_an_error() {
        let output = format!("{MARKER}\nPATH=/bin\0");
        assert!(read(&output).await.is_err());
    }
}
