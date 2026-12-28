//! Agents in their own terminal, with a stand-in for herdr-core.

use sente_core::api::{Colors, Interface, Screen, TerminalSize};
use sente_core::frames::{FromTerminal, ToTerminal};
use sente_daemon::client::Terminal;
use tokio::io::AsyncWriteExt;

use super::*;

const ENDED: SessionState = SessionState::Idle;

fn screen(columns: u16, rows: u16) -> Screen {
    Screen {
        size: TerminalSize { columns, rows },
        colors: Some(Colors {
            foreground: "#eeeeee".to_owned(),
            background: "#102030".to_owned(),
        }),
    }
}

fn shutdown(force: bool, keep_terminals: bool) -> Request {
    Request::Shutdown {
        force,
        keep_terminals,
    }
}

/// What an agent in a terminal does as soon as it is there. Codex is also asked to store the
/// session first.
fn terminal_script(agent: Agent) -> &'static str {
    match agent {
        Agent::Claude => "",
        Agent::Codex => "recording codex-terminal\n",
    }
}

/// A window that shows a terminal.
struct Window {
    terminal: Terminal,
    shown: String,
    sizes: Vec<TerminalSize>,
    has_ended: bool,
}

impl Window {
    async fn open(world: &World, session: &str, screen: Screen) -> Result<Self, ApiError> {
        // This connection must not be used for anything else before.
        let sender = Sender {
            client: "window".to_owned(),
            acts_for: ActsFor::Person,
        };
        let connection = Client::connect(&world.location, &sender).await.unwrap();
        let (client, _) = connection.expect("no daemon");
        let attached = timeout(LIMIT, client.attach(session, screen, 0)).await;
        Ok(Self {
            terminal: attached.expect("no answer").unwrap()?,
            shown: String::new(),
            sizes: Vec::new(),
            has_ended: false,
        })
    }

    async fn send(&mut self, frame: ToTerminal) {
        let frame = frame.encode().unwrap();
        self.terminal.input.write_all(&frame).await.unwrap();
    }

    async fn type_line(&mut self, line: &str) {
        let input = ToTerminal::Input(format!("{line}\n").into_bytes());
        self.send(input).await;
    }

    async fn until(&mut self, what: &str, done: impl Fn(&Self) -> bool) {
        let wait = async {
            while !done(self) {
                match FromTerminal::read(&mut self.terminal.output).await.unwrap() {
                    Some(FromTerminal::Output(bytes)) => {
                        self.shown += &String::from_utf8_lossy(&bytes);
                        self.send(ToTerminal::Shown(bytes.len() as u32)).await;
                    }
                    Some(FromTerminal::Size(size)) => self.sizes.push(size),
                    Some(FromTerminal::Ended) => self.has_ended = true,
                    None => panic!("no {what}, and the daemon has left"),
                }
            }
        };
        if timeout(LIMIT, wait).await.is_err() {
            panic!("no {what}: {}", self.shown);
        }
    }

    async fn until_shown(&mut self, text: &str) {
        self.until(text, |window| window.shown.contains(text)).await;
    }
}

impl Viewer {
    /// Starts a session in the agent's own terminal.
    async fn start_terminal(&mut self, agent: Agent, folder: &Path) -> String {
        self.trust(folder).await;
        let Request::StartSession(mut new) = new_session(agent, folder, Workspace::Folder) else {
            unreachable!();
        };
        new.terminal = Some(screen(100, 30));
        match self.ok(Request::StartSession(new)).await {
            Reply::Session(info) => info.id,
            reply => panic!("unexpected {reply:?}"),
        }
    }

    /// Reads the updates that came before the last answer.
    async fn until_interface(&mut self, session: &str, interface: Interface) {
        self.until("move", |viewer| {
            viewer.sessions[session].interface == interface
        })
        .await;
    }

    async fn until_ended(&mut self, session: &str) {
        self.until("end", |viewer| {
            viewer
                .sessions
                .get(session)
                .is_some_and(|info| !info.agent_running && info.state != SessionState::Starting)
        })
        .await;
    }

    async fn until_running(&mut self, session: &str) {
        self.until("running agent", |viewer| {
            viewer
                .sessions
                .get(session)
                .is_some_and(|info| info.agent_running)
        })
        .await;
    }
}

/// Processes of the stand-ins in this folder, apart from herdr-core.
fn programs_in(folder: &Path) -> usize {
    agents_in(folder)
}

#[tokio::test]
async fn an_agent_in_its_own_terminal() {
    let world = World::new().await;
    for agent in BOTH {
        let folder = world.repository(&format!("{agent:?}"), terminal_script(agent));
        let mut viewer = world.client("test").await;
        let id = viewer.start_terminal(agent, &folder).await;
        // It waits for the start.
        let mut window = Window::open(&world, &id, screen(100, 30)).await.unwrap();
        window.until_shown("ready").await;
        window.type_line("hello").await;
        window.until_shown("got <hello>").await;

        viewer.until_running(&id).await;
        assert_eq!(viewer.sessions[&id].interface, Interface::Terminal);
        let launched = lines(folder.join(".launches")).pop().unwrap();
        match agent {
            Agent::Claude => {
                assert!(launched.starts_with("--session-id "), "{launched}");
                assert!(launched.ends_with("--permission-mode manual"), "{launched}");
            }
            Agent::Codex => {
                assert!(launched.starts_with("resume 01a2a4cc-"), "{launched}");
                assert!(launched.contains("trust_level"), "{launched}");
            }
        }
        // An agent that uses herdr-core itself must not find Sente's.
        let variables = lines(folder.join(".variables")).remove(0);
        for name in ["HC_", "XDG_", "SENTE_"] {
            assert!(!variables.contains(name), "{variables}");
        }

        for (typed, state) in [
            ("status state=working", SessionState::Working),
            (
                "status state=blocked:kind=permission",
                SessionState::NeedsYou,
            ),
            ("status state=done", SessionState::Idle),
        ] {
            window.type_line(typed).await;
            viewer.until_state(&id, state.clone()).await;
            let detail = viewer.sessions[&id].detail.as_deref();
            let expected = (state == SessionState::NeedsYou).then_some("asks for permission");
            assert_eq!(detail, expected);
        }
        window.type_line("exit 0").await;
        window.until("end", |window| window.has_ended).await;
        viewer.until_ended(&id).await;
        assert_eq!(viewer.sessions[&id].state, ENDED);
        assert_eq!(programs_in(&folder), 0);
    }
}

#[tokio::test]
async fn several_windows_show_the_same_terminal() {
    let world = World::new().await;
    let folder = world.repository("repo", "");
    let mut viewer = world.client("test").await;
    let id = viewer.start_terminal(Agent::Claude, &folder).await;
    let mut large = Window::open(&world, &id, screen(100, 30)).await.unwrap();
    large.until_shown("ready").await;
    let mut small = Window::open(&world, &id, screen(60, 20)).await.unwrap();
    small.until_shown("ready").await;

    small.type_line("from the small one").await;
    large.until_shown("got <from the small one>").await;
    large.type_line("from the large one").await;
    small.until_shown("got <from the large one>").await;
    // The one that was used last decides about the size.
    let last = |columns| {
        move |window: &Window| {
            window
                .sizes
                .last()
                .is_some_and(|size| size.columns == columns)
        }
    };
    small.until("size", last(100)).await;
    small.send(ToTerminal::Focus(true)).await;
    large.until("size", last(60)).await;

    // Neither the last one to leave nor a size that nobody could use changes anything.
    let nothing = TerminalSize {
        columns: 0,
        rows: 0,
    };
    small.send(ToTerminal::Size(nothing)).await;
    drop(large);
    drop(small);
    sleep(Duration::from_millis(100)).await;
    assert_eq!(programs_in(&folder), 1);
    let mut again = Window::open(&world, &id, screen(60, 20)).await.unwrap();
    again.until_shown("got <from the large one>").await;
    assert!(again.sizes.iter().all(|size| size.columns == 60));
}

#[tokio::test]
async fn a_terminal_outlives_a_daemon_that_was_killed() {
    let mut world = World::new().await;
    let folder = world.repository("repo", "");
    let mut viewer = world.client("test").await;
    let id = viewer.start_terminal(Agent::Claude, &folder).await;
    let mut window = Window::open(&world, &id, screen(100, 30)).await.unwrap();
    window.type_line("title ✳ Choose a drink").await;
    window.type_line("status state=working").await;
    window.type_line("status state=blocked:kind=question").await;
    viewer.until_state(&id, SessionState::NeedsYou).await;
    assert_eq!(
        viewer.sessions[&id].title.as_deref(),
        Some("Choose a drink")
    );

    world.kill_daemon();
    assert_eq!(programs_in(&folder), 1);
    world.start_daemon().await;
    let mut viewer = world.client("test").await;
    // Known at once, before the terminal has been found again.
    let info = &viewer.sessions[&id];
    assert_eq!(info.state, SessionState::NeedsYou);
    assert!(info.agent_running);
    let mut window = Window::open(&world, &id, screen(100, 30)).await.unwrap();
    window.type_line("still here").await;
    window.until_shown("got <still here>").await;
    assert_eq!(viewer.sessions[&id].state, SessionState::NeedsYou);
    assert_eq!(lines(folder.join(".launches")).len(), 1);

    // It ends while no daemon is watching.
    world.kill_daemon();
    let pid = Command::new("pkill")
        .args(["-f", &format!("{}/bin/claude", world.folder.display())])
        .status();
    assert!(pid.unwrap().success());
    world.start_daemon().await;
    viewer = world.client("test").await;
    viewer.until_ended(&id).await;

    // The conversation has had a turn, so it can be continued.
    let start = Request::StartTerminal {
        session: id.clone(),
        screen: screen(80, 24),
    };
    viewer.ok(start).await;
    let mut window = Window::open(&world, &id, screen(80, 24)).await.unwrap();
    window.until_shown("ready").await;
    let launches = lines(folder.join(".launches"));
    assert_eq!(launches.len(), 2);
    let conversation = |launch: &str| launch.split(' ').nth(1).unwrap().to_owned();
    assert!(launches[1].starts_with("--resume "), "{launches:?}");
    assert_eq!(conversation(&launches[0]), conversation(&launches[1]));
}

#[tokio::test]
async fn a_daemon_that_is_killed_while_starting_a_terminal_leaves_nothing() {
    let mut world = World::new().await;
    std::fs::write(world.folder.join("bin/hc-mode"), "slow").unwrap();
    let folder = world.repository("repo", "");
    let mut viewer = world.client("test").await;
    let id = viewer.start_terminal(Agent::Claude, &folder).await;
    let started = async {
        while lines(folder.join(".launches")).is_empty() {
            sleep(Duration::from_millis(10)).await;
        }
    };
    timeout(LIMIT, started).await.unwrap();
    world.kill_daemon();
    assert_eq!(programs_in(&folder), 1);

    world.start_daemon().await;
    let viewer = world.client("test").await;
    assert_eq!(viewer.sessions[&id].state, SessionState::Interrupted);
    let ended = async {
        while programs_in(&folder) > 0 {
            sleep(Duration::from_millis(50)).await;
        }
    };
    timeout(LIMIT, ended).await.expect("it is still running");
}

#[tokio::test]
async fn a_conversation_without_a_turn_starts_anew() {
    let world = World::new().await;
    let folder = world.repository("repo", "");
    let mut viewer = world.client("test").await;
    let id = viewer.start_terminal(Agent::Claude, &folder).await;
    let mut window = Window::open(&world, &id, screen(80, 24)).await.unwrap();
    window.until_shown("ready").await;
    let session = id.clone();
    viewer.ok(Request::StopAgent { session }).await;
    viewer.until_ended(&id).await;
    assert_eq!(programs_in(&folder), 0);
    let error = Window::open(&world, &id, screen(80, 24)).await.err();
    assert_eq!(error.unwrap().code, ErrorCode::TerminalEnded);

    let start = Request::StartTerminal {
        session: id.clone(),
        screen: screen(80, 24),
    };
    viewer.ok(start.clone()).await;
    // Asking twice does not start a second program.
    viewer.ok(start).await;
    let mut window = Window::open(&world, &id, screen(80, 24)).await.unwrap();
    window.until_shown("ready").await;
    let launches = lines(folder.join(".launches"));
    assert_eq!(launches.len(), 2);
    assert!(launches[1].starts_with("--session-id "), "{launches:?}");
}

#[tokio::test]
async fn ending_the_daemon_ends_terminals_only_if_the_user_wants_that() {
    let mut world = World::new().await;
    let folder = world.repository("repo", "");
    let mut viewer = world.client("test").await;
    let id = viewer.start_terminal(Agent::Claude, &folder).await;
    let mut window = Window::open(&world, &id, screen(100, 30)).await.unwrap();
    window.type_line("status state=working").await;
    viewer.until_state(&id, SessionState::Working).await;

    // Ending it would cut off a turn, but replacing it would not.
    assert_eq!(
        viewer.refused(shutdown(false, false)).await,
        ErrorCode::TurnRunning
    );
    viewer.ok(shutdown(false, true)).await;
    assert!(world.daemon.take().unwrap().wait().unwrap().success());
    assert_eq!(programs_in(&folder), 1);

    // Neither does a signal, for example when the user logs out.
    world.start_daemon().await;
    let mut daemon = world.daemon.take().unwrap();
    let terminate = Command::new("kill").arg(daemon.id().to_string()).status();
    assert!(terminate.unwrap().success());
    assert!(daemon.wait().unwrap().success());
    assert_eq!(programs_in(&folder), 1);

    world.start_daemon().await;
    let mut viewer = world.client("test").await;
    viewer.until_state(&id, SessionState::Working).await;
    viewer.ok(shutdown(true, false)).await;
    assert!(world.daemon.take().unwrap().wait().unwrap().success());
    assert_eq!(programs_in(&folder), 0);
    let socket = world.folder.join("data/hc.sock");
    let is_running = std::os::unix::net::UnixStream::connect(socket).is_ok();
    assert!(!is_running, "herdr-core should have ended too");

    world.start_daemon().await;
    let viewer = world.client("test").await;
    assert_eq!(viewer.sessions[&id].state, SessionState::Interrupted);
}

#[tokio::test]
async fn terminals_are_never_stopped_for_being_idle() {
    let mut world = World::with(&[("TEST_LINGER", "1000"), ("TEST_IDLE_LIMIT", "200")]).await;
    let folder = world.repository("repo", "");
    let mut viewer = world.client("test").await;
    let id = viewer.start_terminal(Agent::Claude, &folder).await;
    let mut window = Window::open(&world, &id, screen(100, 30)).await.unwrap();
    window.type_line("status state=idle").await;
    viewer.until_state(&id, SessionState::Idle).await;
    drop(window);
    drop(viewer);

    sleep(Duration::from_millis(2000)).await;
    let daemon = world.daemon.as_mut().unwrap();
    assert!(daemon.try_wait().unwrap().is_none(), "the daemon has ended");
    assert_eq!(programs_in(&folder), 1);
}

#[tokio::test]
async fn a_terminal_that_cannot_start_says_why() {
    let world = World::new().await;
    let folder = world.repository("repo", "fails\n");
    let hc_mode = world.folder.join("bin/hc-mode");
    let mut viewer = world.client("test").await;
    for (mode, reason) in [
        ("", "Loading\nThis model does not exist."),
        ("broken", "the state folder is not private"),
        ("old", "Update it with `hc update`"),
    ] {
        std::fs::write(&hc_mode, mode).unwrap();
        let id = viewer.start_terminal(Agent::Claude, &folder).await;
        let failed = |viewer: &Viewer| {
            let state = viewer.sessions.get(&id).map(|info| &info.state);
            matches!(state, Some(SessionState::Failed { message }) if message.contains(reason))
        };
        viewer.until(reason, failed).await;
        assert!(!viewer.sessions[&id].agent_running);
        assert_eq!(viewer.sessions[&id].interface, Interface::Terminal);
    }

    // herdr-core may still be ending. Another start has to wait for it.
    std::fs::write(&hc_mode, "").unwrap();
    std::fs::write(folder.join(".stand-in"), "").unwrap();
    for id in viewer.sessions.keys().cloned().collect::<Vec<_>>() {
        let screen = screen(80, 24);
        viewer
            .ok(Request::StartTerminal {
                session: id.clone(),
                screen,
            })
            .await;
        viewer.ok(Request::StopAgent { session: id }).await;
    }
}

#[tokio::test]
async fn a_missing_herdr_core_is_explained() {
    let world = World::new().await;
    std::fs::remove_file(world.folder.join("bin/hc")).unwrap();
    let folder = world.repository("repo", "");
    let mut viewer = world.client("test").await;
    let id = viewer.start_terminal(Agent::Claude, &folder).await;
    viewer
        .until("reason", |viewer| {
            let state = viewer.sessions.get(&id).map(|info| &info.state);
            matches!(state, Some(SessionState::Failed { message }) if message.contains("Install it"))
        })
        .await;
}

#[tokio::test]
async fn a_chat_moves_to_the_terminal_and_stays_there() {
    let world = World::new().await;
    for agent in BOTH {
        let folder = world.repository(&format!("{agent:?}"), &script(agent, "stream"));
        let mut viewer = world.client("test").await;
        let id = viewer.chat(agent, &folder).await;
        viewer
            .until_entry("end", ended(TurnOutcome::Completed))
            .await;
        viewer.until_state(&id, SessionState::Idle).await;
        let title = viewer.sessions[&id].title.clone();

        if agent == Agent::Codex {
            let script = terminal_script(agent).to_owned() + "without thread/name/set\n";
            std::fs::write(folder.join(".stand-in"), script).unwrap();
        }
        let move_it = Request::MoveToTerminal {
            session: id.clone(),
            screen: screen(100, 30),
            stop_work: false,
        };
        viewer.ok(move_it.clone()).await;
        viewer.until_interface(&id, Interface::Terminal).await;
        let info = &viewer.sessions[&id];
        assert!(info.agent_running);
        assert_eq!(info.title, title);
        let mut window = Window::open(&world, &id, screen(100, 30)).await.unwrap();
        window.until_shown("ready").await;
        // The chat's own process is gone, because only one may write to the conversation.
        assert_eq!(programs_in(&folder), 1);
        let launched = lines(folder.join(".launches")).pop().unwrap();
        assert!(launched.contains("resume "), "{launched}");
        window.type_line("hello").await;
        window.until_shown("got <hello>").await;
        // What was said in the chat can still be read, but nothing can be added.
        viewer
            .until_entry("move", |entry| {
                matches!(entry, Entry::TerminalStarted { .. })
            })
            .await;
        assert!(viewer.has_text("one two"));
        let moved = Entry::AgentStopped(StopReason::Moved);
        assert!(viewer.events.iter().any(|event| event.entry == moved));
        assert_eq!(viewer.refused(prompt(&id)).await, ErrorCode::Failed);
        assert_eq!(viewer.refused(move_it).await, ErrorCode::Failed);
    }
}

#[tokio::test]
async fn moving_a_busy_chat_has_to_be_confirmed() {
    let world = World::new().await;
    let busy = script(Agent::Claude, "stream") + "hold 4\n";
    let folder = world.repository("repo", &busy);
    let mut viewer = world.client("test").await;
    let id = viewer.chat(Agent::Claude, &folder).await;
    viewer
        .until("text", |viewer| viewer.has_text("one two"))
        .await;
    let move_it = |stop_work| Request::MoveToTerminal {
        session: id.clone(),
        screen: screen(100, 30),
        stop_work,
    };
    assert_eq!(viewer.refused(move_it(false)).await, ErrorCode::TurnRunning);
    assert_eq!(viewer.sessions[&id].interface, Interface::Chat);
    assert_eq!(viewer.sessions[&id].state, SessionState::Working);

    viewer.ok(move_it(true)).await;
    viewer.until_interface(&id, Interface::Terminal).await;
    assert_eq!(programs_in(&folder), 1);
}

#[tokio::test]
async fn a_turn_is_cut_off_even_before_its_terminal_is_found_again() {
    let mut world = World::new().await;
    let folder = world.repository("repo", "");
    let mut viewer = world.client("test").await;
    let id = viewer.start_terminal(Agent::Claude, &folder).await;
    let mut window = Window::open(&world, &id, screen(100, 30)).await.unwrap();
    window.type_line("status state=working").await;
    viewer.until_state(&id, SessionState::Working).await;
    viewer.ok(shutdown(false, true)).await;
    assert!(world.daemon.take().unwrap().wait().unwrap().success());

    std::fs::write(world.folder.join("bin/hc-mode"), "late").unwrap();
    world.start_daemon().await;
    let mut viewer = world.client("test").await;
    assert_eq!(viewer.sessions[&id].state, SessionState::Working);
    viewer.ok(shutdown(true, false)).await;
    assert!(world.daemon.take().unwrap().wait().unwrap().success());
    assert_eq!(programs_in(&folder), 0);

    world.start_daemon().await;
    let viewer = world.client("test").await;
    assert_eq!(viewer.sessions[&id].state, SessionState::Interrupted);
}

#[tokio::test]
async fn a_chat_that_cannot_move_stays_a_chat() {
    let world = World::new().await;
    let folder = world.repository("repo", &script(Agent::Claude, "stream"));
    let mut viewer = world.client("test").await;
    let id = viewer.chat(Agent::Claude, &folder).await;
    viewer.until_state(&id, SessionState::Idle).await;
    std::fs::write(world.folder.join("bin/hc-mode"), "broken").unwrap();
    let move_it = Request::MoveToTerminal {
        session: id.clone(),
        screen: screen(100, 30),
        stop_work: false,
    };
    let error = viewer.request(move_it).await.unwrap_err();
    assert!(error.message.contains("not private"), "{}", error.message);
    assert_eq!(viewer.sessions[&id].interface, Interface::Chat);
    assert_eq!(viewer.sessions[&id].state, SessionState::Idle);

    viewer.events.clear();
    viewer.prompt(&id).await;
    viewer
        .until_entry("end", ended(TurnOutcome::Completed))
        .await;
    assert!(resumes(Agent::Claude, &folder));
}

#[tokio::test]
async fn losing_herdr_core_and_its_terminals_is_noticed() {
    let world = World::new().await;
    let folder = world.repository("repo", "");
    let mut viewer = world.client("test").await;
    let id = viewer.start_terminal(Agent::Claude, &folder).await;
    let mut window = Window::open(&world, &id, screen(100, 30)).await.unwrap();
    window.type_line("status state=working").await;
    viewer.until_state(&id, SessionState::Working).await;
    viewer.open(&id, 0).await;

    let stopped = Command::new("pkill")
        .args(["-9", "-f", &format!("{}/bin/hc", world.folder.display())])
        .status();
    assert!(stopped.unwrap().success());
    window.until("end", |window| window.has_ended).await;
    viewer
        .until_entry("the reason", |entry| {
            *entry == Entry::AgentStopped(StopReason::TerminalLost)
        })
        .await;
    viewer.until_state(&id, SessionState::Interrupted).await;
    assert_eq!(programs_in(&folder), 0);
}

#[tokio::test]
async fn a_terminal_needs_a_connection_of_its_own() {
    let world = World::new().await;
    let folder = world.repository("repo", "");
    let mut viewer = world.client("test").await;
    let id = viewer.start_terminal(Agent::Claude, &folder).await;
    viewer.until_running(&id).await;
    let attach = Request::AttachTerminal {
        session: id,
        screen: screen(100, 30),
        history: 0,
    };
    assert_eq!(viewer.refused(attach).await, ErrorCode::Failed);
    // The connection still works.
    viewer.watch().await;

    let error = Window::open(&world, "unknown", screen(80, 24)).await.err();
    assert_eq!(error.unwrap().code, ErrorCode::TerminalEnded);
}
