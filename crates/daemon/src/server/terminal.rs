//! A connection that shows a terminal. See [`sente_core::frames`].

use std::sync::{Arc, Mutex};
use std::time::Duration;

use anyhow::Result;
use sente_core::api::{ApiError, DaemonMessage, ErrorCode, Reply, Screen, TerminalSize};
use sente_core::frames::{FromTerminal, ToTerminal};
use tokio::io::{AsyncRead, AsyncWrite, AsyncWriteExt};
use tokio::time::{Instant, sleep};

use crate::herdr::{Credit, View, ViewEvent};
use crate::hub::Hub;

/// Longer than it takes to start an agent, or to find its terminal again.
const START_LIMIT: Duration = Duration::from_secs(60);
const RETRY_AFTER: Duration = Duration::from_millis(100);

/// The request that turns a connection into a terminal.
pub struct Attach {
    pub id: u64,
    pub session: String,
    pub screen: Screen,
    pub history: u32,
}

struct Shared {
    /// Of the current view.
    credit: Credit,
    /// The size of the client's window.
    size: TerminalSize,
}

pub async fn serve(
    mut read: impl AsyncRead + Unpin,
    mut write: impl AsyncWrite + Unpin,
    attach: Attach,
    viewer: u64,
    hub: &Arc<Hub>,
) -> Result<()> {
    let Attach {
        id,
        session,
        screen,
        history,
    } = attach;
    let Some(view) = find(hub, &session, history).await else {
        let error = ApiError::new(ErrorCode::TerminalEnded, "This terminal has ended.");
        return send(&mut write, &DaemonMessage::Refused { id, error }).await;
    };
    let reply = Reply::Done;
    send(&mut write, &DaemonMessage::Reply { id, reply }).await?;
    if let Some(colors) = &screen.colors {
        hub.terminals.colors(&session, colors).await;
    }
    hub.terminals.resize(&session, screen.size).await;

    let shared = Mutex::new(Shared {
        credit: view.credit(),
        size: screen.size,
    });
    let result = tokio::select! {
        result = show(&mut write, view, &shared, &session, hub) => result,
        result = control(&mut read, &shared, &session, viewer, hub) => result,
    };
    hub.terminals.focus(&session, viewer, false).await;
    result
}

async fn show(
    write: &mut (impl AsyncWrite + Unpin),
    mut view: View,
    shared: &Mutex<Shared>,
    session: &str,
    hub: &Arc<Hub>,
) -> Result<()> {
    loop {
        while let Some(event) = view.next().await {
            let frame = match event {
                ViewEvent::Output(bytes) => FromTerminal::Output(bytes),
                ViewEvent::Size(size) => FromTerminal::Size(size),
            };
            write.write_all(&frame.encode()).await?;
        }
        // If herdr-core was replaced, the program is still there and the next view draws it again.
        let found = match view.is_lost() {
            true => find(hub, session, 0).await,
            false => None,
        };
        let Some(found) = found else {
            break;
        };
        view = found;
        let size = {
            let mut shared = shared.lock().unwrap();
            shared.credit = view.credit();
            shared.size
        };
        // It has fallen back to another size in the meantime.
        hub.terminals.resize(session, size).await;
    }
    write.write_all(&FromTerminal::Ended.encode()).await?;
    Ok(())
}

async fn control(
    read: &mut (impl AsyncRead + Unpin),
    shared: &Mutex<Shared>,
    session: &str,
    viewer: u64,
    hub: &Arc<Hub>,
) -> Result<()> {
    let terminals = &hub.terminals;
    let size = || shared.lock().unwrap().size;
    while let Some(frame) = ToTerminal::read(read).await? {
        match frame {
            ToTerminal::Input(bytes) => {
                terminals.resize(session, size()).await;
                terminals.input(session, &bytes).await;
            }
            ToTerminal::Size(new) => {
                shared.lock().unwrap().size = new;
                terminals.resize(session, new).await;
            }
            ToTerminal::Focus(focused) => {
                if focused {
                    terminals.resize(session, size()).await;
                }
                terminals.focus(session, viewer, focused).await;
            }
            ToTerminal::Colors(colors) => terminals.colors(session, &colors).await,
            ToTerminal::Shown(bytes) => {
                let credit = shared.lock().unwrap().credit.clone();
                credit.confirm(bytes).await;
            }
        }
    }
    Ok(())
}

/// Waits while the terminal is starting or being found again. Returns `None` if it has ended.
async fn find(hub: &Arc<Hub>, session: &str, history: u32) -> Option<View> {
    let deadline = Instant::now() + START_LIMIT;
    while hub.is_in_terminal(session) && Instant::now() < deadline {
        if let Ok(view) = hub.terminals.view(session, history).await {
            return Some(view);
        }
        sleep(RETRY_AFTER).await;
    }
    None
}

async fn send(write: &mut (impl AsyncWrite + Unpin), message: &DaemonMessage) -> Result<()> {
    let mut line = serde_json::to_vec(message)?;
    line.push(b'\n');
    write.write_all(&line).await?;
    Ok(())
}
