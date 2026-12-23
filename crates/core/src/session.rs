//! Runs an agent and connects it to its adapter.

use std::collections::VecDeque;
use std::sync::Arc;

use anyhow::{Result, bail};
use serde_json::Value;

use crate::claude::Claude;
use crate::codex::Codex;
use crate::environment;
use crate::event::{Capabilities, Event, EventKind, QuestionAnswer, Ready};
use crate::process::{AgentProcess, StopReport, StopTimeouts};
use crate::protocol::{Agent, Protocol, StartOptions, Step};
use crate::recording::{Direction, Recorder};

/// The adapter for `agent`, without a process. Used to replay recordings.
pub fn protocol(agent: Agent, options: StartOptions) -> Box<dyn Protocol> {
    match agent {
        Agent::Claude => Box::new(Claude::new(options)),
        Agent::Codex => Box::new(Codex::new(options)),
    }
}

/// A chat session with a running agent. Every method is safe to cancel.
pub struct Session {
    process: AgentProcess,
    protocol: Box<dyn Protocol>,
    events: VecDeque<Event>,
    recorder: Option<Recorder>,
}

impl Session {
    /// Starts the agent and waits until it accepts prompts.
    pub async fn start(
        agent: Agent,
        options: StartOptions,
        recorder: Option<Recorder>,
    ) -> Result<(Self, Ready)> {
        let login = options.login;
        let mut protocol = protocol(agent, options);
        let mut command = protocol.command()?;
        environment::clean(&mut command, login);

        let opening = protocol.open();
        let mut session = Self {
            process: AgentProcess::spawn(command)?,
            protocol,
            events: VecDeque::new(),
            recorder,
        };
        session.apply(opening)?;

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

    pub fn capabilities(&self) -> Capabilities {
        self.protocol.capabilities()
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
            let step = self.protocol.receive(Arc::from(line));
            // If the agent is gone, the next read returns `None`.
            self.apply(step).ok();
        }
    }

    pub fn prompt(&mut self, text: &str) -> Result<()> {
        let step = self.protocol.prompt(text)?;
        self.apply(step)
    }

    pub fn interrupt(&mut self) -> Result<()> {
        let step = self.protocol.interrupt();
        self.apply(step)
    }

    pub fn answer_approval(&mut self, request: &str, answer: Value) -> Result<()> {
        let step = self.protocol.answer_approval(request, answer)?;
        self.apply(step)
    }

    pub fn answer_questions(&mut self, request: &str, answers: &[QuestionAnswer]) -> Result<()> {
        let step = self.protocol.answer_questions(request, answers)?;
        self.apply(step)
    }

    /// The commands currently running under the agent.
    pub fn running_children(&mut self) -> Vec<String> {
        self.process.running_children()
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
