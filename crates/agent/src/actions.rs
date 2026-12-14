//! Deck buttons. Every action is defined on the PC: built-in media/volume keys
//! plus `%LOCALAPPDATA%\PhoneDeck\deck.toml`. The phone only gets the list and
//! can press a button by id. It can never send keys or commands of its own:
//! any app on the phone can reach the forwarded port, and free-form hotkeys
//! (Win+R, type, Enter) would be remote code execution.

use deck_proto::{ActionDesc, ActionKind, SectionDesc};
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
use windows::Win32::System::Environment::ExpandEnvironmentStringsW;
use windows::Win32::System::Power::SetSuspendState;
use windows::Win32::System::Shutdown::{
    ExitWindowsEx, LockWorkStation, EWX_FORCEIFHUNG, EWX_POWEROFF, EWX_REBOOT, SHTDN_REASON_FLAG_PLANNED,
    SHTDN_REASON_MAJOR_OTHER, SHTDN_REASON_MINOR_OTHER,
};
use windows::Win32::System::Threading::{GetCurrentProcess, OpenProcessToken};
use windows::Win32::UI::Input::KeyboardAndMouse::{
    MapVirtualKeyW, SendInput, INPUT, INPUT_0, INPUT_KEYBOARD, KEYBDINPUT, KEYBD_EVENT_FLAGS, KEYEVENTF_EXTENDEDKEY,
    KEYEVENTF_KEYUP, MAPVK_VK_TO_VSC, VIRTUAL_KEY,
};
use windows::Win32::UI::Shell::{ApplicationActivationManager, IApplicationActivationManager, ShellExecuteW, AO_NONE};
use windows::Win32::UI::WindowsAndMessaging::{AllowSetForegroundWindow, ASFW_ANY, SW_SHOWNORMAL};

#[derive(Clone)]
pub enum Do {
    /// Pressed in order, released in reverse, in whatever window is in front.
    Keys(Vec<u16>),
    /// An app's own shortcut: its window is brought to the front first (see focus.rs).
    FocusKeys { name: String, apps: Vec<String>, keys: Vec<u16> },
    /// Opened like a double-click or Win+R: program, file, folder or URL.
    Launch { target: String, args: String },
    /// A command for one app's media session (Spotify), or the current one when `apps` is empty.
    Media { cmd: MediaCmd, apps: Vec<String> },
    /// One app's slider in the Windows volume mixer.
    AppVolume { apps: Vec<String>, step: VolStep },
    /// OBS Studio through obs-websocket (see obs.rs).
    Obs(crate::obs::ObsCmd),
    /// A DaVinci Resolve command and the keys Resolve has for it (see resolve.rs): Resolve
    /// is brought to the front first, when the button is in a tab with `app`.
    Resolve { command: String, name: String, apps: Vec<String>, keys: Vec<u16> },
    /// Lock, sleep, restart or shut down the PC (built-in only).
    Power(Power),
    /// Mute or unmute the default microphone (built-in; its state is shown live, see mic.rs).
    MicToggle,
    /// A button that cannot work here; pressing it tells why.
    Fail(String),
}

/// DaVinci Resolve's keys, read once per deck load, and only if a button asks.
type ResolveKeys = std::cell::OnceCell<crate::resolve::Keymap>;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum MediaCmd {
    PlayPause,
    Next,
    Prev,
    Stop,
    Shuffle,
    Repeat,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum VolStep {
    Up,
    Down,
    Mute,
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
    /// Index into [`Deck::sections`]; None for the power buttons, which have a row of their own.
    pub section: Option<u16>,
}

/// A tab of buttons on the phone: "Ogólne" first, then one per app.
pub struct Section {
    pub name: String,
    /// Process names, lowercase, without .exe: the tab opens when one of them is in front.
    pub apps: Vec<String>,
}

pub struct Deck {
    pub actions: Vec<Action>,
    pub sections: Vec<Section>,
    /// deck.toml's `[obs]`: only for an OBS whose config is not where OBS keeps it.
    pub obs: crate::obs::ObsConfig,
}

impl Deck {
    /// The sections as the phone gets them: each with its buttons, in order.
    pub fn section_descs(&self) -> Vec<SectionDesc> {
        (0..self.sections.len())
            .map(|i| SectionDesc {
                name: self.sections[i].name.clone(),
                buttons: self.actions.iter().filter(|a| a.section == Some(i as u16)).map(|a| a.desc.id).collect(),
            })
            .collect()
    }

    /// The apps of each section, for following the app in front (focus::watch).
    pub fn section_apps(&self) -> Vec<Vec<String>> {
        self.sections.iter().map(|s| s.apps.clone()).collect()
    }

    /// The buttons that open a page of DaVinci Resolve, with that page: resolve::watch lights them.
    pub fn resolve_pages(&self) -> Vec<(u16, &'static str)> {
        self.actions
            .iter()
            .filter_map(|a| match &a.run {
                Do::Resolve { command, .. } => Some((a.desc.id, crate::resolve::page_of(command)?)),
                _ => None,
            })
            .collect()
    }

    /// The OBS buttons, whose state obs::watch keeps up to date.
    pub fn obs_buttons(&self) -> Vec<(u16, crate::obs::ObsCmd)> {
        self.actions
            .iter()
            .filter_map(|a| match &a.run {
                Do::Obs(cmd) => Some((a.desc.id, cmd.clone())),
                _ => None,
            })
            .collect()
    }

    fn add(&mut self, label: &str, kind: ActionKind, confirm: bool, run: Do, section: Option<u16>) {
        let id = self.actions.len() as u16;
        self.actions.push(Action { desc: ActionDesc { id, label: label.into(), kind, confirm }, run, section });
    }

    /// A section with its valid buttons; one without any is left out (and logged).
    fn add_section(&mut self, s: &SectionCfg, resolve: &ResolveKeys) {
        let apps = app_names(&s.app);
        let mut buttons = Vec::new();
        for b in &s.button {
            match button_action(b, &s.name, &apps, resolve) {
                Ok(x) => buttons.push((b, x)),
                Err(e) => log!("deck: section '{}', button '{}': {e}", s.name, b.label),
            }
        }
        if buttons.is_empty() {
            log!("deck: section '{}' has no usable button, left out", s.name);
            return;
        }
        let index = self.sections.len() as u16;
        self.sections.push(Section { name: s.name.clone(), apps });
        for (b, (kind, run)) in buttons {
            self.add(&b.label, kind, b.confirm, run, Some(index));
        }
    }
}

/// Sections for popular apps: Discord, the browser, Steam, OBS, DaVinci Resolve, Spotify, Windows.
const PRESETS: &str = include_str!("sections.toml");

const DEFAULT_DECK: &str = r#"# Phone Deck buttons. Edit, then reconnect the phone (or restart the agent).
# Only the actions below (plus built-in media, volume, microphone and power) can be triggered from the phone.
#
# hotkey: keys joined with "+": ctrl, shift, alt, win, a-z, 0-9, f1-f24, esc, enter, tab, space,
#         backspace, del, ins, home, end, pgup, pgdn, up, down, left, right, prtsc,
#         period, comma, minus, plus, slash, backslash, semicolon, quote, backtick, lbracket,
#         rbracket, mute, volup, voldown, playpause, next, prev, stop
# launch: program, file, folder or URL, opened like a double-click (%VARIABLES% work); args: optional
# confirm = true: the phone asks for a second tap before pressing it
#
# The buttons below go to the "Ogólne" tab. Built-in tabs for apps (Discord, Przeglądarka, Steam,
# OBS, DaVinci, Spotify, Windows) come with the agent; to hide some of them, uncomment:
# hide = ["obs", "davinci"]
# Built-in power buttons (lock, sleep, restart, shut down); to hide them, uncomment:
# power_buttons = false
#
# A tab of your own: buttons in [[section.button]] tables under it. `app` makes the tab open
# when that program is in front; `focus = true` on a hotkey brings that program to the front
# first. `media` (playpause, next, prev, stop, shuffle, repeat) and `volume` (up, down, mute)
# act on the app without bringing it up. `obs` (record, pause, stream, replaybuffer, replay,
# virtualcam, mic, "mute NAME" for any of OBS's sources, scene N, audio N) talks to OBS through
# its WebSocket server. `resolve` names a DaVinci Resolve command (e.g. "editBladeRazor") and
# presses the keys Resolve itself has for it, a custom keyboard preset too. Example:
#
# [[section]]
# name = "VS Code"
# app = ["Code"]
# [[section.button]]
# label = "Polecenia"
# hotkey = "ctrl+shift+p"
# focus = true

# OBS buttons need OBS's WebSocket server on (OBS: Narzędzia > Ustawienia serwera WebSocket).
# The agent reads its port and password from OBS's settings; only for an OBS that keeps them
# elsewhere (a portable one), uncomment and fill in:
# [obs]
# port = 4455
# password = "..."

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
    /// Built-in sections not to show, by id ("obs", "davinci"...).
    #[serde(default)]
    hide: Vec<String>,
    #[serde(default)]
    button: Vec<ButtonCfg>,
    #[serde(default)]
    section: Vec<SectionCfg>,
    obs: Option<ObsCfg>,
}

#[derive(Deserialize)]
struct ObsCfg {
    port: Option<u16>,
    password: Option<String>,
}

fn yes() -> bool {
    true
}

#[derive(Deserialize)]
struct SectionCfg {
    /// Built-in sections only: the name `hide` uses.
    #[serde(default)]
    id: String,
    name: String,
    #[serde(default)]
    app: Vec<String>,
    #[serde(default)]
    button: Vec<ButtonCfg>,
}

#[derive(Deserialize)]
struct ButtonCfg {
    label: String,
    hotkey: Option<String>,
    launch: Option<String>,
    media: Option<String>,
    volume: Option<String>,
    obs: Option<String>,
    /// A DaVinci Resolve command ("editBladeRazor"): the keys come from Resolve's own settings.
    resolve: Option<String>,
    #[serde(default)]
    args: String,
    #[serde(default)]
    confirm: bool,
    /// For a hotkey: bring the section's app to the front first.
    #[serde(default)]
    focus: bool,
}

/// "Discord.exe" -> "discord": how processes are matched (focus::process_stem).
fn app_names(app: &[String]) -> Vec<String> {
    app.iter().map(|a| a.to_lowercase().trim_end_matches(".exe").to_string()).collect()
}

/// What a button from a file does, for a section named `name` with `apps`.
fn button_action(b: &ButtonCfg, name: &str, apps: &[String], resolve: &ResolveKeys) -> Result<(ActionKind, Do), String> {
    let given = [
        b.hotkey.is_some(),
        b.launch.is_some(),
        b.media.is_some(),
        b.volume.is_some(),
        b.obs.is_some(),
        b.resolve.is_some(),
    ];
    if given.iter().filter(|g| **g).count() != 1 {
        return Err("needs exactly one of `hotkey`, `launch`, `media`, `volume`, `obs` or `resolve`".into());
    }
    if let Some(command) = &b.resolve {
        let keymap = resolve.get_or_init(|| {
            let keymap = crate::resolve::Keymap::load();
            log!("resolve: keys from {}", keymap.source);
            keymap
        });
        // Resolve's shortcuts work only in its own window: always brought to the front first.
        let run = match keymap.keys(command) {
            Some(keys) => {
                Do::Resolve { command: command.clone(), name: name.into(), apps: apps.to_vec(), keys: keys.to_vec() }
            }
            None => {
                log!("deck: button '{}': Resolve has no shortcut for {command}", b.label);
                Do::Fail(format!(
                    "DaVinci Resolve nie ma skrótu do tego ({command}): ustaw go w Resolve, DaVinci Resolve > Klawiatura"
                ))
            }
        };
        return Ok((ActionKind::Hotkey, run));
    }
    if let Some(h) = &b.hotkey {
        let keys = parse_hotkey(h)?;
        let run = if b.focus && !apps.is_empty() {
            Do::FocusKeys { name: name.into(), apps: apps.to_vec(), keys }
        } else {
            Do::Keys(keys)
        };
        return Ok((ActionKind::Hotkey, run));
    }
    if let Some(target) = &b.launch {
        return Ok((ActionKind::Launch, Do::Launch { target: target.clone(), args: b.args.clone() }));
    }
    if let Some(m) = &b.media {
        let cmd = match m.to_ascii_lowercase().as_str() {
            "playpause" | "play" | "pause" => MediaCmd::PlayPause,
            "next" => MediaCmd::Next,
            "prev" | "previous" => MediaCmd::Prev,
            "stop" => MediaCmd::Stop,
            "shuffle" => MediaCmd::Shuffle,
            "repeat" => MediaCmd::Repeat,
            other => return Err(format!("unknown media command '{other}'")),
        };
        return Ok((ActionKind::Media, Do::Media { cmd, apps: apps.to_vec() }));
    }
    if let Some(v) = &b.volume {
        if apps.is_empty() {
            return Err("`volume` needs a section with `app`".into());
        }
        let step = match v.to_ascii_lowercase().as_str() {
            "up" => VolStep::Up,
            "down" => VolStep::Down,
            "mute" => VolStep::Mute,
            other => return Err(format!("unknown volume step '{other}' (up, down, mute)")),
        };
        return Ok((ActionKind::Volume, Do::AppVolume { apps: apps.to_vec(), step }));
    }
    let cmd = crate::obs::parse_cmd(b.obs.as_deref().unwrap_or_default())?;
    Ok((ActionKind::Hotkey, Do::Obs(cmd)))
}

pub fn deck_path() -> Option<PathBuf> {
    Some(crate::logging::app_dir()?.join("deck.toml"))
}

/// Built-ins, deck.toml (created with examples if missing) and the built-in app
/// sections. Read on every phone connection, so edits apply on the next connect.
/// Problems are logged and the bad entries skipped; the built-ins always work.
pub fn load() -> Deck {
    let mut deck = Deck {
        actions: Vec::new(),
        sections: vec![Section { name: "Ogólne".into(), apps: Vec::new() }],
        obs: Default::default(),
    };
    let general = Some(0);
    deck.add("⏮ Poprzedni", ActionKind::Media, false, Do::Keys(vec![VK_MEDIA_PREV]), general);
    deck.add("⏯ Play/Pauza", ActionKind::Media, false, Do::Keys(vec![VK_MEDIA_PLAY_PAUSE]), general);
    deck.add("⏭ Następny", ActionKind::Media, false, Do::Keys(vec![VK_MEDIA_NEXT]), general);
    deck.add("⏹ Stop", ActionKind::Media, false, Do::Keys(vec![VK_MEDIA_STOP]), general);
    deck.add("🔉 Ciszej", ActionKind::Volume, false, Do::Keys(vec![VK_VOLUME_DOWN]), general);
    deck.add("🔊 Głośniej", ActionKind::Volume, false, Do::Keys(vec![VK_VOLUME_UP]), general);
    deck.add("🔇 Wycisz", ActionKind::Volume, false, Do::Keys(vec![VK_VOLUME_MUTE]), general);
    deck.add("🎤 Mikrofon", ActionKind::Volume, false, Do::MicToggle, general);

    let file = read_deck_file();
    if let Some(o) = file.as_ref().and_then(|f| f.obs.as_ref()) {
        deck.obs = crate::obs::ObsConfig { port: o.port, password: o.password.clone() };
    }
    let resolve = ResolveKeys::new();
    if let Some(f) = &file {
        for b in &f.button {
            match button_action(b, "Ogólne", &[], &resolve) {
                Ok((kind, run)) => deck.add(&b.label, kind, b.confirm, run, general),
                Err(e) => log!("deck: button '{}': {e}", b.label),
            }
        }
    }
    // The built-in app sections, minus hidden ones, then the user's own.
    let hide = file.as_ref().map(|f| f.hide.clone()).unwrap_or_default();
    match toml::from_str::<DeckFile>(PRESETS) {
        Ok(presets) => {
            for s in presets.section.iter().filter(|s| !hide.iter().any(|h| h.eq_ignore_ascii_case(&s.id))) {
                deck.add_section(s, &resolve);
            }
        }
        Err(e) => log!("deck: built-in sections are broken: {e}"),
    }
    if let Some(f) = &file {
        for s in &f.section {
            deck.add_section(s, &resolve);
        }
    }
    // Last, so ids of the other buttons do not move when they are hidden. Locking is
    // harmless and quick to undo; the rest end what is running, so the phone asks first.
    if file.as_ref().is_none_or(|f| f.power_buttons) {
        deck.add("Zablokuj", ActionKind::Power, false, Do::Power(Power::Lock), None);
        deck.add("Uśpij", ActionKind::Power, true, Do::Power(Power::Sleep), None);
        deck.add("Uruchom ponownie", ActionKind::Power, true, Do::Power(Power::Restart), None);
        deck.add("Wyłącz", ActionKind::Power, true, Do::Power(Power::Shutdown), None);
    }
    deck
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
        Do::FocusKeys { name, apps, keys } => {
            crate::focus::bring_to_front(name, apps)?;
            send_keys(keys)
        }
        Do::Launch { target, args } => launch(&expand_env(target), &expand_env(args)),
        Do::Media { cmd, apps } => crate::media::command(*cmd, apps),
        Do::AppVolume { apps, step } => crate::audio::app_volume(apps, *step),
        Do::Obs(cmd) => crate::obs::press(cmd),
        Do::Resolve { name, apps, keys, .. } => {
            if !apps.is_empty() {
                crate::focus::bring_to_front(name, apps)?;
            }
            send_keys(keys)?;
            crate::resolve::pressed(); // its page may have changed
            Ok(())
        }
        Do::Fail(why) => Err(why.clone()),
        Do::Power(p) => power(*p),
        // The new state reaches the phone through mic::watch, like a change made on the PC.
        Do::MicToggle => crate::mic::toggle().map(|_| ()),
    }
}

/// Whether running it may take a while (window switching, media and audio calls,
/// ShellExecute): then it runs on a thread of its own, not on the reader thread.
pub fn is_slow(a: &Action) -> bool {
    matches!(
        a.run,
        Do::Launch { .. } | Do::FocusKeys { .. } | Do::Media { .. } | Do::AppVolume { .. } | Do::Obs(_) | Do::Resolve { .. }
    )
}

/// "%LOCALAPPDATA%\Discord\Update.exe" -> the real path: deck.toml targets may use variables.
fn expand_env(s: &str) -> String {
    if !s.contains('%') {
        return s.to_string();
    }
    let mut buf = vec![0u16; 2048];
    let n = unsafe { ExpandEnvironmentStringsW(&HSTRING::from(s), Some(&mut buf)) } as usize;
    if n == 0 || n > buf.len() {
        return s.to_string();
    }
    String::from_utf16_lossy(&buf[..n - 1]) // n counts the terminating NUL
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
        // The scan code a real keyboard would send: Qt apps (DaVinci Resolve) translate
        // shortcuts through it, and with none Shift+6 there matched nothing.
        let scan = unsafe { MapVirtualKeyW(vk as u32, MAPVK_VK_TO_VSC) } as u16;
        INPUT {
            r#type: INPUT_KEYBOARD,
            Anonymous: INPUT_0 {
                ki: KEYBDINPUT { wVk: VIRTUAL_KEY(vk), wScan: scan, dwFlags: flags, time: 0, dwExtraInfo: 0 },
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
        "period" => 0xBE,
        "comma" => 0xBC,
        "minus" => 0xBD,
        "plus" | "equals" => 0xBB,
        "slash" => 0xBF,
        "backslash" => 0xDC,
        "semicolon" => 0xBA,
        "quote" => 0xDE,
        "backtick" | "grave" => 0xC0,
        "lbracket" => 0xDB,
        "rbracket" => 0xDD,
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

    /// Resolve's default keys, whatever this PC's Resolve has.
    fn resolve_defaults() -> ResolveKeys {
        let keys = ResolveKeys::new();
        let _ = keys.set(crate::resolve::Keymap::defaults());
        keys
    }

    #[test]
    fn built_in_sections_are_valid() {
        let file: DeckFile = toml::from_str(PRESETS).unwrap();
        let mut ids = std::collections::HashSet::new();
        let resolve = resolve_defaults();
        for s in &file.section {
            assert!(ids.insert(s.id.clone()), "duplicate section id '{}'", s.id);
            assert!(!s.button.is_empty(), "section '{}' has no buttons", s.name);
            for b in &s.button {
                let (_, run) = button_action(b, &s.name, &app_names(&s.app), &resolve)
                    .unwrap_or_else(|e| panic!("{} / {}: {e}", s.name, b.label));
                // Every Resolve command of the built-in tab has a default key.
                assert!(!matches!(run, Do::Fail(_)), "{} / {}: no key", s.name, b.label);
            }
        }
        for id in ["discord", "browser", "steam", "obs", "obs-audio", "davinci", "spotify", "windows"] {
            assert!(ids.contains(id), "no built-in section '{id}'");
        }
    }

    #[test]
    fn resolve_buttons_take_resolves_keys() {
        let file: DeckFile = toml::from_str(
            "[[section]]\nname = \"DaVinci\"\napp = [\"Resolve\"]\n\
             [[section.button]]\nlabel = \"Tnij\"\nresolve = \"editBladeRazor\"\n\
             [[section.button]]\nlabel = \"Nie ma\"\nresolve = \"noSuchCommand\"\n",
        )
        .unwrap();
        let s = &file.section[0];
        let apps = app_names(&s.app);
        let resolve = resolve_defaults();
        match button_action(&s.button[0], &s.name, &apps, &resolve).unwrap().1 {
            Do::Resolve { command, keys, apps, .. } => {
                assert_eq!(command, "editBladeRazor");
                assert_eq!(keys, vec![0x11, 0x42], "Ctrl+B in Resolve's own layout");
                assert_eq!(apps, vec!["resolve"]);
            }
            _ => panic!("Resolve's window first, then its keys"),
        }
        assert!(matches!(button_action(&s.button[1], &s.name, &apps, &resolve).unwrap().1, Do::Fail(_)));
    }

    #[test]
    fn sections_of_your_own_parse() {
        let file: DeckFile = toml::from_str(
            "hide = [\"obs\"]\n[[section]]\nname = \"VS Code\"\napp = [\"Code.exe\"]\n\
             [[section.button]]\nlabel = \"Polecenia\"\nhotkey = \"ctrl+shift+p\"\nfocus = true\n\
             [[section.button]]\nlabel = \"Ciszej\"\nvolume = \"down\"\n",
        )
        .unwrap();
        assert_eq!(file.hide, vec!["obs"]);
        let s = &file.section[0];
        let apps = app_names(&s.app);
        assert_eq!(apps, vec!["code"]);
        let resolve = ResolveKeys::new();
        match button_action(&s.button[0], &s.name, &apps, &resolve).unwrap().1 {
            Do::FocusKeys { keys, .. } => assert_eq!(keys, vec![0x11, 0x10, 0x50]),
            _ => panic!("a focused hotkey"),
        }
        assert!(matches!(
            button_action(&s.button[1], &s.name, &apps, &resolve).unwrap().1,
            Do::AppVolume { step: VolStep::Down, .. }
        ));
        // Outside a section there is no app to bring up or to turn down.
        assert!(matches!(button_action(&s.button[0], "Ogólne", &[], &resolve).unwrap().1, Do::Keys(_)));
        assert!(button_action(&s.button[1], "Ogólne", &[], &resolve).is_err());
        assert!(resolve.get().is_none(), "Resolve's settings are read only for its buttons");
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
