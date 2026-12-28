//! Starts an agent and stops everything it started.
//!
//! Agents put the commands they run in separate process groups, so signalling the agent's own
//! group is not enough. Stopping follows the process tree instead.

use std::collections::VecDeque;
use std::process::ExitStatus;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use anyhow::{Context, Result};
use serde::{Deserialize, Serialize};
use tokio::io::{AsyncBufReadExt, AsyncRead, AsyncWriteExt, BufReader};
use tokio::process::{Child, ChildStdin, Command};
use tokio::sync::mpsc;
use tokio::time::{Instant, sleep};

use tree::Tree;

const STDERR_LINES_KEPT: usize = 50;
const POLL_INTERVAL: Duration = Duration::from_millis(50);

/// A process, identified by its ID and start time together because IDs are reused.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
pub struct ProcessId {
    pub pid: i32,
    /// Seconds and microseconds.
    pub started: (u64, u64),
}

/// Stops processes that were left behind when their owner crashed, and everything they started.
/// Returns the ones that are still running.
pub async fn stop_leftovers(processes: &[ProcessId], timeouts: StopTimeouts) -> Vec<String> {
    let mut tree = Tree::of(processes);
    for (step, timeout) in [
        (StopStep::Terminated, timeouts.terminate),
        (StopStep::Killed, timeouts.kill),
    ] {
        if step == StopStep::Killed {
            tree.kill();
        } else {
            tree.terminate();
        }
        let deadline = Instant::now() + timeout;
        loop {
            tree.refresh();
            if tree.is_empty() {
                return Vec::new();
            }
            if Instant::now() >= deadline {
                break;
            }
            sleep(POLL_INTERVAL).await;
        }
    }
    tree.names()
}

/// Follows a program that something else runs, and everything under it.
pub struct Followed(Tree);

impl Followed {
    pub fn new(pid: u32) -> Self {
        Self(Tree::new(pid))
    }

    pub fn processes(&mut self) -> Vec<ProcessId> {
        self.0.refresh();
        self.0.processes()
    }
}

/// How long [`AgentProcess::stop`] waits after each step before trying a stronger one.
#[derive(Debug, Clone, Copy)]
pub struct StopTimeouts {
    /// After closing stdin, which asks the agent to exit by itself.
    pub exit: Duration,
    /// After SIGTERM.
    pub terminate: Duration,
    /// After SIGKILL.
    pub kill: Duration,
}

impl Default for StopTimeouts {
    fn default() -> Self {
        Self {
            exit: Duration::from_secs(3),
            terminate: Duration::from_secs(3),
            kill: Duration::from_secs(2),
        }
    }
}

/// The strongest step that was needed to stop an agent and its children.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum StopStep {
    Exited,
    Terminated,
    Killed,
}

#[derive(Debug)]
pub struct StopReport {
    pub step: StopStep,
    pub status: Option<ExitStatus>,
    /// Children that were still running after the agent itself had exited.
    pub outlived_agent: Vec<String>,
    /// Processes that were still running when we gave up.
    pub remaining: Vec<String>,
}

/// A running agent that exchanges one message per line over stdin and stdout.
pub struct AgentProcess {
    child: Child,
    stdin: Option<mpsc::UnboundedSender<String>>,
    lines: mpsc::UnboundedReceiver<String>,
    stderr: Arc<Mutex<VecDeque<String>>>,
    tree: Tree,
}

impl AgentProcess {
    /// Starts `command`, which must have all three standard streams piped.
    pub fn spawn(mut command: Command) -> Result<Self> {
        #[cfg(unix)]
        command.process_group(0);
        command.kill_on_drop(true);
        let mut child = command.spawn().context("could not start the agent")?;

        let stdin = child.stdin.take().context("stdin is not piped")?;
        let stdout = child.stdout.take().context("stdout is not piped")?;
        let stderr_pipe = child.stderr.take().context("stderr is not piped")?;
        let pid = child.id().context("the agent exited immediately")?;

        // Tasks do the reading and writing, because a caller that gives up halfway through either
        // would lose or corrupt a message.
        let (stdin_sender, stdin_lines) = mpsc::unbounded_channel();
        tokio::spawn(write_lines(stdin, stdin_lines));
        let (sender, lines) = mpsc::unbounded_channel();
        tokio::spawn(for_each_line(stdout, move |line| sender.send(line).is_ok()));

        let stderr = Arc::new(Mutex::new(VecDeque::new()));
        let kept = Arc::clone(&stderr);
        tokio::spawn(for_each_line(stderr_pipe, move |line| {
            let mut kept = kept.lock().unwrap();
            if kept.len() == STDERR_LINES_KEPT {
                kept.pop_front();
            }
            kept.push_back(line);
            true
        }));

        Ok(Self {
            child,
            stdin: Some(stdin_sender),
            lines,
            stderr,
            tree: Tree::new(pid),
        })
    }

    /// Queues one message for the agent. `line` must not contain a line break.
    pub fn send_line(&self, line: String) -> Result<()> {
        debug_assert!(!line.contains('\n'));
        self.stdin
            .as_ref()
            .and_then(|stdin| stdin.send(line).ok())
            .context("the agent is no longer accepting messages")
    }

    /// Returns the next message, or `None` once the agent has closed stdout. Safe to cancel.
    pub async fn next_line(&mut self) -> Option<String> {
        self.lines.recv().await
    }

    /// The last lines the agent wrote to stderr.
    pub fn stderr_tail(&self) -> Vec<String> {
        self.stderr.lock().unwrap().iter().cloned().collect()
    }

    /// The commands currently running under the agent.
    pub fn running_children(&mut self) -> Vec<String> {
        self.tree.refresh();
        self.tree.children()
    }

    /// The agent and everything seen running under it.
    pub fn processes(&mut self) -> Vec<ProcessId> {
        self.tree.refresh();
        self.tree.processes()
    }

    /// Stops the agent and every process it started. Interrupt a running turn first, because
    /// this does not let the agent finish or record it.
    pub async fn stop(&mut self, timeouts: StopTimeouts) -> Result<StopReport> {
        self.tree.refresh();
        self.stdin = None;

        let mut outlived_agent = Vec::new();
        let steps = [
            (StopStep::Exited, timeouts.exit),
            (StopStep::Terminated, timeouts.terminate),
            (StopStep::Killed, timeouts.kill),
        ];
        for (step, timeout) in steps {
            match step {
                StopStep::Exited => {}
                StopStep::Terminated => self.tree.terminate(),
                StopStep::Killed => {
                    self.child.start_kill().ok();
                    self.tree.kill();
                }
            }
            let deadline = Instant::now() + timeout;
            loop {
                let status = self.child.try_wait()?;
                self.tree.refresh();
                let children = self.tree.children();
                if status.is_some() {
                    if children.is_empty() {
                        return Ok(StopReport {
                            step,
                            status,
                            outlived_agent,
                            remaining: Vec::new(),
                        });
                    }
                    if outlived_agent.is_empty() {
                        outlived_agent = children;
                    }
                    // The agent is gone, so nothing will end its children but us.
                    if step == StopStep::Exited {
                        break;
                    }
                }
                if Instant::now() >= deadline {
                    break;
                }
                sleep(POLL_INTERVAL).await;
            }
        }

        Ok(StopReport {
            step: StopStep::Killed,
            status: self.child.try_wait()?,
            outlived_agent,
            remaining: self.tree.children(),
        })
    }
}

impl Drop for AgentProcess {
    fn drop(&mut self) {
        self.tree.refresh();
        self.tree.kill();
    }
}

async fn write_lines(mut stdin: ChildStdin, mut lines: mpsc::UnboundedReceiver<String>) {
    while let Some(mut line) = lines.recv().await {
        line.push('\n');
        if stdin.write_all(line.as_bytes()).await.is_err() {
            return;
        }
    }
}

async fn for_each_line(stream: impl AsyncRead + Unpin, mut handle: impl FnMut(String) -> bool) {
    let mut reader = BufReader::new(stream);
    let mut bytes = Vec::new();
    loop {
        bytes.clear();
        match reader.read_until(b'\n', &mut bytes).await {
            Ok(0) | Err(_) => return,
            Ok(_) => {
                let line = String::from_utf8_lossy(&bytes);
                let line = line.trim_end_matches(['\r', '\n']);
                if !line.is_empty() && !handle(line.to_owned()) {
                    return;
                }
            }
        }
    }
}

#[cfg(target_os = "macos")]
mod tree {
    use std::collections::HashMap;
    use std::ffi::CStr;
    use std::mem::{size_of, zeroed};

    use super::ProcessId;

    struct Info {
        parent: i32,
        started: (u64, u64),
        name: String,
    }

    /// An agent process and everything seen running under it.
    ///
    /// Children are remembered once seen, because a child whose parent has exited can no longer
    /// be traced back to the agent. A child that starts and loses its parent between two calls to
    /// [`Tree::refresh`] is missed.
    pub struct Tree {
        root: Option<i32>,
        seen: HashMap<i32, ((u64, u64), String)>,
    }

    impl Tree {
        pub fn new(pid: u32) -> Self {
            let pid = pid as i32;
            let root = info(pid).map(|info| (pid, (info.started, info.name)));
            Self {
                root: Some(pid),
                seen: root.into_iter().collect(),
            }
        }

        /// A tree without an agent, made of whatever is left of `processes`.
        pub fn of(processes: &[ProcessId]) -> Self {
            let seen = processes
                .iter()
                .map(|process| (process.pid, (process.started, String::new())))
                .collect();
            let mut tree = Self { root: None, seen };
            tree.refresh();
            tree
        }

        pub fn processes(&self) -> Vec<ProcessId> {
            let mut processes: Vec<_> = self
                .seen
                .iter()
                .map(|(&pid, &(started, _))| ProcessId { pid, started })
                .collect();
            processes.sort();
            processes
        }

        pub fn is_empty(&self) -> bool {
            self.seen.is_empty()
        }

        pub fn names(&self) -> Vec<String> {
            self.names_except(None)
        }

        /// Forgets processes that have ended and adds new children of those still running.
        /// Names are updated too, because a new child has its parent's name until it calls exec.
        pub fn refresh(&mut self) {
            let running: HashMap<i32, Info> = all_pids()
                .into_iter()
                .filter_map(|pid| Some((pid, info(pid)?)))
                .collect();
            self.seen
                .retain(|pid, (started, name)| match running.get(pid) {
                    Some(info) if info.started == *started => {
                        name.clone_from(&info.name);
                        true
                    }
                    _ => false,
                });
            loop {
                let found: Vec<_> = running
                    .iter()
                    .filter(|(pid, info)| {
                        !self.seen.contains_key(pid) && self.seen.contains_key(&info.parent)
                    })
                    .map(|(pid, info)| (*pid, (info.started, info.name.clone())))
                    .collect();
                if found.is_empty() {
                    return;
                }
                self.seen.extend(found);
            }
        }

        pub fn children(&self) -> Vec<String> {
            self.names_except(self.root)
        }

        fn names_except(&self, skipped: Option<i32>) -> Vec<String> {
            let mut names: Vec<String> = self
                .seen
                .iter()
                .filter(|(pid, _)| Some(**pid) != skipped)
                .map(|(pid, (_, name))| format!("{name} ({pid})"))
                .collect();
            names.sort();
            names
        }

        pub fn terminate(&self) {
            self.signal(libc::SIGTERM);
        }

        pub fn kill(&self) {
            self.signal(libc::SIGKILL);
        }

        fn signal(&self, signal: i32) {
            for (pid, (started, _)) in &self.seen {
                if info(*pid).is_some_and(|info| info.started == *started) {
                    // SAFETY: sends a signal and touches no memory.
                    unsafe { libc::kill(*pid, signal) };
                }
            }
        }
    }

    fn all_pids() -> Vec<i32> {
        // SAFETY: with a null buffer this only returns the number of processes.
        let count = unsafe { libc::proc_listallpids(std::ptr::null_mut(), 0) };
        // Leave room for processes that start before the second call.
        let mut pids = vec![0i32; count.max(0) as usize + 64];
        let bytes = (pids.len() * size_of::<i32>()) as i32;
        // SAFETY: the buffer is valid for `bytes` bytes.
        let written = unsafe { libc::proc_listallpids(pids.as_mut_ptr().cast(), bytes) };
        pids.truncate(written.max(0) as usize);
        pids
    }

    /// Returns `None` if the process has ended, including one waiting to be reaped.
    fn info(pid: i32) -> Option<Info> {
        let size = size_of::<libc::proc_bsdinfo>() as i32;
        // SAFETY: `proc_bsdinfo` is plain data, and the buffer is valid for `size` bytes.
        let (raw, written) = unsafe {
            let mut raw: libc::proc_bsdinfo = zeroed();
            let written =
                libc::proc_pidinfo(pid, libc::PROC_PIDTBSDINFO, 0, (&raw mut raw).cast(), size);
            (raw, written)
        };
        if written != size || raw.pbi_status == libc::SZOMB {
            return None;
        }
        // SAFETY: the kernel always ends the name with a zero byte.
        let name = unsafe { CStr::from_ptr(raw.pbi_comm.as_ptr()) };
        Some(Info {
            parent: raw.pbi_ppid as i32,
            started: (raw.pbi_start_tvsec, raw.pbi_start_tvusec),
            name: name.to_string_lossy().into_owned(),
        })
    }
}

/// Only the agent itself is stopped here. Windows needs a Job Object (Phase 5) and Linux needs
/// `/proc` (Phase 6) to find its children.
#[cfg(not(target_os = "macos"))]
mod tree {
    use super::ProcessId;

    pub struct Tree;

    impl Tree {
        pub fn new(_pid: u32) -> Self {
            Self
        }

        pub fn of(_processes: &[ProcessId]) -> Self {
            Self
        }

        pub fn processes(&self) -> Vec<ProcessId> {
            Vec::new()
        }

        pub fn is_empty(&self) -> bool {
            true
        }

        pub fn names(&self) -> Vec<String> {
            Vec::new()
        }

        pub fn refresh(&mut self) {}

        pub fn children(&self) -> Vec<String> {
            Vec::new()
        }

        pub fn terminate(&self) {}

        pub fn kill(&self) {}
    }
}
