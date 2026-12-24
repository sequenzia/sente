//! What Mac users expect: closing the window keeps the app in the Dock, quitting asks first if
//! agents are at work, and a held key repeats as in other terminals.

use objc2_foundation::{NSDictionary, NSNumber, NSString, NSUserDefaults, ns_string};
use tauri::menu::{Menu, MenuEvent, MenuItem, MenuItemKind};
use tauri::{AppHandle, Builder, Manager, Window, WindowEvent, Wry};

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
}
