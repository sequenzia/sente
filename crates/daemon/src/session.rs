//! One task per session. It owns the agent, everything the agent is waiting for, and the clients
//! that have the session open.

mod terminal;

use std::sync::Arc;
use std::time::Duration;

use anyhow::{Context, Result, ensure};
use sente_core::adapter::StartOptions;
use sente_core::api::{
    AgentModels, AgentUsage, ApiError, DaemonMessage, Entry, ErrorCode, Interface, NewPullRequest,
    OpenRequest, Reply, Screen, Sender, SessionEvent, SessionState, StopReason,
};
use sente_core::environment::Login;
use sente_core::event::{Event, EventKind, PlanUsage, QuestionAnswer, ToolOutcome, TurnOutcome};
use sente_core::process::{StopTimeouts, stop_leftovers};
use sente_core::session::Session as Agent;
use tokio::sync::{Mutex, mpsc, oneshot};
use tokio::time::{Instant, interval, timeout_at};

use self::terminal::Terminal;
use crate::folders::Git;
use crate::herdr::Update;
use crate::hub::{Hub, check_worktree, is_busy};
use crate::now;
use crate::server::{Answer, Client};
use crate::storage::Record;

const TITLE_LENGTH: usize = 80;

const STOPPED: &str = "The turn was stopped";

/// How long an interrupted turn may take to end before its agent is stopped.
const INTERRUPT_LIMIT: Duration = Duration::from_secs(3);

pub enum Message {
    /// Something a client asked for.
    Request {
        action: Action,
        from: Sender,
        client: Client,
        answer: Answer,
    },
    ClientGone(u64),
    /// Something happened in the session's terminal.
    Terminal(Update),
    /// The daemon is ending. Answered once the agent is gone.
    End {
        keep_terminal: bool,
        done: oneshot::Sender<()>,
    },
}

pub enum Action {
    Open {
        after: u64,
    },
    Close,
    Prompt(String),
    Interrupt,
    ChooseOption {
        request: String,
        option: usize,
    },
    AnswerQuestions {
        request: String,
        answers: Vec<QuestionAnswer>,
    },
    StopAgent,
    RemoveWorktree {
        discard_changes: bool,
    },
    MoveToTerminal {
        screen: Screen,
        stop_work: bool,
    },
    StartTerminal {
        screen: Screen,
    },
    Publish(Step),
}

/// One step from changed files to a pull request.
pub enum Step {
    Commit(Commit),
    Push,
    OpenPullRequest(NewPullRequest),
}

pub struct Commit {
    pub snapshot: String,
    pub message: String,
    pub paths: Vec<String>,
}

impl Action {
    /// In a terminal, the user does this directly.
    fn is_for_chats(&self) -> bool {
        matches!(
            self,
            Self::Prompt(_)
                | Self::Interrupt
                | Self::ChooseOption { .. }
                | Self::AnswerQuestions { .. }
        )
    }
}

/// Where a session comes from when its task starts.
pub enum Origin {
    /// With the first screen and who asked for it, if the agent runs in its own terminal.
    New(Option<(Screen, Sender)>),
    Stored,
    /// The previous daemon may have left the agent running in its terminal.
    InTerminal,
    /// The previous daemon ended without stopping the agent.
    Crashed,
}

pub struct SessionTask {
    hub: Arc<Hub>,
    record: Record,
    /// What the database and the watching clients have.
    published: Record,
    agent: Option<Agent>,
    /// Instead of `agent`, if it runs in its own terminal.
    terminal: Option<Terminal>,
    /// The agent's own ID of the conversation, from when it is ready.
    ready_id: Option<String>,
    /// The agent is being started and does not accept prompts yet.
    starting: bool,
    turn_running: bool,
    /// The state when nothing is running or waiting.
    resting: SessionState,
    /// Sent as soon as the agent is ready.
    queued: Option<String>,
    /// Replies and tool output that are still arriving, joined into one event each.
    unfinished: Vec<EventKind>,
    clients: Vec<Client>,
    usage: Option<PlanUsage>,
    idle_since: Instant,
    /// Held during each [`Step`], so that asking twice does it once.
    publishing: Arc<Mutex<()>>,
    /// Held during a commit, so that no turn changes the files.
    committing: Arc<Mutex<()>>,
}

impl SessionTask {
    pub fn new(hub: Arc<Hub>, record: Record) -> Self {
        Self {
            hub,
            published: record.clone(),
            resting: record.info.state.clone(),
            record,
            agent: None,
            terminal: None,
            ready_id: None,
            starting: false,
            turn_running: false,
            queued: None,
            unfinished: Vec::new(),
            clients: Vec::new(),
            usage: None,
            idle_since: Instant::now(),
            publishing: Arc::default(),
            committing: Arc::default(),
        }
    }

    pub async fn run(mut self, mut messages: mpsc::UnboundedReceiver<Message>, origin: Origin) {
        let started = match origin {
            Origin::New(None) => self.start().await,
            Origin::New(Some((screen, from))) => self.start_terminal(screen, from).await,
            Origin::Stored => Ok(()),
            Origin::InTerminal => {
                self.terminal = Some(Terminal::not_found_yet());
                Ok(())
            }
            Origin::Crashed => self.recover().await,
        };
        if let Err(error) = started {
            self.fail(&error).await;
        }
        self.publish();

        let mut check = interval(self.hub.settings.check_every);
        let mut check_terminal = interval(self.hub.settings.check_every);
        loop {
            let result = tokio::select! {
                message = messages.recv() => match message {
                    Some(Message::Request { action, from, client, answer }) => {
                        self.act(action, from, client, answer).await;
                        Ok(())
                    }
                    Some(Message::ClientGone(id)) => {
                        self.clients.retain(|client| client.id() != id);
                        Ok(())
                    }
                    Some(Message::Terminal(update)) => self.receive_update(update).await,
                    Some(Message::End { keep_terminal, done }) => {
                        if keep_terminal && self.terminal.is_some() {
                            done.send(()).ok();
                            return;
                        }
                        if let Err(error) = self.stop(StopReason::Asked).await {
                            self.fail(&error).await;
                        }
                        self.publish();
                        done.send(()).ok();
                        return;
                    }
                    None => return,
                },
                event = next_event(&mut self.agent) => match event {
                    Some(event) => self.receive(event).await,
                    None => self.agent_exited().await,
                },
                _ = check_terminal.tick(), if self.terminal.is_some() => {
                    self.check_terminal();
                    Ok(())
                }
                _ = check.tick(), if self.agent.is_some() => self.check().await,
            };
            if let Err(error) = result {
                self.fail(&error).await;
            }
            self.publish();
        }
    }

    /// Cleans up after a daemon that ended without stopping its agents.
    async fn recover(&mut self) -> Result<()> {
        self.stop_old_processes().await?;
        self.agent_stopped(StopReason::DaemonLost)
    }

    /// Two processes must never write to one conversation, so this comes before starting one.
    async fn stop_old_processes(&mut self) -> Result<()> {
        let left = stop_leftovers(&self.record.processes, StopTimeouts::default()).await;
        ensure!(
            left.is_empty(),
            "the previous agent is still running and could not be stopped: {}",
            left.join(", ")
        );
        self.record.processes.clear();
        Ok(())
    }

    fn options(&self) -> StartOptions {
        let info = &self.record.info;
        StartOptions {
            cwd: info.folder.path.clone(),
            project: info.project.path.clone(),
            mode: info.mode,
            login: Login::SubscriptionOnly,
            model: info.model.clone(),
            effort: info.effort.clone(),
            resume: self.record.native_id.clone(),
            for_terminal: false,
            extra_args: Vec::new(),
        }
    }

    async fn start(&mut self) -> Result<()> {
        self.starting = true;
        self.publish();
        self.stop_old_processes().await?;
        let environment = self.hub.environment().await?;
        let agent = self.record.info.agent;
        let mut agent = Agent::spawn(agent, self.options(), environment, None)?;
        // Stored before anything else happens, so that a crash can never lose track of the agent.
        self.record.processes = agent.processes();
        self.agent = Some(agent);
        self.publish();
        Ok(())
    }

    async fn act(&mut self, action: Action, from: Sender, client: Client, answer: Answer) {
        if self.record.info.interface == Interface::Terminal && action.is_for_chats() {
            let message = "This session runs in its own terminal.";
            return answer.send(Err(ApiError::new(ErrorCode::Failed, message)));
        }
        let result = match action {
            Action::Open { after } => {
                self.open(after, client, answer);
                return;
            }
            Action::Publish(step) => {
                self.start_publishing(step, answer);
                return;
            }
            Action::Close => {
                self.clients.retain(|open| open.id() != client.id());
                Ok(())
            }
            Action::Prompt(text) => self.prompt(text, from).await,
            Action::Interrupt => self.interrupt(from),
            Action::ChooseOption { request, option } => self.choose(&request, option, from),
            Action::AnswerQuestions { request, answers } => {
                self.answer_questions(&request, &answers, from)
            }
            Action::StopAgent => self.stop(StopReason::Asked).await.map_err(ApiError::from),
            Action::RemoveWorktree { discard_changes } => {
                self.remove_worktree(discard_changes).await
            }
            Action::MoveToTerminal { screen, stop_work } => {
                self.move_to_terminal(screen, stop_work, from).await
            }
            Action::StartTerminal { screen } => self.start_terminal_again(screen, from).await,
        };
        // Others should see the result of a request no later than the one who asked.
        self.publish();
        answer.send(result.map(|()| Reply::Done));
    }

    fn open(&mut self, after: u64, client: Client, answer: Answer) {
        let mut events = match self.hub.storage.events_after(&self.record.info.id, after) {
            Ok(events) => events,
            Err(error) => return answer.send(Err(error.into())),
        };
        events.extend(self.unfinished.iter().cloned().map(live));
        answer.send(Ok(Reply::Done));
        client.send(DaemonMessage::Events {
            session: self.record.info.id.clone(),
            events,
        });
        self.clients.retain(|open| open.id() != client.id());
        self.clients.push(client);
    }

    /// Hooks and servers can take a while, so this does not wait for the result.
    fn start_publishing(&self, step: Step, answer: Answer) {
        let is_commit = matches!(step, Step::Commit(_));
        if is_commit && (self.is_starting_turn() || is_busy(&self.record.info)) {
            let message = "The agent is still working. Commit its changes when it is done.";
            return answer.send(Err(ApiError::new(ErrorCode::TurnRunning, message)));
        }
        let Ok(publishing) = Arc::clone(&self.publishing).try_lock_owned() else {
            let message = "The previous step for this session is not finished yet.";
            return answer.send(Err(ApiError::new(ErrorCode::Failed, message)));
        };
        let committing = is_commit.then(|| Arc::clone(&self.committing).try_lock_owned());
        let hub = Arc::clone(&self.hub);
        let id = self.record.info.id.clone();
        tokio::spawn(async move {
            let result = hub.publish(&id, step).await;
            drop((publishing, committing));
            answer.send(result);
        });
    }

    fn is_starting_turn(&self) -> bool {
        self.turn_running || self.queued.is_some()
    }

    fn check_not_committing(&self) -> Result<(), ApiError> {
        if self.committing.try_lock().is_ok() {
            return Ok(());
        }
        let message = "Sente is committing this session's changes. Try again in a moment.";
        Err(ApiError::new(ErrorCode::Failed, message))
    }

    async fn prompt(&mut self, text: String, from: Sender) -> Result<(), ApiError> {
        if self.is_starting_turn() {
            return Err(ApiError::new(
                ErrorCode::TurnRunning,
                "The agent is still working on the previous prompt.",
            ));
        }
        self.check_not_committing()?;
        check_worktree(&self.record.info)?;
        if self.agent.is_none()
            && let Err(error) = self.start().await
        {
            self.fail(&error).await;
            return Err(error.into());
        }
        match &mut self.agent {
            Some(agent) if !self.starting => {
                agent.prompt(&text)?;
                self.turn_running = true;
            }
            _ => self.queued = Some(text.clone()),
        }
        if self.record.info.title.is_none() {
            self.record.info.title = Some(title(&text));
        }
        self.record.info.detail = None;
        self.log(Entry::Prompt { text, from }, None)?;
        Ok(())
    }

    fn interrupt(&mut self, from: Sender) -> Result<(), ApiError> {
        if self.queued.take().is_some() {
            self.interrupted(STOPPED);
        } else if self.turn_running
            && let Some(agent) = &mut self.agent
        {
            agent.interrupt()?;
        } else {
            return Ok(());
        }
        self.log(Entry::InterruptAsked { from }, None)?;
        Ok(())
    }

    fn choose(&mut self, request: &str, option: usize, from: Sender) -> Result<(), ApiError> {
        let position = self.pending_position(request)?;
        let OpenRequest::Approval(approval) = &self.record.info.waiting[position] else {
            return Err(ApiError::new(ErrorCode::Failed, "This is not an approval."));
        };
        let option = approval
            .options
            .get(option)
            .context("this approval has no such option")?;
        let label = option.label.clone();
        let agent = self.agent.as_mut().context("the agent is not running")?;
        agent.answer_approval(request, option.answer.clone())?;
        self.record.info.waiting.remove(position);
        let request = request.to_owned();
        let entry = Entry::OptionChosen {
            request,
            label,
            from,
        };
        self.log(entry, None)?;
        Ok(())
    }

    fn answer_questions(
        &mut self,
        request: &str,
        answers: &[QuestionAnswer],
        from: Sender,
    ) -> Result<(), ApiError> {
        let position = self.pending_position(request)?;
        let OpenRequest::Questions { questions, .. } = &self.record.info.waiting[position] else {
            return Err(ApiError::new(ErrorCode::Failed, "This is not a question."));
        };
        let is_secret = |answer: &QuestionAnswer| {
            questions
                .iter()
                .any(|question| question.id == answer.question && question.secret)
        };
        let shown = answers
            .iter()
            .filter(|answer| !is_secret(answer))
            .cloned()
            .collect();
        let agent = self.agent.as_mut().context("the agent is not running")?;
        agent.answer_questions(request, answers)?;
        self.record.info.waiting.remove(position);
        let request = request.to_owned();
        let entry = Entry::QuestionsAnswered {
            request,
            answers: shown,
            from,
        };
        self.log(entry, None)?;
        Ok(())
    }

    fn pending_position(&self, request: &str) -> Result<usize, ApiError> {
        self.record
            .info
            .waiting
            .iter()
            .position(|open| open.request() == request)
            .ok_or_else(|| {
                ApiError::new(
                    ErrorCode::AlreadyResolved,
                    "This was already answered, or the agent no longer needs an answer.",
                )
            })
    }

    async fn remove_worktree(&mut self, discard_changes: bool) -> Result<(), ApiError> {
        let is_busy = self.terminal.is_some() && is_busy(&self.record.info);
        if self.turn_running || self.starting || is_busy {
            return Err(ApiError::new(
                ErrorCode::TurnRunning,
                "The agent is still working in this worktree.",
            ));
        }
        self.check_not_committing()?;
        let worktree = self.record.info.worktree.as_ref();
        if worktree
            .context("this session has no worktree of its own")?
            .removed
        {
            return Ok(());
        }
        let hub = Arc::clone(&self.hub);
        let git = Git(hub.environment().await?);
        if !discard_changes {
            git.check_committed(&self.record.root).await?;
        }
        self.stop(StopReason::Asked).await?;
        git.remove_worktree(
            &self.record.info.project.path,
            &self.record.root,
            discard_changes,
        )
        .await?;
        if let Some(worktree) = &mut self.record.info.worktree {
            worktree.removed = true;
        }
        Ok(())
    }

    async fn receive(&mut self, event: Event) -> Result<()> {
        self.idle_since = Instant::now();
        let mut kind = event.kind;
        match &mut kind {
            EventKind::TextDelta { .. } | EventKind::ToolOutput { .. } => {
                self.send(live(kind.clone()));
                self.add_unfinished(kind);
                return Ok(());
            }
            EventKind::Other { partial: true, .. } => return Ok(()),
            EventKind::Text { item, .. } => {
                self.take_unfinished(item);
            }
            EventKind::ToolFinished { id, output, .. } => {
                let printed = self.take_unfinished(id);
                if output.is_empty() {
                    *output = printed;
                }
            }
            EventKind::TurnEnded(_) => self.close_replies()?,
            // Every process of a session reports the same one again.
            EventKind::Notice { message } => {
                if self.record.notice.as_ref() == Some(message) {
                    return Ok(());
                }
                self.record.notice = Some(message.clone());
            }
            _ => {}
        }
        self.log(Entry::Agent(kind.clone()), Some(&event.raw))?;

        match kind {
            EventKind::Ready(ready) => {
                self.starting = false;
                self.record.agent_version = Some(ready.version);
                self.ready_id = Some(ready.native_id);
                self.hub.models(AgentModels {
                    agent: self.record.info.agent,
                    models: ready.available_models,
                })?;
                if let Some(text) = self.queued.take()
                    && let Some(agent) = &mut self.agent
                {
                    agent.prompt(&text)?;
                    self.turn_running = true;
                } else if self.resting == SessionState::Starting {
                    self.resting = SessionState::Idle;
                }
            }
            // Without anything to describe, the summary is only the tool's name again.
            EventKind::ToolStarted { name, summary, .. } if name != summary => {
                self.record.info.detail = summary.lines().next().map(str::to_owned);
            }
            EventKind::TurnStarted => {
                self.turn_running = true;
                // Before its first turn, a conversation is not saved and cannot be resumed.
                self.record.native_id.clone_from(&self.ready_id);
            }
            EventKind::TurnEnded(outcome) => self.turn_ended(outcome)?,
            EventKind::ApprovalRequested(approval) => {
                self.record
                    .info
                    .waiting
                    .push(OpenRequest::Approval(approval));
            }
            EventKind::QuestionsAsked { request, questions } => {
                let open = OpenRequest::Questions { request, questions };
                self.record.info.waiting.push(open);
            }
            EventKind::RequestResolved { request } => {
                let waiting = &mut self.record.info.waiting;
                waiting.retain(|open| open.request() != request);
            }
            EventKind::PlanUsage(usage) => {
                self.hub.plan_usage(AgentUsage {
                    agent: self.record.info.agent,
                    usage: usage.clone(),
                })?;
                self.usage = Some(usage);
            }
            EventKind::BackgroundCommands { running } => self.record.info.background = running,
            EventKind::Error {
                message,
                will_retry: false,
            } if self.starting => {
                self.stop(StopReason::Exited {
                    message: message.clone(),
                })
                .await?;
                self.failed(message);
            }
            _ => {}
        }
        Ok(())
    }

    fn turn_ended(&mut self, outcome: TurnOutcome) -> Result<()> {
        self.turn_running = false;
        self.record.info.detail = match &outcome {
            TurnOutcome::Interrupted => Some(STOPPED.to_owned()),
            TurnOutcome::StoppedByAgent { reason } => Some(reason.clone()),
            TurnOutcome::Completed | TurnOutcome::Failed { .. } => None,
        };
        let exhausted = self.usage.as_ref().filter(|usage| usage.exhausted);
        self.resting = match (&outcome, exhausted) {
            (TurnOutcome::Completed, _) => SessionState::Idle,
            (TurnOutcome::Interrupted | TurnOutcome::StoppedByAgent { .. }, _) => {
                SessionState::Interrupted
            }
            (TurnOutcome::Failed { .. }, Some(usage)) => SessionState::UsageLimit {
                resets_at: resets_at(usage),
            },
            (TurnOutcome::Failed { message }, None) => SessionState::Failed {
                message: message.clone(),
            },
        };
        // Whoever stopped the turn is not going to answer what it asked.
        if outcome == TurnOutcome::Interrupted {
            for open in std::mem::take(&mut self.record.info.waiting) {
                let request = open.request().to_owned();
                self.log(Entry::Agent(EventKind::RequestResolved { request }), None)?;
            }
        }
        Ok(())
    }

    /// Looks at the agent's processes, and stops it if it has had nothing to do for a while.
    async fn check(&mut self) -> Result<()> {
        if let Some(agent) = &mut self.agent {
            self.record.processes = agent.processes();
        }
        let has_work = self.starting
            || self.turn_running
            || !self.record.info.waiting.is_empty()
            || !self.record.info.background.is_empty();
        if has_work {
            self.idle_since = Instant::now();
        } else if self.idle_since.elapsed() >= self.hub.settings.idle_limit {
            self.stop(StopReason::Idle).await?;
        }
        Ok(())
    }

    /// Stops the agent, after letting it save a turn that is still running.
    async fn stop(&mut self, reason: StopReason) -> Result<()> {
        if self.terminal.is_some() {
            return self.stop_terminal(reason).await;
        }
        let was_busy = self.turn_running || self.starting;
        if self.turn_running
            && let Some(agent) = &mut self.agent
        {
            agent.interrupt().ok();
            let deadline = Instant::now() + INTERRUPT_LIMIT;
            while self.turn_running
                && let Ok(Some(event)) = timeout_at(deadline, next_event(&mut self.agent)).await
            {
                Box::pin(self.receive(event)).await?;
            }
        }
        let Some(agent) = self.agent.take() else {
            return Ok(());
        };
        let report = agent.stop().await?;
        self.agent_stopped(reason)?;
        if was_busy {
            self.interrupted(STOPPED);
        }
        ensure!(
            report.remaining.is_empty(),
            "could not stop {}",
            report.remaining.join(", ")
        );
        Ok(())
    }

    async fn agent_exited(&mut self) -> Result<()> {
        let was_busy = self.turn_running || self.starting;
        let Some(agent) = self.agent.take() else {
            return Ok(());
        };
        let message = match agent.stderr_tail().join("\n") {
            text if text.is_empty() => "The agent ended without saying why.".to_owned(),
            text => text,
        };
        agent.stop().await?;
        self.agent_stopped(StopReason::Exited {
            message: message.clone(),
        })?;
        if was_busy {
            self.failed(message);
        }
        Ok(())
    }

    fn agent_stopped(&mut self, reason: StopReason) -> Result<()> {
        self.close_replies()?;
        for tool in std::mem::take(&mut self.unfinished) {
            if let EventKind::ToolOutput { id, text } = tool {
                let finished = EventKind::ToolFinished {
                    id,
                    outcome: ToolOutcome::Interrupted,
                    output: text,
                };
                self.log(Entry::Agent(finished), None)?;
            }
        }
        self.starting = false;
        self.turn_running = false;
        self.queued = None;
        self.record.info.waiting.clear();
        self.record.info.background.clear();
        self.record.processes.clear();
        self.log(Entry::AgentStopped(reason), None)
    }

    /// Ends the session's current work after an error that this task cannot handle.
    async fn fail(&mut self, error: &anyhow::Error) {
        if let Some(agent) = self.agent.take() {
            agent.stop().await.ok();
        }
        if self.terminal.take().is_some() {
            self.hub.terminals.end(&self.record.info.id).await.ok();
        }
        let message = format!("{error:#}");
        eprintln!("session {}: {message}", self.record.info.id);
        // The error may be that nothing can be stored any more.
        self.agent_stopped(StopReason::Exited {
            message: message.clone(),
        })
        .ok();
        self.starting = false;
        self.turn_running = false;
        self.failed(message);
    }

    fn interrupted(&mut self, why: &str) {
        self.resting = SessionState::Interrupted;
        self.record.info.detail = Some(why.to_owned());
    }

    fn failed(&mut self, message: String) {
        self.resting = SessionState::Failed { message };
        self.record.info.detail = None;
    }

    fn add_unfinished(&mut self, piece: EventKind) {
        for open in &mut self.unfinished {
            match (open, &piece) {
                (
                    EventKind::TextDelta { item: id, text },
                    EventKind::TextDelta {
                        item: new_id,
                        text: new,
                    },
                )
                | (
                    EventKind::ToolOutput { id, text },
                    EventKind::ToolOutput {
                        id: new_id,
                        text: new,
                    },
                ) if id == new_id => {
                    text.push_str(new);
                    return;
                }
                _ => {}
            }
        }
        self.unfinished.push(piece);
    }

    fn take_unfinished(&mut self, id: &str) -> String {
        let position = self.unfinished.iter().position(|open| match open {
            EventKind::TextDelta { item, .. } => item == id,
            EventKind::ToolOutput { id: open, .. } => open == id,
            _ => false,
        });
        match position.map(|position| self.unfinished.remove(position)) {
            Some(EventKind::TextDelta { text, .. } | EventKind::ToolOutput { text, .. }) => text,
            _ => String::new(),
        }
    }

    /// Stores replies that were cut off, because the user has already seen them.
    fn close_replies(&mut self) -> Result<()> {
        let (replies, tools) = std::mem::take(&mut self.unfinished)
            .into_iter()
            .partition(|open| matches!(open, EventKind::TextDelta { .. }));
        self.unfinished = tools;
        let replies: Vec<EventKind> = replies;
        for reply in replies {
            if let EventKind::TextDelta { item, text } = reply {
                self.log(Entry::Agent(EventKind::Text { item, text }), None)?;
            }
        }
        Ok(())
    }

    /// Stores an event and sends it to the clients that have the session open.
    fn log(&mut self, entry: Entry, raw: Option<&str>) -> Result<()> {
        let number = self.record.info.last_event + 1;
        let at = now();
        let id = &self.record.info.id;
        self.hub.storage.append(id, number, at, &entry, raw)?;
        self.record.info.last_event = number;
        self.record.info.changed_at = at;
        self.send(SessionEvent {
            number: Some(number),
            at,
            entry,
        });
        Ok(())
    }

    fn send(&self, event: SessionEvent) {
        for client in &self.clients {
            client.send(DaemonMessage::Events {
                session: self.record.info.id.clone(),
                events: vec![event.clone()],
            });
        }
    }

    /// Stores the session and tells everyone who is watching, if anything has changed.
    fn publish(&mut self) {
        self.record.info.agent_running = self.agent.is_some() || self.terminal.is_some();
        self.record.info.state = if !self.record.info.waiting.is_empty() {
            SessionState::NeedsYou
        } else if self.starting {
            SessionState::Starting
        } else if self.turn_running {
            SessionState::Working
        } else if let Some(state) = self.terminal.as_ref().and_then(Terminal::state) {
            state
        } else {
            self.resting.clone()
        };
        if self.record == self.published {
            return;
        }
        if let Err(error) = self.hub.storage.save(&self.record) {
            eprintln!("could not store session {}: {error:#}", self.record.info.id);
        }
        if self.record.info != self.published.info {
            self.hub.session_changed(self.record.info.clone());
        }
        self.published = self.record.clone();
    }
}

/// Waits forever if there is no agent.
async fn next_event(agent: &mut Option<Agent>) -> Option<Event> {
    match agent {
        Some(agent) => agent.next_event().await,
        None => std::future::pending().await,
    }
}

fn live(kind: EventKind) -> SessionEvent {
    SessionEvent {
        number: None,
        at: now(),
        entry: Entry::Agent(kind),
    }
}

/// When the window that is used up resets.
fn resets_at(usage: &PlanUsage) -> Option<i64> {
    usage
        .windows
        .iter()
        .max_by(|a, b| a.used_percent.total_cmp(&b.used_percent))?
        .resets_at
}

/// The first line of a prompt, cut if it is long.
fn title(prompt: &str) -> String {
    let line = prompt.trim().lines().next().unwrap_or_default();
    match line.char_indices().nth(TITLE_LENGTH) {
        Some((end, _)) => format!("{}…", line[..end].trim_end()),
        None => line.to_owned(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_long_title_shows_that_it_was_cut() {
        assert_eq!(title("  Count\nto twenty"), "Count");
        let full = "é".repeat(TITLE_LENGTH);
        assert_eq!(title(&full), full);
        assert_eq!(title(&format!("{full}é")), format!("{full}…"));
        assert_eq!(
            title(&"four ".repeat(17)),
            format!("{}four…", "four ".repeat(15))
        );
    }
}
