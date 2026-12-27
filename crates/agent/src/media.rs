//! "Now playing" from the Windows media session manager (SMTC: the same data as
//! the media flyout next to the volume OSD). Event-driven: the thread sleeps on
//! a channel and wakes only when Windows reports a change or the phone leaves.
//! While a track plays the phone advances the position itself, so a message is
//! sent only on real changes (track, play/pause, seek), not every second.

use crate::actions::MediaCmd;
use deck_proto::{MediaInfo, ServerMsg};
use std::net::TcpStream;
use std::sync::mpsc::{channel, Receiver, Sender};
use std::sync::{Arc, Mutex};
use std::thread::{self, JoinHandle};
use std::time::{Duration, Instant};
use windows::Foundation::TypedEventHandler;
use windows::Media::Control::{
    GlobalSystemMediaTransportControlsSession as Session, GlobalSystemMediaTransportControlsSessionManager as Manager,
    GlobalSystemMediaTransportControlsSessionPlaybackStatus as Status,
};
use windows::Media::MediaPlaybackAutoRepeatMode;
use windows::Win32::System::Com::{CoInitializeEx, COINIT_MULTITHREADED};
use windows::Win32::System::SystemInformation::GetSystemTimeAsFileTime;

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

/// Starts watching; dropping the returned value stops it and unhooks every event.
pub fn watch(out: Arc<Mutex<TcpStream>>) -> Watcher {
    let (tx, rx) = channel();
    let events = tx.clone();
    let thread = thread::Builder::new()
        .name("media".into())
        .spawn(move || {
            if let Err(e) = run(&out, events, rx) {
                log!("media: now playing unavailable: {e}");
            }
        })
        .ok();
    Watcher { stop: tx, thread }
}

/// Event tokens of the session we are subscribed to.
struct Hooked {
    session: Session,
    tokens: [i64; 3],
}

impl Hooked {
    fn new(session: Session, tx: &Sender<Event>) -> windows::core::Result<Self> {
        let (a, b, c) = (tx.clone(), tx.clone(), tx.clone());
        let tokens = [
            session.MediaPropertiesChanged(&TypedEventHandler::new(move |_, _| {
                let _ = a.send(Event::Changed);
                Ok(())
            }))?,
            session.PlaybackInfoChanged(&TypedEventHandler::new(move |_, _| {
                let _ = b.send(Event::Changed);
                Ok(())
            }))?,
            session.TimelinePropertiesChanged(&TypedEventHandler::new(move |_, _| {
                let _ = c.send(Event::Changed);
                Ok(())
            }))?,
        ];
        Ok(Self { session, tokens })
    }
}

impl Drop for Hooked {
    fn drop(&mut self) {
        let _ = self.session.RemoveMediaPropertiesChanged(self.tokens[0]);
        let _ = self.session.RemovePlaybackInfoChanged(self.tokens[1]);
        let _ = self.session.RemoveTimelinePropertiesChanged(self.tokens[2]);
    }
}

fn run(out: &Mutex<TcpStream>, tx: Sender<Event>, rx: Receiver<Event>) -> windows::core::Result<()> {
    unsafe {
        let _ = CoInitializeEx(None, COINIT_MULTITHREADED);
    }
    let manager = Manager::RequestAsync()?.get()?;
    let mgr_tx = tx.clone();
    let mgr_token = manager.CurrentSessionChanged(&TypedEventHandler::new(move |_, _| {
        let _ = mgr_tx.send(Event::Changed);
        Ok(())
    }))?;

    let mut hooked: Option<Hooked> = None;
    let mut sent: Option<(Option<MediaInfo>, Instant)> = None;
    let mut buf = Vec::new();
    loop {
        // Follow the session Windows considers current (it changes when another app starts playing).
        let current = manager.GetCurrentSession().ok();
        if current.as_ref() != hooked.as_ref().map(|h| &h.session) {
            hooked = None; // unhooks the old session
            if let Some(s) = current.clone() {
                hooked = Hooked::new(s, &tx).ok();
            }
        }

        let info = current.and_then(|s| read(&s).ok());
        if should_send(&sent, &info) {
            if write_msg(out, &ServerMsg::Media(info.clone()), &mut buf).is_err() {
                break;
            }
            sent = Some((info, Instant::now()));
        }

        // Sleep until Windows reports something. Events come in bursts (title,
        // artist, art, timeline), so wait a moment and coalesce them.
        match rx.recv() {
            Ok(Event::Changed) => {
                thread::sleep(Duration::from_millis(150));
                let mut stop = false;
                while let Ok(e) = rx.try_recv() {
                    stop |= matches!(e, Event::Stop);
                }
                if stop {
                    break;
                }
            }
            Ok(Event::Stop) | Err(_) => break,
        }
    }
    drop(hooked);
    let _ = manager.RemoveCurrentSessionChanged(mgr_token);
    Ok(())
}

/// One-shot description for `deck-agent --media`.
pub fn describe_now() -> String {
    unsafe {
        let _ = CoInitializeEx(None, COINIT_MULTITHREADED);
    }
    let session = Manager::RequestAsync().and_then(|op| op.get()).and_then(|m| m.GetCurrentSession());
    match session {
        Err(_) => "nothing is playing (no media session)".into(),
        Ok(s) => match read(&s) {
            Ok(i) => format!(
                "{} | {} - {} | {} | {}:{:02} / {}:{:02}",
                i.app,
                i.artist,
                i.title,
                if i.playing { "playing" } else { "paused" },
                i.position_ms / 60_000,
                i.position_ms / 1000 % 60,
                i.duration_ms / 60_000,
                i.duration_ms / 1000 % 60
            ),
            Err(e) => format!("media session unreadable: {e}"),
        },
    }
}

fn write_msg(out: &Mutex<TcpStream>, msg: &ServerMsg, buf: &mut Vec<u8>) -> std::io::Result<usize> {
    deck_proto::write_msg(&mut *out.lock().unwrap(), msg, buf)
}

/// Skip messages the phone would compute itself: same track and state, and a
/// position where the phone's own extrapolation already puts it.
fn should_send(sent: &Option<(Option<MediaInfo>, Instant)>, now: &Option<MediaInfo>) -> bool {
    let Some((last, at)) = sent else { return true };
    match (last, now) {
        (None, None) => false,
        (Some(a), Some(b)) => {
            let same_track = a.app == b.app && a.title == b.title && a.artist == b.artist;
            if !same_track || a.playing != b.playing || a.duration_ms != b.duration_ms {
                return true;
            }
            let expected = if a.playing {
                a.position_ms as i64 + at.elapsed().as_millis() as i64
            } else {
                a.position_ms as i64
            };
            (b.position_ms as i64 - expected).abs() > 2_000 // a seek
        }
        _ => true,
    }
}

fn read(s: &Session) -> windows::core::Result<MediaInfo> {
    let props = s.TryGetMediaPropertiesAsync()?.get()?;
    let playing = s.GetPlaybackInfo()?.PlaybackStatus()? == Status::Playing;
    let tl = s.GetTimelineProperties()?;
    // TimeSpan and DateTime are in 100 ns units.
    let start = tl.StartTime()?.Duration;
    let end = tl.EndTime()?.Duration;
    let mut pos = tl.Position()?.Duration - start;
    if playing {
        // Position is as of LastUpdatedTime; bring it to now.
        let updated = tl.LastUpdatedTime()?.UniversalTime;
        let ft = unsafe { GetSystemTimeAsFileTime() };
        let now = ((ft.dwHighDateTime as i64) << 32) | ft.dwLowDateTime as i64;
        if updated > 0 && now > updated {
            pos += now - updated;
        }
    }
    let duration = (end - start).max(0);
    let pos = pos.clamp(0, if duration > 0 { duration } else { i64::MAX });
    Ok(MediaInfo {
        app: app_name(&s.SourceAppUserModelId()?.to_string()),
        title: props.Title()?.to_string(),
        artist: props.Artist()?.to_string(),
        playing,
        position_ms: (pos / 10_000).min(u32::MAX as i64) as u32,
        duration_ms: (duration / 10_000).min(u32::MAX as i64) as u32,
    })
}

/// A media command for one app's session (`apps`: process-like names such as
/// "spotify", matched in its app id), or for the current session when empty.
/// Works without bringing the app to the front.
pub fn command(cmd: MediaCmd, apps: &[String]) -> Result<(), String> {
    unsafe {
        let _ = CoInitializeEx(None, COINIT_MULTITHREADED);
    }
    let fail = |e: windows::core::Error| format!("multimedia: {e}");
    let manager = Manager::RequestAsync().and_then(|op| op.get()).map_err(fail)?;
    let session = if apps.is_empty() {
        manager.GetCurrentSession().ok()
    } else {
        let all = manager.GetSessions().map_err(fail)?;
        (0..all.Size().map_err(fail)?).filter_map(|i| all.GetAt(i).ok()).find(|s| {
            s.SourceAppUserModelId()
                .map(|id| id.to_string().to_lowercase())
                .is_ok_and(|id| apps.iter().any(|a| id.contains(a.as_str())))
        })
    };
    let s = session.ok_or_else(|| "ta aplikacja nic teraz nie odtwarza (albo nie jest uruchomiona)".to_string())?;
    let done = match cmd {
        MediaCmd::PlayPause => s.TryTogglePlayPauseAsync().and_then(|op| op.get()),
        MediaCmd::Next => s.TrySkipNextAsync().and_then(|op| op.get()),
        MediaCmd::Prev => s.TrySkipPreviousAsync().and_then(|op| op.get()),
        MediaCmd::Stop => s.TryStopAsync().and_then(|op| op.get()),
        MediaCmd::Shuffle => {
            let on = s.GetPlaybackInfo().and_then(|p| p.IsShuffleActive()).and_then(|r| r.Value()).unwrap_or(false);
            s.TryChangeShuffleActiveAsync(!on).and_then(|op| op.get())
        }
        MediaCmd::Repeat => {
            let now = s
                .GetPlaybackInfo()
                .and_then(|p| p.AutoRepeatMode())
                .and_then(|r| r.Value())
                .unwrap_or(MediaPlaybackAutoRepeatMode::None);
            let next = match now {
                MediaPlaybackAutoRepeatMode::None => MediaPlaybackAutoRepeatMode::List,
                MediaPlaybackAutoRepeatMode::List => MediaPlaybackAutoRepeatMode::Track,
                _ => MediaPlaybackAutoRepeatMode::None,
            };
            s.TryChangeAutoRepeatModeAsync(next).and_then(|op| op.get())
        }
    }
    .map_err(fail)?;
    if done {
        Ok(())
    } else {
        Err("aplikacja nie przyjęła tego polecenia".into())
    }
}

/// The name the Start menu shows for an app id ("1758567194" -> "Opera"), with
/// a string-based fallback. Shell lookups are cached per id.
fn app_name(aumid: &str) -> String {
    static CACHE: Mutex<Option<std::collections::HashMap<String, String>>> = Mutex::new(None);
    let mut cache = CACHE.lock().unwrap();
    let map = cache.get_or_insert_with(Default::default);
    if let Some(n) = map.get(aumid) {
        return n.clone();
    }
    let name = shell_display_name(aumid).unwrap_or_else(|| friendly_app(aumid));
    map.insert(aumid.to_string(), name.clone());
    name
}

fn shell_display_name(aumid: &str) -> Option<String> {
    use windows::core::HSTRING;
    use windows::Win32::System::Com::CoTaskMemFree;
    use windows::Win32::UI::Shell::{
        IShellItem, SHCreateItemInKnownFolder, FOLDERID_AppsFolder, KNOWN_FOLDER_FLAG, SIGDN_NORMALDISPLAY,
    };
    if aumid.is_empty() {
        return None;
    }
    unsafe {
        let item: IShellItem =
            SHCreateItemInKnownFolder(&FOLDERID_AppsFolder, KNOWN_FOLDER_FLAG(0), &HSTRING::from(aumid)).ok()?;
        let p = item.GetDisplayName(SIGDN_NORMALDISPLAY).ok()?;
        let name = p.to_string().ok();
        CoTaskMemFree(Some(p.0 as *const _));
        name.filter(|n| !n.is_empty() && n != aumid)
    }
}

/// "Spotify.exe" -> "Spotify", "Microsoft.ZuneMusic_8wekyb3d8bbwe!Microsoft.ZuneMusic" -> "ZuneMusic".
fn friendly_app(aumid: &str) -> String {
    let s = aumid.rsplit('!').next().unwrap_or(aumid);
    let s = s.rsplit('\\').next().unwrap_or(s);
    let s = s.strip_suffix(".exe").or_else(|| s.strip_suffix(".EXE")).unwrap_or(s);
    let s = s.rsplit('.').next().filter(|p| !p.is_empty()).unwrap_or(s);
    let mut c = s.chars();
    match c.next() {
        Some(f) => f.to_uppercase().chain(c).collect(),
        None => String::new(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn app_names() {
        assert_eq!(friendly_app("Spotify.exe"), "Spotify");
        assert_eq!(friendly_app("chrome"), "Chrome");
        assert_eq!(friendly_app("Microsoft.ZuneMusic_8wekyb3d8bbwe!Microsoft.ZuneMusic"), "ZuneMusic");
        assert_eq!(friendly_app(r"C:\Program Files\foobar2000\foobar2000.exe"), "Foobar2000");
    }

    fn info(title: &str, playing: bool, pos: u32) -> Option<MediaInfo> {
        Some(MediaInfo {
            app: "A".into(),
            title: title.into(),
            artist: "B".into(),
            playing,
            position_ms: pos,
            duration_ms: 200_000,
        })
    }

    #[test]
    fn sends_only_real_changes() {
        let sent = Some((info("x", true, 10_000), Instant::now()));
        assert!(!should_send(&sent, &info("x", true, 10_300)), "normal progress");
        assert!(should_send(&sent, &info("x", true, 60_000)), "seek");
        assert!(should_send(&sent, &info("x", false, 10_000)), "pause");
        assert!(should_send(&sent, &info("y", true, 0)), "next track");
        assert!(should_send(&sent, &None), "stopped");
        assert!(should_send(&None, &None), "first message always goes out");
    }
}
