mod changes;
mod chat;
mod keys;
mod probe;
mod run;
mod sessions;
mod terminal;
mod turn;
mod workspace;

use std::path::PathBuf;
use std::process::ExitCode;

use anyhow::{Result, bail};
use clap::{Args, Parser, Subcommand, ValueEnum};
use sente_core::adapter::{Agent, Mode};
use sente_core::api::{
    ActsFor, ErrorCode, Interface, NewSession, Place, Reply, Request, Sender, SessionInfo,
    SessionState, Workspace,
};
use sente_daemon::Settings;
use sente_daemon::client::Client;
use sente_daemon::location::Location;
use tokio::io::{AsyncBufReadExt, BufReader};

use crate::changes::PullRequestOptions;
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
        #[command(flatten)]
        options: SessionOptions,
        /// Use the agent's own terminal instead of a chat.
        #[arg(long)]
        terminal: bool,
    },
    /// Send one prompt, wait for the agent, and print the result as JSON.
    ///
    /// The exit code is 0 if the agent finished, 1 if something failed, 3 if the agent needs an
    /// answer, and 4 if the plan's usage limit is reached. Sente never answers by itself. Ending
    /// this command does not stop the agent.
    Run {
        /// `claude` or `codex` for a new session, or the start of a session's ID to continue it.
        target: String,
        /// Use `-` to read it from stdin.
        prompt: String,
        #[command(flatten)]
        options: SessionOptions,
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
    /// List what a session changed.
    Changes {
        session: String,
        /// Show the changes in this file instead.
        file: Option<String>,
    },
    /// Commit a session's changed files, with your own Git settings and hooks.
    Commit {
        session: String,
        /// The session's title if missing.
        #[arg(long, short)]
        message: Option<String>,
        /// Do not commit this file. Can be used several times.
        #[arg(long)]
        leave_out: Vec<String>,
    },
    /// Push a session's branch, but never the default branch.
    Push { session: String },
    /// Show the pull request for a session's branch, and open it if you say yes. Needs `gh`.
    #[command(visible_alias = "pr")]
    PullRequest {
        session: String,
        /// If missing, the title of its only commit, or the session's title.
        #[arg(long, short)]
        title: Option<String>,
        /// The titles of its commits if missing.
        #[arg(long, short)]
        body: Option<String>,
        #[arg(long)]
        draft: bool,
        /// Open it without asking.
        #[arg(long, short)]
        yes: bool,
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

/// How a new session starts.
#[derive(Args, Default, PartialEq)]
struct SessionOptions {
    /// [default: auto]
    #[arg(long, value_enum)]
    mode: Option<ModeName>,
    /// The folder the agent works in. [default: this one]
    #[arg(long)]
    cwd: Option<PathBuf>,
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
}

impl SessionOptions {
    fn new_session(self, agent: AgentName) -> Result<NewSession> {
        let folder = self.cwd.unwrap_or_else(|| ".".into()).canonicalize()?;
        Ok(NewSession {
            agent: agent.into(),
            mode: self.mode.unwrap_or(ModeName::Auto).into(),
            model: self.model,
            effort: self.effort,
            folder: Place::local(folder),
            workspace: match self.worktree {
                Some(name) => Workspace::NewWorktree { name: Some(name) },
                None if self.here => Workspace::Folder,
                None => Workspace::Automatic,
            },
            terminal: None,
        })
    }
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

#[derive(Clone, Copy, PartialEq, ValueEnum)]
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
            options,
            terminal,
        } => {
            let new = options.new_session(agent)?;
            if terminal {
                start_terminal(new).await?;
            } else {
                chat::start(connect().await?, new).await?;
            }
        }
        Command::Run {
            target,
            prompt,
            options,
        } => {
            let prompt = run::read_prompt(prompt).await?;
            let mut client = connect().await?;
            let session = match AgentName::from_str(&target, false) {
                Ok(agent) => start_session(&mut client, options.new_session(agent)?).await?,
                Err(_) if options == SessionOptions::default() => {
                    sessions::find(&mut client, &target).await?
                }
                Err(_) => bail!("Only a new session has options. This one keeps its own."),
            };
            return run::run(client, &session, prompt).await;
        }
        Command::Changes { session, file } => {
            let mut client = connect().await?;
            let session = sessions::find(&mut client, &session).await?;
            match file {
                Some(file) => changes::show_file(&mut client, &session, file).await?,
                None => changes::show(&mut client, &session).await?,
            }
        }
        Command::Commit {
            session,
            message,
            leave_out,
        } => {
            let mut client = connect().await?;
            let session = sessions::find(&mut client, &session).await?;
            changes::commit(&mut client, &session, message, &leave_out).await?;
        }
        Command::Push { session } => {
            let mut client = connect().await?;
            let session = sessions::find(&mut client, &session).await?;
            changes::push(&mut client, &session).await?;
        }
        Command::PullRequest {
            session,
            title,
            body,
            draft,
            yes,
        } => {
            let mut client = connect().await?;
            let session = sessions::find(&mut client, &session).await?;
            let options = PullRequestOptions {
                title,
                body,
                draft,
                yes,
            };
            changes::open_pull_request(&mut client, &session, options).await?;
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
    let info = start_session(&mut client, new).await?;
    terminal::show(client, connect().await?, &info.id, console).await
}

async fn start_session(client: &mut Client, new: NewSession) -> Result<SessionInfo> {
    match client.request(Request::StartSession(new)).await? {
        Ok(Reply::Session(info)) => Ok(*info),
        Ok(_) => bail!("unexpected answer from the daemon"),
        Err(error) if error.code == ErrorCode::NotTrusted => {
            bail!(
                "{} Start a session there with `sente chat` to do that.",
                error.message
            )
        }
        Err(error) => bail!(error.message),
    }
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
