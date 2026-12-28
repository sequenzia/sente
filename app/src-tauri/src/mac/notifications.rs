//! Notifications. macOS allows them only for an app in a bundle, and only if the user agrees.

use std::ptr::NonNull;
use std::sync::Mutex;

use block2::{DynBlock, RcBlock};
use objc2::rc::Retained;
use objc2::runtime::{Bool, NSObject, NSObjectProtocol, ProtocolObject};
use objc2::{AnyThread, DefinedClass, define_class, msg_send};
use objc2_foundation::{NSArray, NSBundle, NSError, NSString, ns_string};
use objc2_user_notifications::{
    UNAuthorizationOptions, UNAuthorizationStatus, UNMutableNotificationContent, UNNotification,
    UNNotificationPresentationOptions, UNNotificationRequest, UNNotificationResponse,
    UNNotificationSettings, UNNotificationSound, UNUserNotificationCenter,
    UNUserNotificationCenterDelegate,
};
use serde::Serialize;
use tauri::ipc::Channel;
use tauri::{AppHandle, Manager, State, Url};
use tokio::sync::oneshot;

/// Where the UI hears which session's notification the user has clicked.
#[derive(Default)]
pub struct ClickListener(Mutex<Option<Channel<String>>>);

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Permission {
    On,
    Off,
    /// The user has not answered yet, or macOS has not asked.
    Undecided,
    Unavailable,
}

impl From<UNAuthorizationStatus> for Permission {
    fn from(status: UNAuthorizationStatus) -> Self {
        match status {
            UNAuthorizationStatus::NotDetermined => Self::Undecided,
            UNAuthorizationStatus::Denied => Self::Off,
            _ => Self::On,
        }
    }
}

define_class!(
    // SAFETY: NSObject can be subclassed freely, and this has no `Drop`.
    #[unsafe(super(NSObject))]
    #[ivars = AppHandle]
    struct Delegate;

    // SAFETY: nothing to uphold.
    unsafe impl NSObjectProtocol for Delegate {}

    // SAFETY: the signatures are those of the protocol.
    unsafe impl UNUserNotificationCenterDelegate for Delegate {
        /// Without this, macOS shows nothing while the app is in front. The UI has already decided
        /// that the user is looking at something else.
        #[unsafe(method(userNotificationCenter:willPresentNotification:withCompletionHandler:))]
        fn will_present(
            &self,
            _: &UNUserNotificationCenter,
            _: &UNNotification,
            done: &DynBlock<dyn Fn(UNNotificationPresentationOptions)>,
        ) {
            use UNNotificationPresentationOptions as Options;
            done.call((Options::Banner | Options::List | Options::Sound,));
        }

        #[unsafe(method(userNotificationCenter:didReceiveNotificationResponse:withCompletionHandler:))]
        fn clicked(
            &self,
            _: &UNUserNotificationCenter,
            response: &UNNotificationResponse,
            done: &DynBlock<dyn Fn()>,
        ) {
            let session = response.notification().request().identifier().to_string();
            let listener = self.ivars().state::<ClickListener>();
            if let Some(clicks) = &*listener.0.lock().unwrap() {
                clicks.send(session).ok();
            }
            done.call(());
        }
    }
);

impl Delegate {
    fn new(app: AppHandle) -> Retained<Self> {
        let this = Self::alloc().set_ivars(app);
        // SAFETY: this is how an NSObject starts.
        unsafe { msg_send![super(this), init] }
    }
}

pub fn set_up(app: &AppHandle) {
    app.manage(ClickListener::default());
    let Some(center) = center() else { return };
    let delegate = Delegate::new(app.clone());
    center.setDelegate(Some(ProtocolObject::from_ref(&*delegate)));
    // The center does not keep it, and needs it until the app ends.
    std::mem::forget(delegate);
    // The UI does not know what the app has shown before it was started again.
    center.removeAllDeliveredNotifications();
}

/// macOS ends a program without a bundle that asks for this, such as that of `pnpm tauri dev`.
fn center() -> Option<Retained<UNUserNotificationCenter>> {
    let path = NSBundle::mainBundle().bundlePath();
    path.hasSuffix(ns_string!(".app"))
        .then(UNUserNotificationCenter::currentNotificationCenter)
}

/// Lets macOS ask the user first, if wanted. It does that only once, and this waits for the answer.
#[tauri::command]
pub async fn notification_permission(ask: bool) -> Permission {
    let (found, permission) = oneshot::channel();
    if ask {
        let (answer, answered) = oneshot::channel();
        ask_user(answer);
        answered.await.ok();
    }
    read_permission(found);
    // Without a center, the channel is closed.
    permission.await.unwrap_or(Permission::Unavailable)
}

fn ask_user(answer: oneshot::Sender<()>) {
    let Some(center) = center() else { return };
    let answer = Mutex::new(Some(answer));
    let answered = RcBlock::new(move |_: Bool, _: *mut NSError| {
        if let Some(answer) = answer.lock().unwrap().take() {
            answer.send(()).ok();
        }
    });
    // Without the last one, macOS also hides the number on the Dock icon.
    let options = UNAuthorizationOptions::Alert
        | UNAuthorizationOptions::Sound
        | UNAuthorizationOptions::Badge;
    center.requestAuthorizationWithOptions_completionHandler(options, &answered);
}

fn read_permission(found: oneshot::Sender<Permission>) {
    let Some(center) = center() else { return };
    let found = Mutex::new(Some(found));
    let read = RcBlock::new(move |settings: NonNull<UNNotificationSettings>| {
        // SAFETY: macOS passes a valid object.
        let status = unsafe { settings.as_ref() }.authorizationStatus();
        if let Some(found) = found.lock().unwrap().take() {
            found.send(status.into()).ok();
        }
    });
    center.getNotificationSettingsWithCompletionHandler(&read);
}

/// Replaces the notification of the same session, if there is one.
#[tauri::command]
pub fn notify(session: &str, title: &str, text: &str) {
    let Some(center) = center() else { return };
    let content = UNMutableNotificationContent::new();
    content.setTitle(&NSString::from_str(title));
    content.setBody(&NSString::from_str(text));
    content.setSound(Some(&UNNotificationSound::defaultSound()));
    let request = UNNotificationRequest::requestWithIdentifier_content_trigger(
        &NSString::from_str(session),
        &content,
        None,
    );
    // This fails if the user does not allow it, which the UI says all the time.
    center.addNotificationRequest_withCompletionHandler(&request, None);
}

#[tauri::command]
pub fn withdraw_notification(session: &str) {
    if let Some(center) = center() {
        let sessions = NSArray::from_retained_slice(&[NSString::from_str(session)]);
        center.removeDeliveredNotificationsWithIdentifiers(&sessions);
    }
}

#[tauri::command]
pub fn listen_for_clicks(clicks: Channel<String>, listener: State<'_, ClickListener>) {
    *listener.0.lock().unwrap() = Some(clicks);
}

/// Shows the app's own page there.
#[tauri::command]
pub async fn open_notification_settings(app: AppHandle) {
    crate::open_address(&settings_address(&app.config().identifier)).await;
}

fn settings_address(app: &str) -> Url {
    let page = "x-apple.systempreferences:com.apple.Notifications-Settings.extension";
    format!("{page}?id={app}")
        .parse()
        .expect("the address is valid")
}

#[cfg(test)]
mod tests {
    use objc2::{ClassType, sel};

    use super::*;

    #[tokio::test]
    async fn a_program_without_a_bundle_goes_on_without_notifications() {
        for ask in [false, true] {
            assert_eq!(notification_permission(ask).await, Permission::Unavailable);
        }
        notify("a", "Fix the timetable", "Needs you");
        withdraw_notification("a");
    }

    #[test]
    fn macos_finds_the_methods_that_it_looks_for() {
        // In a debug build, this also compares their signatures with the protocol.
        let class = Delegate::class();
        for method in [
            sel!(userNotificationCenter:willPresentNotification:withCompletionHandler:),
            sel!(userNotificationCenter:didReceiveNotificationResponse:withCompletionHandler:),
        ] {
            assert!(class.responds_to(method), "{method:?}");
        }
    }

    #[test]
    fn only_a_clear_no_counts_as_off() {
        let permission = |status: UNAuthorizationStatus| Permission::from(status);
        assert_eq!(permission(UNAuthorizationStatus::Denied), Permission::Off);
        assert_eq!(
            permission(UNAuthorizationStatus::NotDetermined),
            Permission::Undecided
        );
        assert_eq!(
            permission(UNAuthorizationStatus::Authorized),
            Permission::On
        );
        // Quiet ones, without an answer from the user.
        assert_eq!(
            permission(UNAuthorizationStatus::Provisional),
            Permission::On
        );
    }

    #[test]
    fn the_settings_open_at_the_app() {
        assert_eq!(
            settings_address("dev.sente.desktop").as_str(),
            "x-apple.systempreferences:com.apple.Notifications-Settings.extension?id=dev.sente.desktop"
        );
    }
}
