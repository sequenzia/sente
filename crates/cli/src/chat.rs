//! A plain interactive session, for trying an agent by hand.

use std::io::Write;
use std::path::PathBuf;

use anyhow::Result;
use sente_core::environment::Login;
use sente_core::event::{Approval, EventKind, Question, QuestionAnswer, TurnOutcome};
use sente_core::protocol::{Agent, Mode, StartOptions};
use sente_core::session::Session;
use tokio::io::{AsyncBufReadExt, BufReader};

/// What the next line typed by the user answers.
enum Waiting {
    Prompt,
    Approval(Approval),
    Questions {
        request: String,
        questions: Vec<Question>,
        answers: Vec<QuestionAnswer>,
    },
    Turn,
}

pub async fn run(
    agent: Agent,
    mode: Mode,
    cwd: PathBuf,
    model: Option<String>,
    resume: Option<String>,
) -> Result<()> {
    let options = StartOptions {
        cwd,
        mode,
        login: Login::SubscriptionOnly,
        model,
        effort: None,
        resume,
        extra_args: Vec::new(),
    };
    let (mut session, ready) = Session::start(agent, options, None).await?;
    println!(
        "Version {}, {:?} login, session {}",
        ready.version, ready.login, ready.native_id
    );
    println!("Ctrl-C stops a turn. Ctrl-D quits.");

    let mut lines = BufReader::new(tokio::io::stdin()).lines();
    let mut waiting = Waiting::Prompt;
    show("\n> ");
    loop {
        tokio::select! {
            event = session.next_event() => match event {
                Some(event) => handle(event.kind, &mut waiting),
                None => {
                    println!("\nThe agent exited. {}", session.stderr_tail().join("\n"));
                    break;
                }
            },
            line = lines.next_line() => match line? {
                Some(line) => enter(&mut session, line.trim(), &mut waiting)?,
                None => break,
            },
            _ = tokio::signal::ctrl_c() => match waiting {
                Waiting::Prompt => break,
                _ => session.interrupt()?,
            },
        }
    }
    session.interrupt()?;
    let report = session.stop().await?;
    println!("\nStopped ({:?}).", report.step);
    Ok(())
}

fn handle(event: EventKind, waiting: &mut Waiting) {
    match event {
        EventKind::TextDelta { text, .. } | EventKind::ToolOutput { text, .. } => show(&text),
        EventKind::Text { .. } => println!(),
        EventKind::ToolStarted { name, summary, .. } => println!("[{name}] {summary}"),
        EventKind::ToolFinished { outcome, .. } => println!("[{outcome:?}]"),
        EventKind::ActionReviewed {
            allowed, reason, ..
        } => {
            println!(
                "[reviewer {}] {reason}",
                if allowed { "allowed" } else { "blocked" }
            );
        }
        EventKind::ApprovalRequested(approval) => {
            println!("\nAllow this? {}", approval.summary);
            if let Some(reason) = &approval.reason {
                println!("Reason: {reason}");
            }
            for (number, option) in approval.options.iter().enumerate() {
                println!("  {}. {}", number + 1, option.label);
            }
            show("Number: ");
            *waiting = Waiting::Approval(approval);
        }
        EventKind::QuestionsAsked { request, questions } => {
            if let Some(first) = questions.first() {
                ask(first);
            }
            *waiting = Waiting::Questions {
                request,
                questions,
                answers: Vec::new(),
            };
        }
        EventKind::Error {
            message,
            will_retry,
        } => {
            println!(
                "\nError{}: {message}",
                if will_retry { ", retrying" } else { "" }
            );
        }
        EventKind::TurnEnded(outcome) => {
            if outcome != TurnOutcome::Completed {
                println!("[{outcome:?}]");
            }
            *waiting = Waiting::Prompt;
            show("\n> ");
        }
        _ => {}
    }
}

fn enter(session: &mut Session, line: &str, waiting: &mut Waiting) -> Result<()> {
    match std::mem::replace(waiting, Waiting::Turn) {
        Waiting::Prompt if line.is_empty() => {
            *waiting = Waiting::Prompt;
            show("> ");
        }
        Waiting::Prompt => session.prompt(line)?,
        Waiting::Approval(approval) => match pick(line, &approval.options) {
            Some(option) => {
                session.answer_approval(&approval.request, option.answer.clone())?;
            }
            None => {
                show("Number: ");
                *waiting = Waiting::Approval(approval);
            }
        },
        Waiting::Questions {
            request,
            questions,
            mut answers,
        } => {
            let question = &questions[answers.len()];
            let answer = match pick(line, &question.choices) {
                Some(choice) => choice.label.clone(),
                None => line.to_owned(),
            };
            answers.push(QuestionAnswer {
                question: question.id.clone(),
                answers: vec![answer],
            });
            if let Some(next) = questions.get(answers.len()) {
                ask(next);
                *waiting = Waiting::Questions {
                    request,
                    questions,
                    answers,
                };
            } else {
                session.answer_questions(&request, &answers)?;
            }
        }
        Waiting::Turn => println!("A turn is running. Ctrl-C stops it."),
    }
    Ok(())
}

fn ask(question: &Question) {
    println!("\n{}", question.text);
    for (number, choice) in question.choices.iter().enumerate() {
        println!("  {}. {}: {}", number + 1, choice.label, choice.description);
    }
    show("Number or your own answer: ");
}

fn pick<'a, T>(line: &str, options: &'a [T]) -> Option<&'a T> {
    options.get(line.parse::<usize>().ok()?.checked_sub(1)?)
}

fn show(text: &str) {
    print!("{text}");
    std::io::stdout().flush().ok();
}
