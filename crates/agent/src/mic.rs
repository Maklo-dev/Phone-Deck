//! Microphone mute for the deck: one button mutes or unmutes the default
//! microphone and shows its state live. Windows calls back on every change,
//! made from the phone or anywhere on the PC (Sound settings, a headset
//! button), and when another microphone becomes the default; nothing is polled.
//!
//! The callbacks only post to a channel: Core Audio forbids blocking or
//! unregistering inside them. One thread per phone session does the rest.

use deck_proto::{write_msg, ServerMsg};
use std::net::TcpStream;
use std::sync::mpsc::{channel, Receiver, Sender};
use std::sync::{Arc, Mutex};
use std::thread::{self, JoinHandle};
use windows::core::{implement, Result, PCWSTR};
use windows::Win32::Foundation::PROPERTYKEY;
use windows::Win32::Media::Audio::Endpoints::{
    IAudioEndpointVolume, IAudioEndpointVolumeCallback, IAudioEndpointVolumeCallback_Impl,
};
use windows::Win32::Media::Audio::{
    eCapture, eCommunications, eConsole, EDataFlow, ERole, IMMDevice, IMMDeviceEnumerator, IMMNotificationClient,
    IMMNotificationClient_Impl, MMDeviceEnumerator, AUDIO_VOLUME_NOTIFICATION_DATA, DEVICE_STATE,
};
use windows::Win32::System::Com::{CoCreateInstance, CoInitializeEx, CoTaskMemFree, CLSCTX_ALL, COINIT_MULTITHREADED};

enum Event {
    Muted(bool),
    DefaultChanged,
    Stop,
}

/// Mute or volume of the watched microphone changed.
#[implement(IAudioEndpointVolumeCallback)]
struct VolumeEvents(Sender<Event>);

impl IAudioEndpointVolumeCallback_Impl for VolumeEvents_Impl {
    fn OnNotify(&self, data: *mut AUDIO_VOLUME_NOTIFICATION_DATA) -> Result<()> {
        if let Some(d) = unsafe { data.as_ref() } {
            let _ = self.0.send(Event::Muted(d.bMuted.as_bool()));
        }
        Ok(())
    }
}

/// Another microphone became the default (plugged in, unplugged, chosen in Settings).
#[implement(IMMNotificationClient)]
struct DeviceEvents(Sender<Event>);

impl IMMNotificationClient_Impl for DeviceEvents_Impl {
    fn OnDeviceStateChanged(&self, _: &PCWSTR, _: DEVICE_STATE) -> Result<()> {
        Ok(())
    }
    fn OnDeviceAdded(&self, _: &PCWSTR) -> Result<()> {
        Ok(())
    }
    fn OnDeviceRemoved(&self, _: &PCWSTR) -> Result<()> {
        Ok(())
    }
    fn OnDefaultDeviceChanged(&self, flow: EDataFlow, role: ERole, _: &PCWSTR) -> Result<()> {
        if flow == eCapture && role == eConsole {
            let _ = self.0.send(Event::DefaultChanged);
        }
        Ok(())
    }
    fn OnPropertyValueChanged(&self, _: &PCWSTR, _: &PROPERTYKEY) -> Result<()> {
        Ok(())
    }
}

/// Reports the microphone as deck button `id` for as long as it lives (one phone session).
pub struct Watch {
    tx: Sender<Event>,
    thread: Option<JoinHandle<()>>,
}

impl Drop for Watch {
    fn drop(&mut self) {
        let _ = self.tx.send(Event::Stop);
        if let Some(t) = self.thread.take() {
            let _ = t.join();
        }
    }
}

pub fn watch(out: Arc<Mutex<TcpStream>>, id: u16) -> Watch {
    let (tx, rx) = channel();
    let events = tx.clone();
    let thread = thread::Builder::new().name("mic".into()).spawn(move || run(&out, id, events, rx)).ok();
    Watch { tx, thread }
}

fn run(out: &Mutex<TcpStream>, id: u16, tx: Sender<Event>, rx: Receiver<Event>) {
    unsafe {
        let _ = CoInitializeEx(None, COINIT_MULTITHREADED);
    }
    let Ok(en) = (unsafe { CoCreateInstance::<_, IMMDeviceEnumerator>(&MMDeviceEnumerator, None, CLSCTX_ALL) }) else {
        report(out, id, None);
        return;
    };
    let devices: IMMNotificationClient = DeviceEvents(tx.clone()).into();
    let volume_events: IAudioEndpointVolumeCallback = VolumeEvents(tx).into();
    let _ = unsafe { en.RegisterEndpointNotificationCallback(&devices) };

    let mut watched: Option<IAudioEndpointVolume> = None;
    let mut told: Option<Option<bool>> = None; // what the phone last heard
    let mut state = bind(&en, &volume_events, &mut watched);
    loop {
        if told != Some(state) {
            report(out, id, state);
            told = Some(state);
        }
        match rx.recv() {
            Ok(Event::Muted(m)) => state = Some(m),
            Ok(Event::DefaultChanged) => state = bind(&en, &volume_events, &mut watched),
            Ok(Event::Stop) | Err(_) => break,
        }
    }
    unsafe {
        if let Some(v) = watched.take() {
            let _ = v.UnregisterControlChangeNotify(&volume_events);
        }
        let _ = en.UnregisterEndpointNotificationCallback(&devices);
    }
}

/// Moves the mute callback to the current default microphone; returns its state
/// (None: there is no microphone).
fn bind(
    en: &IMMDeviceEnumerator,
    events: &IAudioEndpointVolumeCallback,
    watched: &mut Option<IAudioEndpointVolume>,
) -> Option<bool> {
    unsafe {
        if let Some(old) = watched.take() {
            let _ = old.UnregisterControlChangeNotify(events);
        }
        let dev = en.GetDefaultAudioEndpoint(eCapture, eConsole).ok()?;
        let vol: IAudioEndpointVolume = dev.Activate(CLSCTX_ALL, None).ok()?;
        let _ = vol.RegisterControlChangeNotify(events);
        let muted = vol.GetMute().ok()?.as_bool();
        *watched = Some(vol);
        Some(muted)
    }
}

fn report(out: &Mutex<TcpStream>, id: u16, muted: Option<bool>) {
    let (active, state) = match muted {
        Some(true) => (true, "WYCISZONY"),
        Some(false) => (false, "WŁĄCZONY"),
        None => (false, "BRAK MIKROFONU"),
    };
    let msg = ServerMsg::ActionState { id, active, state: state.into() };
    let _ = write_msg(&mut *out.lock().unwrap(), &msg, &mut Vec::new());
}

fn device_id(dev: &IMMDevice) -> Option<String> {
    unsafe {
        let p = dev.GetId().ok()?;
        let id = p.to_string().ok();
        CoTaskMemFree(Some(p.0 as *const _));
        id
    }
}

/// For `deck-agent --mic`: the default microphone's state, and the one for calls if it is another.
pub fn describe() -> String {
    let word = |m: bool| if m { "muted" } else { "on" };
    unsafe {
        let _ = CoInitializeEx(None, COINIT_MULTITHREADED);
        let Ok(en) = CoCreateInstance::<_, IMMDeviceEnumerator>(&MMDeviceEnumerator, None, CLSCTX_ALL) else {
            return "audio unavailable".into();
        };
        let state = |role: ERole| -> Option<(String, bool)> {
            let dev = en.GetDefaultAudioEndpoint(eCapture, role).ok()?;
            let vol: IAudioEndpointVolume = dev.Activate(CLSCTX_ALL, None).ok()?;
            Some((device_id(&dev)?, vol.GetMute().ok()?.as_bool()))
        };
        match (state(eConsole), state(eCommunications)) {
            (None, _) => "no microphone".into(),
            (Some((a, m)), Some((b, n))) if a != b => {
                format!("default microphone: {}; default for calls (another device): {}", word(m), word(n))
            }
            (Some((_, m)), _) => format!("default microphone: {} (also the default for calls)", word(m)),
        }
    }
}

/// Mutes the default microphone if it is on, unmutes it if it is muted. The
/// default microphone for calls (Discord, Teams) may be another one: it gets the
/// same state, so muting means no app hears you. Returns the new state.
pub fn toggle() -> std::result::Result<bool, String> {
    unsafe {
        let _ = CoInitializeEx(None, COINIT_MULTITHREADED);
        let en: IMMDeviceEnumerator =
            CoCreateInstance(&MMDeviceEnumerator, None, CLSCTX_ALL).map_err(|e| format!("dźwięk niedostępny: {e}"))?;
        let dev = en.GetDefaultAudioEndpoint(eCapture, eConsole).map_err(|_| "brak mikrofonu".to_string())?;
        let vol: IAudioEndpointVolume = dev.Activate(CLSCTX_ALL, None).map_err(|e| format!("mikrofon: {e}"))?;
        let mute = !vol.GetMute().map_err(|e| format!("mikrofon: {e}"))?.as_bool();
        vol.SetMute(mute, std::ptr::null()).map_err(|e| format!("nie można przełączyć mikrofonu: {e}"))?;
        if let Ok(calls) = en.GetDefaultAudioEndpoint(eCapture, eCommunications) {
            if device_id(&calls) != device_id(&dev) {
                if let Ok(v) = calls.Activate::<IAudioEndpointVolume>(CLSCTX_ALL, None) {
                    let _ = v.SetMute(mute, std::ptr::null());
                }
            }
        }
        Ok(mute)
    }
}
