//! Runs one turn and collects what happened.

use std::time::Duration;

use anyhow::{Context, Result, bail};
use sente_core::event::{Event, EventKind, ToolOutcome, TurnOutcome};
use sente_core::session::Session;
use tokio::time::timeout;

const TURN_LIMIT: Duration = Duration::from_secs(120);

pub struct Turn {
    pub events: Vec<Event>,
    pub outcome: TurnOutcome,
}

impl Turn {
    /// Sends `prompt` and passes every event to `handle` until the turn ends.
    pub async fn run(
        session: &mut Session,
        prompt: &str,
        mut handle: impl FnMut(&mut Session, &EventKind) -> Result<()>,
    ) -> Result<Self> {
        session.prompt(prompt)?;
        let mut events = Vec::new();
        let finish = async {
            while let Some(event) = session.next_event().await {
                handle(session, &event.kind)?;
                let outcome = match &event.kind {
                    EventKind::TurnEnded(outcome) => Some(outcome.clone()),
                    _ => None,
                };
                events.push(event);
                if let Some(outcome) = outcome {
                    return Ok(outcome);
                }
            }
            bail!(
                "the agent exited during a turn: {}",
                session.stderr_tail().join("\n")
            );
        };
        let outcome = timeout(TURN_LIMIT, finish)
            .await
            .context("the turn took too long")??;
        Ok(Self { events, outcome })
    }

    /// Runs a turn that needs no answers from us.
    pub async fn simple(session: &mut Session, prompt: &str) -> Result<Self> {
        Self::run(session, prompt, |_, _| Ok(())).await
    }

    pub fn text(&self) -> String {
        let texts: Vec<_> = self
            .events
            .iter()
            .filter_map(|event| match &event.kind {
                EventKind::Text { text, .. } => Some(text.as_str()),
                _ => None,
            })
            .collect();
        texts.join("\n")
    }

    pub fn tool_outcomes(&self) -> Vec<ToolOutcome> {
        self.events
            .iter()
            .filter_map(|event| match event.kind {
                EventKind::ToolFinished { outcome, .. } => Some(outcome),
                _ => None,
            })
            .collect()
    }
}
