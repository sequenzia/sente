//! Runs an agent and connects it to its adapter.

use std::collections::VecDeque;
use std::sync::Arc;

use anyhow::{Result, bail};
use serde_json::Value;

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
        let program = match agent {
            Agent::Claude => "claude",
            Agent::Codex => "codex",
        };
        let mut command = adapter.command(&environment.find(program)?)?;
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
        let mut before_ready = Vec::new();
        while let Some(event) = session.next_event().await {
            match event.kind {
                EventKind::Ready(ref ready) => {
                    let ready = ready.clone();
                    before_ready.extend(session.events.drain(..));
                    session.events.extend(before_ready);
                    return Ok((session, ready));
                }
                EventKind::Error { message, .. } => bail!("the agent did not start: {message}"),
                _ => before_ready.push(event),
            }
        }
        bail!(
            "the agent exited while starting: {}",
            session.process.stderr_tail().join("\n")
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
