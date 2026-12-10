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

use deck_proto::{NotificationInfo, NotificationsState, ServerMsg};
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
    let ft = unsafe { GetSystemTimeAsFileTime() };
    let now = ((ft.dwHighDateTime as i64) << 32) | ft.dwLowDateTime as i64;
    let mut items = Vec::new();
    for i in 0..list.Size()? {
        if let Ok(n) = list.GetAt(i) {
            if let Ok(info) = describe(&n, now) {
                items.push(info);
            }
        }
    }
    items.sort_by_key(|n| n.age_s);
    items.truncate(MAX_ITEMS);
    Ok(items)
}

fn describe(n: &UserNotification, now: i64) -> windows::core::Result<NotificationInfo> {
    let app = n
        .AppInfo()
        .and_then(|a| a.DisplayInfo())
        .and_then(|d| d.DisplayName())
        .map(|s| s.to_string())
        .unwrap_or_default();
    let texts = n.Notification()?.Visual()?.GetBinding(&KnownNotificationBindings::ToastGeneric()?)?.GetTextElements()?;
    let mut lines = Vec::new();
    for i in 0..texts.Size()? {
        let t = texts.GetAt(i)?.Text()?.to_string();
        if !t.trim().is_empty() {
            lines.push(t);
        }
    }
    let created = n.CreationTime()?.UniversalTime; // 100 ns since 1601, same as FILETIME
    Ok(NotificationInfo {
        id: n.Id()?,
        app,
        title: lines.first().cloned().unwrap_or_default(),
        body: lines.get(1..).map(|r| r.join("\n")).unwrap_or_default(),
        age_s: ((now - created).max(0) / 10_000_000).min(u32::MAX as i64) as u32,
    })
}
