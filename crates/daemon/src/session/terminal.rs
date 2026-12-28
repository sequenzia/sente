//! What is different when the agent runs in its own terminal. Sente sees only what the agent says
//! about its state there, and never answers for the user.

use std::sync::Arc;
use std::time::Duration;

use anyhow::Result;
use sente_core::api::{
    ApiError, Entry, ErrorCode, Interface, Screen, Sender, SessionState, StopReason,
};
use sente_core::process::Followed;
use sente_core::session::{prepare_terminal, task_title};
use tokio::time::{Instant, sleep};

use super::{STOPPED, SessionTask};
use crate::herdr::{Change, End, NewTerminal, Running, Status, Update};
use crate::hub::check_worktree;
use crate::now;

/// An agent that has not said anything after this time probably never will.
const SILENCE_LIMIT: Duration = Duration::from_secs(10);

/// How long an agent may take to save its conversation after its terminal was closed.
const EXIT_LIMIT: Duration = Duration::from_secs(3);

/// The terminal that a session runs in.
pub struct Terminal {
    /// Unknown until it has been found again after a restart of the daemon.
    address: Option<String>,
    program: Option<Followed>,
    status: Option<Status>,
    has_reported: bool,
    started: Instant,
}

impl Terminal {
    /// The previous daemon left it running.
    pub fn not_found_yet() -> Self {
        Self {
            address: None,
            program: None,
            status: None,
            has_reported: false,
            started: Instant::now(),
        }
    }

    fn found(running: Running) -> Self {
        Self {
            address: Some(running.address),
            program: running.pid.map(Followed::new),
            has_reported: running.status.is_some() || running.turns > 0,
            status: running.status,
            started: Instant::now(),
        }
    }

    /// Returns `None` as long as the agent has not said anything.
    pub fn state(&self) -> Option<SessionState> {
        let status = self.status.as_ref();
        if status.is_none() && !self.has_reported {
            return None;
        }
        Some(match status.map(|status| status.state.as_str()) {
            Some("working") => SessionState::Working,
            Some("blocked") => SessionState::NeedsYou,
            Some("error") => SessionState::Failed {
                message: status
                    .map(|status| status.message.clone())
                    .filter(|message| !message.is_empty())
                    .unwrap_or_else(|| "The agent reports an error.".to_owned()),
            },
            _ => SessionState::Idle,
        })
    }

    /// Why the agent needs the user, in its own words if it has any.
    fn detail(&self) -> Option<String> {
        let status = self.status.as_ref()?;
        if !matches!(status.state.as_str(), "working" | "blocked") {
            return None;
        }
        if !status.message.is_empty() {
            return Some(status.message.clone());
        }
        let reason = match status.kind.as_deref()? {
            "permission" => "asks for permission",
            "question" => "asks a question",
            "auth" => "asks you to log in",
            _ => return None,
        };
        Some(reason.to_owned())
    }
}

impl SessionTask {
    pub(super) async fn start_terminal(&mut self, screen: Screen, from: Sender) -> Result<()> {
        self.starting = true;
        self.publish();
        self.stop_old_processes().await?;
        let hub = Arc::clone(&self.hub);
        let environment = hub.environment().await?;
        let agent = self.record.info.agent;
        let prepared = prepare_terminal(agent, self.options(), environment).await?;
        // Stored first, because a crash of the daemon does not end the terminal.
        self.record.planned_id = Some(prepared.native_id);
        if prepared.is_saved {
            self.record.native_id.clone_from(&self.record.planned_id);
        }
        self.publish();
        let new = NewTerminal {
            program: prepared.program,
            args: prepared.args,
            cwd: self.record.info.folder.path.clone(),
            screen,
        };
        let id = &self.record.info.id;
        let running = hub.terminals.start(environment, id, new).await?;
        self.record.info.interface = Interface::Terminal;
        self.record.info.detail = None;
        self.resting = SessionState::Idle;
        self.log(Entry::TerminalStarted { from }, None)?;
        self.found(running);
        Ok(())
    }

    /// Ends the chat's process first, because only one process may write to a conversation.
    pub(super) async fn move_to_terminal(
        &mut self,
        screen: Screen,
        stop_work: bool,
        from: Sender,
    ) -> Result<(), ApiError> {
        if self.record.info.interface == Interface::Terminal {
            return Err(ApiError::new(
                ErrorCode::Failed,
                "This session is already in a terminal.",
            ));
        }
        check_worktree(&self.record.info)?;
        if let Some(work) = self.work()
            && !stop_work
        {
            return Err(ApiError::new(ErrorCode::TurnRunning, work));
        }
        self.stop(StopReason::Moved).await?;
        let started = self.start_terminal(screen, from).await;
        // It stays a chat, and its next prompt continues the conversation.
        if started.is_err() {
            self.starting = false;
        }
        Ok(started?)
    }

    /// What moving the chat would end.
    fn work(&self) -> Option<String> {
        if self.turn_running || self.starting || self.queued.is_some() {
            return Some("The agent is still working. Moving the chat ends this turn.".to_owned());
        }
        let commands = &self.record.info.background;
        if commands.is_empty() {
            return None;
        }
        Some(format!(
            "Still running, and moving the chat ends it: {}",
            commands.join(", ")
        ))
    }

    pub(super) async fn start_terminal_again(
        &mut self,
        screen: Screen,
        from: Sender,
    ) -> Result<(), ApiError> {
        if self.record.info.interface == Interface::Chat {
            return Err(ApiError::new(ErrorCode::Failed, "This session is a chat."));
        }
        if self.terminal.is_some() {
            return Ok(());
        }
        check_worktree(&self.record.info)?;
        if let Err(error) = self.start_terminal(screen, from).await {
            self.fail(&error).await;
            return Err(error.into());
        }
        Ok(())
    }

    pub(super) async fn receive_update(&mut self, update: Update) -> Result<()> {
        let Some(terminal) = &mut self.terminal else {
            return Ok(());
        };
        let is_other = |known: &String| update.address.as_ref().is_some_and(|new| new != known);
        if terminal.address.as_ref().is_some_and(is_other) {
            return Ok(());
        }
        match update.change {
            Change::Found(running) => {
                if running.turns > 0 {
                    self.conversation_saved();
                }
                self.found(running);
                // It has been running, even if it never says anything about itself.
                if let Some(terminal) = &mut self.terminal
                    && self.record.info.state != SessionState::Starting
                {
                    terminal.has_reported = true;
                    self.starting = false;
                }
            }
            Change::Status(status) => {
                terminal.has_reported |= status.is_some();
                terminal.status = status;
                self.status_changed();
            }
            Change::Title(title) => self.set_title(&title),
            Change::Ended(end) => self.terminal_ended(end).await?,
        }
        Ok(())
    }

    fn found(&mut self, running: Running) {
        self.set_title(&running.title);
        let terminal = Terminal::found(running);
        self.starting = terminal.state().is_none();
        self.terminal = Some(terminal);
        self.follow_processes();
        self.status_changed();
    }

    fn status_changed(&mut self) {
        let Some(terminal) = &self.terminal else {
            return;
        };
        let Some(state) = terminal.state() else {
            return;
        };
        self.starting = false;
        if state == SessionState::Working {
            self.conversation_saved();
        }
        if state != self.record.info.state {
            self.record.info.changed_at = now();
        }
        self.record.info.detail = self.terminal.as_ref().and_then(Terminal::detail);
    }

    /// Before its first turn, a conversation of Claude cannot be resumed.
    fn conversation_saved(&mut self) {
        if self.record.planned_id.is_some() {
            self.record.native_id.clone_from(&self.record.planned_id);
        }
    }

    fn set_title(&mut self, title: &str) {
        if self.record.info.title.is_none() {
            self.record.info.title = task_title(self.record.info.agent, title);
        }
    }

    /// Remembers what runs in the terminal, to stop what is left if the terminal is lost.
    fn follow_processes(&mut self) {
        if let Some(terminal) = &mut self.terminal
            && let Some(program) = &mut terminal.program
        {
            self.record.processes = program.processes();
        }
    }

    pub(super) fn check_terminal(&mut self) {
        self.follow_processes();
        if let Some(terminal) = &mut self.terminal
            && self.starting
            && terminal.started.elapsed() >= SILENCE_LIMIT
        {
            self.starting = false;
            terminal.has_reported = true;
        }
    }

    async fn terminal_ended(&mut self, end: End) -> Result<()> {
        let Some(terminal) = self.terminal.take() else {
            return Ok(());
        };
        let message = end.message();
        if end == End::Lost {
            self.stop_old_processes().await?;
            self.agent_stopped(StopReason::TerminalLost)?;
            self.interrupted("The terminal was lost");
            return Ok(());
        }
        let has_failed =
            !terminal.has_reported && !matches!(end, End::Exited { code: Some(0), .. });
        self.agent_stopped(StopReason::Exited {
            message: message.clone(),
        })?;
        if has_failed {
            self.failed(message);
        } else {
            self.resting = SessionState::Idle;
            self.record.info.detail = None;
        }
        Ok(())
    }

    /// Ends the terminal and everything that runs in it.
    pub(super) async fn stop_terminal(&mut self, reason: StopReason) -> Result<()> {
        self.follow_processes();
        let Some(terminal) = self.terminal.take() else {
            return Ok(());
        };
        // Until a new daemon has found the terminal again, only the stored state is known.
        let state = terminal.state();
        let state = state.as_ref().unwrap_or(&self.record.info.state);
        let was_busy =
            self.starting || matches!(state, SessionState::Working | SessionState::NeedsYou);
        self.hub.terminals.end(&self.record.info.id).await?;
        if let Some(mut program) = terminal.program {
            let deadline = Instant::now() + EXIT_LIMIT;
            while !program.processes().is_empty() && Instant::now() < deadline {
                sleep(Duration::from_millis(50)).await;
            }
        }
        let stopped = self.stop_old_processes().await;
        self.agent_stopped(reason)?;
        self.resting = SessionState::Idle;
        self.record.info.detail = None;
        if was_busy {
            self.interrupted(STOPPED);
        }
        stopped
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn terminal(state: &str, kind: Option<&str>, message: &str) -> Terminal {
        Terminal::found(Running {
            address: "t1".to_owned(),
            pid: None,
            status: Some(Status {
                state: state.to_owned(),
                kind: kind.map(str::to_owned),
                message: message.to_owned(),
            }),
            title: String::new(),
            turns: 0,
        })
    }

    #[test]
    fn an_agents_words_become_a_state() {
        let state = |word| terminal(word, None, "").state().unwrap();
        assert_eq!(state("working"), SessionState::Working);
        assert_eq!(state("blocked"), SessionState::NeedsYou);
        for word in ["idle", "done", "added next week"] {
            assert_eq!(state(word), SessionState::Idle);
        }
        let failed = |message: &str| SessionState::Failed {
            message: message.to_owned(),
        };
        assert_eq!(state("error"), failed("The agent reports an error."));
        let error = terminal("error", None, "No credit left");
        assert_eq!(error.state().unwrap(), failed("No credit left"));
    }

    #[test]
    fn the_reason_for_waiting_is_the_agents_own_if_it_has_one() {
        let detail = |state, kind, message| terminal(state, kind, message).detail();
        let claude = detail("blocked", Some("permission"), "approve Bash: touch a");
        assert_eq!(claude.as_deref(), Some("approve Bash: touch a"));
        let codex = detail("blocked", Some("permission"), "");
        assert_eq!(codex.as_deref(), Some("asks for permission"));
        assert_eq!(detail("blocked", None, ""), None);
        assert_eq!(detail("idle", None, "All done"), None);
    }

    #[test]
    fn an_agent_that_has_not_said_anything_is_still_starting() {
        assert_eq!(Terminal::not_found_yet().state(), None);
        let mut silent = terminal("idle", None, "");
        silent.status = None;
        assert_eq!(silent.state(), Some(SessionState::Idle));
    }
}
