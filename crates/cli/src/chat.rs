//! A chat in the terminal. The session lives in the daemon, so several terminals can show the same
//! one, and closing them does not stop the agent.

use std::collections::HashSet;
use std::io::Write;

use anyhow::{Result, bail};
use sente_core::api::{
    DaemonMessage, Entry, NewSession, Place, Reply, Request, SessionInfo, SessionState, StopReason,
};
use sente_core::event::{Approval, EventKind, Question, QuestionAnswer, TurnOutcome};
use sente_daemon::client::Client;
use tokio::io::{AsyncBufReadExt, BufReader, Lines, Stdin};

use crate::sessions::{describe, short};

/// Longer output of a finished command is cut, because it can be thousands of lines.
const OUTPUT_LINES: usize = 10;

type Input = Lines<BufReader<Stdin>>;

/// Starts a session and shows it. Asks first if the user has not trusted the project yet.
pub async fn start(mut client: Client, new: NewSession) -> Result<()> {
    let mut input = BufReader::new(tokio::io::stdin()).lines();
    if !is_trusted(&mut client, &new.folder, &mut input).await? {
        return Ok(());
    }
    let Reply::Session(info) = request(&mut client, Request::StartSession(new)).await? else {
        bail!("unexpected answer from the daemon");
    };
    if let Some(worktree) = &info.worktree {
        println!(
            "Working in {}, on the branch {}.",
            info.folder.path.display(),
            worktree.branch
        );
    }
    open(client, *info, input).await
}

/// Asks the user if they have not trusted the project yet.
pub async fn is_trusted(client: &mut Client, folder: &Place, input: &mut Input) -> Result<bool> {
    let inspect = Request::InspectFolder(folder.clone());
    let Reply::Folder(folder) = request(client, inspect).await? else {
        bail!("unexpected answer from the daemon");
    };
    if folder.trusted {
        return Ok(true);
    }
    println!(
        "Agents can run code from {} without asking, such as its hooks and settings.",
        folder.project.path.display()
    );
    show("Do you trust this project? [y/N] ");
    let answer = input.next_line().await?.unwrap_or_default();
    if !answer.trim().eq_ignore_ascii_case("y") {
        println!("Nothing was started.");
        return Ok(false);
    }
    request(client, Request::TrustFolder(folder.project)).await?;
    Ok(true)
}

/// Shows an existing session.
pub async fn join(client: Client, info: SessionInfo) -> Result<()> {
    let input = BufReader::new(tokio::io::stdin()).lines();
    open(client, info, input).await
}

async fn open(mut client: Client, info: SessionInfo, mut input: Input) -> Result<()> {
    let session = info.id.clone();
    println!(
        "Session {}. Ctrl-C stops a turn. Ctrl-D leaves, and the agent keeps running.",
        short(&session)
    );
    request(&mut client, Request::WatchSessions).await?;
    let after = 0;
    let open = Request::OpenSession {
        session: session.clone(),
        after,
    };
    request(&mut client, open).await?;

    let mut screen = Screen::new(std::io::stdout(), info);
    loop {
        tokio::select! {
            message = client.next() => match message? {
                Some(message) => screen.receive(message),
                None => {
                    println!("\nThe daemon has ended.");
                    return Ok(());
                }
            },
            line = input.next_line() => match line? {
                Some(line) => {
                    if let Some(request) = screen.enter(line.trim()) {
                        client.send(request).await?;
                    }
                }
                None => break,
            },
            _ = tokio::signal::ctrl_c() => {
                if !screen.is_busy() {
                    break;
                }
                client.send(Request::Interrupt { session: session.clone() }).await?;
            }
        }
    }
    println!("\nTo come back: sente open {}", short(&session));
    Ok(())
}

async fn request(client: &mut Client, request: Request) -> Result<Reply> {
    match client.request(request).await? {
        Ok(reply) => Ok(reply),
        Err(error) => bail!(error.message),
    }
}

/// Something the agent is waiting for.
enum Open {
    Approval(Approval),
    Questions {
        request: String,
        questions: Vec<Question>,
        answers: Vec<QuestionAnswer>,
    },
}

impl Open {
    fn request(&self) -> &str {
        match self {
            Self::Approval(approval) => &approval.request,
            Self::Questions { request, .. } => request,
        }
    }
}

struct Screen<W> {
    output: W,
    info: SessionInfo,
    open: Vec<Open>,
    /// A prompt from this terminal, which is already on the screen.
    typed: Option<String>,
    /// Something was printed since the last message from the daemon.
    printed: bool,
    /// Everything from before this terminal opened the session has been shown.
    loaded: bool,
    /// Replies and tools of which something has been shown already.
    streamed: HashSet<String>,
}

impl<W: Write> Screen<W> {
    fn new(output: W, info: SessionInfo) -> Self {
        Self {
            output,
            info,
            open: Vec::new(),
            typed: None,
            printed: false,
            loaded: false,
            streamed: HashSet::new(),
        }
    }

    fn is_busy(&self) -> bool {
        matches!(
            self.info.state,
            SessionState::Starting | SessionState::Working | SessionState::NeedsYou
        )
    }

    fn print(&mut self, text: &str) {
        // A closed terminal ends the program in another way.
        write!(self.output, "{text}").ok();
        self.printed = true;
        self.output.flush().ok();
    }

    fn receive(&mut self, message: DaemonMessage) {
        let was_busy = self.is_busy();
        self.printed = false;
        match message {
            DaemonMessage::Session(info) if info.id == self.info.id => {
                let changed = info.state != self.info.state;
                self.info = *info;
                if changed && self.info.state != SessionState::Idle && !self.is_busy() {
                    let state = describe(&self.info);
                    self.print(&format!("[{state}]\n"));
                }
            }
            DaemonMessage::Events { events, .. } => {
                for event in events {
                    self.show(event.entry);
                }
                self.printed |= !std::mem::replace(&mut self.loaded, true);
            }
            DaemonMessage::Refused { error, .. } => {
                self.typed = None;
                self.print(&format!("{}\n", error.message));
            }
            _ => {}
        }
        if self.loaded && !self.is_busy() && (was_busy || self.printed) {
            self.print("\n> ");
        }
    }

    fn show(&mut self, entry: Entry) {
        match entry {
            Entry::Agent(kind) => self.show_agent(kind),
            Entry::Prompt { text, from } => {
                if self.typed.take().as_ref() != Some(&text) {
                    self.print(&format!("\n{}> {text}\n", from.client));
                }
            }
            Entry::OptionChosen {
                request,
                label,
                from,
            } => {
                self.answered(&request);
                self.print(&format!("[{}: {label}]\n", from.client));
            }
            Entry::QuestionsAnswered {
                request,
                answers,
                from,
            } => {
                self.answered(&request);
                let answers: Vec<_> = answers.iter().map(|a| a.answers.join(", ")).collect();
                self.print(&format!("[{}: {}]\n", from.client, answers.join("; ")));
            }
            Entry::InterruptAsked { from } => {
                self.print(&format!("\n[{} stopped the turn]\n", from.client));
            }
            Entry::TerminalStarted { from } => {
                let text = "continues in a terminal. Leave with Ctrl-D and open it again";
                self.print(&format!("\n[{}: {text}]\n", from.client));
            }
            Entry::AgentStopped(reason) => {
                self.open.clear();
                match reason {
                    StopReason::Idle | StopReason::Moved => {}
                    StopReason::Asked => self.print("[agent stopped]\n"),
                    StopReason::DaemonLost => {
                        self.print(
                            "\n[the daemon ended unexpectedly, and the agent was stopped]\n",
                        );
                    }
                    StopReason::TerminalLost => self.print("\n[the terminal was lost]\n"),
                    StopReason::Exited { message } => {
                        self.print(&format!("\n[the agent ended: {message}]\n"));
                    }
                }
            }
        }
    }

    /// Leaves the line where the user was asked, if the answer came from somewhere else.
    fn answered(&mut self, request: &str) {
        let count = self.open.len();
        self.open.retain(|open| open.request() != request);
        if self.open.len() != count {
            self.print("\n");
        }
    }

    fn show_agent(&mut self, kind: EventKind) {
        match kind {
            EventKind::TextDelta { item: id, text } | EventKind::ToolOutput { id, text } => {
                self.streamed.insert(id);
                self.print(&text);
            }
            EventKind::Text { item, text } => {
                if self.streamed.remove(&item) {
                    self.print("\n");
                } else {
                    self.print(&format!("{text}\n"));
                }
            }
            EventKind::ToolStarted { name, summary, .. } => {
                self.print(&format!("[{name}] {summary}\n"));
            }
            EventKind::ToolFinished {
                id,
                outcome,
                output,
            } => {
                if !self.streamed.remove(&id) {
                    self.print(&shorten(&output));
                }
                self.print(&format!("[{outcome:?}]\n"));
            }
            EventKind::ActionReviewed {
                allowed, reason, ..
            } => {
                let verdict = if allowed { "allowed" } else { "blocked" };
                self.print(&format!("[reviewer {verdict}] {reason}\n"));
            }
            EventKind::ApprovalRequested(approval) => {
                self.open.push(Open::Approval(approval));
                self.ask();
            }
            EventKind::QuestionsAsked { request, questions } => {
                self.open.push(Open::Questions {
                    request,
                    questions,
                    answers: Vec::new(),
                });
                self.ask();
            }
            EventKind::RequestResolved { request } => {
                let count = self.open.len();
                self.open.retain(|open| open.request() != request);
                if self.open.len() != count {
                    self.print("\n[no longer needs an answer]\n");
                }
                self.ask();
            }
            EventKind::Notice { message } => self.print(&format!("[note] {message}\n")),
            EventKind::Error {
                message,
                will_retry,
            } => {
                let retry = if will_retry { ", retrying" } else { "" };
                self.print(&format!("\nError{retry}: {message}\n"));
            }
            EventKind::BackgroundCommands { running } if !running.is_empty() => {
                self.print(&format!("[still running] {}\n", running.join(", ")));
            }
            EventKind::TurnEnded(TurnOutcome::StoppedByAgent { reason }) => {
                self.print(&format!("[the agent stopped] {reason}\n"));
            }
            _ => {}
        }
    }

    /// Shows the first thing that needs an answer.
    fn ask(&mut self) {
        let text = match self.open.first() {
            None => return,
            Some(Open::Approval(approval)) => {
                let mut text = format!("\nAllow this? {}\n", approval.summary);
                if let Some(reason) = &approval.reason {
                    text += &format!("Reason: {reason}\n");
                }
                for (number, option) in approval.options.iter().enumerate() {
                    text += &format!("  {}. {}\n", number + 1, option.label);
                }
                text + "Number: "
            }
            Some(Open::Questions {
                questions, answers, ..
            }) => {
                let Some(question) = questions.get(answers.len()) else {
                    return;
                };
                let mut text = format!("\n{}\n", question.text);
                for (number, choice) in question.choices.iter().enumerate() {
                    text += &format!("  {}. {}", number + 1, choice.label);
                    if !choice.description.is_empty() {
                        text += &format!(": {}", choice.description);
                    }
                    text += "\n";
                }
                text + "Number or your own answer: "
            }
        };
        self.print(&text);
    }

    /// What a line typed by the user asks for. It answers what is open, or else is a prompt.
    fn enter(&mut self, line: &str) -> Option<Request> {
        let session = self.info.id.clone();
        match self.open.first_mut() {
            Some(Open::Approval(approval)) => {
                let option = line.parse::<usize>().ok().and_then(|n| n.checked_sub(1));
                let Some(option) = option.filter(|option| *option < approval.options.len()) else {
                    self.print("Number: ");
                    return None;
                };
                let request = approval.request.clone();
                self.open.remove(0);
                Some(Request::ChooseOption {
                    session,
                    request,
                    option,
                })
            }
            Some(Open::Questions {
                request,
                questions,
                answers,
            }) => {
                let question = &questions[answers.len()];
                let choice = line.parse::<usize>().ok().and_then(|n| n.checked_sub(1));
                let choice = choice.and_then(|index| question.choices.get(index));
                let answer = choice.map_or(line, |choice| &choice.label);
                answers.push(QuestionAnswer {
                    question: question.id.clone(),
                    answers: vec![answer.to_owned()],
                });
                if answers.len() < questions.len() {
                    self.ask();
                    return None;
                }
                let (request, answers) = (request.clone(), std::mem::take(answers));
                self.open.remove(0);
                Some(Request::AnswerQuestions {
                    session,
                    request,
                    answers,
                })
            }
            None if line.is_empty() => {
                if !self.is_busy() {
                    self.print("> ");
                }
                None
            }
            None => {
                self.typed = Some(line.to_owned());
                Some(Request::Prompt {
                    session,
                    text: line.to_owned(),
                })
            }
        }
    }
}

fn shorten(output: &str) -> String {
    let lines: Vec<_> = output.lines().collect();
    let skipped = lines.len().saturating_sub(OUTPUT_LINES);
    let mut text = String::new();
    if skipped > 0 {
        text += &format!("... {skipped} more lines\n");
    }
    for line in &lines[skipped..] {
        text += line;
        text += "\n";
    }
    text
}

fn show(text: &str) {
    print!("{text}");
    std::io::stdout().flush().ok();
}

#[cfg(test)]
mod tests {
    use sente_core::adapter::{Agent, Mode};
    use sente_core::api::{ActsFor, Interface, Sender, SessionEvent};
    use sente_core::event::{ApprovalKind, ApprovalOption, Capabilities};
    use serde_json::Value;

    use super::*;

    fn screen() -> Screen<Vec<u8>> {
        let info = SessionInfo {
            id: "s".to_owned(),
            agent: Agent::Codex,
            capabilities: Capabilities {
                streams_tool_output: true,
            },
            interface: Interface::Chat,
            mode: Mode::Ask,
            model: None,
            effort: None,
            project: Place::local("/repo"),
            folder: Place::local("/repo"),
            worktree: None,
            title: None,
            state: SessionState::Working,
            detail: None,
            waiting: Vec::new(),
            agent_running: true,
            background: Vec::new(),
            last_event: 0,
            created_at: 0,
            changed_at: 0,
        };
        Screen::new(Vec::new(), info)
    }

    impl Screen<Vec<u8>> {
        fn events(&mut self, entries: Vec<Entry>) -> String {
            let events = entries.into_iter().map(|entry| SessionEvent {
                number: None,
                at: 0,
                entry,
            });
            self.receive(DaemonMessage::Events {
                session: "s".to_owned(),
                events: events.collect(),
            });
            String::from_utf8(std::mem::take(&mut self.output)).unwrap()
        }
    }

    fn other() -> Sender {
        Sender {
            client: "app".to_owned(),
            acts_for: ActsFor::Person,
        }
    }

    fn delta(text: &str) -> Entry {
        let item = "1".to_owned();
        let text = text.to_owned();
        Entry::Agent(EventKind::TextDelta { item, text })
    }

    fn finished(text: &str) -> Entry {
        let item = "1".to_owned();
        let text = text.to_owned();
        Entry::Agent(EventKind::Text { item, text })
    }

    fn approval(request: &str) -> Entry {
        let option = |kind, label: &str| ApprovalOption {
            kind,
            label: label.to_owned(),
            answer: Value::Null,
        };
        Entry::Agent(EventKind::ApprovalRequested(Approval {
            request: request.to_owned(),
            summary: format!("run {request}"),
            reason: None,
            options: vec![
                option(ApprovalKind::AllowOnce, "Allow once"),
                option(ApprovalKind::Deny, "Deny"),
            ],
        }))
    }

    #[test]
    fn a_saved_session_does_not_look_like_an_agent_that_waits() {
        let mut info = screen().info;
        info.state = SessionState::Idle;
        assert_eq!(describe(&info), "idle");
        info.agent_running = false;
        assert_eq!(describe(&info), "stopped");
    }

    #[test]
    fn a_reply_looks_the_same_live_and_later() {
        let live = screen().events(vec![delta("Hel"), delta("lo"), finished("Hello")]);
        let later = screen().events(vec![finished("Hello")]);
        assert_eq!(live, "Hello\n");
        assert_eq!(live, later);
    }

    #[test]
    fn a_prompt_is_repeated_only_in_other_terminals() {
        let prompt = || Entry::Prompt {
            text: "hi".to_owned(),
            from: other(),
        };
        let mut typed_here = screen();
        assert!(matches!(
            typed_here.enter("hi"),
            Some(Request::Prompt { .. })
        ));
        assert_eq!(typed_here.events(vec![prompt()]), "");
        assert_eq!(screen().events(vec![prompt()]), "\napp> hi\n");
    }

    #[test]
    fn an_approval_answered_elsewhere_makes_room_for_the_next() {
        let mut screen = screen();
        screen.events(vec![approval("a"), approval("b")]);
        let chosen = Entry::OptionChosen {
            request: "a".to_owned(),
            label: "Allow once".to_owned(),
            from: other(),
        };
        let resolved = Entry::Agent(EventKind::RequestResolved {
            request: "a".to_owned(),
        });
        let shown = screen.events(vec![chosen, resolved]);
        assert!(shown.starts_with("\n[app: Allow once]\n"), "{shown}");
        assert!(shown.contains("Allow this? run b"), "{shown}");

        // A number that is not on the list must not answer anything.
        for line in ["", "0", "3", "yes"] {
            assert!(screen.enter(line).is_none());
        }
        let Some(Request::ChooseOption {
            request, option, ..
        }) = screen.enter("2")
        else {
            panic!("no answer");
        };
        assert_eq!((request.as_str(), option), ("b", 1));
    }

    #[test]
    fn the_prompt_comes_back_after_anything_shown_while_idle() {
        let mut screen = screen();
        screen.info.state = SessionState::Idle;
        assert_eq!(screen.events(Vec::new()), "\n> ");
        let message = "careful".to_owned();
        let notice = Entry::Agent(EventKind::Notice { message });
        assert_eq!(screen.events(vec![notice]), "[note] careful\n\n> ");
        let stopped = Entry::AgentStopped(StopReason::Idle);
        assert_eq!(screen.events(vec![stopped]), "");
    }

    #[test]
    fn long_output_keeps_its_end() {
        let output: Vec<_> = (1..=12).map(|number| number.to_string()).collect();
        let short = shorten(&output.join("\n"));
        assert!(short.starts_with("... 2 more lines\n3\n"), "{short}");
        assert!(short.ends_with("12\n"), "{short}");
        assert_eq!(shorten(""), "");
    }
}
