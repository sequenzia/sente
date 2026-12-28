//! The terminal that the page shows. It has a connection to the daemon of its own, so that a lot of
//! output never delays other messages.

use std::sync::Mutex;

use anyhow::{Result, bail};
use sente_core::api::{Colors, ErrorCode, Screen, TerminalSize};
use sente_core::frames::{FromTerminal, ToTerminal};
use sente_daemon::client::Terminal;
use serde::{Deserialize, Serialize};
use tauri::State;
use tauri::ipc::{Channel, InvokeResponseBody};
use tokio::io::AsyncWriteExt;
use tokio::sync::mpsc;

/// How many lines from above the picture to show, so that the user can scroll up to them.
const HISTORY: u32 = 1000;

/// The page shows one terminal at a time. Opening another one ends the connection of the last, also
/// after a reload.
#[derive(Default)]
pub struct Shown(Mutex<Option<Open>>);

struct Open {
    id: u32,
    input: mpsc::UnboundedSender<Input>,
}

#[derive(Deserialize)]
#[serde(tag = "type", content = "data", rename_all = "snake_case")]
pub enum Input {
    Typed(String),
    /// The size of the page's terminal.
    Size(TerminalSize),
    Focus(bool),
    Colors(Colors),
    /// This many bytes of output have been shown.
    Shown(u32),
}

/// Everything but the output, which the page gets as plain bytes.
#[derive(Serialize)]
#[serde(tag = "type", content = "data", rename_all = "snake_case")]
enum Update {
    /// Applies to all output after it.
    Size(TerminalSize),
    Ended,
    /// The connection was lost, for this reason. The program may still run.
    Lost(String),
}

/// `id` is a number that the page has not used before.
#[tauri::command]
pub fn open_terminal(
    id: u32,
    session: String,
    screen: Screen,
    updates: Channel<InvokeResponseBody>,
    shown: State<'_, Shown>,
) {
    let (input, received) = mpsc::unbounded_channel();
    *shown.0.lock().unwrap() = Some(Open { id, input });
    tauri::async_runtime::spawn(async move {
        let last = match show(&session, screen, received, &updates).await {
            Ok(()) => Update::Ended,
            Err(error) => Update::Lost(format!("{error:#}")),
        };
        send(&updates, &last).ok();
    });
}

#[tauri::command]
pub fn send_to_terminal(id: u32, input: Input, shown: State<'_, Shown>) {
    if let Some(open) = &*shown.0.lock().unwrap()
        && open.id == id
    {
        // If this fails, the page is just about to hear that the terminal is gone.
        open.input.send(input).ok();
    }
}

#[tauri::command]
pub fn close_terminal(id: u32, shown: State<'_, Shown>) {
    shown.0.lock().unwrap().take_if(|open| open.id == id);
}

/// Returns once the program has ended or the page has closed the terminal.
async fn show(
    session: &str,
    screen: Screen,
    mut received: mpsc::UnboundedReceiver<Input>,
    updates: &Channel<InvokeResponseBody>,
) -> Result<()> {
    let attached = crate::open()
        .await?
        .attach(session, screen, HISTORY)
        .await?;
    let Terminal {
        mut output,
        mut input,
    } = match attached {
        Ok(terminal) => terminal,
        Err(error) if error.code == ErrorCode::TerminalEnded => return Ok(()),
        Err(error) => bail!(error.message),
    };
    let show = async {
        while let Some(frame) = FromTerminal::read(&mut output).await? {
            match frame {
                FromTerminal::Output(bytes) => updates.send(InvokeResponseBody::Raw(bytes))?,
                FromTerminal::Size(size) => send(updates, &Update::Size(size))?,
                FromTerminal::Ended => return Ok(()),
            }
        }
        bail!("The connection to this terminal was lost.")
    };
    let pass_input = async {
        while let Some(received) = received.recv().await {
            let frame = match received {
                Input::Typed(text) => ToTerminal::Input(text.into_bytes()),
                Input::Size(size) => ToTerminal::Size(size),
                Input::Focus(focused) => ToTerminal::Focus(focused),
                Input::Colors(colors) => ToTerminal::Colors(colors),
                Input::Shown(bytes) => ToTerminal::Shown(bytes),
            };
            input.write_all(&frame.encode()?).await?;
        }
        Ok(())
    };
    tokio::select! {
        result = show => result,
        result = pass_input => result,
    }
}

fn send(updates: &Channel<InvokeResponseBody>, update: &Update) -> Result<()> {
    let update = serde_json::to_string(update)?;
    Ok(updates.send(InvokeResponseBody::Json(update))?)
}
