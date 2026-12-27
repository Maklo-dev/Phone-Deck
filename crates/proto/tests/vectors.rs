//! Golden wire vectors shared with the Android app.
//!
//! Each message below is written to `proto-vectors/<name>.bin` (full frame:
//! length prefix + postcard body). The Kotlin tests
//! (android/app/src/test/.../ProtoVectorsTest.kt) decode the `server_*` files
//! and must encode the `client_*` ones byte for byte.
//!
//! Intentional protocol change:
//!   $env:UPDATE_VECTORS=1; cargo test -p deck-proto; Remove-Item Env:UPDATE_VECTORS
//! then make the Kotlin side pass: `cd android; .\gradlew.bat testDebugUnitTest`.

use deck_proto::{
    read_msg, write_msg, ActionDesc, ActionKind, AudioApp, AudioState, BatteryInfo, ClientMsg, MediaInfo, MetricDesc,
    NotificationAction, NotificationActionKind, NotificationInfo, NotificationsState, SectionDesc, ServerMsg, Unit,
    WakeTarget, Clock, MASTER_VOLUME, PROTOCOL_VERSION,
};
use serde::Serialize;
use std::fs;
use std::path::PathBuf;

fn dir() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../proto-vectors")
}

fn enc<T: Serialize>(msg: &T) -> Vec<u8> {
    let mut wire = Vec::new();
    write_msg(&mut wire, msg, &mut Vec::new()).unwrap();
    wire
}

fn metric(id: u16, key: &str, unit: Unit, scale: u16) -> MetricDesc {
    MetricDesc { id, key: key.into(), unit, scale }
}

/// Keep in sync with the expectations in ProtoVectorsTest.kt.
fn vectors() -> Vec<(&'static str, Vec<u8>)> {
    vec![
        (
            "server_hello",
            enc(&ServerMsg::Hello {
                version: PROTOCOL_VERSION,
                host: "PC-ŁÓDŹ".into(), // non-ASCII: UTF-8 length is in bytes, not chars
                metrics: vec![
                    metric(0, "cpu.load", Unit::Percent, 10),
                    metric(1, "mem.used", Unit::MiB, 1),
                    metric(2, "net.rx", Unit::KiBps, 1),
                    metric(3, "gpu.temp", Unit::Celsius, 1),
                    metric(4, "gpu.power", Unit::Watt, 10),
                    metric(5, "gpu.clock", Unit::MHz, 1),
                    metric(200, "cpu.core199.load", Unit::Percent, 10), // id needs a 2-byte varint
                ],
            }),
        ),
        (
            "server_frame",
            enc(&ServerMsg::Frame {
                t_ms: 123_456,
                changes: vec![(0, 523), (1, 16_384), (3, -5), (4, i64::MAX), (5, i64::MIN), (300, 0)],
            }),
        ),
        ("server_frame_empty", enc(&ServerMsg::Frame { t_ms: u32::MAX, changes: vec![] })),
        (
            "server_actions",
            enc(&ServerMsg::Actions(vec![
                ActionDesc { id: 0, label: "⏯ Play/Pauza".into(), kind: ActionKind::Media, confirm: false },
                ActionDesc { id: 1, label: "🔊 Głośniej".into(), kind: ActionKind::Volume, confirm: false },
                ActionDesc { id: 2, label: "Menedżer zadań".into(), kind: ActionKind::Hotkey, confirm: false },
                ActionDesc { id: 300, label: "Kalkulator".into(), kind: ActionKind::Launch, confirm: true },
                ActionDesc { id: 301, label: "Wyłącz".into(), kind: ActionKind::Power, confirm: true },
            ])),
        ),
        ("server_action_done_ok", enc(&ServerMsg::ActionDone { id: 2, ok: true, error: String::new() })),
        (
            "server_action_done_error",
            enc(&ServerMsg::ActionDone { id: 300, ok: false, error: "nie można uruchomić: brak pliku".into() }),
        ),
        (
            "server_media",
            enc(&ServerMsg::Media(Some(MediaInfo {
                app: "Spotify".into(),
                title: "Żółta łódź".into(),
                artist: "Zespół".into(),
                playing: true,
                position_ms: 83_500,
                duration_ms: 245_000,
            }))),
        ),
        ("server_media_none", enc(&ServerMsg::Media(None))),
        (
            "server_audio",
            enc(&ServerMsg::Audio(AudioState {
                master: 42,
                master_muted: false,
                apps: vec![
                    AudioApp { pid: 0, name: "Dźwięki systemowe".into(), volume: 100, muted: false, active: false },
                    AudioApp { pid: 31_337, name: "Spotify".into(), volume: 65, muted: true, active: true },
                ],
            })),
        ),
        (
            "server_notifications",
            enc(&ServerMsg::Notifications(NotificationsState {
                available: true,
                reason: String::new(),
                items: vec![
                    NotificationInfo {
                        id: 4_000_000_001,
                        app: "Discord".into(),
                        title: "Kuba".into(),
                        body: "gramy dziś? 🎮".into(),
                        age_s: 75,
                        actions: vec![
                            NotificationAction { kind: NotificationActionKind::OpenApp, label: "Discord".into() },
                            NotificationAction { kind: NotificationActionKind::CopyText, label: String::new() },
                        ],
                    },
                    NotificationInfo {
                        id: 7,
                        app: "Outlook".into(),
                        title: "Kod logowania".into(),
                        body: "Twój kod: 123456, https://example.com/x".into(),
                        age_s: 0,
                        actions: vec![
                            NotificationAction { kind: NotificationActionKind::CopyCode, label: "123456".into() },
                            NotificationAction { kind: NotificationActionKind::OpenLink, label: "example.com".into() },
                        ],
                    },
                ],
            })),
        ),
        (
            "server_notification_action_done",
            enc(&ServerMsg::NotificationActionDone { id: 7, ok: true, message: "skopiowano kod 123456".into() }),
        ),
        (
            "server_wake",
            enc(&ServerMsg::Wake(Some(WakeTarget {
                adapter: "Intel(R) Ethernet Controller (3) I225-V".into(),
                mac: [0x02, 0x00, 0x5e, 0xab, 0xcd, 0xef],
                ipv4: [192, 168, 0, 42],
                prefix: 24,
                wired: true,
                armed: Some(false),
            }))),
        ),
        (
            "server_wake_unknown_armed",
            enc(&ServerMsg::Wake(Some(WakeTarget {
                adapter: "Karta sieciowa Wi-Fi ż".into(),
                mac: [0xff, 0xff, 0xff, 0xff, 0xff, 0xfe],
                ipv4: [10, 1, 255, 254],
                prefix: 16,
                wired: false,
                armed: None,
            }))),
        ),
        ("server_wake_none", enc(&ServerMsg::Wake(None))),
        ("server_action_state", enc(&ServerMsg::ActionState { id: 7, active: true, state: "WYCISZONY".into() })),
        (
            "server_action_state_off",
            enc(&ServerMsg::ActionState { id: 300, active: false, state: "WŁĄCZONY".into() }),
        ),
        (
            "server_sections",
            enc(&ServerMsg::Sections(vec![
                SectionDesc { name: "Ogólne".into(), buttons: vec![0, 1, 2] },
                SectionDesc { name: "Przeglądarka".into(), buttons: vec![300, 7] },
                SectionDesc { name: "Pusta".into(), buttons: vec![] },
            ])),
        ),
        ("server_active_section", enc(&ServerMsg::ActiveSection(Some(1)))),
        ("server_active_section_none", enc(&ServerMsg::ActiveSection(None))),
        ("server_action_label", enc(&ServerMsg::ActionLabel { id: 12, label: "Gra — ekran 2".into() })),
        ("server_action_label_hidden", enc(&ServerMsg::ActionLabel { id: 300, label: String::new() })),
        (
            "server_action_clock",
            enc(&ServerMsg::ActionClock { id: 5, clock: Some(Clock { elapsed_ms: 3_723_000, running: true }) }),
        ),
        (
            "server_action_clock_stopped",
            enc(&ServerMsg::ActionClock { id: 300, clock: Some(Clock { elapsed_ms: 59_999, running: false }) }),
        ),
        ("server_action_clock_none", enc(&ServerMsg::ActionClock { id: 5, clock: None })),
        (
            "server_challenge",
            enc(&ServerMsg::Challenge { version: PROTOCOL_VERSION, nonce: std::array::from_fn(|i| 0xa0 + i as u8) }),
        ),
        ("client_auth", enc(&ClientMsg::Auth { proof: std::array::from_fn(|i| 0xff - i as u8) })),
        ("client_notification_action", enc(&ClientMsg::NotificationAction { id: 4_000_000_001, index: 1 })),
        ("client_clear_notifications", enc(&ClientMsg::ClearNotifications)),
        (
            "server_notifications_unavailable",
            enc(&ServerMsg::Notifications(NotificationsState {
                available: false,
                reason: "brak zgody".into(),
                items: vec![],
            })),
        ),
        ("client_dismiss_notification", enc(&ClientMsg::DismissNotification { id: 4_000_000_001 })),
        ("client_subscribe", enc(&ClientMsg::Subscribe { interval_ms: 500 })),
        ("client_get_audio", enc(&ClientMsg::GetAudio)),
        ("client_set_volume_master", enc(&ClientMsg::SetVolume { pid: MASTER_VOLUME, volume: 30 })),
        ("client_set_volume_app", enc(&ClientMsg::SetVolume { pid: 31_337, volume: 100 })),
        ("client_set_mute", enc(&ClientMsg::SetMute { pid: 31_337, muted: true })),
        ("client_subscribe_max", enc(&ClientMsg::Subscribe { interval_ms: 60_000 })),
        ("client_pause", enc(&ClientMsg::Pause)),
        ("client_invoke", enc(&ClientMsg::Invoke { id: 300 })),
        (
            "client_battery",
            enc(&ClientMsg::Battery(BatteryInfo {
                level: 75,
                status: 2,
                plugged: 2,
                temp_c10: 324,
                voltage_mv: 4104,
                current_ma: -450,
            })),
        ),
        (
            "client_battery_extremes",
            enc(&ClientMsg::Battery(BatteryInfo {
                level: 100,
                status: 4,
                plugged: 2,
                temp_c10: -125,
                voltage_mv: u16::MAX,
                current_ma: i32::MIN,
            })),
        ),
    ]
}

#[test]
fn vectors_match_files() {
    let update = std::env::var_os("UPDATE_VECTORS").is_some();
    let mut problems = Vec::new();
    for (name, bytes) in vectors() {
        let path = dir().join(format!("{name}.bin"));
        if update {
            fs::create_dir_all(dir()).unwrap();
            fs::write(&path, &bytes).unwrap();
            continue;
        }
        match fs::read(&path) {
            Ok(file) if file == bytes => {}
            Ok(file) => problems.push(format!("{name}: file {file:02x?}\n    encoder {bytes:02x?}")),
            Err(e) => problems.push(format!("{name}: {e}")),
        }
    }
    assert!(
        problems.is_empty(),
        "Rust encoding no longer matches proto-vectors/:\n  {}\n\
         If the protocol change is intentional, regenerate with UPDATE_VECTORS=1 and update the Android side.",
        problems.join("\n  ")
    );
}

/// The vectors must also decode with our own reader (they are what the agent accepts).
#[test]
fn vectors_decode() {
    for (name, bytes) in vectors() {
        let mut buf = Vec::new();
        if name.starts_with("server_") {
            read_msg::<_, ServerMsg>(&mut bytes.as_slice(), &mut buf).unwrap_or_else(|e| panic!("{name}: {e}"));
        } else {
            read_msg::<_, ClientMsg>(&mut bytes.as_slice(), &mut buf).unwrap_or_else(|e| panic!("{name}: {e}"));
        }
    }
}
