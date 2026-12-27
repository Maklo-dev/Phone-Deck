//! Wire protocol shared by the PC agent and the phone.
//!
//! Framing: `u32 little-endian length` + postcard body.
//! Flow: phone connects -> sends `Subscribe` -> agent asks for proof that the
//! phone is paired (`Challenge`), phone answers (`Auth`) -> agent sends `Hello`
//! with the metric catalog, then `Frame`s carrying only values that changed.

use serde::{de::DeserializeOwned, Deserialize, Serialize};
use std::io::{self, Read, Write};

/// Bumped on every change that is not purely additive (2: actions on notifications,
/// 3: power buttons and confirmation on deck buttons, 4: pairing). The phone refuses
/// an agent with a different version instead of misreading it.
pub const PROTOCOL_VERSION: u16 = 4;
pub const DEFAULT_PORT: u16 = 47800;
const MAX_FRAME: usize = 1 << 20;

#[derive(Serialize, Deserialize, Debug, Clone, Copy, PartialEq, Eq)]
pub enum Unit {
    Percent,
    MiB,
    KiBps,
    Celsius,
    Watt,
    MHz,
}

impl Unit {
    pub fn suffix(self) -> &'static str {
        match self {
            Unit::Percent => "%",
            Unit::MiB => " MiB",
            Unit::KiBps => " KiB/s",
            Unit::Celsius => " °C",
            Unit::Watt => " W",
            Unit::MHz => " MHz",
        }
    }
}

/// One metric in the catalog. Real value = raw / scale.
#[derive(Serialize, Deserialize, Debug, Clone)]
pub struct MetricDesc {
    pub id: u16,
    pub key: String,
    pub unit: Unit,
    pub scale: u16,
}

#[derive(Serialize, Deserialize, Debug, Clone)]
pub enum ServerMsg {
    Hello {
        version: u16,
        host: String,
        metrics: Vec<MetricDesc>,
    },
    /// `changes` holds `(metric id, raw value)` for values that changed since the last frame.
    Frame { t_ms: u32, changes: Vec<(u16, i64)> },
    /// Deck buttons the phone may show, sent after `Hello`. They are defined on the
    /// PC (built-ins + deck.toml); the phone can only trigger them by id.
    Actions(Vec<ActionDesc>),
    /// Result of an `Invoke`. `error` is empty on success.
    ActionDone { id: u16, ok: bool, error: String },
    /// What Windows reports as playing (media session); `None` when nothing is.
    /// Sent on connect and on every change, never on a timer.
    Media(Option<MediaInfo>),
    /// Volume mixer: the answer to `GetAudio`, `SetVolume` and `SetMute`.
    Audio(AudioState),
    /// Windows notifications in the action center, newest first. A full snapshot
    /// (the list is short), sent on connect and whenever it changes.
    Notifications(NotificationsState),
    /// Result of a `NotificationAction`; `message` says what happened ("skopiowano…")
    /// or why it failed.
    NotificationActionDone { id: u32, ok: bool, message: String },
    /// Where to send a Wake-on-LAN packet once this PC is off, sent after `Hello`.
    /// The phone remembers it; `None` means the PC has no adapter that could wake it.
    Wake(Option<WakeTarget>),
    /// Live state of a deck button that has one, like the microphone: sent on
    /// connect and whenever it changes on the PC. `active` makes the phone
    /// highlight the button, `state` is the short text it shows under the label.
    ActionState { id: u16, active: bool, state: String },
    /// Deck sections, shown as tabs: the general one first, then one per app
    /// (Discord, the browser, OBS...). Each lists its buttons by id; power buttons
    /// are in none, the phone keeps them in their own row. Sent after `Actions`.
    Sections(Vec<SectionDesc>),
    /// The section of the app in front on the PC, sent on connect and whenever it
    /// changes; `None` when that app has no section. The phone opens that tab.
    ActiveSection(Option<u16>),
    /// A deck button's label changed on the PC, e.g. a scene slot now named after
    /// the scene in OBS. An empty label hides the button until it gets one again.
    ActionLabel { id: u16, label: String },
    /// A clock after a button's state text, e.g. "NAGRYWA 12:34" while OBS records.
    /// The phone keeps a running one ticking by itself; `None` removes it.
    ActionClock { id: u16, clock: Option<Clock> },
    /// The agent's first message, before anything about the PC: every app on the phone
    /// can reach the forwarded port, so the phone has to prove that it is the paired
    /// Phone Deck app. Answered with `ClientMsg::Auth`. An agent run with `--no-auth`
    /// goes straight to `Hello`.
    Challenge { version: u16, nonce: [u8; 16] },
}

#[derive(Serialize, Deserialize, Debug, Clone, PartialEq, Eq)]
pub struct SectionDesc {
    pub name: String,
    pub buttons: Vec<u16>,
}

#[derive(Serialize, Deserialize, Debug, Clone, Copy, PartialEq, Eq)]
pub struct Clock {
    /// Time on the clock when the message was sent.
    pub elapsed_ms: u32,
    /// False: stopped at `elapsed_ms` (a paused recording).
    pub running: bool,
}

/// The network adapter that can wake the PC (onboard or PCIe, never USB or virtual).
#[derive(Serialize, Deserialize, Debug, Clone, PartialEq, Eq)]
pub struct WakeTarget {
    /// Its name in Windows, e.g. "Intel(R) Ethernet Controller (3) I225-V".
    pub adapter: String,
    pub mac: [u8; 6],
    /// Its IPv4 address and prefix length: the phone sends to this subnet's broadcast.
    pub ipv4: [u8; 4],
    pub prefix: u8,
    /// Ethernet. Wi-Fi adapters can rarely wake a PC that is off.
    pub wired: bool,
    /// Windows lets this adapter wake the PC (Device Manager, Power Management).
    /// `None` when the agent could not tell.
    pub armed: Option<bool>,
}

#[derive(Serialize, Deserialize, Debug, Clone, PartialEq, Eq)]
pub struct NotificationsState {
    /// False when the agent cannot read notifications; `reason` says why.
    pub available: bool,
    pub reason: String,
    pub items: Vec<NotificationInfo>,
}

#[derive(Serialize, Deserialize, Debug, Clone, PartialEq, Eq)]
pub struct NotificationInfo {
    pub id: u32,
    pub app: String,
    pub title: String,
    pub body: String,
    /// Seconds since it arrived, as of this message (no clock sync needed).
    pub age_s: u32,
    /// What the phone may do with it. Worked out by the agent from the notification
    /// itself; the phone answers with an index into this list, never with a target.
    pub actions: Vec<NotificationAction>,
}

#[derive(Serialize, Deserialize, Debug, Clone, PartialEq, Eq)]
pub struct NotificationAction {
    pub kind: NotificationActionKind,
    /// What the button shows next to its verb: the code, the link's host, the app.
    pub label: String,
}

#[derive(Serialize, Deserialize, Debug, Clone, Copy, PartialEq, Eq)]
pub enum NotificationActionKind {
    /// Start or bring up the app that sent it.
    OpenApp,
    /// Copy a one-time code found in it to the PC clipboard.
    CopyCode,
    /// Open an http(s) link found in it on the PC.
    OpenLink,
    /// Copy its title and text to the PC clipboard.
    CopyText,
}

#[derive(Serialize, Deserialize, Debug, Clone, PartialEq, Eq)]
pub struct MediaInfo {
    /// Source app, e.g. "Spotify".
    pub app: String,
    pub title: String,
    pub artist: String,
    pub playing: bool,
    /// Position when this message was built. While `playing`, the phone advances it itself.
    pub position_ms: u32,
    /// 0 when the app does not report a length (e.g. live streams).
    pub duration_ms: u32,
}

/// `pid` value that means the master (endpoint) volume.
pub const MASTER_VOLUME: u32 = u32::MAX;

#[derive(Serialize, Deserialize, Debug, Clone, PartialEq, Eq)]
pub struct AudioState {
    /// Percent, 0..=100.
    pub master: u8,
    pub master_muted: bool,
    pub apps: Vec<AudioApp>,
}

/// One process in the mixer (all of its audio sessions together).
#[derive(Serialize, Deserialize, Debug, Clone, PartialEq, Eq)]
pub struct AudioApp {
    /// Process id; 0 is Windows system sounds.
    pub pid: u32,
    pub name: String,
    /// Percent, 0..=100.
    pub volume: u8,
    pub muted: bool,
    /// Currently producing sound.
    pub active: bool,
}

#[derive(Serialize, Deserialize, Debug, Clone, PartialEq, Eq)]
pub struct ActionDesc {
    pub id: u16,
    pub label: String,
    pub kind: ActionKind,
    /// The phone asks for a second tap before sending it (sleep, restart, shutdown).
    pub confirm: bool,
}

/// What a button does, so the phone can group and colour it.
#[derive(Serialize, Deserialize, Debug, Clone, Copy, PartialEq, Eq)]
pub enum ActionKind {
    Media,
    Volume,
    Hotkey,
    Launch,
    /// Lock, sleep, restart or shut down the PC: shown apart from the other buttons.
    Power,
}

#[derive(Serialize, Deserialize, Debug, Clone)]
pub enum ClientMsg {
    /// Start (or retune) streaming. Clamped by the agent to 100..=60000 ms.
    Subscribe { interval_ms: u32 },
    /// Stop sampling entirely (e.g. phone screen off). Resume with `Subscribe`.
    Pause,
    /// Phone battery: sent after `Hello` and whenever Android reports a change.
    Battery(BatteryInfo),
    /// Press deck button `id` (from `Actions`).
    Invoke { id: u16 },
    /// Ask for the volume mixer (the phone does this only while its mixer page is open).
    GetAudio,
    /// Set a volume in percent; `pid` is an app from `AudioState` or [`MASTER_VOLUME`].
    SetVolume { pid: u32, volume: u8 },
    SetMute { pid: u32, muted: bool },
    /// Remove notification `id` from the Windows action center.
    DismissNotification { id: u32 },
    /// Run `actions[index]` of notification `id`.
    NotificationAction { id: u32, index: u8 },
    /// Remove every notification from the Windows action center.
    ClearNotifications,
    /// Answer to `Challenge`: HMAC-SHA256 of its nonce with the pairing key. A phone
    /// that has no key yet sends zeros, and gets the key from the agent over adb.
    Auth { proof: [u8; 32] },
}

/// Values as Android reports them (`ACTION_BATTERY_CHANGED`, `BatteryManager`).
#[derive(Serialize, Deserialize, Debug, Clone, Copy, PartialEq, Eq)]
pub struct BatteryInfo {
    /// Percent, 0..=100.
    pub level: u8,
    /// `BATTERY_STATUS_*`: 2 charging, 3 discharging, 4 not charging (e.g. paused at 80%), 5 full.
    pub status: u8,
    /// `BATTERY_PLUGGED_*` bits: 0 none, 1 AC, 2 USB, 4 wireless.
    pub plugged: u8,
    /// Tenths of °C.
    pub temp_c10: i16,
    pub voltage_mv: u16,
    /// `BATTERY_PROPERTY_CURRENT_NOW` in mA. The sign convention differs between vendors.
    pub current_ma: i32,
}

impl BatteryInfo {
    pub fn status_text(&self) -> &'static str {
        match self.status {
            2 => "ładuje",
            3 => "rozładowuje",
            4 if self.plugged != 0 => "ładowanie wstrzymane",
            4 => "nie ładuje",
            5 => "pełna",
            _ => "nieznany",
        }
    }
}

/// Serializes `msg` into `buf` (reused between calls) and writes one frame.
/// Returns bytes put on the wire.
pub fn write_msg<W: Write, T: Serialize>(w: &mut W, msg: &T, buf: &mut Vec<u8>) -> io::Result<usize> {
    buf.clear();
    buf.extend_from_slice(&[0; 4]);
    let mut out = postcard::to_extend(msg, std::mem::take(buf)).map_err(io_err)?;
    let len = (out.len() - 4) as u32;
    out[..4].copy_from_slice(&len.to_le_bytes());
    let res = w.write_all(&out).map(|_| out.len());
    *buf = out;
    res
}

/// Reads one frame into `buf` (reused between calls) and decodes it.
///
/// `ErrorKind::InvalidData` means the whole frame was read but could not be
/// decoded (e.g. a message from a newer peer): the stream is still in sync and
/// the caller may skip it. Any other error means the connection is unusable.
pub fn read_msg<R: Read, T: DeserializeOwned>(r: &mut R, buf: &mut Vec<u8>) -> io::Result<T> {
    let mut len = [0u8; 4];
    r.read_exact(&mut len)?;
    let len = u32::from_le_bytes(len) as usize;
    if len > MAX_FRAME {
        // The body was not read, so the stream is out of sync: not InvalidData.
        return Err(io::Error::new(io::ErrorKind::InvalidInput, "frame too large"));
    }
    buf.resize(len, 0);
    r.read_exact(buf)?;
    postcard::from_bytes(buf).map_err(io_err)
}

fn io_err(e: postcard::Error) -> io::Error {
    io::Error::new(io::ErrorKind::InvalidData, e)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Exact bytes the Android app (Proto.battery) must produce for this message.
    #[test]
    fn battery_wire_format_matches_android() {
        let msg = ClientMsg::Battery(BatteryInfo {
            level: 75,
            status: 2,
            plugged: 2,
            temp_c10: 324,
            voltage_mv: 4104,
            current_ma: -450,
        });
        let mut wire = Vec::new();
        write_msg(&mut wire, &msg, &mut Vec::new()).unwrap();
        // variant 2, u8 x3 raw, i16 zigzag 648, u16 varint 4104, i32 zigzag 899
        let body = [0x02, 75, 2, 2, 0x88, 0x05, 0x88, 0x20, 0x83, 0x07];
        assert_eq!(&wire[..4], &(body.len() as u32).to_le_bytes());
        assert_eq!(&wire[4..], &body);
    }

    #[test]
    fn frame_roundtrip_is_compact() {
        let msg = ServerMsg::Frame { t_ms: 1234, changes: vec![(0, 523), (5, 61), (12, 4096)] };
        let mut wire = Vec::new();
        let mut buf = Vec::new();
        let n = write_msg(&mut wire, &msg, &mut buf).unwrap();
        assert!(n < 20, "frame took {n} bytes");
        let back: ServerMsg = read_msg(&mut wire.as_slice(), &mut buf).unwrap();
        match back {
            ServerMsg::Frame { t_ms, changes } => {
                assert_eq!(t_ms, 1234);
                assert_eq!(changes, vec![(0, 523), (5, 61), (12, 4096)]);
            }
            _ => panic!("wrong variant"),
        }
    }
}
