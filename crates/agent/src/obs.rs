//! OBS Studio over obs-websocket 5 (built into OBS 28 and newer). The deck's OBS
//! buttons start and stop recording, streaming and the replay buffer, save a
//! replay, switch scenes and mute OBS's sources, and show all of it live: OBS
//! pushes every change as an event. Recording and streaming show their time, which
//! the phone keeps ticking itself; scene and sound slots take the names of OBS's
//! scenes and sources.
//!
//! Only during a phone session, and only when the deck has OBS buttons. While OBS
//! is closed the agent retries a localhost connect every few seconds; a press
//! retries at once. The password is OBS's own, read from its settings, so turning
//! the server on in OBS is the whole setup. It never reaches the phone or the log.

use crate::ws;
use deck_proto::{write_msg, Clock, ServerMsg};
use serde_json::{json, Value};
use std::collections::{HashMap, HashSet};
use std::io::{BufReader, Write};
use std::net::{Shutdown, TcpStream};
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, AtomicU32, Ordering};
use std::sync::mpsc::{channel, Receiver, RecvTimeoutError, Sender};
use std::sync::{Arc, Mutex};
use std::thread::{self, JoinHandle};
use std::time::Duration;
use windows::Win32::Security::Cryptography::{BCryptHash, BCRYPT_SHA256_ALG_HANDLE};

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ObsCmd {
    Record,
    Pause,
    Stream,
    /// Starts or stops the replay buffer ("Nagrywanie powtórek").
    ReplayBuffer,
    /// Saves the replay buffer ("Zapisz powtórkę").
    Replay,
    VirtualCam,
    /// OBS's own microphone, muted only in what OBS records and streams: Mic/Aux from
    /// OBS's audio settings or, without one, the first "Audio Input Capture" source.
    Mic,
    /// Mutes or unmutes one of OBS's sources, by its name in OBS.
    Mute(String),
    /// The n-th scene of OBS's list, from the top, 1-based.
    Scene(u8),
    /// The n-th of OBS's sources with sound, in OBS's order, 1-based: mutes or unmutes it.
    Audio(u8),
}

pub fn parse_cmd(s: &str) -> Result<ObsCmd, String> {
    let t = s.trim();
    let lower = t.to_ascii_lowercase();
    let slot = |prefix: &str| {
        lower.strip_prefix(prefix).map(str::trim).and_then(|n| n.parse::<u8>().ok()).filter(|n| *n >= 1)
    };
    Ok(match lower.as_str() {
        "record" => ObsCmd::Record,
        "pause" => ObsCmd::Pause,
        "stream" => ObsCmd::Stream,
        "replaybuffer" => ObsCmd::ReplayBuffer,
        "replay" => ObsCmd::Replay,
        "virtualcam" => ObsCmd::VirtualCam,
        "mic" => ObsCmd::Mic,
        // The name keeps its case: OBS tells sources apart by it.
        _ if lower.starts_with("mute ") && !t[5..].trim().is_empty() => ObsCmd::Mute(t[5..].trim().to_string()),
        _ => match (slot("scene"), slot("audio")) {
            (Some(n), _) => ObsCmd::Scene(n),
            (_, Some(n)) => ObsCmd::Audio(n),
            _ => {
                return Err(format!(
                    "unknown OBS command '{t}' (record, pause, stream, replaybuffer, replay, virtualcam, mic, \
                     mute NAME, scene N, audio N)"
                ))
            }
        },
    })
}

/// deck.toml's `[obs]`, for an OBS whose settings are elsewhere (a portable one).
#[derive(Clone, Default)]
pub struct ObsConfig {
    pub port: Option<u16>,
    pub password: Option<String>,
}

/// obs-websocket's answer to its challenge: base64(sha256(base64(sha256(password + salt)) + challenge)).
pub fn auth_string(password: &str, salt: &str, challenge: &str) -> String {
    let secret = ws::base64(&sha256(format!("{password}{salt}").as_bytes()));
    ws::base64(&sha256(format!("{secret}{challenge}").as_bytes()))
}

fn sha256(data: &[u8]) -> [u8; 32] {
    let mut out = [0u8; 32];
    let _ = unsafe { BCryptHash(BCRYPT_SHA256_ALG_HANDLE, None, data, &mut out) };
    out
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
enum Conn {
    #[default]
    Closed,
    ServerOff,
    NoPassword,
    BadPassword,
    Up,
}

/// For the phone, when a press finds OBS out of reach.
fn reason(conn: Conn) -> &'static str {
    match conn {
        Conn::Closed | Conn::Up => "OBS nie jest uruchomiony",
        Conn::ServerOff => "włącz w OBS: Narzędzia > Ustawienia serwera WebSocket > Włącz serwer WebSocket",
        Conn::NoPassword => "nie mogę odczytać hasła serwera WebSocket z ustawień OBS",
        Conn::BadPassword => "OBS odrzucił hasło serwera WebSocket",
    }
}

fn log_text(conn: Conn) -> &'static str {
    match conn {
        Conn::Closed | Conn::Up => "not running (or its WebSocket server is not reachable)",
        Conn::ServerOff => "its WebSocket server is off (Tools > WebSocket Server Settings)",
        Conn::NoPassword => "it asks for a password and none could be read from its settings",
        Conn::BadPassword => "it refused the password; not trying it again until it changes or a button is pressed",
    }
}

/// OBS's kind of source for a microphone or another input device ("Audio Input Capture").
const AUDIO_INPUT: &str = "wasapi_input_capture";

#[derive(Clone, Debug, Default)]
struct State {
    conn: Conn,
    recording: bool,
    paused: bool,
    /// From OBS's answers only, so a pause shows exactly where it stopped the clock.
    record_clock: Option<Clock>,
    streaming: bool,
    reconnecting: bool,
    stream_clock: Option<Clock>,
    /// None: OBS has no replay buffer set up, or no virtual camera.
    replay: Option<bool>,
    vcam: Option<bool>,
    /// Top of OBS's list first.
    scenes: Vec<String>,
    current: String,
    /// OBS's sources (inputs) in its order, with their kinds.
    inputs: Vec<(String, String)>,
    /// Whether each source with sound is muted; sources without sound are not here.
    muted: HashMap<String, bool>,
    /// Sources that could have sound but do not send it to OBS (see `sends_audio`):
    /// OBS's mixer leaves them out, and so do the sound slots.
    quiet: HashSet<String>,
    /// Mic/Aux from OBS's audio settings: None until OBS said, Some(None) when it has none.
    special_mic: Option<Option<String>>,
}

impl State {
    /// OBS's microphone: Mic/Aux, or without one the first Audio Input Capture source.
    fn mic(&self) -> Option<&str> {
        match &self.special_mic {
            Some(Some(mic)) => Some(mic),
            Some(None) => self.inputs.iter().find(|(_, kind)| kind == AUDIO_INPUT).map(|(name, _)| name.as_str()),
            None => None,
        }
    }

    /// The sources whose sound goes to OBS, in OBS's order, and whether each is muted.
    fn audio(&self) -> impl Iterator<Item = (&str, bool)> + '_ {
        self.inputs
            .iter()
            .filter(|(name, _)| !self.quiet.contains(name))
            .filter_map(|(name, _)| Some((name.as_str(), *self.muted.get(name)?)))
    }

    /// Notes from a source's settings whether its sound goes to OBS.
    fn set_quiet(&mut self, name: &str, kind: &str, settings: &Value) {
        if sends_audio(kind, settings) {
            self.quiet.remove(name);
        } else {
            self.quiet.insert(name.to_string());
        }
    }
}

/// Sources whose sound reaches OBS only when a setting of theirs says so: a browser
/// with "Control audio via OBS", window and game capture with "Capture audio".
fn audio_by_setting(kind: &str) -> bool {
    matches!(kind, "browser_source" | "window_capture" | "game_capture")
}

fn sends_audio(kind: &str, settings: &Value) -> bool {
    match kind {
        "browser_source" => settings["reroute_audio"].as_bool() == Some(true),
        "window_capture" | "game_capture" => settings["capture_audio"].as_bool() == Some(true),
        _ => true,
    }
}

/// What a press needs while a session lasts: the socket to OBS, the latest state,
/// and who waits for which answer.
struct Link {
    writer: Mutex<Option<TcpStream>>,
    state: Mutex<State>,
    wake: Sender<()>,
    waiting: Mutex<HashMap<String, Sender<Result<(), String>>>>,
    next_id: AtomicU32,
}

static LINK: Mutex<Option<Arc<Link>>> = Mutex::new(None);

const RETRY: Duration = Duration::from_secs(5);
const ANSWER_WAIT: Duration = Duration::from_secs(3);

fn send(link: &Link, msg: &Value) -> Result<(), String> {
    let mut w = link.writer.lock().unwrap();
    let s = w.as_mut().ok_or("OBS: rozłączono")?;
    ws::send_text(s, &msg.to_string()).map_err(|e| format!("OBS: {e}"))
}

fn request(link: &Link, kind: &str, id: &str, data: Value) -> Result<(), String> {
    send(link, &json!({ "op": 6, "d": { "requestType": kind, "requestId": id, "requestData": data } }))
}

const NO_REPLAY: &str = "OBS: nagrywanie powtórek jest wyłączone w ustawieniach (Wyjście > Włącz nagrywanie powtórek)";

/// A request and what to say if OBS refuses it (None: OBS's own words).
type Ask = (&'static str, Value, Option<&'static str>);

/// What a press asks OBS for, given what OBS is doing. Some presses cannot work at
/// all: their Err goes to the phone without asking OBS.
fn request_for(cmd: &ObsCmd, st: &State) -> Result<Ask, String> {
    let none = json!({});
    let mute = |name: &str| -> Ask { ("ToggleInputMute", json!({ "inputName": name }), None) };
    Ok(match cmd {
        ObsCmd::Record => ("ToggleRecord", none, None),
        ObsCmd::Pause if st.recording => ("ToggleRecordPause", none, None),
        ObsCmd::Pause => return Err("OBS nic teraz nie nagrywa".into()),
        ObsCmd::Stream => ("ToggleStream", none, None),
        // Without a buffer at connect time, still ask: it may have been turned on in OBS's settings since.
        ObsCmd::ReplayBuffer => ("ToggleReplayBuffer", none, st.replay.is_none().then_some(NO_REPLAY)),
        ObsCmd::Replay => match st.replay {
            Some(true) => ("SaveReplayBuffer", none, None),
            Some(false) => return Err("OBS: najpierw włącz nagrywanie powtórek".into()),
            None => ("SaveReplayBuffer", none, Some(NO_REPLAY)),
        },
        ObsCmd::VirtualCam => {
            ("ToggleVirtualCam", none, st.vcam.is_none().then_some("OBS: kamera wirtualna jest niedostępna"))
        }
        ObsCmd::Mic => match st.mic() {
            Some(name) => mute(name),
            None => {
                return Err("OBS nie ma mikrofonu: ani w Ustawienia > Dźwięk, ani źródła Przechwytywanie wejścia dźwięku".into())
            }
        },
        ObsCmd::Mute(name) if st.muted.contains_key(name) => mute(name),
        ObsCmd::Mute(name) => return Err(format!("OBS nie ma źródła dźwięku „{name}”")),
        ObsCmd::Audio(n) => match st.audio().nth(*n as usize - 1) {
            Some((name, _)) => mute(name),
            None => return Err("OBS nie ma tylu źródeł dźwięku".into()),
        },
        ObsCmd::Scene(n) => match st.scenes.get(*n as usize - 1) {
            Some(name) => ("SetCurrentProgramScene", json!({ "sceneName": name }), None),
            None => return Err("OBS nie ma tylu scen".into()),
        },
    })
}

/// OBS's refusal, for the phone.
fn refusal(status: &Value) -> String {
    match status["code"].as_u64() {
        Some(207) => "OBS jeszcze się uruchamia".into(),
        Some(code) => match status["comment"].as_str() {
            Some(c) if !c.is_empty() => format!("OBS: {c}"),
            _ => format!("OBS odmówił (kod {code})"),
        },
        None => "OBS odmówił".into(),
    }
}

/// A press of an OBS button: Ok once OBS has done it. Its effect then shows on the
/// buttons through OBS's events.
pub fn press(cmd: &ObsCmd) -> Result<(), String> {
    let link = LINK.lock().unwrap().clone().ok_or("OBS: brak sesji")?;
    let st = link.state.lock().unwrap().clone();
    if st.conn != Conn::Up {
        let _ = link.wake.send(()); // try at once: OBS may have just been started
        return Err(reason(st.conn).into());
    }
    let (kind, data, refused) = request_for(cmd, &st)?;
    let id = format!("p{}", link.next_id.fetch_add(1, Ordering::Relaxed));
    let (tx, rx) = channel();
    link.waiting.lock().unwrap().insert(id.clone(), tx);
    let result = request(&link, kind, &id, data).and_then(|()| match rx.recv_timeout(ANSWER_WAIT) {
        Ok(Ok(())) => Ok(()),
        Ok(Err(e)) => Err(refused.map_or(e, String::from)),
        Err(RecvTimeoutError::Timeout) => Err("OBS nie odpowiada".into()),
        Err(RecvTimeoutError::Disconnected) => Err("OBS: rozłączono".into()),
    });
    link.waiting.lock().unwrap().remove(&id);
    result
}

/// Follows OBS for one phone session.
pub struct Watch {
    stop: Arc<AtomicBool>,
    link: Arc<Link>,
    thread: Option<JoinHandle<()>>,
}

impl Drop for Watch {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::Release);
        let _ = self.link.wake.send(());
        if let Some(s) = self.link.writer.lock().unwrap().as_mut() {
            let _ = ws::write_frame(s, 0x8, &1000u16.to_be_bytes()); // a normal goodbye to OBS
            let _ = s.shutdown(Shutdown::Both); // ends a read in progress
        }
        if let Some(t) = self.thread.take() {
            let _ = t.join();
        }
        let mut link = LINK.lock().unwrap();
        if link.as_ref().is_some_and(|l| Arc::ptr_eq(l, &self.link)) {
            *link = None;
        }
    }
}

/// `buttons`: the deck's OBS buttons. None when there are none (then no thread at all).
pub fn watch(out: Arc<Mutex<TcpStream>>, buttons: Vec<(u16, ObsCmd)>, config: ObsConfig) -> Option<Watch> {
    if buttons.is_empty() {
        return None;
    }
    let (wake, wakes) = channel();
    let link = Arc::new(Link {
        writer: Mutex::new(None),
        state: Mutex::new(State::default()),
        wake,
        waiting: Mutex::new(HashMap::new()),
        next_id: AtomicU32::new(1),
    });
    *LINK.lock().unwrap() = Some(link.clone());
    let stop = Arc::new(AtomicBool::new(false));
    let (l, s) = (link.clone(), stop.clone());
    let thread = thread::Builder::new()
        .name("obs".into())
        .spawn(move || run(&l, &out, &buttons, &config, &s, &wakes))
        .ok();
    Some(Watch { stop, link, thread })
}

/// What the phone was last told, per button.
#[derive(Default)]
struct Shown {
    labels: HashMap<u16, String>,
    states: HashMap<u16, (bool, String)>,
    clocks: HashMap<u16, Clock>,
}

fn run(
    link: &Link,
    out: &Mutex<TcpStream>,
    buttons: &[(u16, ObsCmd)],
    config: &ObsConfig,
    stop: &AtomicBool,
    wakes: &Receiver<()>,
) {
    let mut shown = Shown::default();
    let mut logged = None;
    // The password OBS turned down: not tried again until it changes or a button is pressed.
    let mut refused: Option<Option<String>> = None;
    let mut pressed = false;
    while !stop.load(Ordering::Acquire) {
        let s = settings(config);
        if pressed || refused.as_ref() != Some(&s.password) {
            let conn = session(link, out, buttons, &s, stop, &mut shown).err().unwrap_or(Conn::Closed);
            *link.writer.lock().unwrap() = None;
            link.waiting.lock().unwrap().clear(); // presses still waiting hear "rozłączono"
            if stop.load(Ordering::Acquire) {
                break;
            }
            if link.state.lock().unwrap().conn == Conn::Up {
                log!("obs: disconnected");
            } else if logged != Some(conn) {
                log!("obs: {}", log_text(conn));
            }
            logged = Some(conn);
            refused = (conn == Conn::BadPassword).then(|| s.password.clone());
            let st = State { conn, ..State::default() };
            *link.state.lock().unwrap() = st.clone();
            report(out, buttons, &st, &mut shown);
        }
        // A press or the end of the phone session wakes this early.
        pressed = wakes.recv_timeout(RETRY).is_ok();
        while wakes.try_recv().is_ok() {}
    }
}

struct Settings {
    port: u16,
    password: Option<String>,
    /// From OBS's settings; None when they could not be read or deck.toml has its own.
    enabled: Option<bool>,
}

/// obs-websocket's settings, from its config.json in OBS's profile; deck.toml's `[obs]` wins.
fn settings(config: &ObsConfig) -> Settings {
    let file = std::env::var_os("APPDATA")
        .map(|a| PathBuf::from(a).join(r"obs-studio\plugin_config\obs-websocket\config.json"));
    let json: Value = file
        .and_then(|f| std::fs::read_to_string(f).ok())
        .and_then(|t| serde_json::from_str(&t).ok())
        .unwrap_or(Value::Null);
    let own = config.port.is_some() || config.password.is_some();
    Settings {
        port: config.port.or(json["server_port"].as_u64().and_then(|p| u16::try_from(p).ok())).unwrap_or(4455),
        password: config
            .password
            .clone()
            .or_else(|| json["server_password"].as_str().map(String::from))
            .filter(|p| !p.is_empty()),
        enabled: if own { None } else { json["server_enabled"].as_bool() },
    }
}

/// Scenes (1 << 2), inputs (1 << 3), outputs (1 << 6) and config (1 << 1, for a
/// switch of scene collection): obs-websocket's event groups.
const SUBSCRIPTIONS: u32 = 2 | 4 | 8 | 64;

/// One connection, from the handshake until OBS goes away (Ok when the session ended).
fn session(
    link: &Link,
    out: &Mutex<TcpStream>,
    buttons: &[(u16, ObsCmd)],
    s: &Settings,
    stop: &AtomicBool,
    shown: &mut Shown,
) -> Result<(), Conn> {
    if s.enabled == Some(false) {
        return Err(Conn::ServerOff);
    }
    let (mut rd, wr) = ws::connect(s.port, "obswebsocket.json").map_err(|_| Conn::Closed)?;
    *link.writer.lock().unwrap() = Some(wr);
    if stop.load(Ordering::Acquire) {
        return Ok(()); // ended while connecting, before Drop could shut this socket
    }
    let hello = read_json(&mut rd, link)?;
    if hello["op"].as_u64() != Some(0) {
        return Err(Conn::Closed);
    }
    let mut identify = json!({ "op": 1, "d": { "rpcVersion": 1, "eventSubscriptions": SUBSCRIPTIONS } });
    let challenge = &hello["d"]["authentication"];
    if challenge.is_object() {
        let password = s.password.as_deref().ok_or(Conn::NoPassword)?;
        let salt = challenge["salt"].as_str().unwrap_or_default();
        let nonce = challenge["challenge"].as_str().unwrap_or_default();
        identify["d"]["authentication"] = json!(auth_string(password, salt, nonce));
    }
    send(link, &identify).map_err(|_| Conn::Closed)?;
    if read_json(&mut rd, link)?["op"].as_u64() != Some(2) {
        return Err(Conn::Closed);
    }
    log!("obs: connected (obs-websocket {})", hello["d"]["obsWebSocketVersion"].as_str().unwrap_or("?"));
    link.state.lock().unwrap().conn = Conn::Up;
    for (kind, id) in [
        ("GetRecordStatus", "s-record"),
        ("GetStreamStatus", "s-stream"),
        ("GetReplayBufferStatus", "s-replay"),
        ("GetVirtualCamStatus", "s-vcam"),
        ("GetSceneList", "s-scenes"),
        ("GetSpecialInputs", "s-special"),
        ("GetInputList", "s-inputs"),
    ] {
        request(link, kind, id, json!({})).map_err(|_| Conn::Closed)?;
    }
    loop {
        let msg = match read_json(&mut rd, link) {
            Ok(m) => m,
            Err(_) if stop.load(Ordering::Acquire) => return Ok(()),
            Err(e) => return Err(e),
        };
        for (kind, id, data) in handle(&msg, link) {
            request(link, kind, &id, data).map_err(|_| Conn::Closed)?;
        }
        let st = link.state.lock().unwrap().clone();
        report(out, buttons, &st, shown);
    }
}

fn read_json(rd: &mut BufReader<TcpStream>, link: &Link) -> Result<Value, Conn> {
    let mut pong = |p: &[u8]| -> std::io::Result<()> {
        match link.writer.lock().unwrap().as_mut() {
            Some(w) => ws::send_pong(w, p),
            None => Ok(()),
        }
    };
    match ws::read_message(rd, &mut pong) {
        Ok(ws::Message::Text(t)) => serde_json::from_str(&t).map_err(|_| Conn::Closed),
        Ok(ws::Message::Close(4009)) => Err(Conn::BadPassword), // obs-websocket: AuthenticationFailed
        Ok(ws::Message::Close(_)) | Err(_) => Err(Conn::Closed),
    }
}

/// A request to make because of what OBS said: (type, id, data).
type FollowUp = (&'static str, String, Value);

/// Applies an answer or an event from OBS; an answer to a press goes to whoever waits for it.
fn handle(msg: &Value, link: &Link) -> Vec<FollowUp> {
    let d = &msg["d"];
    let op = msg["op"].as_u64();
    let mut more = Vec::new();
    let id = d["requestId"].as_str().unwrap_or_default();
    let ok = d["requestStatus"]["result"].as_bool() == Some(true);
    if op == Some(7) && id.starts_with('p') {
        if let Some(tx) = link.waiting.lock().unwrap().remove(id) {
            let _ = tx.send(if ok { Ok(()) } else { Err(refusal(&d["requestStatus"])) });
        }
        return more;
    }
    let mut st = link.state.lock().unwrap();
    let mic = st.mic().map(String::from);
    match op {
        Some(7) => apply_answer(&mut st, id, ok, &d["responseData"], &mut more),
        Some(5) => apply_event(&mut st, d["eventType"].as_str().unwrap_or_default(), &d["eventData"], &mut more),
        _ => {}
    }
    if st.mic() != mic.as_deref() {
        if let Some(m) = st.mic() {
            log!("obs: the microphone button mutes OBS's '{m}'");
        }
    }
    more
}

fn text(v: &Value) -> String {
    v.as_str().unwrap_or_default().to_string()
}

/// A source from OBS's list or event: its name and kind.
fn input(i: &Value) -> Option<(String, String)> {
    let kind = i["unversionedInputKind"].as_str().or(i["inputKind"].as_str()).unwrap_or_default();
    Some((i["inputName"].as_str()?.to_string(), kind.to_string()))
}

/// The time of an output (recording, stream) as OBS counts it: paused time excluded.
fn clock(data: &Value, running: bool) -> Clock {
    let ms = data["outputDuration"].as_u64().unwrap_or(0);
    Clock { elapsed_ms: u32::try_from(ms).unwrap_or(u32::MAX), running }
}

fn ask_mute(name: &str) -> FollowUp {
    ("GetInputMute", format!("m:{name}"), json!({ "inputName": name }))
}

fn apply_answer(st: &mut State, id: &str, ok: bool, data: &Value, more: &mut Vec<FollowUp>) {
    if let Some(name) = id.strip_prefix("m:") {
        // Refused for a source without sound (an image, a text...).
        match data["inputMuted"].as_bool() {
            Some(muted) if ok => st.muted.insert(name.to_string(), muted),
            _ => st.muted.remove(name),
        };
        return;
    }
    if let Some(name) = id.strip_prefix("c:") {
        if ok {
            st.set_quiet(name, data["inputKind"].as_str().unwrap_or_default(), &data["inputSettings"]);
        }
        return;
    }
    let active = data["outputActive"].as_bool().unwrap_or(false);
    match id {
        "s-record" if ok => {
            st.recording = active;
            st.paused = data["outputPaused"].as_bool().unwrap_or(false);
            st.record_clock = active.then(|| clock(data, !st.paused));
        }
        "s-stream" if ok => {
            st.streaming = active;
            st.reconnecting = data["outputReconnecting"].as_bool().unwrap_or(false);
            st.stream_clock = active.then(|| clock(data, true));
        }
        // Refused: OBS has none set up.
        "s-replay" => st.replay = ok.then_some(active),
        "s-vcam" => st.vcam = ok.then_some(active),
        "s-scenes" if ok => {
            st.scenes = scene_names(&data["scenes"]);
            st.current = text(&data["currentProgramSceneName"]);
        }
        "s-special" if ok => st.special_mic = Some(data["mic1"].as_str().filter(|m| !m.is_empty()).map(String::from)),
        "s-inputs" if ok => {
            st.inputs = data["inputs"].as_array().map(|a| a.iter().filter_map(input).collect()).unwrap_or_default();
            let inputs = &st.inputs;
            st.muted.retain(|name, _| inputs.iter().any(|(n, _)| n == name));
            st.quiet.clear();
            // Which of them have sound, and whether they are muted: one question each; for
            // a browser or a capture also whether it sends its sound to OBS (quiet until known).
            for (name, kind) in &st.inputs {
                more.push(ask_mute(name));
                if audio_by_setting(kind) {
                    st.quiet.insert(name.clone());
                    more.push(("GetInputSettings", format!("c:{name}"), json!({ "inputName": name })));
                }
            }
        }
        _ => {}
    }
}

fn apply_event(st: &mut State, kind: &str, data: &Value, more: &mut Vec<FollowUp>) {
    let active = data["outputActive"].as_bool().unwrap_or(false);
    let output = data["outputState"].as_str().unwrap_or_default().trim_start_matches("OBS_WEBSOCKET_OUTPUT_");
    match kind {
        "RecordStateChanged" => {
            st.recording = active;
            match output {
                "PAUSED" => st.paused = true,
                "RESUMED" => st.paused = false,
                "STOPPED" => {
                    st.paused = false;
                    st.record_clock = None;
                }
                _ => {}
            }
            // The clock comes from OBS's answer, exact to where a pause stopped it.
            if matches!(output, "STARTED" | "PAUSED" | "RESUMED") {
                more.push(("GetRecordStatus", "s-record".into(), json!({})));
            }
        }
        "StreamStateChanged" => {
            st.streaming = active;
            st.reconnecting = output == "RECONNECTING";
            if output == "STOPPED" {
                st.stream_clock = None;
            }
            if matches!(output, "STARTED" | "RECONNECTED") {
                more.push(("GetStreamStatus", "s-stream".into(), json!({})));
            }
        }
        "ReplayBufferStateChanged" => st.replay = Some(active),
        "VirtualcamStateChanged" => st.vcam = Some(active),
        "CurrentProgramSceneChanged" => st.current = text(&data["sceneName"]),
        "SceneListChanged" => st.scenes = scene_names(&data["scenes"]),
        "SceneNameChanged" => {
            let (old, new) = (text(&data["oldSceneName"]), text(&data["sceneName"]));
            for s in st.scenes.iter_mut().filter(|s| **s == old) {
                *s = new.clone();
            }
            if st.current == old {
                st.current = new;
            }
        }
        "CurrentSceneCollectionChanged" => {
            for (kind, id) in [("GetSceneList", "s-scenes"), ("GetSpecialInputs", "s-special"), ("GetInputList", "s-inputs")] {
                more.push((kind, id.into(), json!({})));
            }
        }
        "InputCreated" => {
            if let Some((name, kind)) = input(data) {
                more.push(ask_mute(&name));
                st.set_quiet(&name, &kind, &data["inputSettings"]);
                st.inputs.push((name, kind));
            }
            // It may be OBS's Mic/Aux, turned on again in its audio settings.
            more.push(("GetSpecialInputs", "s-special".into(), json!({})));
        }
        // "Control audio via OBS" or "Capture audio" switched on or off.
        "InputSettingsChanged" => {
            let name = text(&data["inputName"]);
            if let Some((_, kind)) = st.inputs.iter().find(|(n, _)| *n == name).cloned() {
                if audio_by_setting(&kind) {
                    st.set_quiet(&name, &kind, &data["inputSettings"]);
                }
            }
        }
        "InputRemoved" => {
            let gone = text(&data["inputName"]);
            st.inputs.retain(|(name, _)| *name != gone);
            st.muted.remove(&gone);
            st.quiet.remove(&gone);
            if st.special_mic.as_ref().is_some_and(|m| m.as_deref() == Some(gone.as_str())) {
                st.special_mic = Some(None);
            }
        }
        "InputNameChanged" => {
            let (old, new) = (text(&data["oldInputName"]), text(&data["inputName"]));
            for (name, _) in st.inputs.iter_mut().filter(|(name, _)| *name == old) {
                *name = new.clone();
            }
            if let Some(muted) = st.muted.remove(&old) {
                st.muted.insert(new.clone(), muted);
            }
            if st.quiet.remove(&old) {
                st.quiet.insert(new.clone());
            }
            if let Some(Some(mic)) = &mut st.special_mic {
                if *mic == old {
                    *mic = new;
                }
            }
        }
        "InputMuteStateChanged" => {
            st.muted.insert(text(&data["inputName"]), data["inputMuted"].as_bool().unwrap_or(false));
        }
        _ => {}
    }
}

/// OBS lists scenes bottom first; the deck wants them as OBS shows them, top first.
fn scene_names(list: &Value) -> Vec<String> {
    let mut scenes: Vec<(i64, String)> = list
        .as_array()
        .map(|a| a.iter().filter_map(|s| Some((s["sceneIndex"].as_i64()?, s["sceneName"].as_str()?.to_string()))).collect())
        .unwrap_or_default();
    scenes.sort_by_key(|(i, _)| std::cmp::Reverse(*i));
    scenes.into_iter().map(|(_, n)| n).collect()
}

/// How a button looks for a state.
#[derive(Debug, PartialEq)]
struct Look {
    /// None: the deck's own; empty: hidden.
    label: Option<String>,
    lit: bool,
    /// Under the label.
    text: String,
    /// After `text`, kept ticking by the phone.
    clock: Option<Clock>,
}

fn look(label: Option<String>, lit: bool, text: &str) -> Look {
    Look { label, lit, text: text.into(), clock: None }
}

fn muted_text(muted: bool) -> &'static str {
    if muted {
        "WYCISZONY"
    } else {
        "WŁĄCZONY"
    }
}

fn view(cmd: &ObsCmd, st: &State) -> Look {
    let up = st.conn == Conn::Up;
    match cmd {
        // A slot without a scene or a source, or with OBS out of reach, is hidden.
        ObsCmd::Scene(n) => {
            return match st.scenes.get(*n as usize - 1).filter(|_| up) {
                Some(name) => {
                    let on = *name == st.current;
                    look(Some(name.clone()), on, if on { "NA EKRANIE" } else { "" })
                }
                None => look(Some(String::new()), false, ""),
            }
        }
        ObsCmd::Audio(n) => {
            return match st.audio().nth(*n as usize - 1).filter(|_| up) {
                Some((name, muted)) => look(Some(name.to_string()), muted, muted_text(muted)),
                None => look(Some(String::new()), false, ""),
            }
        }
        _ => {}
    }
    let out_of_reach = match st.conn {
        Conn::Up => None,
        Conn::ServerOff => Some("WŁĄCZ WEBSOCKET"),
        Conn::NoPassword => Some("BRAK HASŁA"),
        Conn::BadPassword => Some("ZŁE HASŁO"),
        Conn::Closed => Some("OBS ZAMKNIĘTY"),
    };
    if let Some(text) = out_of_reach {
        return look(None, false, text);
    }
    match cmd {
        ObsCmd::Record => Look {
            label: None,
            lit: st.recording,
            text: (if st.paused { "PAUZA" } else if st.recording { "NAGRYWA" } else { "WYŁĄCZONE" }).into(),
            clock: st.record_clock.filter(|_| st.recording),
        },
        ObsCmd::Pause => {
            look(None, st.paused, if st.paused { "WSTRZYMANE" } else if st.recording { "" } else { "NIE NAGRYWA" })
        }
        ObsCmd::Stream => Look {
            label: None,
            lit: st.streaming,
            text: (if st.reconnecting { "ŁĄCZENIE" } else if st.streaming { "NA ŻYWO" } else { "WYŁĄCZONA" }).into(),
            clock: st.stream_clock.filter(|_| st.streaming),
        },
        ObsCmd::ReplayBuffer => match st.replay {
            Some(on) => look(None, on, if on { "WŁĄCZONE" } else { "WYŁĄCZONE" }),
            None => look(None, false, "NIEDOSTĘPNE"),
        },
        ObsCmd::Replay => look(
            None,
            false,
            match st.replay {
                Some(true) => "GOTOWE",
                Some(false) => "WYŁĄCZONE",
                None => "NIEDOSTĘPNE",
            },
        ),
        ObsCmd::VirtualCam => match st.vcam {
            Some(on) => look(None, on, if on { "WŁĄCZONA" } else { "WYŁĄCZONA" }),
            None => look(None, false, "NIEDOSTĘPNA"),
        },
        ObsCmd::Mic => match st.mic().and_then(|m| st.muted.get(m)) {
            Some(&muted) => look(None, muted, muted_text(muted)),
            None => look(None, false, "BRAK"),
        },
        ObsCmd::Mute(name) => match st.muted.get(name) {
            Some(&muted) => look(None, muted, muted_text(muted)),
            None => look(None, false, "BRAK"),
        },
        ObsCmd::Scene(_) | ObsCmd::Audio(_) => unreachable!("slots are handled above"),
    }
}

/// Tells the phone what changed since it was last told.
fn report(out: &Mutex<TcpStream>, buttons: &[(u16, ObsCmd)], st: &State, shown: &mut Shown) {
    let mut msgs = Vec::new();
    for (id, cmd) in buttons {
        let id = *id;
        let Look { label, lit, text, clock } = view(cmd, st);
        if let Some(label) = label {
            if shown.labels.get(&id) != Some(&label) {
                shown.labels.insert(id, label.clone());
                msgs.push(ServerMsg::ActionLabel { id, label });
            }
        }
        if shown.states.get(&id) != Some(&(lit, text.clone())) {
            shown.states.insert(id, (lit, text.clone()));
            msgs.push(ServerMsg::ActionState { id, active: lit, state: text });
        }
        if shown.clocks.get(&id).copied() != clock {
            match clock {
                Some(c) => shown.clocks.insert(id, c),
                None => shown.clocks.remove(&id),
            };
            msgs.push(ServerMsg::ActionClock { id, clock });
        }
    }
    if msgs.is_empty() {
        return;
    }
    let mut w = out.lock().unwrap();
    let mut buf = Vec::new();
    for m in &msgs {
        let _ = write_msg(&mut *w, m, &mut buf);
    }
    let _ = w.flush();
}

#[cfg(test)]
mod tests {
    use super::*;
    use deck_proto::read_msg;
    use std::io::BufRead;
    use std::net::TcpListener;
    use std::time::Instant;

    #[test]
    fn auth_matches_the_obs_websocket_example() {
        // From obs-websocket's protocol documentation.
        assert_eq!(
            auth_string(
                "supersecretpassword",
                "lM1GncleQOaCu9lT1yeUZhFYnqhsLLP1G5lAGo3ixaI=",
                "+IxH4CnCiqpX1rM9scsNynZzbOe4KhDeYcTNS3PDaeY="
            ),
            "1Ct943GAT+6YQUUX47Ia/ncufilbe6+oD6lY+5kaCu4="
        );
    }

    #[test]
    fn commands_parse() {
        assert_eq!(parse_cmd("record").unwrap(), ObsCmd::Record);
        assert_eq!(parse_cmd(" Scene 3 ").unwrap(), ObsCmd::Scene(3));
        assert_eq!(parse_cmd("replay").unwrap(), ObsCmd::Replay);
        assert_eq!(parse_cmd("replaybuffer").unwrap(), ObsCmd::ReplayBuffer);
        assert_eq!(parse_cmd("audio 12").unwrap(), ObsCmd::Audio(12));
        assert_eq!(parse_cmd("mute Mic Quest2").unwrap(), ObsCmd::Mute("Mic Quest2".into()));
        assert_eq!(parse_cmd("MUTE  Discord ").unwrap(), ObsCmd::Mute("Discord".into()), "the name keeps its case");
        assert!(parse_cmd("mute").is_err());
        assert!(parse_cmd("scene 0").is_err());
        assert!(parse_cmd("audio x").is_err());
        assert!(parse_cmd("explode").is_err());
    }

    #[test]
    fn scenes_come_top_first() {
        let list = json!([
            { "sceneIndex": 0, "sceneName": "Przerwa" },
            { "sceneIndex": 2, "sceneName": "Gra" },
            { "sceneIndex": 1, "sceneName": "Kamera" }
        ]);
        assert_eq!(scene_names(&list), vec!["Gra", "Kamera", "Przerwa"]);
    }

    fn inputs(list: &[(&str, &str)]) -> Vec<(String, String)> {
        list.iter().map(|(n, k)| (n.to_string(), k.to_string())).collect()
    }

    #[test]
    fn buttons_show_the_state() {
        let st = State {
            conn: Conn::Up,
            recording: true,
            record_clock: Some(Clock { elapsed_ms: 61_000, running: true }),
            replay: Some(false),
            scenes: vec!["Gra".into(), "Kamera".into()],
            current: "Kamera".into(),
            inputs: inputs(&[("Pulpit", "wasapi_output_capture"), ("Logo", "image_source"), ("Muzyka", "x")]),
            muted: HashMap::from([("Pulpit".to_string(), false), ("Muzyka".to_string(), true)]),
            special_mic: Some(None),
            ..State::default()
        };
        let record = view(&ObsCmd::Record, &st);
        assert_eq!((record.lit, record.text.as_str()), (true, "NAGRYWA"));
        assert_eq!(record.clock, Some(Clock { elapsed_ms: 61_000, running: true }));
        assert_eq!(view(&ObsCmd::Scene(2), &st), look(Some("Kamera".into()), true, "NA EKRANIE"));
        assert_eq!(view(&ObsCmd::Scene(1), &st), look(Some("Gra".into()), false, ""));
        assert_eq!(view(&ObsCmd::Scene(3), &st).label, Some(String::new()), "a slot without a scene is hidden");
        // Sound slots skip sources without sound.
        assert_eq!(view(&ObsCmd::Audio(1), &st), look(Some("Pulpit".into()), false, "WŁĄCZONY"));
        assert_eq!(view(&ObsCmd::Audio(2), &st), look(Some("Muzyka".into()), true, "WYCISZONY"));
        assert_eq!(view(&ObsCmd::Audio(3), &st).label, Some(String::new()));
        assert_eq!(view(&ObsCmd::Mute("Muzyka".into()), &st), look(None, true, "WYCISZONY"));
        assert_eq!(view(&ObsCmd::Mute("Logo".into()), &st), look(None, false, "BRAK"));
        assert_eq!(view(&ObsCmd::Mic, &st), look(None, false, "BRAK"), "no microphone at all");
        let off = State { conn: Conn::ServerOff, ..st.clone() };
        assert_eq!(view(&ObsCmd::Stream, &off), look(None, false, "WŁĄCZ WEBSOCKET"));
        assert_eq!(view(&ObsCmd::Record, &off).clock, None);
        assert_eq!(view(&ObsCmd::Scene(1), &off).label, Some(String::new()));
        assert_eq!(view(&ObsCmd::Audio(1), &off).label, Some(String::new()));
        // Presses that cannot work are answered without asking OBS.
        assert!(request_for(&ObsCmd::Replay, &st).is_err(), "no replay buffer running");
        assert!(request_for(&ObsCmd::Scene(3), &st).is_err());
        assert!(request_for(&ObsCmd::Mute("Logo".into()), &st).is_err(), "no sound to mute");
        assert_eq!(request_for(&ObsCmd::Audio(2), &st).unwrap().1, json!({ "inputName": "Muzyka" }));
        assert_eq!(request_for(&ObsCmd::Scene(1), &st).unwrap().0, "SetCurrentProgramScene");
        let idle = State { recording: false, ..st };
        assert!(request_for(&ObsCmd::Pause, &idle).is_err(), "nothing to pause");
    }

    #[test]
    fn the_microphone_is_mic_aux_or_else_the_first_audio_input_capture() {
        let mut st = State {
            inputs: inputs(&[("Discord", "wasapi_process_output_capture"), ("Mic", AUDIO_INPUT), ("Mic Quest2", AUDIO_INPUT)]),
            ..State::default()
        };
        assert_eq!(st.mic(), None, "not before OBS said whether it has Mic/Aux");
        st.special_mic = Some(None);
        assert_eq!(st.mic(), Some("Mic"));
        st.special_mic = Some(Some("Mikrofon/Aux".into()));
        assert_eq!(st.mic(), Some("Mikrofon/Aux"));
    }

    #[test]
    fn sources_and_their_sound() {
        let mut st = State::default();
        let mut more = Vec::new();
        let list = json!({ "inputs": [
            { "inputName": "Pulpit", "inputKind": "wasapi_output_capture", "unversionedInputKind": "wasapi_output_capture" },
            { "inputName": "Logo", "inputKind": "image_source", "unversionedInputKind": "image_source" },
            { "inputName": "Alerty", "inputKind": "browser_source", "unversionedInputKind": "browser_source" }
        ] });
        apply_answer(&mut st, "s-inputs", true, &list, &mut more);
        let asked: Vec<String> = more.drain(..).map(|(kind, id, _)| format!("{kind} {id}")).collect();
        assert_eq!(asked, ["GetInputMute m:Pulpit", "GetInputMute m:Logo", "GetInputMute m:Alerty", "GetInputSettings c:Alerty"]);
        apply_answer(&mut st, "m:Pulpit", true, &json!({ "inputMuted": true }), &mut more);
        apply_answer(&mut st, "m:Logo", false, &Value::Null, &mut more);
        apply_answer(&mut st, "m:Alerty", true, &json!({ "inputMuted": false }), &mut more);
        assert_eq!(st.audio().collect::<Vec<_>>(), [("Pulpit", true)], "a browser only once it sends its sound to OBS");
        let routed = json!({ "inputKind": "browser_source", "inputSettings": { "url": "x", "reroute_audio": true } });
        apply_answer(&mut st, "c:Alerty", true, &routed, &mut more);
        assert_eq!(st.audio().collect::<Vec<_>>(), [("Pulpit", true), ("Alerty", false)]);
        let off = json!({ "inputName": "Alerty", "inputSettings": { "url": "x", "reroute_audio": false } });
        apply_event(&mut st, "InputSettingsChanged", &off, &mut more);
        assert_eq!(st.audio().collect::<Vec<_>>(), [("Pulpit", true)]);
        // Renamed, then removed in OBS.
        apply_event(&mut st, "InputNameChanged", &json!({ "oldInputName": "Pulpit", "inputName": "Głośniki" }), &mut more);
        assert_eq!(st.audio().collect::<Vec<_>>(), [("Głośniki", true)]);
        apply_event(&mut st, "InputMuteStateChanged", &json!({ "inputName": "Głośniki", "inputMuted": false }), &mut more);
        assert_eq!(st.audio().collect::<Vec<_>>(), [("Głośniki", false)]);
        apply_event(&mut st, "InputRemoved", &json!({ "inputName": "Głośniki" }), &mut more);
        assert_eq!(st.audio().count(), 0);
        // A new source: asked whether it has sound, and whether it is Mic/Aux.
        let new = json!({ "inputName": "Mic", "inputKind": AUDIO_INPUT, "unversionedInputKind": AUDIO_INPUT });
        apply_event(&mut st, "InputCreated", &new, &mut more);
        let asked: Vec<String> = more.drain(..).map(|(kind, id, _)| format!("{kind} {id}")).collect();
        assert_eq!(asked, ["GetInputMute m:Mic", "GetSpecialInputs s-special"]);
    }

    #[test]
    fn clocks_follow_obs() {
        let mut st = State { conn: Conn::Up, ..State::default() };
        let mut more = Vec::new();
        let event = |state: &str, active: bool| {
            json!({ "outputActive": active, "outputState": format!("OBS_WEBSOCKET_OUTPUT_{state}") })
        };
        apply_event(&mut st, "RecordStateChanged", &event("STARTED", true), &mut more);
        assert_eq!(more.pop().map(|(kind, id, _)| (kind, id)), Some(("GetRecordStatus", "s-record".to_string())));
        let status = json!({ "outputActive": true, "outputPaused": false, "outputDuration": 1500 });
        apply_answer(&mut st, "s-record", true, &status, &mut more);
        assert_eq!(view(&ObsCmd::Record, &st).clock, Some(Clock { elapsed_ms: 1500, running: true }));
        // A pause stops the clock where OBS says it stopped.
        apply_event(&mut st, "RecordStateChanged", &event("PAUSED", true), &mut more);
        let status = json!({ "outputActive": true, "outputPaused": true, "outputDuration": 7250 });
        apply_answer(&mut st, "s-record", true, &status, &mut more);
        let paused = view(&ObsCmd::Record, &st);
        assert_eq!((paused.text.as_str(), paused.clock), ("PAUZA", Some(Clock { elapsed_ms: 7250, running: false })));
        apply_event(&mut st, "RecordStateChanged", &event("STOPPED", false), &mut more);
        assert_eq!(view(&ObsCmd::Record, &st).clock, None);
        // Streams: a reconnect says so; the clock goes on.
        apply_event(&mut st, "StreamStateChanged", &event("STARTED", true), &mut more);
        apply_answer(&mut st, "s-stream", true, &json!({ "outputActive": true, "outputDuration": 0 }), &mut more);
        apply_event(&mut st, "StreamStateChanged", &event("RECONNECTING", true), &mut more);
        let stream = view(&ObsCmd::Stream, &st);
        assert_eq!((stream.text.as_str(), stream.clock.map(|c| c.running)), ("ŁĄCZENIE", Some(true)));
        apply_event(&mut st, "StreamStateChanged", &event("STOPPED", false), &mut more);
        assert_eq!(view(&ObsCmd::Stream, &st), look(None, false, "WYŁĄCZONA"));
    }

    #[test]
    fn scene_events_update_the_state() {
        let mut st = State { scenes: vec!["A".into()], current: "A".into(), ..State::default() };
        let mut more = Vec::new();
        apply_event(&mut st, "SceneNameChanged", &json!({ "oldSceneName": "A", "sceneName": "B" }), &mut more);
        assert_eq!((st.scenes.clone(), st.current.clone()), (vec!["B".to_string()], "B".to_string()));
        apply_event(&mut st, "CurrentSceneCollectionChanged", &json!({ "sceneCollectionName": "Inna" }), &mut more);
        assert_eq!(more.len(), 3, "scenes, Mic/Aux and sources asked again");
    }

    /// A stand-in for OBS: obs-websocket's handshake with a password, the requests
    /// the deck makes and the events they cause.
    struct FakeObs {
        password: String,
        /// Top first.
        scenes: Vec<String>,
        current: String,
        /// Recorded before the current run, and since when it runs.
        record_ms: u64,
        record_run: Option<Instant>,
        recording: bool,
        paused: bool,
        stream_since: Option<Instant>,
        replay: Option<bool>,
        /// Name, kind, muted (None: no sound), settings.
        sources: Vec<(String, &'static str, Option<bool>, Value)>,
        /// How the last client left: Some(close code), None without a word.
        goodbye: Option<u16>,
    }

    const SALT: &str = "lM1GncleQOaCu9lT1yeUZhFYnqhsLLP1G5lAGo3ixaI=";
    const CHALLENGE: &str = "+IxH4CnCiqpX1rM9scsNynZzbOe4KhDeYcTNS3PDaeY=";
    const MIC: &str = "Mikrofon/Aux";
    /// A recording or stream the fake pretends was already going on.
    const RECORDED_MS: u64 = 61_000;
    const STREAMED_MS: u64 = 3_723_000;

    /// OBS's answer to a request (data, or a refusal's code and comment) and the events it causes.
    type Answer = (Result<Value, (u16, &'static str)>, Vec<(&'static str, Value)>);

    fn output(active: bool, state: &str) -> Value {
        json!({ "outputActive": active, "outputState": format!("OBS_WEBSOCKET_OUTPUT_{state}") })
    }

    fn started(on: bool) -> &'static str {
        if on {
            "STARTED"
        } else {
            "STOPPED"
        }
    }

    impl FakeObs {
        fn new(password: &str) -> Self {
            let source = |name: &str, kind, muted| (name.to_string(), kind, muted, json!({}));
            FakeObs {
                password: password.into(),
                scenes: vec!["Gra".into(), "Kamera".into(), "Przerwa".into()],
                current: "Gra".into(),
                record_ms: 0,
                record_run: None,
                recording: false,
                paused: false,
                stream_since: None,
                replay: Some(false),
                sources: vec![
                    source("Dźwięk pulpitu", "wasapi_output_capture", Some(false)),
                    source(MIC, AUDIO_INPUT, Some(false)),
                    source("Logo", "image_source", None),
                    // Its sound plays on the PC, not in OBS: left out like in OBS's mixer.
                    ("Alerty".into(), "browser_source", Some(false), json!({ "url": "x", "reroute_audio": false })),
                    source("Muzyka", "wasapi_process_output_capture", Some(true)),
                ],
                goodbye: None,
            }
        }

        fn recorded(&self) -> u64 {
            self.record_ms + self.record_run.map_or(0, |t| t.elapsed().as_millis() as u64)
        }

        fn answer(&mut self, kind: &str, data: &Value) -> Answer {
            let name = data["inputName"].as_str().unwrap_or_default();
            let source = self.sources.iter_mut().find(|(n, _, _, _)| n == name);
            match kind {
                "GetRecordStatus" => {
                    let status = json!({ "outputActive": self.recording, "outputPaused": self.paused, "outputDuration": self.recorded() });
                    (Ok(status), vec![])
                }
                "GetStreamStatus" => {
                    let ms = self.stream_since.map_or(0, |t| STREAMED_MS + t.elapsed().as_millis() as u64);
                    let status = json!({ "outputActive": self.stream_since.is_some(), "outputReconnecting": false, "outputDuration": ms });
                    (Ok(status), vec![])
                }
                "GetReplayBufferStatus" => match self.replay {
                    Some(on) => (Ok(json!({ "outputActive": on })), vec![]),
                    None => (Err((604, "Replay buffer is not available.")), vec![]),
                },
                "GetVirtualCamStatus" => (Err((604, "VirtualCam is not available.")), vec![]),
                "GetSceneList" => {
                    // obs-websocket's order: the bottom of OBS's list first, indexes counted from there.
                    let n = self.scenes.len();
                    let scenes: Vec<Value> =
                        (0..n).rev().map(|i| json!({ "sceneIndex": n - 1 - i, "sceneName": self.scenes[i] })).collect();
                    (Ok(json!({ "currentProgramSceneName": self.current, "scenes": scenes })), vec![])
                }
                "GetSpecialInputs" => (Ok(json!({ "desktop1": "Dźwięk pulpitu", "mic1": MIC, "mic2": null })), vec![]),
                "GetInputList" => {
                    let list: Vec<Value> = self
                        .sources
                        .iter()
                        .map(|(n, k, _, _)| json!({ "inputName": n, "inputKind": k, "unversionedInputKind": k }))
                        .collect();
                    (Ok(json!({ "inputs": list })), vec![])
                }
                "GetInputSettings" => match source {
                    Some((_, kind, _, settings)) => (Ok(json!({ "inputKind": kind, "inputSettings": settings })), vec![]),
                    None => (Err((600, "No source was found.")), vec![]),
                },
                "GetInputMute" | "ToggleInputMute" => match source {
                    Some((_, _, Some(muted), _)) => {
                        if kind == "GetInputMute" {
                            return (Ok(json!({ "inputMuted": *muted })), vec![]);
                        }
                        *muted = !*muted;
                        let event = json!({ "inputName": name, "inputMuted": *muted });
                        (Ok(json!({ "inputMuted": *muted })), vec![("InputMuteStateChanged", event)])
                    }
                    Some(_) => (Err((604, "The specified input does not support audio.")), vec![]),
                    None => (Err((600, "No source was found.")), vec![]),
                },
                "ToggleRecord" => {
                    self.recording = !self.recording;
                    self.paused = false;
                    (self.record_ms, self.record_run) =
                        if self.recording { (RECORDED_MS, Some(Instant::now())) } else { (0, None) };
                    let event = output(self.recording, started(self.recording));
                    (Ok(json!({ "outputActive": self.recording })), vec![("RecordStateChanged", event)])
                }
                "ToggleRecordPause" if self.recording => {
                    self.paused = !self.paused;
                    if self.paused {
                        self.record_ms = self.recorded();
                        self.record_run = None;
                    } else {
                        self.record_run = Some(Instant::now());
                    }
                    let event = output(true, if self.paused { "PAUSED" } else { "RESUMED" });
                    (Ok(json!({})), vec![("RecordStateChanged", event)])
                }
                "ToggleStream" => {
                    self.stream_since = if self.stream_since.is_some() { None } else { Some(Instant::now()) };
                    let on = self.stream_since.is_some();
                    (Ok(json!({ "outputActive": on })), vec![("StreamStateChanged", output(on, started(on)))])
                }
                "ToggleReplayBuffer" if self.replay.is_some() => {
                    let on = self.replay != Some(true);
                    self.replay = Some(on);
                    (Ok(json!({ "outputActive": on })), vec![("ReplayBufferStateChanged", output(on, started(on)))])
                }
                "SaveReplayBuffer" if self.replay == Some(true) => (Ok(json!({})), vec![]),
                "ToggleRecordPause" | "SaveReplayBuffer" | "ToggleReplayBuffer" => {
                    (Err((501, "The output is not running.")), vec![])
                }
                "SetCurrentProgramScene" => match data["sceneName"].as_str() {
                    Some(s) if self.scenes.iter().any(|x| x == s) => {
                        self.current = s.into();
                        (Ok(json!({})), vec![("CurrentProgramSceneChanged", json!({ "sceneName": s }))])
                    }
                    _ => (Err((600, "No source was found.")), vec![]),
                },
                _ => (Err((204, "Your request type is not valid.")), vec![]),
            }
        }

        /// Serves one client the way OBS would; returns when it leaves.
        fn serve(&mut self, listener: &TcpListener) {
            let (socket, _) = listener.accept().unwrap();
            let mut w = socket.try_clone().unwrap();
            let mut r = BufReader::new(socket);
            let mut line = String::new();
            let mut json_asked = false;
            loop {
                line.clear();
                if r.read_line(&mut line).unwrap() == 0 {
                    return;
                }
                json_asked |= line.eq_ignore_ascii_case("Sec-WebSocket-Protocol: obswebsocket.json\r\n");
                if line == "\r\n" {
                    break;
                }
            }
            assert!(json_asked, "the client asks for obs-websocket's JSON protocol");
            w.write_all(
                b"HTTP/1.1 101 Switching Protocols\r\nUpgrade: websocket\r\nConnection: Upgrade\r\n\
                  Sec-WebSocket-Protocol: obswebsocket.json\r\n\r\n",
            )
            .unwrap();
            let auth = json!({ "challenge": CHALLENGE, "salt": SALT });
            server_send(&mut w, &json!({ "op": 0, "d": { "obsWebSocketVersion": "5.6.3", "rpcVersion": 1, "authentication": auth } }));
            let Ok(identify) = next_message(&mut r, &mut w) else { return };
            assert_eq!(identify["op"], 1);
            assert_eq!(identify["d"]["eventSubscriptions"], SUBSCRIPTIONS);
            if identify["d"]["authentication"] != auth_string(&self.password, SALT, CHALLENGE) {
                let _ = frame(&mut w, 0x8, &4009u16.to_be_bytes()); // AuthenticationFailed
                return;
            }
            server_send(&mut w, &json!({ "op": 2, "d": { "negotiatedRpcVersion": 1 } }));
            loop {
                let msg = match next_message(&mut r, &mut w) {
                    Ok(m) => m,
                    Err(how) => {
                        self.goodbye = how;
                        return;
                    }
                };
                assert_eq!(msg["op"], 6, "only requests");
                let kind = msg["d"]["requestType"].as_str().unwrap().to_string();
                let (result, events) = self.answer(&kind, &msg["d"]["requestData"]);
                let status = match &result {
                    Ok(_) => json!({ "result": true, "code": 100 }),
                    Err((code, comment)) => json!({ "result": false, "code": code, "comment": comment }),
                };
                let mut d = json!({ "requestType": kind, "requestId": msg["d"]["requestId"], "requestStatus": status });
                if let Ok(data) = result {
                    d["responseData"] = data;
                }
                server_send(&mut w, &json!({ "op": 7, "d": d }));
                for (event, data) in events {
                    server_send(&mut w, &json!({ "op": 5, "d": { "eventType": event, "eventIntent": 0, "eventData": data } }));
                }
            }
        }
    }

    /// A server's frame: not masked.
    fn frame(w: &mut TcpStream, opcode: u8, payload: &[u8]) -> std::io::Result<()> {
        let mut f = vec![0x80 | opcode];
        if payload.len() < 126 {
            f.push(payload.len() as u8);
        } else {
            f.push(126);
            f.extend_from_slice(&(payload.len() as u16).to_be_bytes());
        }
        f.extend_from_slice(payload);
        w.write_all(&f)
    }

    fn server_send(w: &mut TcpStream, msg: &Value) {
        frame(w, 0x1, msg.to_string().as_bytes()).unwrap();
    }

    /// The client's next message, or how it left: Some(close code), None without a word.
    fn next_message(r: &mut BufReader<TcpStream>, w: &mut TcpStream) -> Result<Value, Option<u16>> {
        match ws::read_message(r, &mut |p: &[u8]| frame(w, 0xA, p)) {
            Ok(ws::Message::Text(t)) => Ok(serde_json::from_str(&t).unwrap()),
            Ok(ws::Message::Close(code)) => Err(Some(code)),
            Err(_) => Err(None),
        }
    }

    /// The deck as the phone sees it: labels, states and clocks by button.
    #[derive(Debug, Default)]
    struct Phone {
        labels: HashMap<u16, String>,
        states: HashMap<u16, (bool, String)>,
        clocks: HashMap<u16, Clock>,
    }

    impl Phone {
        fn label(&self, id: u16) -> &str {
            self.labels.get(&id).map_or("(the deck's own)", String::as_str)
        }

        fn state(&self, id: u16) -> (bool, &str) {
            self.states.get(&id).map_or((false, "(none)"), |(a, s)| (*a, s.as_str()))
        }

        fn clock(&self, id: u16) -> Option<Clock> {
            self.clocks.get(&id).copied()
        }

        /// Reads what the agent sends until `done` holds; fails after 5 s.
        fn until(&mut self, socket: &mut TcpStream, what: &str, done: impl Fn(&Phone) -> bool) {
            let deadline = Instant::now() + Duration::from_secs(5);
            socket.set_read_timeout(Some(Duration::from_millis(200))).unwrap();
            let mut buf = Vec::new();
            while !done(self) {
                assert!(Instant::now() < deadline, "{what}: the phone saw {self:#?}");
                match read_msg::<_, ServerMsg>(socket, &mut buf) {
                    Ok(ServerMsg::ActionLabel { id, label }) => {
                        self.labels.insert(id, label);
                    }
                    Ok(ServerMsg::ActionState { id, active, state }) => {
                        self.states.insert(id, (active, state));
                    }
                    Ok(ServerMsg::ActionClock { id, clock }) => {
                        match clock {
                            Some(c) => self.clocks.insert(id, c),
                            None => self.clocks.remove(&id),
                        };
                    }
                    Ok(other) => panic!("unexpected {other:?}"),
                    Err(_) => {} // nothing yet
                }
            }
        }
    }

    /// Both cases in one test: `press` reaches the session through one global.
    #[test]
    fn follows_and_drives_obs() {
        let (record, pause, mic, stream) = (1, 2, 3, 4);
        let (scene1, scene2, scene3, scene4) = (5, 6, 7, 8);
        let (sound1, sound2, sound3, sound4, music) = (9, 10, 11, 12, 13);
        let buttons = vec![
            (record, ObsCmd::Record),
            (pause, ObsCmd::Pause),
            (mic, ObsCmd::Mic),
            (stream, ObsCmd::Stream),
            (scene1, ObsCmd::Scene(1)),
            (scene2, ObsCmd::Scene(2)),
            (scene3, ObsCmd::Scene(3)),
            (scene4, ObsCmd::Scene(4)),
            (sound1, ObsCmd::Audio(1)),
            (sound2, ObsCmd::Audio(2)),
            (sound3, ObsCmd::Audio(3)),
            (sound4, ObsCmd::Audio(4)),
            (music, ObsCmd::Mute("Muzyka".into())),
        ];
        let phone_side = TcpListener::bind("127.0.0.1:0").unwrap();
        let connect_phone = || {
            let phone = TcpStream::connect(phone_side.local_addr().unwrap()).unwrap();
            (phone, Arc::new(Mutex::new(phone_side.accept().unwrap().0)))
        };

        // OBS with the password the agent has.
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let config = ObsConfig { port: Some(listener.local_addr().unwrap().port()), password: Some("tajne".into()) };
        let obs = thread::spawn(move || {
            let mut fake = FakeObs::new("tajne");
            fake.serve(&listener);
            fake
        });
        let (mut socket, out) = connect_phone();
        let session = watch(out, buttons.clone(), config.clone()).unwrap();
        let mut phone = Phone::default();
        phone.until(&mut socket, "connected", |p| {
            p.label(scene1) == "Gra"
                && p.label(scene3) == "Przerwa"
                && p.label(scene4).is_empty()
                && p.state(scene1) == (true, "NA EKRANIE")
                && p.state(record) == (false, "WYŁĄCZONE")
                && p.state(mic) == (false, "WŁĄCZONY")
                // Sound slots: the sources with sound, the image skipped.
                && p.label(sound1) == "Dźwięk pulpitu"
                && p.label(sound2) == MIC
                && p.label(sound3) == "Muzyka"
                && p.label(sound4).is_empty()
                && p.state(sound3) == (true, "WYCISZONY")
                && p.state(music) == (true, "WYCISZONY")
        });
        assert_eq!(press(&ObsCmd::Pause), Err("OBS nic teraz nie nagrywa".into()));
        press(&ObsCmd::Record).unwrap();
        phone.until(&mut socket, "recording", |p| {
            p.state(record) == (true, "NAGRYWA") && p.clock(record).is_some_and(|c| c.running && c.elapsed_ms >= 61_000)
        });
        press(&ObsCmd::Pause).unwrap();
        phone.until(&mut socket, "paused", |p| {
            p.state(record) == (true, "PAUZA")
                && p.state(pause) == (true, "WSTRZYMANE")
                && p.clock(record).is_some_and(|c| !c.running && c.elapsed_ms >= 61_000)
        });
        press(&ObsCmd::Scene(2)).unwrap();
        phone.until(&mut socket, "scene 2", |p| p.state(scene2) == (true, "NA EKRANIE") && p.state(scene1) == (false, ""));
        press(&ObsCmd::Audio(2)).unwrap(); // the microphone, through its slot
        phone.until(&mut socket, "mic muted", |p| p.state(mic) == (true, "WYCISZONY") && p.state(sound2) == (true, "WYCISZONY"));
        press(&ObsCmd::Mute("Muzyka".into())).unwrap();
        phone.until(&mut socket, "music on", |p| p.state(music) == (false, "WŁĄCZONY") && p.state(sound3) == (false, "WŁĄCZONY"));
        assert!(press(&ObsCmd::Mute("Logo".into())).is_err(), "an image has no sound");
        assert!(press(&ObsCmd::Audio(4)).is_err(), "there is no fourth source with sound");
        assert!(press(&ObsCmd::Scene(4)).is_err(), "there is no fourth scene");
        assert_eq!(press(&ObsCmd::Replay), Err("OBS: najpierw włącz nagrywanie powtórek".into()));
        assert_eq!(press(&ObsCmd::VirtualCam), Err("OBS: kamera wirtualna jest niedostępna".into()));
        press(&ObsCmd::Stream).unwrap();
        phone.until(&mut socket, "live", |p| {
            p.state(stream) == (true, "NA ŻYWO") && p.clock(stream).is_some_and(|c| c.running && c.elapsed_ms >= 3_723_000)
        });
        press(&ObsCmd::Record).unwrap();
        phone.until(&mut socket, "stopped", |p| p.state(record) == (false, "WYŁĄCZONE") && p.clock(record).is_none());
        drop(session); // the phone left: the agent says goodbye to OBS
        let fake = obs.join().unwrap();
        assert_eq!(fake.goodbye, Some(1000));
        assert!(!fake.recording && fake.stream_since.is_some());
        assert_eq!(fake.current, "Kamera");
        let muted: Vec<_> = fake.sources.iter().map(|(n, _, m, _)| (n.as_str(), *m)).collect();
        assert_eq!(
            muted,
            [("Dźwięk pulpitu", Some(false)), (MIC, Some(true)), ("Logo", None), ("Alerty", Some(false)), ("Muzyka", Some(false))]
        );

        // OBS with another password: the buttons say so and the slots stay hidden.
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let config = ObsConfig { port: Some(listener.local_addr().unwrap().port()), ..config };
        let obs = thread::spawn(move || FakeObs::new("inne").serve(&listener));
        let (mut socket, out) = connect_phone();
        let session = watch(out, buttons, config).unwrap();
        let mut phone = Phone::default();
        phone.until(&mut socket, "refused", |p| {
            p.state(record) == (false, "ZŁE HASŁO") && p.label(scene1).is_empty() && p.label(sound1).is_empty()
        });
        assert_eq!(press(&ObsCmd::Record), Err("OBS odrzucił hasło serwera WebSocket".into()));
        drop(session);
        obs.join().unwrap();
        assert!(LINK.lock().unwrap().is_none(), "the session is gone");
    }

    /// Not a check: a fake OBS on 127.0.0.1:4466 with the password "test", for trying the
    /// deck on a phone without OBS. Run it with
    ///   cargo test -p deck-agent fake_obs_for_a_phone -- --ignored --nocapture
    /// and give the agent a deck.toml with  [obs] port = 4466, password = "test".
    #[test]
    #[ignore]
    fn fake_obs_for_a_phone() {
        let listener = TcpListener::bind("127.0.0.1:4466").unwrap();
        let mut fake = FakeObs::new("test");
        loop {
            fake.serve(&listener);
            println!("client left: recording {}, scene {}", fake.recording, fake.current);
        }
    }
}
