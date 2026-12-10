//! Deck buttons. Every action is defined on the PC: built-in media/volume keys
//! plus `%LOCALAPPDATA%\PhoneDeck\deck.toml`. The phone only gets the list and
//! can press a button by id. It can never send keys or commands of its own:
//! any app on the phone can reach the forwarded port, and free-form hotkeys
//! (Win+R, type, Enter) would be remote code execution.

use deck_proto::{ActionDesc, ActionKind};
use serde::Deserialize;
use std::path::PathBuf;
use windows::core::{w, HSTRING, PCWSTR};
use windows::Win32::System::Com::{
    CoCreateInstance, CoInitializeEx, CLSCTX_LOCAL_SERVER, COINIT_APARTMENTTHREADED, COINIT_DISABLE_OLE1DDE,
};
use windows::Win32::UI::Input::KeyboardAndMouse::{
    SendInput, INPUT, INPUT_0, INPUT_KEYBOARD, KEYBDINPUT, KEYBD_EVENT_FLAGS, KEYEVENTF_EXTENDEDKEY, KEYEVENTF_KEYUP,
    VIRTUAL_KEY,
};
use windows::Win32::UI::Shell::{ApplicationActivationManager, IApplicationActivationManager, ShellExecuteW, AO_NONE};
use windows::Win32::UI::WindowsAndMessaging::{AllowSetForegroundWindow, ASFW_ANY, SW_SHOWNORMAL};

#[derive(Clone)]
pub enum Do {
    /// Pressed in order, released in reverse.
    Keys(Vec<u16>),
    /// Opened like a double-click or Win+R: program, file, folder or URL.
    Launch { target: String, args: String },
}

#[derive(Clone)]
pub struct Action {
    pub desc: ActionDesc,
    pub run: Do,
}

const DEFAULT_DECK: &str = r#"# Phone Deck buttons. Edit, then reconnect the phone (or restart the agent).
# Only the actions below (plus built-in media and volume) can be triggered from the phone.
#
# hotkey: keys joined with "+": ctrl, shift, alt, win, a-z, 0-9, f1-f24, esc, enter, tab, space,
#         backspace, del, ins, home, end, pgup, pgdn, up, down, left, right, prtsc,
#         mute, volup, voldown, playpause, next, prev, stop
# launch: program, file, folder or URL, opened like a double-click; args: optional

[[button]]
label = "Menedżer zadań"
hotkey = "ctrl+shift+esc"

[[button]]
label = "Zrzut ekranu"
hotkey = "win+shift+s"

[[button]]
label = "Kalkulator"
launch = "calc.exe"

[[button]]
label = "Pobrane"
launch = "shell:Downloads"
"#;

#[derive(Deserialize)]
struct DeckFile {
    #[serde(default)]
    button: Vec<ButtonCfg>,
}

#[derive(Deserialize)]
struct ButtonCfg {
    label: String,
    hotkey: Option<String>,
    launch: Option<String>,
    #[serde(default)]
    args: String,
}

pub fn deck_path() -> Option<PathBuf> {
    Some(crate::logging::app_dir()?.join("deck.toml"))
}

/// Built-ins plus deck.toml (created with examples if missing). Read on every
/// phone connection, so edits apply on the next connect. Problems are logged
/// and the bad entries skipped; the built-ins always work.
pub fn load() -> Vec<Action> {
    let mut list = Vec::new();
    let mut add = |label: &str, kind: ActionKind, run: Do| {
        let id = list.len() as u16;
        list.push(Action { desc: ActionDesc { id, label: label.into(), kind }, run });
    };
    add("⏮ Poprzedni", ActionKind::Media, Do::Keys(vec![VK_MEDIA_PREV]));
    add("⏯ Play/Pauza", ActionKind::Media, Do::Keys(vec![VK_MEDIA_PLAY_PAUSE]));
    add("⏭ Następny", ActionKind::Media, Do::Keys(vec![VK_MEDIA_NEXT]));
    add("⏹ Stop", ActionKind::Media, Do::Keys(vec![VK_MEDIA_STOP]));
    add("🔉 Ciszej", ActionKind::Volume, Do::Keys(vec![VK_VOLUME_DOWN]));
    add("🔊 Głośniej", ActionKind::Volume, Do::Keys(vec![VK_VOLUME_UP]));
    add("🔇 Wycisz", ActionKind::Volume, Do::Keys(vec![VK_VOLUME_MUTE]));

    let Some(path) = deck_path() else { return list };
    if !path.exists() {
        if let Some(dir) = path.parent() {
            let _ = std::fs::create_dir_all(dir);
        }
        if std::fs::write(&path, DEFAULT_DECK).is_ok() {
            log!("deck: created {} with examples", path.display());
        }
    }
    let text = match std::fs::read_to_string(&path) {
        Ok(t) => t,
        Err(e) => {
            log!("deck: cannot read {}: {e}", path.display());
            return list;
        }
    };
    let file: DeckFile = match toml::from_str(&text) {
        Ok(f) => f,
        Err(e) => {
            log!("deck: {} is not valid TOML, only built-in buttons are shown: {e}", path.display());
            return list;
        }
    };
    for b in file.button {
        match (b.hotkey, b.launch) {
            (Some(h), None) => match parse_hotkey(&h) {
                Ok(keys) => add(&b.label, ActionKind::Hotkey, Do::Keys(keys)),
                Err(e) => log!("deck: button '{}': {e}", b.label),
            },
            (None, Some(target)) => add(&b.label, ActionKind::Launch, Do::Launch { target, args: b.args }),
            _ => log!("deck: button '{}' needs exactly one of `hotkey` or `launch`", b.label),
        }
    }
    list
}

/// Runs an action. Launch may take a moment, so call it off the reader thread.
pub fn run(a: &Action) -> Result<(), String> {
    match &a.run {
        Do::Keys(keys) => send_keys(keys),
        Do::Launch { target, args } => launch(target, args),
    }
}

fn send_keys(keys: &[u16]) -> Result<(), String> {
    let key = |vk: u16, up: bool| {
        let mut flags = if up { KEYEVENTF_KEYUP } else { KEYBD_EVENT_FLAGS(0) };
        if is_extended(vk) {
            flags |= KEYEVENTF_EXTENDEDKEY;
        }
        INPUT {
            r#type: INPUT_KEYBOARD,
            Anonymous: INPUT_0 {
                ki: KEYBDINPUT { wVk: VIRTUAL_KEY(vk), wScan: 0, dwFlags: flags, time: 0, dwExtraInfo: 0 },
            },
        }
    };
    let inputs: Vec<INPUT> = keys
        .iter()
        .map(|&k| key(k, false))
        .chain(keys.iter().rev().map(|&k| key(k, true)))
        .collect();
    let sent = unsafe { SendInput(&inputs, std::mem::size_of::<INPUT>() as i32) };
    if sent as usize == inputs.len() {
        Ok(())
    } else {
        // UIPI: a non-elevated process cannot send input to an elevated window.
        Err("Windows zablokował klawisze (okno uruchomione jako administrator na wierzchu?)".into())
    }
}

/// Brings up the app with this AppUserModelID, like clicking it in the Start menu.
/// Packaged apps go through the activation manager, which also brings them to
/// the front; desktop apps through their Start-menu entry. Call it on a thread
/// of its own (it initialises COM as single-threaded).
pub(crate) fn open_app(aumid: &str) -> Result<(), String> {
    unsafe {
        let _ = CoInitializeEx(None, COINIT_APARTMENTTHREADED | COINIT_DISABLE_OLE1DDE);
        // Let whatever starts take the foreground (only works while we may hand it on).
        let _ = AllowSetForegroundWindow(ASFW_ANY);
        let manager: windows::core::Result<IApplicationActivationManager> =
            CoCreateInstance(&ApplicationActivationManager, None, CLSCTX_LOCAL_SERVER);
        if let Ok(m) = manager {
            if m.ActivateApplication(&HSTRING::from(aumid), PCWSTR::null(), AO_NONE).is_ok() {
                return Ok(());
            }
        }
    }
    launch(&format!("shell:AppsFolder\\{aumid}"), "")
}

/// ShellExecute "open": program, file, folder, shell: location or URL. Call it
/// on a thread of its own (it initialises COM as single-threaded).
pub(crate) fn launch(target: &str, args: &str) -> Result<(), String> {
    unsafe {
        // ShellExecute may use COM (shell: folders, file associations).
        let _ = CoInitializeEx(None, COINIT_APARTMENTTHREADED | COINIT_DISABLE_OLE1DDE);
        let file = HSTRING::from(target);
        let params = HSTRING::from(args);
        let r = ShellExecuteW(
            None,
            w!("open"),
            &file,
            if args.is_empty() { PCWSTR::null() } else { PCWSTR(params.as_ptr()) },
            PCWSTR::null(),
            SW_SHOWNORMAL,
        );
        // Values above 32 mean success.
        if r.0 as isize > 32 {
            Ok(())
        } else {
            Err(format!("nie można uruchomić '{target}' (kod {})", r.0 as isize))
        }
    }
}

const VK_VOLUME_MUTE: u16 = 0xAD;
const VK_VOLUME_DOWN: u16 = 0xAE;
const VK_VOLUME_UP: u16 = 0xAF;
const VK_MEDIA_NEXT: u16 = 0xB0;
const VK_MEDIA_PREV: u16 = 0xB1;
const VK_MEDIA_STOP: u16 = 0xB2;
const VK_MEDIA_PLAY_PAUSE: u16 = 0xB3;

/// Navigation keys must be sent as extended, or Windows treats them as numpad keys.
fn is_extended(vk: u16) -> bool {
    matches!(vk, 0x21..=0x28 | 0x2D | 0x2E | 0x5B | 0x5C | 0xA3 | 0xA5 | 0xAD..=0xB3)
}

pub fn parse_hotkey(spec: &str) -> Result<Vec<u16>, String> {
    let keys: Vec<u16> = spec
        .split('+')
        .map(|p| {
            let name = p.trim().to_ascii_lowercase();
            vk_by_name(&name).ok_or_else(|| format!("unknown key '{}' in hotkey '{spec}'", p.trim()))
        })
        .collect::<Result<_, _>>()?;
    if keys.is_empty() {
        return Err("empty hotkey".into());
    }
    Ok(keys)
}

fn vk_by_name(name: &str) -> Option<u16> {
    Some(match name {
        "ctrl" | "control" => 0x11,
        "shift" => 0x10,
        "alt" => 0x12,
        "win" | "super" => 0x5B,
        "esc" | "escape" => 0x1B,
        "enter" | "return" => 0x0D,
        "tab" => 0x09,
        "space" => 0x20,
        "backspace" => 0x08,
        "del" | "delete" => 0x2E,
        "ins" | "insert" => 0x2D,
        "home" => 0x24,
        "end" => 0x23,
        "pgup" | "pageup" => 0x21,
        "pgdn" | "pagedown" => 0x22,
        "left" => 0x25,
        "up" => 0x26,
        "right" => 0x27,
        "down" => 0x28,
        "prtsc" | "printscreen" => 0x2C,
        "pause" => 0x13,
        "capslock" => 0x14,
        "numlock" => 0x90,
        "scrolllock" => 0x91,
        "mute" => VK_VOLUME_MUTE,
        "voldown" => VK_VOLUME_DOWN,
        "volup" => VK_VOLUME_UP,
        "next" => VK_MEDIA_NEXT,
        "prev" => VK_MEDIA_PREV,
        "stop" => VK_MEDIA_STOP,
        "playpause" => VK_MEDIA_PLAY_PAUSE,
        _ => {
            let b = name.as_bytes();
            match b {
                [c @ b'a'..=b'z'] => (c - b'a' + b'A') as u16,
                [c @ b'0'..=b'9'] => *c as u16,
                [b'f', rest @ ..] => {
                    let n: u16 = std::str::from_utf8(rest).ok()?.parse().ok()?;
                    if (1..=24).contains(&n) {
                        0x70 + n - 1
                    } else {
                        return None;
                    }
                }
                _ => return None,
            }
        }
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn hotkeys_parse() {
        assert_eq!(parse_hotkey("ctrl+shift+esc").unwrap(), vec![0x11, 0x10, 0x1B]);
        assert_eq!(parse_hotkey("Win + Shift + S").unwrap(), vec![0x5B, 0x10, 0x53]);
        assert_eq!(parse_hotkey("alt+f4").unwrap(), vec![0x12, 0x73]);
        assert_eq!(parse_hotkey("f24").unwrap(), vec![0x87]);
        assert_eq!(parse_hotkey("ctrl+1").unwrap(), vec![0x11, 0x31]);
        assert!(parse_hotkey("ctrl+f25").is_err());
        assert!(parse_hotkey("ctrl+banana").is_err());
    }

    #[test]
    fn default_deck_is_valid() {
        let file: DeckFile = toml::from_str(DEFAULT_DECK).unwrap();
        assert_eq!(file.button.len(), 4);
        for b in file.button {
            if let Some(h) = b.hotkey {
                parse_hotkey(&h).unwrap();
            }
        }
    }
}
