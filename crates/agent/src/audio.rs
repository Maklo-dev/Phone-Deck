//! Volume mixer through Core Audio (WASAPI), the same data as Windows' own
//! volume mixer: master volume of the default output plus one entry per
//! process that has an audio session. Nothing here runs on a timer: the phone
//! asks (`GetAudio`) only while its mixer page is open. The default device is
//! looked up on every call, so switching to headphones just works.

use crate::actions::VolStep;
use deck_proto::{AudioApp, AudioState, MASTER_VOLUME};
use std::collections::BTreeMap;
use windows::core::{Interface, PWSTR};
use windows::Win32::Foundation::{CloseHandle, S_OK};
use windows::Win32::Media::Audio::Endpoints::IAudioEndpointVolume;
use windows::Win32::Media::Audio::{
    eConsole, eRender, AudioSessionStateActive, AudioSessionStateExpired, IAudioSessionControl2,
    IAudioSessionManager2, IMMDeviceEnumerator, ISimpleAudioVolume, MMDeviceEnumerator,
};
use windows::Win32::System::Com::{CoCreateInstance, CoInitializeEx, CLSCTX_ALL, COINIT_MULTITHREADED};
use windows::Win32::System::Threading::{
    OpenProcess, QueryFullProcessImageNameW, PROCESS_NAME_WIN32, PROCESS_QUERY_LIMITED_INFORMATION,
};

type Res<T> = windows::core::Result<T>;

/// Call once on each thread that uses this module.
pub fn init_thread() {
    unsafe {
        let _ = CoInitializeEx(None, COINIT_MULTITHREADED);
    }
}

struct Device {
    endpoint: IAudioEndpointVolume,
    sessions: IAudioSessionManager2,
}

fn device() -> Res<Device> {
    unsafe {
        let en: IMMDeviceEnumerator = CoCreateInstance(&MMDeviceEnumerator, None, CLSCTX_ALL)?;
        let dev = en.GetDefaultAudioEndpoint(eRender, eConsole)?;
        Ok(Device { endpoint: dev.Activate(CLSCTX_ALL, None)?, sessions: dev.Activate(CLSCTX_ALL, None)? })
    }
}

/// Every live session of the default output: (pid, system sounds?, active?, volume control).
fn sessions(d: &Device) -> Res<Vec<(u32, bool, bool, ISimpleAudioVolume)>> {
    let mut out = Vec::new();
    unsafe {
        let list = d.sessions.GetSessionEnumerator()?;
        for i in 0..list.GetCount()? {
            let ctl = list.GetSession(i)?;
            let state = ctl.GetState()?;
            if state == AudioSessionStateExpired {
                continue;
            }
            let ctl2: IAudioSessionControl2 = ctl.cast()?;
            let system = ctl2.IsSystemSoundsSession() == S_OK;
            let pid = if system { 0 } else { ctl2.GetProcessId().unwrap_or(0) };
            out.push((pid, system, state == AudioSessionStateActive, ctl.cast()?));
        }
    }
    Ok(out)
}

pub fn state() -> Res<AudioState> {
    let d = device()?;
    let mut apps: BTreeMap<u32, AudioApp> = BTreeMap::new();
    for (pid, system, active, vol) in sessions(&d)? {
        let (v, m) = unsafe { (vol.GetMasterVolume()?, vol.GetMute()?.as_bool()) };
        let app = apps.entry(pid).or_insert_with(|| AudioApp {
            pid,
            name: if system { "Dźwięki systemowe".into() } else { process_name(pid) },
            volume: percent(v),
            muted: m,
            active: false,
        });
        app.active |= active;
    }
    let mut apps: Vec<AudioApp> = apps.into_values().collect();
    // Playing apps first, system sounds last, otherwise by name.
    apps.sort_by_key(|a| (!a.active, a.pid == 0, a.name.to_lowercase()));
    let (master, master_muted) = unsafe { (d.endpoint.GetMasterVolumeLevelScalar()?, d.endpoint.GetMute()?.as_bool()) };
    Ok(AudioState { master: percent(master), master_muted, apps })
}

pub fn set_volume(pid: u32, volume: u8) -> Res<()> {
    let d = device()?;
    let level = volume.min(100) as f32 / 100.0;
    unsafe {
        if pid == MASTER_VOLUME {
            return d.endpoint.SetMasterVolumeLevelScalar(level, std::ptr::null());
        }
        for (p, _, _, vol) in sessions(&d)? {
            if p == pid {
                vol.SetMasterVolume(level, std::ptr::null())?;
            }
        }
    }
    Ok(())
}

pub fn set_mute(pid: u32, muted: bool) -> Res<()> {
    let d = device()?;
    unsafe {
        if pid == MASTER_VOLUME {
            return d.endpoint.SetMute(muted, std::ptr::null());
        }
        for (p, _, _, vol) in sessions(&d)? {
            if p == pid {
                vol.SetMute(muted, std::ptr::null())?;
            }
        }
    }
    Ok(())
}

/// One app's slider in the Windows mixer, without bringing the app up: every
/// audio session of a process named in `apps` (lowercase, no .exe) goes 10 %
/// up or down, or gets its mute toggled (all to the same new state).
pub fn app_volume(apps: &[String], step: VolStep) -> Result<(), String> {
    init_thread();
    let d = device().map_err(|e| format!("dźwięk niedostępny: {e}"))?;
    let mut found = false;
    let mut mute_to: Option<bool> = None;
    for (pid, system, _, vol) in sessions(&d).map_err(|e| format!("mikser: {e}"))? {
        if system || !crate::focus::process_stem(pid).is_some_and(|s| apps.contains(&s)) {
            continue;
        }
        found = true;
        let r = unsafe {
            match step {
                VolStep::Up | VolStep::Down => vol.GetMasterVolume().and_then(|v| {
                    // Whole tens, so a few presses land on round numbers.
                    let tens = (v * 10.0).round() + if step == VolStep::Up { 1.0 } else { -1.0 };
                    vol.SetMasterVolume((tens / 10.0).clamp(0.0, 1.0), std::ptr::null())
                }),
                VolStep::Mute => vol.GetMute().and_then(|m| {
                    let to = *mute_to.get_or_insert(!m.as_bool());
                    vol.SetMute(to, std::ptr::null())
                }),
            }
        };
        r.map_err(|e| format!("mikser: {e}"))?;
    }
    if found {
        Ok(())
    } else {
        Err("tej aplikacji nie ma teraz w mikserze (nie gra albo nie jest uruchomiona)".into())
    }
}

fn percent(scalar: f32) -> u8 {
    (scalar.clamp(0.0, 1.0) * 100.0).round() as u8
}

/// "C:\...\Spotify.exe" -> "Spotify"; "chrome" -> "Chrome".
fn process_name(pid: u32) -> String {
    let path = unsafe {
        let Ok(h) = OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, false, pid) else {
            return format!("proces {pid}");
        };
        let mut buf = [0u16; 1024];
        let mut len = buf.len() as u32;
        let ok = QueryFullProcessImageNameW(h, PROCESS_NAME_WIN32, PWSTR(buf.as_mut_ptr()), &mut len).is_ok();
        let _ = CloseHandle(h);
        if !ok {
            return format!("proces {pid}");
        }
        String::from_utf16_lossy(&buf[..len as usize])
    };
    let stem = std::path::Path::new(&path).file_stem().and_then(|s| s.to_str()).unwrap_or("?");
    let mut c = stem.chars();
    match c.next() {
        Some(f) => f.to_uppercase().chain(c).collect(),
        None => stem.into(),
    }
}
