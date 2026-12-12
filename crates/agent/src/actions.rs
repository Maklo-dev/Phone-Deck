//! Deck buttons. Every action is defined on the PC: built-in media/volume keys
//! plus `%LOCALAPPDATA%\PhoneDeck\deck.toml`. The phone only gets the list and
//! can press a button by id. It can never send keys or commands of its own:
//! any app on the phone can reach the forwarded port, and free-form hotkeys
//! (Win+R, type, Enter) would be remote code execution.

use deck_proto::{ActionDesc, ActionKind};
use serde::Deserialize;
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};
use windows::core::{w, HSTRING, PCWSTR};
use windows::Win32::Foundation::{CloseHandle, GetLastError, ERROR_NOT_ALL_ASSIGNED, HANDLE, LUID};
use windows::Win32::Security::{
    AdjustTokenPrivileges, LookupPrivilegeValueW, LUID_AND_ATTRIBUTES, SE_PRIVILEGE_ENABLED, SE_SHUTDOWN_NAME,
    TOKEN_ADJUST_PRIVILEGES, TOKEN_PRIVILEGES, TOKEN_QUERY,
};
use windows::Win32::System::Com::{
    CoCreateInstance, CoInitializeEx, CLSCTX_LOCAL_SERVER, COINIT_APARTMENTTHREADED, COINIT_DISABLE_OLE1DDE,
};
use windows::Win32::System::Power::SetSuspendState;
use windows::Win32::System::Shutdown::{
    ExitWindowsEx, LockWorkStation, EWX_FORCEIFHUNG, EWX_POWEROFF, EWX_REBOOT, SHTDN_REASON_FLAG_PLANNED,
    SHTDN_REASON_MAJOR_OTHER, SHTDN_REASON_MINOR_OTHER,
};
use windows::Win32::System::Threading::{GetCurrentProcess, OpenProcessToken};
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
    /// Lock, sleep, restart or shut down the PC (built-in only).
    Power(Power),
    /// Mute or unmute the default microphone (built-in; its state is shown live, see mic.rs).
    MicToggle,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Power {
    Lock,
    Sleep,
    Restart,
    Shutdown,
}

/// `--power-dry-run`: power buttons only log what they would do (for testing from the phone).
static POWER_DRY_RUN: AtomicBool = AtomicBool::new(false);

pub fn set_power_dry_run(on: bool) {
    POWER_DRY_RUN.store(on, Ordering::Relaxed);
}

#[derive(Clone)]
pub struct Action {
    pub desc: ActionDesc,
    pub run: Do,
}

const DEFAULT_DECK: &str = r#"# Phone Deck buttons. Edit, then reconnect the phone (or restart the agent).
# Only the actions below (plus built-in media, volume, microphone and power) can be triggered from the phone.
#
# hotkey: keys joined with "+": ctrl, shift, alt, win, a-z, 0-9, f1-f24, esc, enter, tab, space,
#         backspace, del, ins, home, end, pgup, pgdn, up, down, left, right, prtsc,
#         mute, volup, voldown, playpause, next, prev, stop
# launch: program, file, folder or URL, opened like a double-click; args: optional
# confirm = true: the phone asks for a second tap before pressing it
#
# Built-in power buttons (lock, sleep, restart, shut down); to hide them, uncomment:
# power_buttons = false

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
    #[serde(default = "yes")]
    power_buttons: bool,
    #[serde(default)]
    button: Vec<ButtonCfg>,
}

fn yes() -> bool {
    true
}

#[derive(Deserialize)]
struct ButtonCfg {
    label: String,
    hotkey: Option<String>,
    launch: Option<String>,
    #[serde(default)]
    args: String,
    #[serde(default)]
    confirm: bool,
}

pub fn deck_path() -> Option<PathBuf> {
    Some(crate::logging::app_dir()?.join("deck.toml"))
}

/// Built-ins plus deck.toml (created with examples if missing). Read on every
/// phone connection, so edits apply on the next connect. Problems are logged
/// and the bad entries skipped; the built-ins always work.
pub fn load() -> Vec<Action> {
    let mut list = Vec::new();
    let mut add = |label: &str, kind: ActionKind, confirm: bool, run: Do| {
        let id = list.len() as u16;
        list.push(Action { desc: ActionDesc { id, label: label.into(), kind, confirm }, run });
    };
    add("⏮ Poprzedni", ActionKind::Media, false, Do::Keys(vec![VK_MEDIA_PREV]));
    add("⏯ Play/Pauza", ActionKind::Media, false, Do::Keys(vec![VK_MEDIA_PLAY_PAUSE]));
    add("⏭ Następny", ActionKind::Media, false, Do::Keys(vec![VK_MEDIA_NEXT]));
    add("⏹ Stop", ActionKind::Media, false, Do::Keys(vec![VK_MEDIA_STOP]));
    add("🔉 Ciszej", ActionKind::Volume, false, Do::Keys(vec![VK_VOLUME_DOWN]));
    add("🔊 Głośniej", ActionKind::Volume, false, Do::Keys(vec![VK_VOLUME_UP]));
    add("🔇 Wycisz", ActionKind::Volume, false, Do::Keys(vec![VK_VOLUME_MUTE]));
    add("🎤 Mikrofon", ActionKind::Volume, false, Do::MicToggle);

    let file = read_deck_file();
    if let Some(f) = &file {
        for b in &f.button {
            match (&b.hotkey, &b.launch) {
                (Some(h), None) => match parse_hotkey(h) {
                    Ok(keys) => add(&b.label, ActionKind::Hotkey, b.confirm, Do::Keys(keys)),
                    Err(e) => log!("deck: button '{}': {e}", b.label),
                },
                (None, Some(target)) => add(
                    &b.label,
                    ActionKind::Launch,
                    b.confirm,
                    Do::Launch { target: target.clone(), args: b.args.clone() },
                ),
                _ => log!("deck: button '{}' needs exactly one of `hotkey` or `launch`", b.label),
            }
        }
    }
    // Last, so ids of the other buttons do not move when they are hidden. Locking is
    // harmless and quick to undo; the rest end what is running, so the phone asks first.
    if file.as_ref().is_none_or(|f| f.power_buttons) {
        add("Zablokuj", ActionKind::Power, false, Do::Power(Power::Lock));
        add("Uśpij", ActionKind::Power, true, Do::Power(Power::Sleep));
        add("Uruchom ponownie", ActionKind::Power, true, Do::Power(Power::Restart));
        add("Wyłącz", ActionKind::Power, true, Do::Power(Power::Shutdown));
    }
    list
}

/// deck.toml, created with examples if missing. None (logged) when unreadable or invalid.
fn read_deck_file() -> Option<DeckFile> {
    let path = deck_path()?;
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
            return None;
        }
    };
    match toml::from_str(&text) {
        Ok(f) => Some(f),
        Err(e) => {
            log!("deck: {} is not valid TOML, only built-in buttons are shown: {e}", path.display());
            None
        }
    }
}

/// Runs a key or launch action. Launch may take a moment, so call it off the
/// reader thread. Power actions go through [`power_prepare`] and [`power`].
pub fn run(a: &Action) -> Result<(), String> {
    match &a.run {
        Do::Keys(keys) => send_keys(keys),
        Do::Launch { target, args } => launch(target, args),
        Do::Power(p) => power(*p),
        // The new state reaches the phone through mic::watch, like a change made on the PC.
        Do::MicToggle => crate::mic::toggle().map(|_| ()),
    }
}

/// Id of the microphone button, whose state is watched for the phone.
pub fn mic_button(list: &[Action]) -> Option<u16> {
    list.iter().find(|a| matches!(a.run, Do::MicToggle)).map(|a| a.desc.id)
}

/// Checks that `p` can be done (sleep, restart and shutdown need SeShutdownPrivilege)
/// before the phone is told it worked: once the PC goes down, nothing more gets sent.
/// Runs in a dry run too: enabling the privilege does nothing by itself.
pub fn power_prepare(p: Power) -> Result<(), String> {
    if p == Power::Lock {
        return Ok(());
    }
    enable_shutdown_privilege()
}

/// Does it. Sleep returns only after the PC wakes up again; restart and shutdown
/// return at once while Windows closes the apps (ones with unsaved work can still
/// stop it, apps that hang are closed).
pub fn power(p: Power) -> Result<(), String> {
    if POWER_DRY_RUN.load(Ordering::Relaxed) {
        log!("power: {p:?} (--power-dry-run: not done)");
        return Ok(());
    }
    let reason = SHTDN_REASON_MAJOR_OTHER | SHTDN_REASON_MINOR_OTHER | SHTDN_REASON_FLAG_PLANNED;
    unsafe {
        match p {
            Power::Lock => LockWorkStation().map_err(|e| format!("nie można zablokować: {e}")),
            Power::Sleep => {
                // Wake events stay enabled, or Wake-on-LAN from the phone could not wake it.
                if SetSuspendState(false, false, false) {
                    Ok(())
                } else {
                    Err(format!("nie można uśpić: {:?}", GetLastError()))
                }
            }
            Power::Restart => ExitWindowsEx(EWX_REBOOT | EWX_FORCEIFHUNG, reason)
                .map_err(|e| format!("nie można uruchomić ponownie: {e}")),
            Power::Shutdown => ExitWindowsEx(EWX_POWEROFF | EWX_FORCEIFHUNG, reason)
                .map_err(|e| format!("nie można wyłączyć: {e}")),
        }
    }
}

/// Every interactive user holds SeShutdownPrivilege, but processes start with it disabled.
fn enable_shutdown_privilege() -> Result<(), String> {
    unsafe {
        let mut token = HANDLE::default();
        OpenProcessToken(GetCurrentProcess(), TOKEN_ADJUST_PRIVILEGES | TOKEN_QUERY, &mut token)
            .map_err(|e| format!("brak dostępu do uprawnień: {e}"))?;
        let mut luid = LUID::default();
        let mut result = LookupPrivilegeValueW(PCWSTR::null(), SE_SHUTDOWN_NAME, &mut luid)
            .map_err(|e| format!("brak uprawnienia do wyłączania: {e}"));
        if result.is_ok() {
            let tp = TOKEN_PRIVILEGES {
                PrivilegeCount: 1,
                Privileges: [LUID_AND_ATTRIBUTES { Luid: luid, Attributes: SE_PRIVILEGE_ENABLED }],
            };
            result = AdjustTokenPrivileges(token, false, Some(&tp), 0, None, None)
                .map_err(|e| format!("nie można włączyć uprawnienia do wyłączania: {e}"));
            // It "succeeds" without the privilege too: only the last error tells.
            if result.is_ok() && GetLastError() == ERROR_NOT_ALL_ASSIGNED {
                result = Err("to konto nie może wyłączać tego komputera".into());
            }
        }
        let _ = CloseHandle(token);
        result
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
        assert!(file.power_buttons, "power buttons are on unless deck.toml says otherwise");
        for b in file.button {
            assert!(!b.confirm);
            if let Some(h) = b.hotkey {
                parse_hotkey(&h).unwrap();
            }
        }
    }

    #[test]
    fn deck_options_parse() {
        let file: DeckFile = toml::from_str(
            "power_buttons = false\n[[button]]\nlabel = \"Zamknij grę\"\nlaunch = \"taskkill\"\nconfirm = true\n",
        )
        .unwrap();
        assert!(!file.power_buttons);
        assert!(file.button[0].confirm);
    }
}
