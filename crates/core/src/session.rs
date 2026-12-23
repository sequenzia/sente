//! Runs an agent and connects it to its adapter.

use std::collections::VecDeque;
use std::path::PathBuf;
use std::sync::Arc;
use std::time::Duration;

use anyhow::{Context, Result, bail, ensure};
use serde_json::Value;
use tokio::time::timeout;

use crate::adapter::{Adapter, Agent, StartOptions, Step};
use crate::claude::Claude;
use crate::codex::Codex;
use crate::environment::Environment;
use crate::event::{Capabilities, Event, EventKind, QuestionAnswer, Ready};
use crate::process::{AgentProcess, ProcessId, StopReport, StopTimeouts};
use crate::recording::{Direction, Recorder};

/// The adapter for `agent`, without a process. Used to replay recordings.
pub fn adapter(agent: Agent, options: StartOptions) -> Box<dyn Adapter> {
    match agent {
        Agent::Claude => Box::new(Claude::new(options)),
        Agent::Codex => Box::new(Codex::new(options)),
    }
}

/// What `agent` can do, without starting it.
pub fn capabilities(agent: Agent) -> Capabilities {
    match agent {
        Agent::Claude => Claude::CAPABILITIES,
        Agent::Codex => Codex::CAPABILITIES,
    }
}

fn program(agent: Agent) -> &'static str {
    match agent {
        Agent::Claude => "claude",
        Agent::Codex => "codex",
    }
}

/// How long Codex may take to store a session for its terminal.
const PREPARE_LIMIT: Duration = Duration::from_secs(30);

/// What to run in a terminal.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TerminalProgram {
    pub program: PathBuf,
    pub args: Vec<String>,
    /// The agent's own ID of the conversation.
    pub native_id: String,
    /// The conversation can already be resumed, even without a turn.
    pub is_saved: bool,
}

/// Gets a session ready for the agent's own terminal. No other process may have it open.
pub async fn prepare_terminal(
    agent: Agent,
    mut options: StartOptions,
    environment: &Environment,
) -> Result<TerminalProgram> {
    options.for_terminal = true;
    let path = environment.find(program(agent))?;
    let resumes = options.resume.clone();
    match agent {
        Agent::Claude => {
            let claude = Claude::new(options);
            Ok(TerminalProgram {
                program: path,
                args: claude.terminal_args(),
                native_id: claude.session_id().to_owned(),
                is_saved: resumes.is_some(),
            })
        }
        // Its terminal takes most settings only from the stored session.
        Agent::Codex => {
            let mut session = Session::spawn(agent, options, environment, None)?;
            let ready = timeout(PREPARE_LIMIT, session.wait_until_ready())
                .await
                .context("Codex did not get the session ready in time")??;
            let args = session.adapter.terminal_args();
            let report = session.stop().await?;
            ensure!(
                report.remaining.is_empty(),
                "could not stop {}",
                report.remaining.join(", ")
            );
            Ok(TerminalProgram {
                program: path,
                args,
                native_id: ready.native_id,
                is_saved: true,
            })
        }
    }
}

/// What an agent's terminal title says about its task, if anything.
pub fn task_title(agent: Agent, title: &str) -> Option<String> {
    match agent {
        // "✳ Fix the tests", where the first character is animated while Claude works.
        Agent::Claude => {
            let task = title.trim_start_matches(|c: char| !c.is_ascii() && !c.is_alphanumeric());
            let task = task.trim();
            (!task.is_empty() && task != "Claude Code").then(|| task.to_owned())
        }
        // It shows the session's name, which Sente has set itself.
        Agent::Codex => None,
    }
}

/// A chat session with a running agent. Every method is safe to cancel.
pub struct Session {
    process: AgentProcess,
    adapter: Box<dyn Adapter>,
    events: VecDeque<Event>,
    recorder: Option<Recorder>,
}

impl Session {
    /// Starts the agent. It accepts prompts after [`EventKind::Ready`].
    pub fn spawn(
        agent: Agent,
        options: StartOptions,
        environment: &Environment,
        recorder: Option<Recorder>,
    ) -> Result<Self> {
        let login = options.login;
        let mut adapter = adapter(agent, options);
        let mut command = adapter.command(&environment.find(program(agent))?)?;
        environment.apply(&mut command, login);

        let opening = adapter.open();
        let mut session = Self {
            process: AgentProcess::spawn(command)?,
            adapter,
            events: VecDeque::new(),
            recorder,
        };
        session.apply(opening)?;
        Ok(session)
    }

    /// Starts the agent in this program's environment and waits until it accepts prompts.
    pub async fn start(
        agent: Agent,
        options: StartOptions,
        recorder: Option<Recorder>,
    ) -> Result<(Self, Ready)> {
        let mut session = Self::spawn(agent, options, &Environment::inherited(), recorder)?;
        let ready = session.wait_until_ready().await?;
        Ok((session, ready))
    }

    async fn wait_until_ready(&mut self) -> Result<Ready> {
        let mut before_ready = Vec::new();
        while let Some(event) = self.next_event().await {
            match event.kind {
                EventKind::Ready(ref ready) => {
                    let ready = ready.clone();
                    before_ready.extend(self.events.drain(..));
                    self.events.extend(before_ready);
                    return Ok(ready);
                }
                EventKind::Error { message, .. } => bail!("the agent did not start: {message}"),
                _ => before_ready.push(event),
            }
        }
        bail!(
            "the agent exited while starting: {}",
            self.process.stderr_tail().join("\n")
        );
    }

    /// Returns the next event, or `None` once the agent has exited.
    pub async fn next_event(&mut self) -> Option<Event> {
        loop {
            if let Some(event) = self.events.pop_front() {
                return Some(event);
            }
            let line = self.process.next_line().await?;
            if let Some(recorder) = &mut self.recorder {
                recorder.write(Direction::FromAgent, &line);
            }
            let step = self.adapter.receive(Arc::from(line));
            // If the agent is gone, the next read returns `None`.
            self.apply(step).ok();
        }
    }

    pub fn prompt(&mut self, text: &str) -> Result<()> {
        let step = self.adapter.prompt(text)?;
        self.apply(step)
    }

    pub fn interrupt(&mut self) -> Result<()> {
        let step = self.adapter.interrupt();
        self.apply(step)
    }

    pub fn answer_approval(&mut self, request: &str, answer: Value) -> Result<()> {
        let step = self.adapter.answer_approval(request, answer)?;
        self.apply(step)
    }

    pub fn answer_questions(&mut self, request: &str, answers: &[QuestionAnswer]) -> Result<()> {
        let step = self.adapter.answer_questions(request, answers)?;
        self.apply(step)
    }

    /// The commands currently running under the agent.
    pub fn running_children(&mut self) -> Vec<String> {
        self.process.running_children()
    }

    /// The agent and everything running under it.
    pub fn processes(&mut self) -> Vec<ProcessId> {
        self.process.processes()
    }

    pub fn stderr_tail(&self) -> Vec<String> {
        self.process.stderr_tail()
    }

    /// Stops the agent and everything it started. Interrupt a running turn first.
    pub async fn stop(mut self) -> Result<StopReport> {
        self.process.stop(StopTimeouts::default()).await
    }

    fn apply(&mut self, step: Step) -> Result<()> {
        self.events.extend(step.events);
        for line in step.send {
            if let Some(recorder) = &mut self.recorder {
                recorder.write(Direction::ToAgent, &line);
            }
            self.process.send_line(line)?;
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_terminal_title_is_used_only_if_it_names_the_task() {
        let title = |text| task_title(Agent::Claude, text);
        assert_eq!(title("✳ Fix the tests").as_deref(), Some("Fix the tests"));
        assert_eq!(title("⠂ Fix the tests").as_deref(), Some("Fix the tests"));
        assert_eq!(title("Übersetzen").as_deref(), Some("Übersetzen"));
        for nothing in ["", "✳", "✳ ", "Claude Code", "✳ Claude Code"] {
            assert_eq!(title(nothing), None, "{nothing:?}");
        }
        assert_eq!(task_title(Agent::Codex, "sente | repo"), None);
    }
}
