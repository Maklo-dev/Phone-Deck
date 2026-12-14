# Phone-Deck

Turn an old phone into a PC info & control panel: live metrics, notifications, media and app control.

The PC side is a tiny Rust agent that only **collects and forwards** data. Everything else
(rendering, charts, history, rules, layouts) runs on the phone, so the PC pays almost nothing.

## Status

- [x] Metrics agent (Windows): CPU total + per core, RAM, network, disk, NVIDIA GPU
- [x] Wire protocol (self-describing catalog + delta frames, postcard)
- [x] `deck-probe`: desktop client that stands in for the phone
- [x] Android app, basic: live text view of every metric (plain Kotlin, no AndroidX, minSdk 21)
- [x] Plug and play: agent keeps `adb reverse` alive itself, tray icon, autostart (`--install`)
- [x] Phone battery on the phone screen, in the tray and as a charging curve in the agent log
- [x] Shared protocol tests (golden vectors for Rust and Kotlin) and CI
- [x] Phone-side history (last 20 min) and chart tiles drawn on a Canvas
- [x] Chart history saved on the phone: 24 h of 10 s and 30 days of 5 min buckets, chart windows
  from 1 minute to 30 days
- [x] PC off: the phone shows only a power button that wakes the PC (Wake-on-LAN over Wi-Fi)
- [x] Chart tiles chosen and ordered on the phone (hold a finger on the charts), five new ones
- [x] Deck tabs per app (Discord, browser, Steam, OBS, DaVinci Resolve, Spotify, Windows, your own);
  the tab of the app in front on the PC opens by itself
- [x] Deck buttons: media and volume keys, hotkeys and launchers from `deck.toml`
- [x] Power buttons: lock, sleep, restart and shut down the PC from the phone, with a confirming tap
- [x] Microphone mute button that shows the state live, whether it is changed on the phone or the PC
- [x] OBS through its WebSocket server: recording and streaming with their time, replay buffer,
  scenes named after OBS's own and a mute button for each of its sources with sound, all shown live
- [x] DaVinci Resolve tab whose buttons name Resolve commands: the keys come from Resolve's own
  keyboard settings, a custom keyboard preset included
- [x] Now playing (Windows media session, event-driven) and per-app volume mixer (WASAPI)
- [x] Windows notifications on the phone (needs package identity: [packaging/](packaging/README.md))
- [x] Notification actions: open the app on the PC, copy a one-time code or the text to the PC
  clipboard, open a link on the PC, close, clear all

## Layout

| Crate | What it is |
|---|---|
| `crates/proto` | Wire protocol shared by agent and phone |
| `crates/agent` | Windows agent: sensors, EcoQoS, adb watcher, tray, deck with app sections (`sections.toml`), app in front, microphone, OBS (`obs.rs` over a small WebSocket client, `ws.rs`), DaVinci Resolve's keys (`resolve.rs`), Wake-on-LAN target, TCP server on `127.0.0.1:47800`. Two exes: `deck-agent` (console) and `deck-agentw` (no window, for autostart) |
| `crates/probe` | Test client: prints values and wire stats |
| `android` | Phone app: hand-written postcard decoder (`Proto.kt`), reconnecting client, history in memory (`History.kt`) and on disk (`HistoryStore.kt`), chart tiles (`Tiles.kt`, `ChartView.kt`), power button and Wake-on-LAN (`PowerView.kt`, `Wake.kt`), text list |

## Protocol

Framing is `u32 LE length + postcard body`.

1. Phone connects and sends `Subscribe { interval_ms }`.
2. Agent answers `Hello` with the metric catalog: `id, key, unit, scale` (real value = raw / scale).
3. Agent streams `Frame { t_ms, changes: [(id, raw)] }` holding only the values that changed.
4. `Pause` stops sampling entirely (phone screen off); `Subscribe` resumes.
5. Phone sends `Battery(BatteryInfo)` after `Hello` and on every Android battery change.
6. Agent sends `Actions([ActionDesc])` after `Hello` (`id, label, kind, confirm`: the kind groups the
   buttons, `Power` ones in a row of their own; `confirm` asks for a second tap); phone sends
   `Invoke { id }`, agent answers `ActionDone { id, ok, error }`.
7. Agent sends `Media(Option<MediaInfo>)` on connect and on every change of what is playing.
8. Phone sends `GetAudio` (only while its mixer page is open), `SetVolume { pid, volume }`,
   `SetMute { pid, muted }`; agent answers each with `Audio(AudioState)`. `pid = u32::MAX` is the
   master volume, `pid = 0` the Windows system sounds.
9. Agent sends `Notifications(NotificationsState)`, a full snapshot of the action center (newest
   first, at most 30, each with the `actions` the agent found for it), on connect and on every
   change. Phone may send `DismissNotification { id }`, `NotificationAction { id, index }` (answered
   with `NotificationActionDone { id, ok, message }`) and `ClearNotifications`.
10. Agent sends `Wake(Option<WakeTarget>)` after `Hello`: the network adapter that can wake the PC
   (name, MAC, IPv4 address and prefix, wired, whether Windows lets it wake the PC). The phone keeps
   it for when the PC is off. Added without a version bump: older peers skip it.
11. Agent sends `ActionState { id, active, state }` for deck buttons with a live state (the
   microphone), on connect and on every change: the phone outlines active buttons in white and shows
   `state` under the label. Also added without a version bump.
12. Agent sends `Sections([SectionDesc { name, buttons }])` after `Actions`: the deck's tabs, each
   listing its button ids (power buttons are in none), and `ActiveSection(Option<u16>)` on connect
   and whenever the app in front on the PC changes. Both added without a version bump: an older
   phone shows all buttons at once.
13. Agent sends `ActionLabel { id, label }` when a button's label changes on the PC: an OBS scene
   slot takes the name of the scene, and an empty label hides the button (a slot without a scene,
   or OBS out of reach). Added without a version bump.
14. Agent sends `ActionClock { id, clock: Option<Clock { elapsed_ms, running }> }` when a clock
   after a button's state starts, stops or pauses (OBS recording and stream time). The phone keeps
   a running one ticking itself, so a long recording costs no message per second. Added without a
   version bump.

`Hello` carries `PROTOCOL_VERSION` (now 3: the `Power` kind and `confirm` changed `ActionDesc`). It
is bumped on every change that is not purely additive, and the phone refuses an agent with another
version ("zaktualizuj agenta lub apkę") instead of misreading its messages.

Both ends skip a whole frame they cannot decode instead of dropping the connection, so a newer
app or agent with extra messages still works with an older peer.

### Keeping Rust and Kotlin in sync

The Android app decodes and encodes postcard by hand, so both ends are tested against the same
golden files in [`proto-vectors/`](proto-vectors/README.md):

- `cargo test -p deck-proto` fails when the Rust encoding drifts from the files
  (regenerate with `UPDATE_VECTORS=1` when the change is intentional);
- `cd android; .\gradlew.bat testDebugUnitTest` decodes every `server_*` file and must encode every
  `client_*` file byte for byte.

The vectors cover every message and unit, non-ASCII host names, multi-byte varint ids, `i64::MIN/MAX`
values, the largest timestamp and negative battery readings. GitHub Actions runs both suites on every
push, plus a Windows build and test of the whole workspace.

## Phone battery

A phone that sits on a PC cable all day stays at 100% and warm, which is what wears a battery out.
There is no Android API to stop charging without root, so the plan is:

1. Use the phone's own protection if it has one. Xiaomi/POCO (HyperOS): Settings → Battery →
   Battery protection → *Smart charging*, which "stops charging at 80% when appropriate".
   Samsung: *Protect battery* (85%). Pixel: *Charging optimization* (80%).
2. Verify it: the agent logs the battery curve (every level/status change, every 1 °C) to
   `agent.log`. `ładowanie wstrzymane` (status 4 while plugged in) means the phone paused charging.
3. Hardware fallback if the phone does not hold: a USB hub with per-port power switching. It cuts
   data too, so the dashboard drops while the port is off.

The phone app shows level, temperature, status, voltage and current; it turns yellow when charging
above 80% and red at 40 °C or more.

New metrics need no phone update: the UI is driven by the catalog.

## Design rules for the agent

- No phone connected -> blocked in `accept()`, zero CPU, no sensors loaded.
- Sensors live only for a phone session: created on connect (~30-60 ms), dropped on disconnect,
  then the working set is trimmed.
- No WMI. CPU via `NtQuerySystemInformation`, disk via `IOCTL_DISK_PERFORMANCE`
  (PDH fallback), network via `GetIfEntry2`, GPU via NVML.
- NVML is loaded from the DriverStore, not through the `System32\nvml.dll` shim, because the shim
  never unloads the real 23 MB DLL.
- Slow-moving values are read in tiers (GPU temp/fan every 2 s, clock/VRAM every 1 s, VRAM total once).
- No kernel driver of our own, no allocations in the sampling loop.
- EcoQoS + below-normal priority: on hybrid Intel CPUs the agent lands on E-cores.

`disk.busy` is the busiest physical disk, not the average: one HDD pegged at 100% shows as 100%,
where the PDH `_Total` average would show ~30%.

## Cost

Measured on i9-12900KF + RTX 3080, 6 disks, 41 metrics. `deck-agent --bench [interval_ms] [rounds]`
prints the cost of each sensor in CPU cycles actually executed.

| | v0.1 | now |
|---|---|---|
| CPU per sample, every 250 ms | 2.6-3.0 M cycles | **~1.0 M cycles** |
| CPU per sample, every 1000 ms | 2.6-3.0 M cycles | ~1.5 M cycles |
| GPU sensor | 1.9 M cycles | 0.36-0.48 M |
| Disk sensor | 0.45 M cycles (PDH) | 0.04 M (ioctl) |
| RAM, no phone connected | 38 MB WS / 29 MB private | **0.2 MB / 1.0 MB** (0.7 / 2.2 MB with tray + adb watcher) |
| RAM, after the phone left | 38 MB / 29 MB | 0.5 MB / 1.7 MB |
| RAM, streaming | 38 MB / 29 MB | 26 MB / 22 MB (mostly NVML) |

~1 M cycles every 250 ms is about 0.1% of one core. Wire traffic is 60-100 B per frame.
The most expensive sensor left is network (`GetIfEntry2`, ~0.2 M cycles per adapter): Windows
has no cheaper public API for interface counters.

## Releases

Each [release](https://github.com/Maklo-dev/Phone-Deck/releases) has the phone app
(`PhoneDeck-<version>.apk`), the Windows agent (`PhoneDeck-agent-<version>-windows-x64.zip`) and
`SHA256SUMS.txt`. How to install them: [packaging/INSTALL.md](packaging/INSTALL.md). Use the app and
the agent of the same release.

Making one: bump `version` in the root `Cargo.toml` (the APK takes the same version and derives
its `versionCode` from it), then:

```powershell
$env:JAVA_HOME = "C:\path\to\jdk-17"
.\scripts\release.ps1 -Keystore "$env:USERPROFILE\.android\phonedeck-release.jks"
gh release create v0.1.0 dist\* --title "Phone Deck 0.1.0" --notes-file <notes>
```

The script runs both test suites, builds the agent and the release APK (R8), zips the agent with
the install notes and the packaging scripts, aligns and signs the APK, and writes the checksums,
all into `dist\`. `apksigner` asks for the keystore password itself (unattended builds may set
`PHONEDECK_KS_PASS`): it is never stored in the build, the script or the repository, and keystores
are git-ignored. Keep the keystore and its
password safe: an update must be signed with the same key, or phones have to uninstall the app
(and lose its history and settings) to install it.

## Build & run

```powershell
cargo build --release
.\target\release\deck-agent.exe          # console run; --help lists the options
.\target\release\deck-agent.exe --bench  # per-sensor cost: [interval_ms=250] [rounds=40]
.\target\release\deck-probe.exe 500 10   # interval_ms, seconds, [--quiet] [--port N]
```

Agent options: `--port N`, `--adb PATH`, `--no-adb`, `--no-tray`, `--no-eco`, `--power-dry-run`, `--install`, `--uninstall`.
Only one agent runs at a time: a second copy cannot bind the port and exits.

### Install (autostart)

```powershell
.\target\release\deck-agent.exe --install --adb W:\path\to\platform-tools\adb.exe
```

Run it from your own terminal. A process started from inside an MSIX-packaged app (for example a
terminal embedded in a packaged desktop app) inherits that app's file and registry virtualization:
the copy and the autostart entry would land in the other app's private storage, invisible to
Windows at the next login.

Copies `deck-agentw.exe` to `%LOCALAPPDATA%\PhoneDeck\app` (so it never locks `target\release`; log
and `deck.toml` stay in `%LOCALAPPDATA%\PhoneDeck`), adds
`HKCU\...\CurrentVersion\Run\PhoneDeckAgent` and starts it. No admin needed. Without `--adb` it looks
for adb in `DECK_ADB`, `ANDROID_HOME`, `ANDROID_SDK_ROOT`, `%LOCALAPPDATA%\Android\Sdk` and `PATH`.
The tray icon shows phone and adb status, opens the log (`%LOCALAPPDATA%\PhoneDeck\agent.log`)
and quits the agent. To update: quit from the tray, run `--install` again. `--uninstall` removes the
autostart entry.

### Phone app

Needs JDK 17 and the Android SDK (`local.properties` with `sdk.dir`, or `ANDROID_HOME`).

```powershell
cd android
.\gradlew.bat assembleDebug
adb install -r app\build\outputs\apk\debug\app-debug.apk
```

Plug the phone in over USB (USB debugging on). The app connects to `127.0.0.1:47800` on the phone,
which adb forwards to the agent. It reconnects every 2 s, and disconnects when it goes to the
background, so the agent releases its sensors.

### Deck

Buttons are **defined on the PC**; the phone only gets the list and presses a button by id. The
forwarded port is reachable by every app on the phone, so the agent never accepts free-form keys
or commands (a remote Win+R would be remote code execution).

- Built in: previous / play-pause / next / stop, volume down / up / mute (media keys, so every
  player that reacts to keyboard media keys works).
- Built in: **🎤 Mikrofon** mutes or unmutes the default microphone, and the default microphone for
  calls (Discord, Teams) too when that is another device, so muted means no app hears you. Under the
  label it shows *WŁĄCZONY* or *WYCISZONY* (white outline) live: Windows calls the agent back on
  every change, made from the phone, in Sound settings or with a headset button, and when another
  microphone becomes the default. Nothing is polled; `deck-agent --mic` prints the state.
- Built in, in a dimmer row of their own along the bottom: **Zablokuj, Uśpij, Uruchom ponownie,
  Wyłącz** (lock, sleep, restart, shut down). All but lock need a second tap: the first turns the
  button white and asks *NA PEWNO?* for 3 s, and a second tap sooner than 0.4 s counts as a bounce,
  not a decision.
- `%LOCALAPPDATA%\PhoneDeck\deck.toml` (created with examples on first connect, re-read on every
  connect):

```toml
# power_buttons = false        # hide the power row (top of the file, before any [[button]])

[[button]]
label = "Menedżer zadań"
hotkey = "ctrl+shift+esc"      # ctrl/shift/alt/win + a-z, 0-9, f1-f24, esc, enter, arrows, ...

[[button]]
label = "Kalkulator"
launch = "calc.exe"            # program, file, folder, shell:Downloads, https://..., steam://...
args = ""                      # optional
confirm = true                 # optional: ask for a second tap first
```

Hotkeys go through `SendInput`; Windows blocks them for windows running as administrator (UIPI)
and the phone shows the error. Launches use `ShellExecute` on their own thread. Every press and
its result is in the agent log.

The power buttons answer the phone first and act half a second later, since sleep and shutdown
take the connection down with them. Lock is `LockWorkStation`; sleep is `SetSuspendState` with wake
events left on, so the phone can wake the PC again ([below](#pc-off-one-power-button)); restart and
shutdown are `ExitWindowsEx`, a full shutdown, where apps with unsaved work can still stop it and
apps that hang are closed. Sleep, restart and shutdown first enable SeShutdownPrivilege, which
every interactive user holds but processes start without. To try the buttons from the phone
without losing the PC, start the agent with `--power-dry-run`: they then only write to the log.

#### Tabs for apps

The deck has a tab per app above the buttons: *Ogólne* (the built-ins and the `[[button]]`s of
`deck.toml`), then Discord, Przeglądarka, Steam, OBS, OBS dźwięk, DaVinci, Spotify and Windows, which come
with the agent (`crates/agent/src/sections.toml`), then tabs of your own. When an app with a tab
comes to the front on the PC, its tab opens on the phone by itself (a WinEvent hook on the
foreground window: Windows calls the agent on every change, nothing is polled); a tap opens any
tab, and an app without a tab leaves the open one alone. The power row stays in every tab. The
*now playing* card above the buttons stays only on tabs with media buttons (Ogólne, Spotify); on
the others (OBS, DaVinci...) the buttons get its room, a third row on a phone in landscape.

A button does one of these things, chosen to disturb the PC as little as possible:

| Key in `deck.toml` | What happens | Used for |
|---|---|---|
| `hotkey` + `focus = true` | the tab's app is brought to the front, then the keys go to it | the browser |
| `resolve` | a DaVinci Resolve command (`editBladeRazor`): Resolve is brought to the front and gets the keys its own settings have for it ([below](#davinci-resolve)) | DaVinci Resolve |
| `hotkey` | the keys go to whatever is in front | Windows shortcuts; global shortcuts of Discord |
| `media` | `playpause`, `next`, `prev`, `stop`, `shuffle`, `repeat` for the app's own media session, without bringing it up | Spotify |
| `volume` | `up`, `down` (by 10 %) or `mute` of the app's slider in the Windows mixer | Discord, Spotify |
| `launch` | a program, file, folder or URL, `%VARIABLES%` allowed | Steam (`steam://open/games`), opening apps |
| `obs` | `record`, `pause`, `stream`, `replaybuffer`, `replay`, `virtualcam`, `mic`, `mute NAME`, `scene N`, `audio N` through OBS's WebSocket server ([below](#obs)) | OBS |

Discord reacts to keys only while it is in front, unless a shortcut is set as global in it. Its
buttons send F13 and F14, which no keyboard has, so they never clash with anything: bind them once
in Discord (Ustawienia → Skróty klawiszowe: F13 Przełącz wyciszenie, F14 Przełącz wyłączenie
dźwięku) by recording a shortcut there and pressing the button on the phone.

In `deck.toml`, `hide = ["obs", "davinci"]` hides built-in tabs (ids: `discord`, `browser`,
`steam`, `obs`, `obs-audio`, `davinci`, `spotify`, `windows`) and a tab of your own is a `[[section]]`:

```toml
[[section]]
name = "VS Code"
app = ["Code"]               # process names without .exe: the tab follows them

[[section.button]]
label = "Polecenia"
hotkey = "ctrl+shift+p"
focus = true                 # bring VS Code to the front first
```

#### DaVinci Resolve

The free Resolve cannot be driven by another program (`scriptapp("Resolve")` answers only in
Resolve Studio), so the DaVinci tab presses keys, but not fixed ones: each button names a Resolve
command and the agent looks up the keys Resolve itself has for it. On every phone connection it
reads Resolve's settings (`%APPDATA%\Blackmagic Design\DaVinci Resolve\Preferences`): which
keyboard preset is active in `config.user.xml`, and that preset's shortcuts from
`keyboard.preset.xml` (a Qt `QDataStream` in hex: per command its alternative key sequences, each
key Qt's modifiers and key code). A custom preset, or shortcuts changed later, need nothing on the
deck; with a built-in preset the deck uses Resolve's default keys. `deck-agent --resolve` prints
the keys it found next to the defaults.

The tab: play/stop, J/K/L, a frame back and on, full screen, the previous and next cut, In and
Out, a marker, cut at the playhead, ripple delete, undo, redo, save, and the Edit, Color,
Fairlight and Deliver pages. A command Resolve has no shortcut for answers on the phone that it
needs one in Resolve's keyboard settings. Buttons of your own take any command name from
`deck-agent --resolve`:

```toml
[[section.button]]
label = "Węzeł szeregowy"
resolve = "nodesAddSerial"
```

The page buttons light up for the page open in Resolve (*OTWARTA*, the others *STRONA*), changed
on the phone or in Resolve. The agent reads it through UI Automation from Resolve's page switcher:
check boxes whose AutomationId (Qt's object names) ends in `buttonConformPanel`,
`buttonColorPanel`... Resolve raises no event when the page changes, so the agent looks: once a
second while Resolve is in front (only input there changes the page), right after a Resolve
button, and when Resolve's window appears; a look reads the seven check boxes, about a
millisecond. Keys go out with the scan code a keyboard would send: Qt translates shortcuts through
it, and without one Resolve ignored Shift+6.

#### OBS

The OBS tab talks to OBS Studio through obs-websocket, which comes with OBS 28 and newer. The only
setup is turning its server on in OBS: *Narzędzia → Ustawienia serwera WebSocket → Włącz serwer
WebSocket*. The agent reads the port and the password from OBS's own settings
(`%APPDATA%\obs-studio\plugin_config\obs-websocket\config.json`), so there is nothing to copy; the
password never leaves the PC and is never logged. For an OBS that keeps its settings elsewhere (a
portable one), put them in `deck.toml`:

```toml
[obs]
port = 4455
password = "..."
```

| Button | Does | Shows |
|---|---|---|
| Nagrywanie | start or stop recording | *NAGRYWA 12:34* or *PAUZA 12:34* (white outline), *WYŁĄCZONE* |
| Pauza | pause or resume the recording | *WSTRZYMANE* (outlined), *NIE NAGRYWA* |
| Transmisja | start or stop streaming, after a confirming tap | *NA ŻYWO 1:02:03* (outlined), *ŁĄCZENIE* while OBS reconnects, *WYŁĄCZONA* |
| Mikrofon | mute OBS's microphone: Mic/Aux from OBS's audio settings, or without one the first *Przechwytywanie wejścia dźwięku* source. Silent in the recording and the stream, not for other apps | *WYCISZONY* (outlined), *WŁĄCZONY*, *BRAK* |
| Nagrywanie powtórek | start or stop the replay buffer | *WŁĄCZONE* (outlined), *WYŁĄCZONE*, *NIEDOSTĘPNE* when OBS has it off in its settings |
| Zapisz powtórkę | save the replay buffer | *GOTOWE*, *WYŁĄCZONE* |
| Scena 1 to 8 | switch to that scene | the scene's name as the label, *NA EKRANIE* (outlined) on the one in the program |

Scene slots follow OBS's list from the top and take its names: add, rename or reorder scenes in
OBS and the phone follows; slots without a scene are hidden. The time of a recording or a stream
is OBS's own (a pause stops it), sent when it starts, pauses or stops; the phone ticks it. With
OBS out of reach every button says why (*OBS ZAMKNIĘTY*, *WŁĄCZ WEBSOCKET*, *ZŁE HASŁO*) and a
press tells where to fix it.

The *OBS dźwięk* tab is OBS's audio mixer as buttons: up to 20 slots, one per source with sound,
in OBS's order and with its name (*WYCISZONY* outlined, *WŁĄCZONY*); a tap mutes or unmutes it in what OBS
records and streams. Sources without sound (images, text) are skipped, and like in OBS's mixer
so are browsers without *Control audio via OBS* and window or game captures without *Capture
audio*; empty slots are hidden. Sources added, renamed, removed or switched in OBS show up at once. A button for one source, in any tab, is
`obs = "mute Discord"` (the name as in OBS, case included). `virtualcam` (the virtual camera) is
there for buttons of your own too.

The agent connects only during a phone session and only when the deck has OBS buttons. OBS pushes
every change as an event, so nothing is polled while it runs; while it is closed the agent tries a
localhost connect every 5 s, and a press tries at once. A refused password is tried again only
once it changes or a button is pressed, so OBS's log does not fill with failed logins. The
WebSocket client is under 200 lines over std `TcpStream` (`ws.rs`), with SHA-256 from Windows
(CNG) for the login: the only new dependency is `serde_json`. To try the deck without OBS, run a
fake one on port 4466 with the password `test` and point `[obs]` at it:
`cargo test -p deck-agent fake_obs_for_a_phone -- --ignored`.

### Look: monochrome for an always-on OLED

The phone sits on the PC all day with the screen on, so the UI is built around OLED:

- Pure black everywhere (window, bars, pages): a black OLED pixel is off, so it neither glows,
  draws power nor wears.
- Monochrome: hierarchy by brightness, not colour. Live values and chart lines are white, labels
  grey, outlines barely visible; static elements stay dim because static bright pixels burn in.
  The whole UI is drawn through a greyscale filter, so colour emoji in deck labels from the PC turn
  grey too.
- Full screen: status and navigation bars are hidden (swipe from an edge to show them); content
  keeps clear of the camera cutout, centred.
- Pixel shift: all content moves by up to 4 dp once a minute, around a 3×3 pattern.
- Dimming: after 2 minutes without touch the app sets the screen to 2% brightness; the first touch
  only wakes it (it never presses a button) and a new notification wakes it too.
- Layout fits the screen: one 40 dp top bar (tabs left; connection and phone battery right; on the
  charts page the time windows next to them). If the bar does not fit, on a narrow phone or with a
  long reason for a lost connection, the windows fold into the chosen one, which opens a menu.
  Connected shows just a dot; the PC's name is on the *Lista* tab. Chart text scales with the
  tile, deck buttons add columns until they all fit. Technical stats live on the *Lista* tab.

### Now playing and volume mixer

- **Now playing** comes from the Windows media session manager (the same data as the media flyout
  by the volume OSD): app, title, artist, play state, position and length. The agent hooks the
  session's events and sleeps until Windows reports a change; while a track plays the phone
  advances the progress bar itself, so nothing is sent every second. App ids are turned into the
  Start-menu name (`1758567194` -> "Przeglądarka Opera GX"). On the deck page the card shows above
  tabs with media buttons only.
- **Mixer**: master volume of the default output and every app with an audio session, each with
  a slider and mute. The phone asks every 2 s and only while the page is open; the default device
  is looked up on each call, so switching to headphones just works.
- `deck-agent --media` and `deck-agent --audio` print both from the console.

### Notifications

Windows notifications from the action center (any app, including phone notifications mirrored
by Phone Link) appear in the phone's *Powiadomienia* tab. Windows only lets apps with package
identity read them, so the agent is registered as a signed sparse package: see
[packaging/README.md](packaging/README.md). Without it the phone shows why notifications are
unavailable; everything else works.

Tap a notification to expand it and get its actions:

| Button | What happens on the PC |
|---|---|
| OTWÓRZ NA PC | starts or brings up the app that sent it (packaged apps through the activation manager, desktop apps through their Start-menu entry) |
| KOPIUJ KOD 123456 | copies a one-time code to the clipboard, marked to stay out of clipboard history (Win+V) and the cloud clipboard |
| OTWÓRZ EXAMPLE.COM | opens an http(s) link from the text in the default browser |
| KOPIUJ TEKST | copies the title and text to the clipboard |
| ZAMKNIJ | removes it from the action center |

*Wyczyść wszystkie* above the list needs a second tap within 3 s. Nothing is removed by a long
press: a resting thumb would silently delete notifications. A new notification does not reshuffle
the list while a finger is on it, so taps land where you aimed.

How actions stay safe: the agent works out the actions from the notification itself (codes only
when the text mentions a code: 4–8 digits or 3+3, never parts of dates, times, phone or parcel
numbers; links only http(s)), and the phone answers with an index. On a press the agent reads the
notification from Windows again and derives the target itself, so no app on the phone can make the
PC open an address or copy text of its choosing. The detection rules are unit-tested in
`crates/agent/src/extract.rs`.

Not possible: replying, pressing a notification's own buttons or opening the exact conversation.
Windows does not expose those to other apps (`UserNotificationListener` gives only app, text and
time), so *OTWÓRZ NA PC* opens the app, not the message.

Check the whole path with a sample notification (installed agent only, it needs the identity):

```powershell
& "$env:LOCALAPPDATA\PhoneDeck\app\deck-agentw.exe" --test-notification
```

### Crash reports

The windowless agent has no console, so a vectored exception handler and a panic hook write
crashes with a backtrace to `agent.log`. For function names, build with
`CARGO_PROFILE_RELEASE_DEBUG=line-tables-only CARGO_PROFILE_RELEASE_STRIP=none`.

### Charts

All history and drawing live on the phone; the agent only streams current values.

- **Last 20 minutes, in memory**: `History` keeps the last 2400 samples (500 ms) of every metric,
  keyed by metric name, so it survives reconnects and catalog changes. Missing samples are NaN.
- **Saved on the phone**: `HistoryStore` writes every metric that some tile can chart (15, shown
  or not, so a tile added later already has its past) into two ring files in the app's private
  storage. They survive app restarts and updates:

  | File | Bucket | Keeps | Size |
  |---|---|---|---|
  | `history-10s.bin` | 10 s | 24 hours | 1.1 MB |
  | `history-5min.bin` | 5 min | 30 days | 1.1 MB |

  Every row holds the average and the peak of each metric over its bucket, so a 30-day chart
  still shows a short spike. The files are memory-mapped and never grow: a row is written when its
  bucket ends and when the app goes to the background, the kernel saves it even if the app is
  killed, and a row is one small contiguous write, so recording all day wears the flash very
  little. Each row stores its own time, so earlier laps of the ring, gaps and clock jumps are
  skipped. When the set of charted metrics changes, the rows are carried over by metric name: a
  metric added since has no history (NaN, not zeros), a dropped one is left out. Only a different
  bucket size or length starts a file over.
  They are filled with zeros up front (not sparse), so a full phone cannot crash recording later.
  The *Lista* tab shows how many rows each file holds, since when, and their size.
- **Windows**: 1m, 5m, 15m from memory (right after a restart the older part comes from the 10 s
  file), 1h, 6h, 24h from the 10 s file, 7d and 30d from the 5 min file. Pick one in the top bar
  or tap the charts to step through them; the choice is remembered. The charts show the saved
  history even while the PC is disconnected.
- **Drawing**: every series is first reduced to one value per pixel column: the average is the
  white line and, once a column spans 3 s or more, the peak is a dim line above it. A 30-day chart
  costs as much to draw as a 1-minute one, and long windows are recomputed only when a new row
  arrives. A gap longer than three samples (and at least 3 s) breaks the line: the PC was off or
  the app was in the background. A lone point is drawn as a dot.
- **Tiles are the user's**: hold a finger on the charts to open the editor. Every tile of the
  catalog is a card there: the shown ones in order, with ✕ to remove them, then the rest with a
  dashed outline and "+". Drag a card to move it (the others make room as it passes), tap a "+"
  card to add it, *DOMYŚLNE* brings back the default eight, *GOTOWE* or Back closes the editor.
  The layout is saved at once and survives restarts.
- The catalog (`Tiles.kt`): CPU with per-core bars, RAM, GPU load, GPU temperature, GPU power,
  network, disk and phone battery (the default eight), plus GPU memory, GPU clock, GPU fan, disk
  busy time and phone temperature. The grid picks the number of columns that keeps tiles closest
  to 4:3 for however many there are (8: 4×2 in landscape, 2×4 in portrait).
- `ChartView` draws the tiles by hand on a Canvas. Paints, the Path and the per-column arrays are
  reused, so drawing allocates nothing per point.
- Cost on the POCO X6 5G at 2 frames/s: ~4% of one core with the 1m window, ~5% with 5m, ~7%
  with 15m (the *Lista* tab alone is ~5%).

### PC off: one power button

When the PC is off or asleep, the phone shows nothing but a power button. A press sends a
Wake-on-LAN "magic packet" (6 × `FF`, then the PC's MAC 16 times) over Wi-Fi, and the PC's network
adapter, which keeps listening while the PC is off, powers it on. The agent does not have to run
for that.

- **Which adapter**: the agent looks it up at the start of every session and sends it in `Wake`:
  an onboard or PCIe adapter (its Plug and Play id starts with `PCI\`) that is up with an IPv4
  gateway, wired before Wi-Fi. USB adapters, like the phone's own USB tethering, and virtual ones
  are skipped: they cannot wake a PC that is off. The agent also asks Windows whether the adapter
  may wake the PC (what `powercfg /devicequery wake_armed` lists). `deck-agent --wake` prints it all.
  The phone keeps the last one it got, so it knows where to send once the PC is gone.
- **When the PC counts as off**: the agent does not answer and Android has reported no USB host
  for 3 s (the PC re-detecting the phone takes well under a second). On sleep and on shutdown
  Android reports the USB host gone within seconds. Unplugging the cable looks the same, so the
  button shows then too; pressing it does no harm.
- **Battery**: while the PC is off, the screen stays on only if the phone is charging; on battery
  it is left to turn off as usual.
- After a press the screen counts the time until the PC is back; after 2 minutes it says what to
  check. The *Lista* tab shows the adapter and whether waking would work from here right now.

What it needs:

| Where | What |
|---|---|
| PC | a network cable: Wi-Fi adapters can rarely wake a PC that is off |
| Windows | Device Manager → network adapter → *Power Management*: allow the device to wake the computer; *Advanced*: *Wake on Magic Packet* enabled |
| BIOS/UEFI | wake by the network adapter from off: on MSI boards *Resume By PCI-E Device* enabled and *ErP Ready* disabled; elsewhere *Wake on LAN* or *Power On By PCI-E* |
| Phone | Wi-Fi on, in the same network as the PC: with the PC off there is no USB link, and mobile data cannot reach the home network |

Waking from sleep needs only the Windows settings; waking from a full shutdown needs the BIOS too.

To see the screen while the PC is on (debug builds only):

```powershell
adb shell am start -n dev.maklo.phonedeck/.MainActivity --ez demo_pc_off true
```

### How the agent keeps `adb reverse` alive

The agent talks to the adb server's own protocol on `127.0.0.1:5037` (`host:track-devices-l`), which
pushes the device list on every change, so it waits in a blocking read instead of polling. When a
phone turns `device` (plugged in, authorized, or the adb server restarted) it sends
`host:transport:<serial>` + `reverse:forward:tcp:47800;tcp:47800`. If no adb server is running it
starts one (`adb start-server`, at most once per 10 s). Measured: after `adb kill-server` the phone
is streaming again in ~7 s, ~5 s of which is adb starting up.
