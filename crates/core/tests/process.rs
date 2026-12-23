//! Process handling, tested with shell scripts standing in for agents.
#![cfg(target_os = "macos")]

use std::process::Stdio;
use std::time::Duration;

use sente_core::process::{AgentProcess, ProcessId, StopStep, StopTimeouts, stop_leftovers};
use tokio::process::Command;
use tokio::time::timeout;

const QUICK: StopTimeouts = StopTimeouts {
    exit: Duration::from_millis(300),
    terminate: Duration::from_millis(500),
    kill: Duration::from_secs(2),
};

fn script(source: &str) -> AgentProcess {
    let mut command = Command::new("/bin/bash");
    command
        .args(["-c", source])
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    AgentProcess::spawn(command).unwrap()
}

async fn next(agent: &mut AgentProcess) -> Option<String> {
    timeout(Duration::from_secs(5), agent.next_line())
        .await
        .expect("no output within 5 seconds")
}

fn is_running(pid: &str) -> bool {
    std::process::Command::new("ps")
        .args(["-o", "stat=", "-p", pid])
        .output()
        .is_ok_and(|output| {
            let state = String::from_utf8_lossy(&output.stdout);
            !state.trim().is_empty() && !state.starts_with('Z')
        })
}

#[tokio::test]
async fn exchanges_lines_and_exits_when_stdin_closes() {
    let mut agent = script(r#"while read -r line; do echo "got $line"; done"#);
    agent.send_line("one".to_owned()).unwrap();
    assert_eq!(next(&mut agent).await.as_deref(), Some("got one"));

    let report = agent.stop(QUICK).await.unwrap();
    assert_eq!(report.step, StopStep::Exited);
    assert!(report.status.unwrap().success());
}

#[tokio::test]
async fn output_written_before_exit_is_not_lost() {
    let mut agent = script("echo one; echo; printf two; echo problem >&2");
    assert_eq!(next(&mut agent).await.as_deref(), Some("one"));
    assert_eq!(next(&mut agent).await.as_deref(), Some("two"));
    assert_eq!(next(&mut agent).await, None);
    agent.stop(QUICK).await.unwrap();
    assert_eq!(agent.stderr_tail(), ["problem"]);
}

#[tokio::test]
async fn invalid_utf8_does_not_end_the_stream() {
    let mut agent = script(r"printf 'bad \xff byte\n'; echo after");
    assert_eq!(next(&mut agent).await.as_deref(), Some("bad \u{fffd} byte"));
    assert_eq!(next(&mut agent).await.as_deref(), Some("after"));
}

/// `set -m` gives each background job its own process group, as Claude Code does.
#[tokio::test]
async fn stops_a_command_in_its_own_process_group() {
    let mut agent = script("set -m; sleep 300 & echo $!; wait");
    let sleep = next(&mut agent).await.unwrap();
    assert!(is_running(&sleep));
    assert_eq!(agent.running_children(), [format!("sleep ({sleep})")]);

    let report = agent.stop(QUICK).await.unwrap();
    assert_eq!(report.step, StopStep::Terminated);
    assert!(report.remaining.is_empty());
    assert!(!is_running(&sleep));
}

#[tokio::test]
async fn stops_children_that_outlive_the_agent() {
    let mut agent = script("set -m; sleep 300 & echo $!; read -r _");
    let sleep = next(&mut agent).await.unwrap();

    let report = agent.stop(QUICK).await.unwrap();
    assert_eq!(report.outlived_agent, [format!("sleep ({sleep})")]);
    assert!(report.remaining.is_empty());
    assert!(!is_running(&sleep));
}

#[tokio::test]
async fn kills_a_tree_that_ignores_sigterm() {
    let mut agent = script(
        r#"trap "" TERM; bash -c 'trap "" TERM; echo $$; while :; do sleep 0.1; done' & wait; wait"#,
    );
    let child = next(&mut agent).await.unwrap();

    let report = agent.stop(QUICK).await.unwrap();
    assert_eq!(report.step, StopStep::Killed);
    assert!(report.remaining.is_empty());
    assert!(!is_running(&child));
}

#[tokio::test]
async fn dropping_the_agent_stops_its_children() {
    let mut agent = script("set -m; sleep 300 & echo $!; wait");
    let sleep = next(&mut agent).await.unwrap();
    drop(agent);
    tokio::time::sleep(Duration::from_millis(200)).await;
    assert!(!is_running(&sleep));
}

/// Starts a script that nobody owns, as after a crash, and returns it with its first line.
async fn abandoned(source: &str) -> (Vec<ProcessId>, String) {
    let mut agent = script(source);
    let line = next(&mut agent).await.unwrap();
    let processes = agent.processes();
    std::mem::forget(agent);
    (processes, line)
}

#[tokio::test]
async fn stops_what_a_crash_left_behind() {
    let (processes, sleep) = abandoned("set -m; sleep 300 & echo $!; wait").await;
    assert_eq!(processes.len(), 2);

    // The child's own parent is already gone, so only the stored list can find it.
    std::process::Command::new("kill")
        .args(["-9", &processes[0].pid.min(processes[1].pid).to_string()])
        .status()
        .unwrap();
    assert!(is_running(&sleep));
    assert!(stop_leftovers(&processes, QUICK).await.is_empty());
    assert!(!is_running(&sleep));
}

#[tokio::test]
async fn never_stops_a_newer_process_with_the_same_id() {
    let mut agent = script("echo $$; read -r _");
    let pid = next(&mut agent).await.unwrap();
    let mut older = agent.processes();
    older[0].started.0 -= 1;
    assert!(stop_leftovers(&older, QUICK).await.is_empty());
    assert!(is_running(&pid));
    agent.stop(QUICK).await.unwrap();
}
