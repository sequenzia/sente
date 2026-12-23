//! The desktop window. It passes messages between the UI and the daemon, in both directions and in
//! order, and does not look at them.
#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

use std::sync::Mutex;

use anyhow::{Context, Result};
use sente_core::api::{ActsFor, ClientMessage, DaemonMessage, Sender};
use sente_daemon::client::Client;
use sente_daemon::location::Location;
use serde::Serialize;
use tauri::State;
use tauri::ipc::Channel;
use tokio::sync::mpsc;

/// Where messages from the UI go. Replacing it ends the previous connection.
#[derive(Default)]
struct Connection(Mutex<Option<mpsc::UnboundedSender<ClientMessage>>>);

#[derive(Clone, Serialize)]
#[serde(tag = "type", content = "data", rename_all = "snake_case")]
enum Update {
    Message(Box<DaemonMessage>),
    /// The daemon has ended. Nothing comes after this.
    Closed,
}

/// Connects to the daemon and starts it if needed. The page calls this again after a reload.
#[tauri::command]
async fn connect(
    updates: Channel<Update>,
    connection: State<'_, Connection>,
) -> Result<(), String> {
    let client = open().await.map_err(|error| format!("{error:#}"))?;
    let (requests, received) = mpsc::unbounded_channel();
    *connection.0.lock().unwrap() = Some(requests);
    tauri::async_runtime::spawn(pass_messages(client, received, updates));
    Ok(())
}

#[tauri::command]
fn send(message: ClientMessage, connection: State<'_, Connection>) -> Result<(), String> {
    let requests = connection.0.lock().unwrap();
    requests
        .as_ref()
        .and_then(|requests| requests.send(message).ok())
        .ok_or_else(|| "The daemon has ended.".to_owned())
}

async fn open() -> Result<Client> {
    let sender = Sender {
        client: "app".to_owned(),
        acts_for: ActsFor::Person,
    };
    // Both programs come from the same build, so that their versions always match.
    let program = std::env::current_exe()
        .context("the app's own folder is unknown")?
        .with_file_name(format!("sente{}", std::env::consts::EXE_SUFFIX));
    Client::connect_or_start(&Location::of_user()?, &sender, &program).await
}

async fn pass_messages(
    mut client: Client,
    mut requests: mpsc::UnboundedReceiver<ClientMessage>,
    updates: Channel<Update>,
) {
    loop {
        tokio::select! {
            request = requests.recv() => {
                let Some(request) = request else { return };
                if client.forward(&request).await.is_err() {
                    break;
                }
            }
            message = client.next() => {
                let Ok(Some(message)) = message else { break };
                if updates.send(Update::Message(Box::new(message))).is_err() {
                    return;
                }
            }
        }
    }
    updates.send(Update::Closed).ok();
}

fn main() {
    tauri::Builder::default()
        .manage(Connection::default())
        .invoke_handler(tauri::generate_handler![connect, send])
        .run(tauri::generate_context!())
        .expect("the window could not be opened");
}
