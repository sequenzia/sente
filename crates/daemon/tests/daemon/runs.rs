//! Sending a prompt and waiting for what comes of it.

use sente_daemon::client::TurnResult;
use serde_json::{Value, json};

use super::*;

impl World {
    async fn starts(&self, agent: Agent, name: &str, script: &str) -> (Viewer, SessionInfo) {
        let folder = self.repository(name, script);
        let mut viewer = self.client("test").await;
        let info = viewer.start(agent, &folder, Workspace::Folder).await;
        (viewer, info)
    }
}

impl Viewer {
    async fn try_run(&mut self, info: &SessionInfo) -> Result<TurnResult, ApiError> {
        let run = self.client.run(info, "Count to twenty".to_owned());
        timeout(LIMIT, run).await.expect("no end").unwrap()
    }

    async fn run(&mut self, info: &SessionInfo) -> TurnResult {
        self.try_run(info).await.unwrap()
    }
}

/// A recording of a turn that fails because the plan is used up.
fn usage_limit(world: &World) -> String {
    let source = Path::new(env!("CARGO_MANIFEST_DIR"));
    let source = source.join("../core/tests/recordings/claude-stream.jsonl");
    let source = std::fs::read_to_string(source).unwrap();
    let change = |line: &str| {
        let mut entry: Value = serde_json::from_str(line).unwrap();
        let message = &mut entry["message"];
        if message["type"] == "rate_limit_event" {
            message["rate_limit_info"]["status"] = json!("rejected");
        }
        if message["type"] == "result" {
            message["is_error"] = json!(true);
        }
        entry.to_string()
    };
    let changed: Vec<_> = source.lines().map(change).collect();
    let path = world.folder.join("limit");
    std::fs::write(path.with_extension("jsonl"), changed.join("\n")).unwrap();
    format!("recording {}\n", path.display())
}

#[tokio::test]
async fn a_run_waits_for_the_end_of_its_own_turn() {
    let world = World::new().await;
    for agent in BOTH {
        let name = format!("{agent:?}");
        let (mut viewer, info) = world.starts(agent, &name, &script(agent, "stream")).await;
        // The agent is still starting here.
        let result = viewer.run(&info).await;
        assert_eq!(result.info.state, SessionState::Idle);
        assert_eq!(result.reply.as_deref(), Some(COUNTING));

        // Now the session is idle, has a reply already, and its agent has to be started again.
        let session = info.id.clone();
        viewer.ok(Request::StopAgent { session }).await;
        let mut later = world.client("later").await;
        let info = later.sessions[&info.id].clone();
        let result = later.run(&info).await;
        assert_eq!(result.info.state, SessionState::Idle);
        assert_eq!(result.reply.as_deref(), Some(COUNTING));
        assert_eq!(lines(info.folder.path.join(".launches")).len(), 2);
        assert!(result.info.last_event > info.last_event);
    }
}

#[tokio::test]
async fn a_reply_from_before_is_not_the_result() {
    let world = World::new().await;
    let stream = script(Agent::Claude, "stream");
    let (mut viewer, info) = world.starts(Agent::Claude, "repo", &stream).await;
    viewer.run(&info).await;
    let session = info.id.clone();
    viewer.ok(Request::StopAgent { session }).await;
    std::fs::write(info.folder.path.join(".stand-in"), stream + "crash 1\n").unwrap();
    // This is still what the session was like before the first reply.
    let result = world.client("later").await.run(&info).await;
    assert!(matches!(result.info.state, SessionState::Failed { .. }));
    assert_eq!(result.reply, None);
}

#[tokio::test]
async fn a_run_ends_when_the_agent_needs_an_answer() {
    let world = World::new().await;
    for agent in BOTH {
        for recording in ["approvals", "question"] {
            let name = format!("{agent:?}-{recording}");
            let (mut viewer, info) = world.starts(agent, &name, &script(agent, recording)).await;
            let result = viewer.run(&info).await;
            assert_eq!(result.info.state, SessionState::NeedsYou, "{name}");
            let is_approval = matches!(result.info.waiting[..], [OpenRequest::Approval(_)]);
            assert_eq!(is_approval, recording == "approvals", "{name}");
            // Nobody has answered for the user.
            sleep(Duration::from_millis(200)).await;
            let later = world.client("later").await;
            assert_eq!(later.sessions[&info.id].waiting, result.info.waiting);
        }
    }
}

#[tokio::test]
async fn a_run_says_why_it_did_not_finish() {
    let world = World::new().await;
    let crash = script(Agent::Codex, "stream") + "crash 4\n";
    let (mut viewer, info) = world.starts(Agent::Codex, "crash", &crash).await;
    let message = "out of memory".to_owned();
    let result = viewer.run(&info).await;
    assert_eq!(result.info.state, SessionState::Failed { message });

    let limit = usage_limit(&world);
    let (mut viewer, info) = world.starts(Agent::Claude, "limit", &limit).await;
    let result = viewer.run(&info).await;
    let resets_at = Some(1_798_016_400);
    assert_eq!(result.info.state, SessionState::UsageLimit { resets_at });

    let long = script(Agent::Claude, "interrupt");
    let (mut viewer, info) = world.starts(Agent::Claude, "long", &long).await;
    let mut other = world.client("other").await;
    let session = info.id.clone();
    let interrupt = async {
        other.open(&session, 0).await;
        let is_tool = |entry: &Entry| matches!(entry, Entry::Agent(EventKind::ToolStarted { .. }));
        other.until_entry("a command", is_tool).await;
        let refused = other.try_run(&info).await.err().unwrap();
        assert_eq!(refused.code, ErrorCode::TurnRunning);
        other
            .ok(Request::Interrupt {
                session: session.clone(),
            })
            .await;
    };
    let (result, ()) = tokio::join!(viewer.run(&info), interrupt);
    assert_eq!(result.info.state, SessionState::Interrupted);
}
