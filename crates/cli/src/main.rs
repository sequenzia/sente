mod chat;
mod keys;
mod probe;
mod sessions;
mod terminal;
mod turn;
mod workspace;

use std::path::PathBuf;
use std::process::ExitCode;

use anyhow::{Result, bail};
use clap::{Parser, Subcommand, ValueEnum};
use sente_core::adapter::{Agent, Mode};
use sente_core::api::{
    ActsFor, ErrorCode, Interface, NewSession, Place, Reply, Request, Sender, SessionState,
    Workspace,
};
use sente_daemon::Settings;
use sente_daemon::client::Client;
use sente_daemon::location::Location;
use tokio::io::{AsyncBufReadExt, BufReader};

use crate::terminal::Console;

/// Drives coding agents from the command line.
#[derive(Parser)]
struct Cli {
    #[command(subcommand)]
    command: Command,
}

#[derive(Subcommand)]
enum Command {
    /// Check the connection to an agent, which runs real turns that use your plan. Or check the
    /// installed herdr-core, which runs none.
    Probe {
        what: ProbeName,
        /// Run only these checks, such as `3,4`.
        #[arg(long, value_delimiter = ',')]
        only: Vec<usize>,
        /// Save each session with the agent in this folder, without account details.
        #[arg(long)]
        record: Option<PathBuf>,
        /// Use this model instead of the agent's smallest one.
        #[arg(long)]
        model: Option<String>,
    },
    /// Start a session and talk to its agent.
    Chat {
        agent: AgentName,
        #[arg(long, value_enum, default_value = "auto")]
        mode: ModeName,
        /// The folder the agent works in.
        #[arg(long, default_value = ".")]
        cwd: PathBuf,
        #[arg(long)]
        model: Option<String>,
        #[arg(long)]
        effort: Option<String>,
        /// Work in a new worktree with this name. Without this or --here, that happens only if
        /// another session is active in the folder.
        #[arg(long)]
        worktree: Option<String>,
        /// Work in the folder itself, even if another session is active there.
        #[arg(long, conflicts_with = "worktree")]
        here: bool,
        /// Use the agent's own terminal instead of a chat.
        #[arg(long)]
        terminal: bool,
    },
    /// List every session.
    Ls,
    /// Open a session, given the start of its ID. Several terminals can have the same one open.
    Open { session: String },
    /// Continue a chat in the agent's own terminal. It cannot become a chat again.
    Move {
        session: String,
        /// Also when this ends a turn or a command that is still running.
        #[arg(long)]
        stop_work: bool,
    },
    /// Stop a session's agent. The next prompt continues the conversation.
    Stop { session: String },
    /// Remove a session's worktree and keep its branch.
    RemoveWorktree {
        session: String,
        /// Also delete changes that are not committed.
        #[arg(long)]
        discard_changes: bool,
    },
    /// Control the background program that owns every session.
    Daemon {
        #[command(subcommand)]
        command: DaemonCommand,
    },
}

#[derive(Subcommand)]
enum DaemonCommand {
    /// Run the daemon here. Other commands start it by themselves when needed.
    Run,
    /// Stop every agent and the daemon.
    Stop {
        /// Also when an agent is still working.
        #[arg(long)]
        force: bool,
    },
}

#[derive(Clone, Copy, ValueEnum)]
enum ProbeName {
    Claude,
    Codex,
    Terminals,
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
            what,
            only,
            record,
            model,
        } => {
            let agent = match what {
                ProbeName::Claude => Agent::Claude,
                ProbeName::Codex => Agent::Codex,
                ProbeName::Terminals => return probe::terminals(&only).await,
            };
            return probe::run(agent, model, &only, record).await;
        }
        Command::Chat {
            agent,
            mode,
            cwd,
            model,
            effort,
            worktree,
            here,
            terminal,
        } => {
            let new = NewSession {
                agent: agent.into(),
                mode: mode.into(),
                model,
                effort,
                folder: Place::local(cwd.canonicalize()?),
                workspace: match worktree {
                    Some(name) => Workspace::NewWorktree { name: Some(name) },
                    None if here => Workspace::Folder,
                    None => Workspace::Automatic,
                },
                terminal: None,
            };
            if terminal {
                start_terminal(new).await?;
            } else {
                chat::start(connect().await?, new).await?;
            }
        }
        Command::Ls => sessions::print(sessions::overview(&mut connect().await?).await?),
        Command::Open { session } => {
            let mut client = connect().await?;
            let info = sessions::find(&mut client, &session).await?;
            match info.interface {
                Interface::Chat => chat::join(client, info).await?,
                Interface::Terminal => {
                    let console = Console::open().await?;
                    if !info.agent_running && info.state != SessionState::Starting {
                        let start = Request::StartTerminal {
                            session: info.id.clone(),
                            screen: console.screen()?,
                        };
                        send(&mut client, start).await?;
                    }
                    terminal::show(client, connect().await?, &info.id, console).await?;
                }
            }
        }
        Command::Move { session, stop_work } => {
            let mut client = connect().await?;
            let session = sessions::find(&mut client, &session).await?.id;
            let console = Console::open().await?;
            let request = Request::MoveToTerminal {
                session: session.clone(),
                screen: console.screen()?,
                stop_work,
            };
            match client.request(request).await? {
                Ok(_) => {}
                Err(error) if error.code == ErrorCode::TurnRunning => {
                    bail!("{} To do it anyway, add --stop-work.", error.message)
                }
                Err(error) => bail!(error.message),
            }
            terminal::show(client, connect().await?, &session, console).await?;
        }
        Command::Stop { session } => {
            let mut client = connect().await?;
            let session = sessions::find(&mut client, &session).await?.id;
            send(&mut client, Request::StopAgent { session }).await?;
        }
        Command::RemoveWorktree {
            session,
            discard_changes,
        } => {
            let mut client = connect().await?;
            let session = sessions::find(&mut client, &session).await?.id;
            let request = Request::RemoveWorktree {
                session,
                discard_changes,
            };
            send(&mut client, request).await?;
        }
        Command::Daemon {
            command: DaemonCommand::Run,
        } => sente_daemon::run(&Location::of_user()?, Settings::default()).await?,
        Command::Daemon {
            command: DaemonCommand::Stop { force },
        } => match Client::connect(&Location::of_user()?, &sender()).await? {
            Some((mut client, _)) => {
                let shutdown = Request::Shutdown {
                    force,
                    keep_terminals: false,
                };
                send(&mut client, shutdown).await?;
            }
            None => println!("The daemon is not running."),
        },
    }
    Ok(ExitCode::SUCCESS)
}

async fn start_terminal(mut new: NewSession) -> Result<()> {
    let mut client = connect().await?;
    let mut input = BufReader::new(tokio::io::stdin()).lines();
    if !chat::is_trusted(&mut client, &new.folder, &mut input).await? {
        return Ok(());
    }
    let console = Console::open().await?;
    new.terminal = Some(console.screen()?);
    let info = match client.request(Request::StartSession(new)).await? {
        Ok(Reply::Session(info)) => info,
        Ok(_) => bail!("unexpected answer from the daemon"),
        Err(error) => bail!(error.message),
    };
    terminal::show(client, connect().await?, &info.id, console).await
}

async fn connect() -> Result<Client> {
    let program = std::env::current_exe()?;
    Client::connect_or_start(&Location::of_user()?, &sender(), &program).await
}

fn sender() -> Sender {
    Sender {
        client: "cli".to_owned(),
        acts_for: ActsFor::Person,
    }
}

async fn send(client: &mut Client, request: Request) -> Result<()> {
    match client.request(request).await? {
        Ok(_) => Ok(()),
        Err(error) => bail!(error.message),
    }
}
