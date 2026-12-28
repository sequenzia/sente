//! The desktop window. It passes messages between the UI and the daemon, in both directions and in
//! order, and does not look at them.
#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

#[cfg(target_os = "macos")]
mod mac;
mod terminal;

use std::sync::Mutex;

use anyhow::{Context, Result};
use sente_core::api::{ActsFor, ClientMessage, DaemonMessage, Sender};
use sente_daemon::client::Client;
use sente_daemon::location::Location;
use serde::Serialize;
use tauri::ipc::Channel;
use tauri::plugin::TauriPlugin;
use tauri::{AppHandle, Manager, State, Url, WebviewWindow, Wry};
use tokio::process::Command;
use tokio::sync::mpsc;

/// Where messages from the UI go. Replacing it ends the previous connection.
#[derive(Default)]
struct Connection(Mutex<Option<mpsc::UnboundedSender<ClientMessage>>>);

/// Where the UI hears that the user wants to quit.
#[derive(Default)]
struct QuitListener(Mutex<Option<Channel<()>>>);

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

/// From now on, the UI decides whether to ask something before the app quits.
#[tauri::command]
fn listen_for_quit(asked: Channel<()>, listener: State<'_, QuitListener>) {
    *listener.0.lock().unwrap() = Some(asked);
}

#[tauri::command]
fn show_window(window: WebviewWindow) -> Result<(), String> {
    #[cfg(target_os = "macos")]
    mac::unhide();
    window
        .unminimize()
        .and_then(|()| window.set_focus())
        .map_err(|error| error.to_string())
}

/// Shows on the app's icon how many sessions wait for the user.
#[tauri::command]
fn show_waiting(count: i64, window: WebviewWindow) -> Result<(), String> {
    window
        .set_badge_count((count > 0).then_some(count))
        .map_err(|error| error.to_string())
}

/// Leaves the daemon and its agents alone.
#[tauri::command]
fn quit(app: AppHandle) {
    app.exit(0);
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

/// Keeps the window on the UI. Links in an agent's reply open in the user's browser instead.
fn links() -> TauriPlugin<Wry> {
    tauri::plugin::Builder::new("links")
        .on_navigation(|webview, url| {
            let dev_url = &webview.config().build.dev_url;
            let is_ui = is_ui(url, dev_url.as_ref().filter(|_| tauri::is_dev()));
            if !is_ui && matches!(url.scheme(), "http" | "https") {
                let url = url.clone();
                tauri::async_runtime::spawn(async move { open_address(&url).await });
            }
            is_ui
        })
        .build()
}

fn is_ui(url: &Url, dev_url: Option<&Url>) -> bool {
    let is_own = match url.scheme() {
        "tauri" => true,
        // What Tauri uses on Windows.
        "http" if url.host_str() == Some("tauri.localhost") => true,
        _ => dev_url.is_some_and(|dev_url| url.origin() == dev_url.origin()),
    };
    is_own && matches!(url.path(), "" | "/")
}

/// A web page opens in the user's browser.
async fn open_address(url: &Url) {
    let mut command = if cfg!(windows) {
        let mut command = Command::new("rundll32");
        command.arg("url.dll,FileProtocolHandler");
        command
    } else {
        Command::new("/usr/bin/open")
    };
    if let Err(error) = command.arg(url.as_str()).status().await {
        eprintln!("could not open {url}: {error}");
    }
}

fn main() {
    let builder = tauri::Builder::default()
        .plugin(links())
        .manage(Connection::default())
        .manage(QuitListener::default())
        .manage(terminal::Shown::default())
        .invoke_handler(tauri::generate_handler![
            connect,
            send,
            listen_for_quit,
            show_window,
            show_waiting,
            quit,
            #[cfg(target_os = "macos")]
            mac::copy,
            #[cfg(target_os = "macos")]
            mac::notifications::notification_permission,
            #[cfg(target_os = "macos")]
            mac::notifications::notify,
            #[cfg(target_os = "macos")]
            mac::notifications::withdraw_notification,
            #[cfg(target_os = "macos")]
            mac::notifications::listen_for_clicks,
            #[cfg(target_os = "macos")]
            mac::notifications::open_notification_settings,
            terminal::open_terminal,
            terminal::send_to_terminal,
            terminal::close_terminal
        ]);
    #[cfg(target_os = "macos")]
    let builder = mac::set_up(builder);
    builder
        .run(tauri::generate_context!())
        .expect("the window could not be opened");
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_window_shows_only_the_ui() {
        let is_ui = |url: &str, dev_url: Option<&str>| {
            let dev_url = dev_url.map(|url| url.parse().unwrap());
            is_ui(&url.parse().unwrap(), dev_url.as_ref())
        };
        let dev_url = Some("http://localhost:5173");
        assert!(is_ui("tauri://localhost", None));
        assert!(is_ui("http://tauri.localhost/", None));
        assert!(is_ui("http://localhost:5173/", dev_url));
        // The dev server of a project that an agent works on often has the same address.
        assert!(!is_ui("http://localhost:5173/", None));
        assert!(!is_ui("tauri://localhost/src/app.ts", None));
        assert!(!is_ui("https://example.com/", dev_url));
        assert!(!is_ui("file:///etc/hosts", dev_url));
    }
}
