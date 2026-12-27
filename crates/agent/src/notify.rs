//! Windows notifications (the action center) through UserNotificationListener.
//!
//! Windows only lets apps with package identity read notifications. The agent
//! gets one from a sparse package registered for %LOCALAPPDATA%\PhoneDeck (see
//! packaging/). Without it, or without the user's consent, the phone gets
//! `available: false` and a reason instead of a list.
//!
//! Event-driven when Windows supports `NotificationChanged` for this app;
//! otherwise the snapshot is refreshed every few seconds, only while a phone
//! is connected.

use crate::{actions, clipboard, extract};
use deck_proto::{NotificationAction, NotificationActionKind, NotificationInfo, NotificationsState, ServerMsg};
use std::net::TcpStream;
use std::sync::mpsc::{channel, Receiver, RecvTimeoutError, Sender};
use std::sync::{Arc, Mutex};
use std::thread::{self, JoinHandle};
use std::time::Duration;
use windows::core::PWSTR;
use windows::Foundation::TypedEventHandler;
use windows::UI::Notifications::Management::{UserNotificationListener, UserNotificationListenerAccessStatus};
use windows::UI::Notifications::{KnownNotificationBindings, NotificationKinds, UserNotification};
use windows::Win32::Storage::Packaging::Appx::GetCurrentPackageFullName;
use windows::Win32::System::Com::{CoInitializeEx, COINIT_MULTITHREADED};
use windows::Win32::System::SystemInformation::GetSystemTimeAsFileTime;

const MAX_ITEMS: usize = 30;
const POLL: Duration = Duration::from_secs(3);

/// Full name of our package, or None when the agent runs without identity.
pub fn package_name() -> Option<String> {
    let mut len = 0u32;
    unsafe {
        let _ = GetCurrentPackageFullName(&mut len, None);
        if len == 0 {
            return None;
        }
        let mut buf = vec![0u16; len as usize];
        if GetCurrentPackageFullName(&mut len, Some(PWSTR(buf.as_mut_ptr()))).is_err() {
            return None;
        }
        Some(String::from_utf16_lossy(&buf[..len.saturating_sub(1) as usize]))
    }
}

/// Logs identity and asks Windows for access once at startup (Windows shows
/// its own consent prompt or uses the Settings toggle).
pub fn check_at_startup() {
    let _ = thread::Builder::new().name("notify-access".into()).spawn(|| {
        unsafe {
            let _ = CoInitializeEx(None, COINIT_MULTITHREADED);
        }
        match package_name() {
            None => log!("notifications: no package identity, notifications are off (see packaging/README.md)"),
            Some(p) => {
                log!("notifications: running as package {p}");
                match access(true) {
                    Ok(()) => log!("notifications: access granted"),
                    Err(e) => log!("notifications: {e}"),
                }
            }
        }
    });
}

fn access(request: bool) -> Result<(), String> {
    let l = UserNotificationListener::Current().map_err(|e| format!("listener unavailable: {e}"))?;
    let mut status = l.GetAccessStatus().map_err(|e| e.to_string())?;
    if status == UserNotificationListenerAccessStatus::Unspecified && request {
        status = l.RequestAccessAsync().and_then(|op| op.get()).map_err(|e| format!("access request failed: {e}"))?;
    }
    if status == UserNotificationListenerAccessStatus::Allowed {
        Ok(())
    } else {
        Err("brak zgody na dostęp do powiadomień: Ustawienia → Prywatność i zabezpieczenia → Powiadomienia".into())
    }
}

pub fn dismiss(id: u32) {
    match UserNotificationListener::Current().and_then(|l| l.RemoveNotification(id)) {
        Ok(()) => log!("notifications: dismissed {id}"),
        Err(e) => log!("notifications: dismiss {id} failed: {e}"),
    }
}

enum Event {
    Changed,
    Stop,
}

pub struct Watcher {
    stop: Sender<Event>,
    thread: Option<JoinHandle<()>>,
}

impl Drop for Watcher {
    fn drop(&mut self) {
        let _ = self.stop.send(Event::Stop);
        if let Some(t) = self.thread.take() {
            let _ = t.join();
        }
    }
}

/// Streams the notification list for one phone session.
pub fn watch(out: Arc<Mutex<TcpStream>>) -> Watcher {
    let (tx, rx) = channel();
    let events = tx.clone();
    let thread = thread::Builder::new().name("notify".into()).spawn(move || run(&out, events, rx)).ok();
    Watcher { stop: tx, thread }
}

fn run(out: &Mutex<TcpStream>, tx: Sender<Event>, rx: Receiver<Event>) {
    unsafe {
        let _ = CoInitializeEx(None, COINIT_MULTITHREADED);
    }
    let unavailable = |reason: String| NotificationsState { available: false, reason, items: vec![] };
    let send = |state: &NotificationsState, buf: &mut Vec<u8>| {
        deck_proto::write_msg(&mut *out.lock().unwrap(), &ServerMsg::Notifications(state.clone()), buf).is_ok()
    };
    let mut buf = Vec::new();

    if package_name().is_none() {
        send(&unavailable("agent bez tożsamości pakietu (instrukcja: packaging/README.md)".into()), &mut buf);
        return;
    }
    if let Err(reason) = access(false) {
        send(&unavailable(reason), &mut buf);
        return;
    }
    let Ok(listener) = UserNotificationListener::Current() else { return };

    // Event-driven if Windows allows it for this app, polling otherwise.
    let ev_tx = tx.clone();
    let token = listener
        .NotificationChanged(&TypedEventHandler::new(move |_, _| {
            let _ = ev_tx.send(Event::Changed);
            Ok(())
        }))
        .ok();
    if token.is_none() {
        log!("notifications: change events unavailable, refreshing every {} s while connected", POLL.as_secs());
    }

    let mut last: Option<Vec<(u32, String, String, String)>> = None;
    loop {
        let state = match snapshot(&listener) {
            Ok(items) => NotificationsState { available: true, reason: String::new(), items },
            Err(e) => unavailable(format!("nie można odczytać powiadomień: {e}")),
        };
        // Ages change every second; only resend when the set or content changed.
        let key: Vec<_> = state.items.iter().map(|n| (n.id, n.app.clone(), n.title.clone(), n.body.clone())).collect();
        if last.as_ref() != Some(&key) {
            if !send(&state, &mut buf) {
                break;
            }
            last = Some(key);
        }
        let ev = if token.is_some() { rx.recv().map_err(|_| RecvTimeoutError::Disconnected) } else { rx.recv_timeout(POLL) };
        match ev {
            Ok(Event::Changed) | Err(RecvTimeoutError::Timeout) => thread::sleep(Duration::from_millis(100)),
            Ok(Event::Stop) | Err(RecvTimeoutError::Disconnected) => break,
        }
        while let Ok(e) = rx.try_recv() {
            if matches!(e, Event::Stop) {
                return cleanup(&listener, token);
            }
        }
    }
    cleanup(&listener, token);
}

fn cleanup(listener: &UserNotificationListener, token: Option<i64>) {
    if let Some(t) = token {
        let _ = listener.RemoveNotificationChanged(t);
    }
}

fn snapshot(l: &UserNotificationListener) -> windows::core::Result<Vec<NotificationInfo>> {
    let list = l.GetNotificationsAsync(NotificationKinds::Toast)?.get()?;
    let now = filetime_now();
    let mut items = Vec::new();
    for i in 0..list.Size()? {
        if let Ok(n) = list.GetAt(i) {
            if let Ok((info, _)) = plan(&n, now) {
                items.push(info);
            }
        }
    }
    items.sort_by_key(|n| n.age_s);
    items.truncate(MAX_ITEMS);
    Ok(items)
}

fn filetime_now() -> i64 {
    let ft = unsafe { GetSystemTimeAsFileTime() };
    ((ft.dwHighDateTime as i64) << 32) | ft.dwLowDateTime as i64
}

/// What an action does, kept on the agent: the phone only ever sends an index.
enum Payload {
    App(String),
    Code(String),
    Link(String),
    Text(String),
}

/// The notification as the phone sees it, plus what each of its actions would
/// do. Both the list sent to the phone and `act` use this, so indexes match.
fn plan(n: &UserNotification, now: i64) -> windows::core::Result<(NotificationInfo, Vec<Payload>)> {
    let app_info = n.AppInfo().ok();
    let app = app_info
        .as_ref()
        .and_then(|a| a.DisplayInfo().ok())
        .and_then(|d| d.DisplayName().ok())
        .map(|s| s.to_string())
        .unwrap_or_default();
    let aumid = app_info
        .as_ref()
        .and_then(|a| a.AppUserModelId().ok())
        .map(|s| s.to_string())
        .filter(|s| !s.is_empty());
    let texts = n.Notification()?.Visual()?.GetBinding(&KnownNotificationBindings::ToastGeneric()?)?.GetTextElements()?;
    let mut lines = Vec::new();
    for i in 0..texts.Size()? {
        let t = texts.GetAt(i)?.Text()?.to_string();
        if !t.trim().is_empty() {
            lines.push(t);
        }
    }
    let title = lines.first().cloned().unwrap_or_default();
    let body = lines.get(1..).map(|r| r.join("\n")).unwrap_or_default();
    let all = if body.is_empty() { title.clone() } else { format!("{title}\n{body}") };

    let mut actions = Vec::new();
    let mut payloads = Vec::new();
    let mut add = |kind, label: String, payload| {
        actions.push(NotificationAction { kind, label });
        payloads.push(payload);
    };
    if let Some(id) = aumid {
        add(NotificationActionKind::OpenApp, app.clone(), Payload::App(id));
    }
    if let Some(code) = extract::find_code(&all) {
        add(NotificationActionKind::CopyCode, code.clone(), Payload::Code(code));
    }
    for url in extract::find_links(&all, 2) {
        add(NotificationActionKind::OpenLink, extract::link_host(&url), Payload::Link(url));
    }
    if !all.trim().is_empty() {
        add(NotificationActionKind::CopyText, String::new(), Payload::Text(all));
    }

    let created = n.CreationTime()?.UniversalTime; // 100 ns since 1601, same as FILETIME
    let info = NotificationInfo {
        id: n.Id()?,
        app,
        title,
        body,
        age_s: ((now - created).max(0) / 10_000_000).min(u32::MAX as i64) as u32,
        actions,
    };
    Ok((info, payloads))
}

/// Runs action `index` of notification `id`, as worked out again from the
/// notification itself. Returns what to tell the user.
pub fn act(id: u32, index: u8) -> Result<String, String> {
    let l = UserNotificationListener::Current().map_err(|e| format!("powiadomienia niedostępne: {e}"))?;
    let n = l.GetNotification(id).map_err(|_| "tego powiadomienia już nie ma w Windows".to_string())?;
    let (_, payloads) = plan(&n, filetime_now()).map_err(|e| format!("nie można odczytać powiadomienia: {e}"))?;
    let payload = payloads.into_iter().nth(index as usize).ok_or("nieznana akcja")?;
    match payload {
        Payload::Code(code) => {
            clipboard::set_text(&code, true)?;
            Ok(format!("skopiowano kod {code} do schowka PC"))
        }
        Payload::Text(text) => {
            clipboard::set_text(&text, false)?;
            Ok("skopiowano tekst do schowka PC".into())
        }
        // Shell calls want a single-threaded COM apartment: a thread of their own.
        Payload::Link(url) => {
            let host = extract::link_host(&url);
            // The error would name the whole link, which may be private, in the log.
            on_own_thread(move || actions::launch(&url, "")).map_err(|_| format!("nie można otworzyć {host}"))?;
            Ok(format!("otwarto {host} na PC"))
        }
        Payload::App(aumid) => {
            on_own_thread(move || actions::open_app(&aumid))?;
            Ok("otwarto aplikację na PC".into())
        }
    }
}

fn on_own_thread(f: impl FnOnce() -> Result<(), String> + Send + 'static) -> Result<(), String> {
    thread::spawn(f).join().unwrap_or_else(|_| Err("nie udało się".into()))
}

/// `deck-agentw --test-notification`: shows a Windows notification under the
/// agent's own package identity, with a sample code and link, to check the
/// whole path (Windows -> agent -> phone -> action). Needs the packaged exe.
pub fn show_test() -> i32 {
    use windows::core::HSTRING;
    use windows::Data::Xml::Dom::XmlDocument;
    use windows::UI::Notifications::{ToastNotification, ToastNotificationManager};

    unsafe {
        let _ = CoInitializeEx(None, COINIT_MULTITHREADED);
    }
    if package_name().is_none() {
        log!("test notification: needs package identity, run the installed deck-agentw.exe (see packaging/README.md)");
        return 1;
    }
    let shown = (|| -> windows::core::Result<()> {
        let xml = XmlDocument::new()?;
        xml.LoadXml(&HSTRING::from(TEST_TOAST))?;
        let toast = ToastNotification::CreateToastNotification(&xml)?;
        ToastNotificationManager::CreateToastNotifier()?.Show(&toast)
    })();
    match shown {
        Ok(()) => {
            log!("test notification shown");
            0
        }
        Err(e) => {
            log!("test notification failed: {e}");
            1
        }
    }
}

const TEST_TOAST: &str = "<toast><visual><binding template=\"ToastGeneric\">\
<text>Phone Deck: test</text>\
<text>Kod weryfikacyjny: 482913. Link: https://example.com/phonedeck</text>\
</binding></visual></toast>";

pub fn clear_all() {
    match UserNotificationListener::Current().and_then(|l| l.ClearNotifications()) {
        Ok(()) => log!("notifications: cleared all"),
        Err(e) => log!("notifications: clear all failed: {e}"),
    }
}
