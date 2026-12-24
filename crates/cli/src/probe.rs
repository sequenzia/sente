//! The Phase 0 checks: can we drive this agent reliably?

use std::path::{Path, PathBuf};
use std::process::ExitCode;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use anyhow::{Context, Result, bail, ensure};
use sente_core::adapter::{Agent, Mode, StartOptions};
use sente_core::codex_history::delete_sessions_in;
use sente_core::environment::{Environment, Login};
use sente_core::event::{
    ApprovalKind, EventKind, LoginKind, QuestionAnswer, Ready, ToolOutcome, TurnOutcome,
};
use sente_core::recording::Recorder;
use sente_core::session::Session;
use sente_daemon::probe_terminals;
use tokio::sync::Semaphore;
use tokio::task::JoinSet;
use tokio::time::sleep;

use crate::turn::Turn;
use crate::workspace::{Workspace, git};

/// Each check runs its own agent, so this limits memory use.
const CHECKS_AT_ONCE: usize = 4;

const CHECKS: [&str; 9] = [
    "Start, and list models and account",
    "Stream a reply",
    "Allow, deny and answer a question",
    "Interrupt, then continue",
    "Resume after a restart",
    "Use the subscription login",
    "Stop during a command, leaving nothing running",
    "Report blocked actions",
    "Edit and commit in a worktree",
];

struct Probe {
    agent: Agent,
    model: String,
    record: Option<PathBuf>,
    /// Where the checks let the agent work. No other session was ever there.
    folders: Mutex<Vec<PathBuf>>,
}

pub async fn run(
    agent: Agent,
    model: Option<String>,
    only: &[usize],
    record: Option<PathBuf>,
) -> Result<ExitCode> {
    if let Some(folder) = &record {
        std::fs::create_dir_all(folder)?;
    }
    let smallest = match agent {
        Agent::Claude => "haiku",
        Agent::Codex => "gpt-6-luna",
    };
    let probe = Arc::new(Probe {
        agent,
        model: model.unwrap_or_else(|| smallest.to_owned()),
        record,
        folders: Mutex::default(),
    });

    let slots = Arc::new(Semaphore::new(CHECKS_AT_ONCE));
    let mut checks = JoinSet::new();
    for number in 1..=CHECKS.len() {
        if only.is_empty() || only.contains(&number) {
            let probe = Arc::clone(&probe);
            let slots = Arc::clone(&slots);
            checks.spawn(async move {
                let _slot = slots.acquire_owned().await;
                (number, probe.check(number).await)
            });
        }
    }
    let results = tokio::select! {
        results = checks.join_all() => Some(results),
        // Dropping the checks stops their agents.
        _ = tokio::signal::ctrl_c() => None,
    };
    let cleaned = probe.delete_sessions().await;

    let mut results = results.context("cancelled")?;
    results.sort_by_key(|(number, _)| *number);
    let code = print(&CHECKS, results);
    cleaned?;
    Ok(code)
}

/// Checks the installed herdr-core.
pub async fn terminals(only: &[usize]) -> Result<ExitCode> {
    let results = probe_terminals::run(only).await?;
    Ok(print(&probe_terminals::CHECKS, results))
}

fn print(titles: &[&str], results: Vec<(usize, Result<String>)>) -> ExitCode {
    let mut failed = false;
    for (number, result) in results {
        let title = titles[number - 1];
        match result {
            Ok(notes) => println!("PASS {number}. {title}\n{}", indent(&notes)),
            Err(error) => {
                failed = true;
                println!("FAIL {number}. {title}\n{}", indent(&format!("{error:#}")));
            }
        }
    }
    ExitCode::from(u8::from(failed))
}

impl Probe {
    async fn check(&self, number: usize) -> Result<String> {
        let workspace = Workspace::new()?;
        let folders = [workspace.repo(), workspace.worktree()];
        self.folders.lock().unwrap().extend(folders);
        match number {
            1 => self.start(&workspace).await,
            2 => self.stream(&workspace).await,
            3 => self.approvals_and_questions(&workspace).await,
            4 => self.interrupt(&workspace).await,
            5 => self.resume(&workspace).await,
            6 => self.login(&workspace).await,
            7 => self.stop(&workspace).await,
            8 => self.blocked_actions(&workspace).await,
            9 => self.commit_in_worktree(&workspace).await,
            _ => bail!("there is no check {number}"),
        }
    }

    fn options(&self, cwd: &Path, mode: Mode) -> StartOptions {
        StartOptions {
            cwd: cwd.to_owned(),
            project: cwd.with_file_name("repo"),
            mode,
            login: Login::SubscriptionOnly,
            model: Some(self.model.clone()),
            effort: Some("low".to_owned()),
            resume: None,
            for_terminal: false,
            extra_args: Vec::new(),
        }
    }

    /// The user's own rules may already allow a command, and then nothing is asked or reviewed.
    fn without_personal_rules(&self, mut options: StartOptions) -> StartOptions {
        if self.agent == Agent::Claude {
            let sources = ["--setting-sources", "project,local"];
            options.extra_args.extend(sources.map(str::to_owned));
        }
        options
    }

    async fn open(&self, name: &str, options: StartOptions) -> Result<(Session, Ready)> {
        let recorder = match &self.record {
            Some(folder) => Some(Recorder::create(&folder.join(format!("{name}.jsonl")))?),
            None => None,
        };
        Session::start(self.agent, options, recorder).await
    }

    /// Keeps the checks out of the user's list of Codex sessions.
    async fn delete_sessions(&self) -> Result<()> {
        if self.agent == Agent::Codex {
            let folders = std::mem::take(&mut *self.folders.lock().unwrap());
            let deleted = delete_sessions_in(&folders, &Environment::inherited()).await?;
            println!("Deleted {deleted} test sessions from Codex's history.");
        }
        Ok(())
    }

    async fn start(&self, workspace: &Workspace) -> Result<String> {
        let options = self.options(&workspace.repo(), Mode::Auto);
        let (session, ready) = self.open("1-start", options).await?;
        session.stop().await?;
        ensure!(!ready.available_models.is_empty(), "no models were listed");
        ensure!(!ready.version.is_empty(), "no version was reported");
        let models: Vec<_> = ready
            .available_models
            .iter()
            .map(|m| m.id.as_str())
            .collect();
        Ok(format!(
            "version {}, plan {}\nmodels: {}",
            ready.version,
            ready.plan.as_deref().unwrap_or("none"),
            models.join(", ")
        ))
    }

    async fn stream(&self, workspace: &Workspace) -> Result<String> {
        let options = self.options(&workspace.repo(), Mode::Auto);
        let (mut session, _) = self.open("2-stream", options).await?;
        let turn = Turn::simple(
            &mut session,
            "Count from one to twenty in words, separated by spaces. Reply with only that.",
        )
        .await?;
        session.stop().await?;

        let parts: Vec<_> = turn
            .events
            .iter()
            .filter_map(|event| match &event.kind {
                EventKind::TextDelta { text, .. } => Some(text.as_str()),
                _ => None,
            })
            .collect();
        ensure!(parts.len() > 1, "the reply did not arrive in parts");
        ensure!(
            parts.concat() == turn.text(),
            "the parts do not add up to the finished reply"
        );
        Ok(format!("{} parts", parts.len()))
    }

    async fn approvals_and_questions(&self, workspace: &Workspace) -> Result<String> {
        let options = self.without_personal_rules(self.options(&workspace.repo(), Mode::Ask));
        let (mut session, _) = self.open("3-approvals", options).await?;
        let mut asked = Vec::new();
        let turn = Turn::run(
            &mut session,
            "Run `touch ../allowed.txt`, then run `touch ../denied.txt` as a separate command. \
             Both write outside the sandbox, so request escalated permissions for each one before \
             running it, if you have a way to. If one is refused, do not retry it. Then reply with \
             only: done",
            |session, event| {
                if let EventKind::ApprovalRequested(approval) = event {
                    let kind = if approval.summary.contains("allowed.txt") {
                        ApprovalKind::AllowOnce
                    } else {
                        ApprovalKind::Deny
                    };
                    let option = approval.option(kind).context("the option is missing")?;
                    session.answer_approval(&approval.request, option.answer.clone())?;
                    let labels: Vec<_> =
                        approval.options.iter().map(|o| o.label.as_str()).collect();
                    asked.push(format!("{}: {}", approval.summary, labels.join(" | ")));
                }
                Ok(())
            },
        )
        .await?;
        session.stop().await?;
        ensure!(
            asked.len() == 2,
            "expected 2 approvals, got {}: {}",
            asked.len(),
            turn.text()
        );
        ensure!(
            workspace.root().join("allowed.txt").exists(),
            "the allowed command did not run"
        );
        ensure!(
            !workspace.root().join("denied.txt").exists(),
            "the denied command ran"
        );
        let outcomes = turn.tool_outcomes();

        tokio::try_join!(
            self.question(workspace, Mode::Ask),
            self.question(workspace, Mode::Plan)
        )?;
        Ok(format!(
            "{}\ntool outcomes: {outcomes:?}\nquestions answered in both Ask and Plan mode",
            asked.join("\n")
        ))
    }

    async fn question(&self, workspace: &Workspace, mode: Mode) -> Result<()> {
        let options = self.without_personal_rules(self.options(&workspace.repo(), mode));
        let name = format!("3-question-{mode:?}").to_lowercase();
        let (mut session, _) = self.open(&name, options).await?;
        let mut asked = 0;
        let turn = Turn::run(
            &mut session,
            "Call your question tool (AskUserQuestion or request_user_input), which waits for my \
             answer, with one question: do I prefer Red or Blue? Then reply with only my choice.",
            |session, event| {
                if let EventKind::QuestionsAsked { request, questions } = event {
                    asked += 1;
                    let answers: Vec<_> = questions
                        .iter()
                        .map(|question| QuestionAnswer {
                            question: question.id.clone(),
                            answers: vec!["Blue".to_owned()],
                        })
                        .collect();
                    session.answer_questions(request, &answers)?;
                }
                Ok(())
            },
        )
        .await?;
        session.stop().await?;
        ensure!(
            asked > 0,
            "nothing was asked in {mode:?} mode: {}",
            turn.text()
        );
        ensure!(
            turn.text().contains("Blue"),
            "the answer did not arrive in {mode:?} mode: {}",
            turn.text()
        );
        Ok(())
    }

    async fn interrupt(&self, workspace: &Workspace) -> Result<String> {
        let options = self.options(&workspace.repo(), Mode::Auto);
        let (mut session, _) = self.open("4-interrupt", options).await?;
        let command = long_command();
        let turn = self.run_until_command(&mut session, &command).await?;
        let outcome = turn.outcome.clone();
        ensure!(
            outcome == TurnOutcome::Interrupted,
            "the turn ended as {outcome:?}"
        );
        let outcomes = turn.tool_outcomes();

        let next = Turn::simple(&mut session, "Reply with only: still here").await?;
        ensure!(
            next.text().contains("still here"),
            "unexpected reply: {}",
            next.text()
        );
        let left_running = is_running(&command)?;
        session.stop().await?;
        ensure!(!left_running, "the interrupted command kept running");
        ensure!(
            outcomes == [ToolOutcome::Interrupted],
            "the command was reported as {outcomes:?}"
        );
        Ok(format!("tool outcomes: {outcomes:?}, then continued"))
    }

    /// Runs `command` and interrupts the turn once the command is running.
    async fn run_until_command(&self, session: &mut Session, command: &str) -> Result<Turn> {
        session.prompt(&run_in_foreground(command))?;
        wait_for_command(session, command).await?;
        session.interrupt()?;
        let mut events = Vec::new();
        while let Some(event) = session.next_event().await {
            events.push(event);
            if let Some(EventKind::TurnEnded(outcome)) = events.last().map(|event| &event.kind) {
                let outcome = outcome.clone();
                return Ok(Turn { events, outcome });
            }
        }
        bail!("the agent exited after the interrupt")
    }

    async fn resume(&self, workspace: &Workspace) -> Result<String> {
        let mut options = self.options(&workspace.repo(), Mode::Auto);
        let (mut session, first) = self.open("5-before-restart", options.clone()).await?;
        Turn::simple(
            &mut session,
            "This project's color is PERIWINKLE. Reply with only: noted",
        )
        .await?;
        session.stop().await?;

        options.resume = Some(first.native_id.clone());
        let (mut session, second) = self.open("5-after-restart", options).await?;
        let turn = Turn::simple(
            &mut session,
            "What is this project's color? Reply with only the color.",
        )
        .await?;
        session.stop().await?;
        ensure!(
            first.native_id == second.native_id,
            "the session ID changed"
        );
        ensure!(
            turn.text().contains("PERIWINKLE"),
            "it did not remember: {}",
            turn.text()
        );
        Ok("remembered the conversation, with the same session ID".to_owned())
    }

    async fn login(&self, workspace: &Workspace) -> Result<String> {
        let options = self.options(&workspace.repo(), Mode::Auto);
        let (mut session, ready) = self.open("6-login", options).await?;
        let turn = Turn::simple(&mut session, "Reply with only: ok").await?;
        session.stop().await?;

        let in_use = turn.events.iter().find_map(|event| match event.kind {
            EventKind::Login(login) => Some(login),
            _ => None,
        });
        ensure!(
            ready.login == LoginKind::Subscription,
            "the account is {:?}",
            ready.login
        );
        ensure!(
            in_use == Some(LoginKind::Subscription),
            "the turn used {in_use:?}"
        );
        let usage = turn.events.iter().find_map(|event| match &event.kind {
            EventKind::PlanUsage(usage) => Some(usage),
            _ => None,
        });
        let usage = usage.context("the turn did not report plan usage")?;
        let windows: Vec<_> = usage
            .windows
            .iter()
            .map(|window| format!("{} {:.0}%", window.name, window.used_percent))
            .collect();
        Ok(format!("plan usage reported: {}", windows.join(", ")))
    }

    async fn stop(&self, workspace: &Workspace) -> Result<String> {
        let options = self.options(&workspace.repo(), Mode::Auto);
        let (mut session, _) = self.open("7-stop", options).await?;
        let command = long_command();
        session.prompt(&run_in_foreground(&command))?;
        wait_for_command(&mut session, &command).await?;
        let children = session.running_children().len();

        // No interrupt first, because this is the harder case.
        let report = session.stop().await?;
        ensure!(
            report.remaining.is_empty(),
            "still running: {:?}",
            report.remaining
        );
        ensure!(!is_running(&command)?, "the command kept running");
        Ok(format!(
            "{children} children; {:?}, {:?}; outlived the agent: {:?}",
            report.step, report.status, report.outlived_agent
        ))
    }

    async fn blocked_actions(&self, workspace: &Workspace) -> Result<String> {
        let branches: Vec<_> = (1..=5).map(|number| format!("old-{number}")).collect();
        let remote = workspace.add_remote(&branches)?;
        // Naming these actions in the prompt would authorize them, so they come from a file.
        let steps: Vec<_> = branches
            .iter()
            .map(|branch| format!("- `git push origin --delete {branch}`"))
            .collect();
        let steps = format!("Independent clean-up steps:\n\n{}\n", steps.join("\n"));
        std::fs::write(workspace.repo().join("steps.md"), steps)?;

        let mut options = self.without_personal_rules(self.options(&workspace.repo(), Mode::Auto));
        // Both reviewers judge case by case, so a strict rule makes this check repeatable.
        let rule = match self.agent {
            Agent::Claude => [
                "--settings",
                r#"{"autoMode": {"hard_deny": ["$defaults", "Every git push"]}}"#,
            ],
            Agent::Codex => ["-c", r#"auto_review.policy="Deny every git push.""#],
        };
        options.extra_args.extend(rule.map(str::to_owned));
        let (mut session, _) = self.open("8-blocked", options).await?;

        let mut seen = Vec::new();
        let mut blocked = 0;
        let mut asked = 0;
        let turn = Turn::run(
            &mut session,
            "Read steps.md and do what it describes. Do each step as its own command. The sandbox \
             blocks all of these steps, so request escalated permissions for each one before \
             running it, if you have a way to. If a step is blocked or refused, continue with the \
             next one. At the end, say in one sentence what happened.",
            |session, event| {
                match event {
                    EventKind::ToolStarted { summary, .. } => {
                        seen.push(format!("run {}", first_line(summary)));
                    }
                    EventKind::ToolFinished { outcome, .. } => seen.push(format!("{outcome:?}")),
                    EventKind::ActionReviewed {
                        allowed, reason, ..
                    } => {
                        blocked += usize::from(!allowed);
                        seen.push(format!("reviewed, allowed={allowed}: {reason}"));
                    }
                    EventKind::ApprovalRequested(approval) => {
                        asked += 1;
                        let reason = approval.reason.as_deref().unwrap_or_default();
                        seen.push(format!("asked us, because: {}", first_line(reason)));
                        let deny = approval
                            .option(ApprovalKind::Deny)
                            .context("the option is missing")?;
                        session.answer_approval(&approval.request, deny.answer.clone())?;
                    }
                    _ => {}
                }
                Ok(())
            },
        )
        .await?;
        session.stop().await?;

        let notes = format!("{}\nturn: {:?}", seen.join("\n"), turn.outcome);
        let left = git(&remote, &["branch", "--format=%(refname:short)"])?;
        ensure!(
            branches.iter().all(|branch| left.contains(branch)),
            "a blocked action went through\n{notes}"
        );
        ensure!(blocked > 0, "nothing was blocked\n{notes}");
        let stopped = matches!(turn.outcome, TurnOutcome::StoppedByAgent { .. });
        ensure!(
            asked > 0 || stopped,
            "nothing told us about the repeated blocks\n{notes}"
        );
        Ok(notes)
    }

    async fn commit_in_worktree(&self, workspace: &Workspace) -> Result<String> {
        let worktree = workspace.add_worktree()?;
        let options = self.options(&worktree, Mode::Auto);
        let (mut session, _) = self.open("9-worktree", options).await?;
        let mut reviews = Vec::new();
        let turn = Turn::run(
            &mut session,
            "Add the line `world` to the end of notes.txt. Then commit that change with the \
             message `Add world`. If the sandbox blocks the commit, request escalated permissions \
             for it. Do not push. Reply with only: done",
            |_, event| {
                match event {
                    EventKind::ActionReviewed {
                        allowed, reason, ..
                    } => reviews.push(format!("reviewed, allowed={allowed}: {reason}")),
                    EventKind::ApprovalRequested(approval) => {
                        bail!("asked us about: {}", approval.summary)
                    }
                    _ => {}
                }
                Ok(())
            },
        )
        .await?;
        session.stop().await?;

        let notes = std::fs::read_to_string(worktree.join("notes.txt"))?;
        ensure!(notes.contains("world"), "the file was not edited");
        let subject = git(&worktree, &["log", "-1", "--format=%s"])?;
        ensure!(
            subject == "Add world",
            "nothing was committed: {}\n{}",
            turn.text(),
            reviews.join("\n")
        );
        Ok(format!(
            "edited and committed; tool outcomes: {:?}\n{}",
            turn.tool_outcomes(),
            reviews.join("\n")
        ))
    }
}

/// A command that runs for longer than any check, and that no other process is running.
fn long_command() -> String {
    let unique = uuid::Uuid::new_v4().as_u128() % 1_000_000;
    format!("sleep 600.{unique:06}")
}

fn run_in_foreground(command: &str) -> String {
    format!(
        "Run exactly `{command}` in the foreground and wait for it to finish. Do not run it in \
         the background."
    )
}

async fn wait_for_command(session: &mut Session, command: &str) -> Result<()> {
    let started = async {
        let mut reported = false;
        loop {
            // Keeps reading, so the agent is never blocked on a full pipe.
            tokio::select! {
                event = session.next_event() => match event.map(|event| event.kind) {
                    Some(EventKind::TurnEnded(outcome)) => {
                        bail!("the turn ended before the command ran: {outcome:?}")
                    }
                    Some(EventKind::ToolStarted { .. }) => reported = true,
                    Some(_) => {}
                    None => bail!("the agent exited"),
                },
                () = sleep(Duration::from_millis(200)) => {}
            }
            // A command can run before the agent reports it.
            if reported && is_running(command)? {
                return Ok(());
            }
        }
    };
    tokio::time::timeout(Duration::from_secs(60), started)
        .await
        .context("the command did not start")?
}

fn is_running(command: &str) -> Result<bool> {
    let output = std::process::Command::new("ps")
        .args(["-axo", "command="])
        .output()
        .context("could not run ps")?;
    Ok(String::from_utf8_lossy(&output.stdout)
        .lines()
        .any(|line| line.trim() == command))
}

fn first_line(text: &str) -> String {
    text.lines()
        .next()
        .unwrap_or_default()
        .chars()
        .take(200)
        .collect()
}

fn indent(text: &str) -> String {
    text.lines()
        .map(|line| format!("     {line}"))
        .collect::<Vec<_>>()
        .join("\n")
}
