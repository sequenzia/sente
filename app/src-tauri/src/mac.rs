//! What Mac users expect: closing the window keeps the app in the Dock, quitting asks first if
//! agents are at work, a held key repeats as in other terminals, and notifications tell what happens
//! while the user is somewhere else.

pub mod notifications;

use std::process::Stdio;

use anyhow::{Context, Result, ensure};
use objc2::rc::Retained;
use objc2::runtime::AnyObject;
use objc2::{class, msg_send};
use objc2_foundation::{NSDictionary, NSNumber, NSString, NSUserDefaults, ns_string};
use tauri::menu::{Menu, MenuEvent, MenuItem, MenuItemKind};
use tauri::{AppHandle, Builder, Manager, Window, WindowEvent, Wry};
use tokio::io::AsyncWriteExt;
use tokio::process::Command;

use crate::QuitListener;

const QUIT: &str = "quit";

pub fn set_up(builder: Builder<Wry>) -> Builder<Wry> {
    repeat_held_keys();
    builder
        .menu(menu)
        .on_menu_event(|app, event: MenuEvent| {
            if event.id() == QUIT {
                ask_to_quit(app);
            }
        })
        .on_window_event(hide_instead_of_closing)
        .setup(|app| {
            notifications::set_up(app.handle());
            Ok(())
        })
}

fn press_and_hold() -> &'static NSString {
    ns_string!("ApplePressAndHoldEnabled")
}

/// Without this, holding a letter offers its accents and types it only once. macOS reads the
/// setting at the first key press and keeps it for the whole app, so the chat cannot differ from
/// the terminal. This is only a default: nothing is saved, and the user's own setting wins.
fn repeat_held_keys() {
    let off = NSNumber::numberWithBool(false);
    let settings = NSDictionary::from_slices(&[press_and_hold()], &[off.as_ref()]);
    // SAFETY: a number is a valid value for a setting.
    unsafe { NSUserDefaults::standardUserDefaults().registerDefaults(&settings) };
}

/// Tauri's menu, with another "Quit". Its own one ends the app at once. "Quit" in the Dock and
/// logging out still do that, and the agents keep running then.
fn menu(app: &AppHandle) -> tauri::Result<Menu<Wry>> {
    let menu = Menu::default(app)?;
    if let Some(MenuItemKind::Submenu(first)) = menu.items()?.first() {
        first.remove_at(first.items()?.len() - 1)?;
        let title = format!("Quit {}", app.package_info().name);
        first.append(&MenuItem::with_id(app, QUIT, title, true, Some("Cmd+Q"))?)?;
    }
    Ok(menu)
}

fn ask_to_quit(app: &AppHandle) {
    let listener = app.state::<QuitListener>();
    let is_told = match &*listener.0.lock().unwrap() {
        Some(asked) => asked.send(()).is_ok(),
        None => false,
    };
    // Before the UI has loaded, nobody could answer.
    if !is_told {
        app.exit(0);
    }
}

/// Puts a text on the clipboard. WebKit lets the page do that only right after a click or a key
/// press, but a program in a terminal can take longer.
#[tauri::command]
pub async fn copy(text: String) -> Result<(), String> {
    let copied = pass_to("/usr/bin/pbcopy", &text).await;
    copied.map_err(|error| format!("could not copy: {error:#}"))
}

async fn pass_to(program: &str, text: &str) -> Result<()> {
    let mut child = Command::new(program)
        // Apps have no language settings, and pbcopy expects an old encoding then.
        .env("LC_CTYPE", "UTF-8")
        .stdin(Stdio::piped())
        .spawn()?;
    let mut input = child.stdin.take().context("it takes no text")?;
    input.write_all(text.as_bytes()).await?;
    drop(input);
    let status = child.wait().await?;
    ensure!(status.success(), "{status}");
    Ok(())
}

/// Brings the app back and to the front if it is hidden. Its window cannot get the focus before.
/// Must run on the main thread.
pub fn unhide() {
    // SAFETY: both methods exist, with these types.
    unsafe {
        let app: Retained<AnyObject> = msg_send![class!(NSApplication), sharedApplication];
        let _: () = msg_send![&app, unhide: None::<&AnyObject>];
    }
}

/// Hides the app and not only its window, so that switching to the app brings it back. The page
/// keeps everything, such as messages that were not sent yet.
fn hide_instead_of_closing(window: &Window, event: &WindowEvent) {
    if let WindowEvent::CloseRequested { api, .. } = event
        && window.app_handle().hide().is_ok()
    {
        api.prevent_close();
    }
}

#[cfg(test)]
mod tests {
    use objc2_foundation::NSRegistrationDomain;

    use super::*;

    #[test]
    fn held_keys_repeat_unless_the_user_chose_otherwise() {
        repeat_held_keys();
        let defaults = NSUserDefaults::standardUserDefaults();
        // SAFETY: the name comes from the system and never changes.
        let registered = defaults.volatileDomainForName(unsafe { NSRegistrationDomain });
        let value = registered.objectForKey(press_and_hold()).unwrap();
        assert!(!value.downcast::<NSNumber>().unwrap().boolValue());
    }

    #[tokio::test]
    async fn copying_uses_the_right_encoding_and_tells_if_it_failed() {
        let shell = |script| pass_to("/bin/sh", script);
        shell("test \"$LC_CTYPE\" = UTF-8").await.unwrap();
        let failed = shell("exit 3").await.unwrap_err();
        assert!(failed.to_string().contains('3'), "{failed}");
    }
}
