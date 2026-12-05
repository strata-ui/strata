//! Notifications on Windows (spec 17.5): a toast through `ToastNotificationManager` when the
//! app's `app_id` is registered as an `AppUserModelID` (spec 28), else a balloon of the shell's
//! notification area. Clicks come back as [`PlatformEvent::NotificationActivated`].

use std::cell::RefCell;
use std::collections::VecDeque;
use std::fmt::Write as _;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};

use windows::Data::Xml::Dom::XmlDocument;
use windows::Foundation::TypedEventHandler;
use windows::UI::Notifications::{
    ToastActivatedEventArgs, ToastNotification, ToastNotificationManager,
};
use windows::core::{HSTRING, IInspectable, Interface};

use super::PlatformEvent;
use super::services::{NotificationSpec, Results};
use super::shell::Wake;

/// Toasts whose clicks this thread still listens for, as many as the kernel keeps live
/// (`MAX_LIVE` in `context/kernel/notify.rs`); the oldest is forgotten beyond this.
const MAX_TOASTS: usize = 1024;
/// Longest tag or group a toast takes (UTF-16 units).
const MAX_TAG: usize = 64;
/// The group of toasts whose app gave no usable tag.
const DEFAULT_GROUP: &str = "strata";
/// The launch argument of a click on the toast itself.
const BODY: &str = "body";

/// A toast shown by this thread.
struct Toast {
    id: u32,
    notification: ToastNotification,
    token: i64,
    group: HSTRING,
    app_id: HSTRING,
    /// Set by the click handler: a click ends the notification, as in the kernel.
    clicked: Arc<AtomicBool>,
}

/// What withdrawing a toast no longer listened to needs: its ID, group and `app_id`.
type Retired = (u32, HSTRING, HSTRING);

thread_local! {
    /// The toasts of the context running on this (UI) thread.
    static TOASTS: RefCell<VecDeque<Toast>> = const { RefCell::new(VecDeque::new()) };
    /// Toasts pushed out of `TOASTS`, so a later withdraw still takes them out of the
    /// notification center; as many as `TOASTS` holds.
    static RETIRED: RefCell<VecDeque<Retired>> = const { RefCell::new(VecDeque::new()) };
    /// Per `app_id` looked at: whether the system shows toasts for it.
    static REGISTERED: RefCell<Option<(String, bool)>> = const { RefCell::new(None) };
}

/// Shows notification `id`; a later one with the same ID replaces it.
pub(super) fn show(id: u32, app_id: &str, spec: &NotificationSpec, results: &Results, wake: Wake) {
    withdraw(id);
    if registered(app_id) && toast(id, app_id, spec, results, &wake).is_ok() {
        return;
    }
    // the kernel reports the fallback once per context
    results.push(PlatformEvent::NotificationFallback);
    super::shell::balloon(id, spec, results, wake);
}

/// Removes notification `id`, toast or balloon.
pub(super) fn withdraw(id: u32) {
    super::shell::withdraw_balloon(id);
    let gone = TOASTS.with_borrow_mut(|toasts| {
        let at = toasts.iter().position(|t| t.id == id)?;
        toasts.remove(at)
    });
    if let Some(t) = gone {
        forget(&t, true);
        return;
    }
    let retired = RETIRED.with_borrow_mut(|retired| {
        let at = retired.iter().position(|r| r.0 == id)?;
        retired.remove(at)
    });
    if let Some((id, group, app_id)) = retired {
        remove_from_history(id, &group, &app_id);
    }
}

/// Stops listening to every toast of this thread (the context ends); they stay in the
/// notification center.
pub(super) fn clear() {
    let all = TOASTS.with_borrow_mut(std::mem::take);
    for t in &all {
        forget(t, false);
    }
    RETIRED.with_borrow_mut(VecDeque::clear);
    REGISTERED.with_borrow_mut(|r| *r = None);
}

/// Stops listening to `t`; `remove` takes it off the screen and out of the notification
/// center too.
fn forget(t: &Toast, remove: bool) {
    let _ = t.notification.RemoveActivated(t.token);
    if remove {
        if let Ok(notifier) = ToastNotificationManager::CreateToastNotifierWithId(&t.app_id) {
            let _ = notifier.Hide(&t.notification);
        }
        remove_from_history(t.id, &t.group, &t.app_id);
    }
}

/// Takes toast `id` out of the notification center.
fn remove_from_history(id: u32, group: &HSTRING, app_id: &HSTRING) {
    if let Ok(history) = ToastNotificationManager::History() {
        let tag = HSTRING::from(id.to_string());
        let _ = history.RemoveGroupedTagWithId(&tag, group, app_id);
    }
}

/// Stops listening to the toasts clicked since the last call: the kernel has forgotten them.
fn forget_clicked() {
    let clicked = TOASTS.with_borrow_mut(|toasts| {
        let (clicked, kept): (VecDeque<Toast>, _) = std::mem::take(toasts)
            .into_iter()
            .partition(|t| t.clicked.load(Ordering::Relaxed));
        *toasts = kept;
        clicked
    });
    for t in &clicked {
        forget(t, false);
    }
}

/// Whether the system shows toasts for `app_id`: an `AppUserModelID` that is not registered
/// (spec 28: a Start menu shortcut or a package) has no notification setting.
fn registered(app_id: &str) -> bool {
    if let Some(known) = REGISTERED.with_borrow(|r| {
        r.as_ref()
            .filter(|(id, _)| id == app_id)
            .map(|(_, known)| *known)
    }) {
        return known;
    }
    let known = ToastNotificationManager::CreateToastNotifierWithId(&HSTRING::from(app_id))
        .and_then(|n| n.Setting())
        .is_ok();
    REGISTERED.with_borrow_mut(|r| *r = Some((app_id.to_owned(), known)));
    known
}

/// `text` for XML: escaped, and without the characters XML 1.0 cannot hold.
fn xml_text(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    for c in text.chars() {
        match c {
            '&' => out.push_str("&amp;"),
            '<' => out.push_str("&lt;"),
            '>' => out.push_str("&gt;"),
            '"' => out.push_str("&quot;"),
            '\'' => out.push_str("&apos;"),
            '\t' | '\n' | '\r' => out.push(c),
            c if c < ' ' || matches!(c, '\u{FFFE}' | '\u{FFFF}') => {}
            c => out.push(c),
        }
    }
    out
}

/// The toast's XML: title, body, up to three buttons; silent and sticky as the flags say.
fn toast_xml(spec: &NotificationSpec) -> String {
    let mut xml = format!("<toast launch=\"{BODY}\"");
    if spec.sticky {
        // a reminder stays on screen until the user reacts; it needs a button
        xml.push_str(if spec.actions.is_empty() {
            " duration=\"long\""
        } else {
            " scenario=\"reminder\""
        });
    }
    xml.push_str("><visual><binding template=\"ToastGeneric\">");
    for text in [&spec.title, &spec.body] {
        if !text.is_empty() {
            xml.push_str("<text>");
            xml.push_str(&xml_text(text));
            xml.push_str("</text>");
        }
    }
    xml.push_str("</binding></visual>");
    if !spec.actions.is_empty() {
        xml.push_str("<actions>");
        for (i, label) in spec.actions.iter().enumerate() {
            let _ = write!(
                xml,
                "<action content=\"{}\" arguments=\"{i}\" activationType=\"foreground\"/>",
                xml_text(label)
            );
        }
        xml.push_str("</actions>");
    }
    if spec.silent {
        xml.push_str("<audio silent=\"true\"/>");
    }
    xml.push_str("</toast>");
    xml
}

/// The action a toast's activation names: its index, or `u32::MAX` for the toast itself.
fn action_of(arguments: &str) -> u32 {
    arguments
        .parse::<u32>()
        .ok()
        .filter(|i| *i < 3)
        .unwrap_or(u32::MAX)
}

/// The group a toast goes into: the app's tag when the system takes it.
fn group_of(tag: &str) -> &str {
    let units = tag.encode_utf16().count();
    if (1..=MAX_TAG).contains(&units) {
        tag
    } else {
        DEFAULT_GROUP
    }
}

/// Shows `spec` as a toast of `app_id`; its clicks go to `results`.
fn toast(
    id: u32,
    app_id: &str,
    spec: &NotificationSpec,
    results: &Results,
    wake: &Wake,
) -> windows::core::Result<()> {
    let app_id = HSTRING::from(app_id);
    let notifier = ToastNotificationManager::CreateToastNotifierWithId(&app_id)?;
    let document = XmlDocument::new()?;
    document.LoadXml(&HSTRING::from(toast_xml(spec)))?;
    let toast = ToastNotification::CreateToastNotification(&document)?;
    let group = HSTRING::from(group_of(&spec.tag));
    toast.SetTag(&HSTRING::from(id.to_string()))?;
    toast.SetGroup(&group)?;
    let clicked = Arc::new(AtomicBool::new(false));
    let (results, wake, seen) = (results.clone(), Arc::clone(wake), Arc::clone(&clicked));
    // runs on a thread of the system's: the click goes through `results`
    let handler = TypedEventHandler::<ToastNotification, IInspectable>::new(move |_, args| {
        let arguments = args
            .as_ref()
            .and_then(|a| a.cast::<ToastActivatedEventArgs>().ok())
            .and_then(|a| a.Arguments().ok())
            .map(|a| a.to_string_lossy())
            .unwrap_or_default();
        seen.store(true, Ordering::Relaxed);
        results.push(PlatformEvent::NotificationActivated {
            id,
            action: action_of(&arguments),
        });
        wake();
        Ok(())
    });
    let token = toast.Activated(&handler)?;
    if let Err(e) = notifier.Show(&toast) {
        let _ = toast.RemoveActivated(token);
        return Err(e);
    }
    forget_clicked();
    let evicted = TOASTS.with_borrow_mut(|toasts| {
        toasts.push_back(Toast {
            id,
            notification: toast,
            token,
            group,
            app_id,
            clicked,
        });
        (toasts.len() > MAX_TOASTS)
            .then(|| toasts.pop_front())
            .flatten()
    });
    if let Some(old) = evicted {
        forget(&old, false);
        RETIRED.with_borrow_mut(|retired| {
            if retired.len() >= MAX_TOASTS {
                retired.pop_front();
            }
            retired.push_back((old.id, old.group, old.app_id));
        });
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn toast_xml_is_escaped_and_follows_the_flags() {
        let spec = NotificationSpec {
            title: "Saved <1> & \"2\"".into(),
            body: "a\u{1}b".into(),
            actions: vec!["Open".into(), "Later".into()],
            silent: true,
            sticky: true,
            ..NotificationSpec::default()
        };
        assert_eq!(
            toast_xml(&spec),
            "<toast launch=\"body\" scenario=\"reminder\"><visual><binding \
             template=\"ToastGeneric\"><text>Saved &lt;1&gt; &amp; &quot;2&quot;</text>\
             <text>ab</text></binding></visual><actions><action content=\"Open\" \
             arguments=\"0\" activationType=\"foreground\"/><action content=\"Later\" \
             arguments=\"1\" activationType=\"foreground\"/></actions><audio \
             silent=\"true\"/></toast>"
        );
        let plain = NotificationSpec {
            sticky: true,
            ..NotificationSpec::default()
        };
        assert!(toast_xml(&plain).starts_with("<toast launch=\"body\" duration=\"long\">"));
    }

    #[test]
    fn an_embedded_context_leaves_nothing_for_the_next_one() {
        for _ in 0..2 {
            let context = super::super::headless::Headless::embedded();
            registered("dev.strata.tests.unregistered");
            RETIRED.with_borrow_mut(|r| {
                r.push_back((7, HSTRING::from(DEFAULT_GROUP), HSTRING::from("dev.strata")));
            });
            drop(context);
            assert!(REGISTERED.with_borrow(Option::is_none));
            assert!(RETIRED.with_borrow(VecDeque::is_empty));
            assert!(TOASTS.with_borrow(VecDeque::is_empty));
        }
    }

    #[test]
    fn activations_name_an_action_or_the_toast() {
        assert_eq!(action_of("1"), 1);
        assert_eq!(action_of(BODY), u32::MAX);
        assert_eq!(action_of("7"), u32::MAX);
        assert_eq!(action_of(""), u32::MAX);
        assert_eq!(group_of(""), DEFAULT_GROUP);
        assert_eq!(group_of("mail"), "mail");
        assert_eq!(group_of(&"x".repeat(65)), DEFAULT_GROUP);
    }
}
