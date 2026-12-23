mod chat;
mod probe;
mod turn;
mod workspace;

use std::path::PathBuf;
use std::process::ExitCode;

use anyhow::Result;
use clap::{Parser, Subcommand, ValueEnum};
use sente_core::protocol::{Agent, Mode};

/// Drives coding agents from the command line.
#[derive(Parser)]
struct Cli {
    #[command(subcommand)]
    command: Command,
}

#[derive(Subcommand)]
enum Command {
    /// Check the connection to an agent. Runs real turns, which use your plan.
    Probe {
        agent: AgentName,
        /// Run only these checks, such as `3,4`.
        #[arg(long, value_delimiter = ',')]
        only: Vec<usize>,
        /// Save each session in this folder, without account details.
        #[arg(long)]
        record: Option<PathBuf>,
        #[arg(long)]
        model: Option<String>,
    },
    /// Talk to an agent.
    Chat {
        agent: AgentName,
        #[arg(long, value_enum, default_value = "auto")]
        mode: ModeName,
        /// The folder the agent works in.
        #[arg(long, default_value = ".")]
        cwd: PathBuf,
        #[arg(long)]
        model: Option<String>,
        /// Continue the session with this ID.
        #[arg(long)]
        resume: Option<String>,
    },
}

#[derive(Clone, Copy, ValueEnum)]
enum AgentName {
    Claude,
    Codex,
}

impl From<AgentName> for Agent {
    fn from(name: AgentName) -> Self {
        match name {
            AgentName::Claude => Agent::Claude,
            AgentName::Codex => Agent::Codex,
        }
    }
}

#[derive(Clone, Copy, ValueEnum)]
enum ModeName {
    /// The agent's own reviewer decides about risky actions.
    Auto,
    /// You decide about risky actions.
    Ask,
    /// Plan without making changes.
    Plan,
}

impl From<ModeName> for Mode {
    fn from(name: ModeName) -> Self {
        match name {
            ModeName::Auto => Mode::Auto,
            ModeName::Ask => Mode::Ask,
            ModeName::Plan => Mode::Plan,
        }
    }
}

#[tokio::main]
async fn main() -> Result<ExitCode> {
    match Cli::parse().command {
        Command::Probe {
            agent,
            only,
            record,
            model,
        } => probe::run(agent.into(), model, &only, record).await,
        Command::Chat {
            agent,
            mode,
            cwd,
            model,
            resume,
        } => {
            chat::run(
                agent.into(),
                mode.into(),
                cwd.canonicalize()?,
                model,
                resume,
            )
            .await?;
            Ok(ExitCode::SUCCESS)
        }
    }
}
