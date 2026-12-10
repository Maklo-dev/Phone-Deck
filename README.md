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
- [ ] Android app UI: configurable tiles and layouts
- [x] Deck buttons: media and volume keys, hotkeys and launchers from `deck.toml`
- [x] Now playing (Windows media session, event-driven) and per-app volume mixer (WASAPI)
- [x] Windows notifications on the phone (needs package identity: [packaging/](packaging/README.md))
- [x] Notification actions: open the app on the PC, copy a one-time code or the text to the PC
  clipboard, open a link on the PC, close, clear all

## Layout

| Crate | What it is |
|---|---|
| `crates/proto` | Wire protocol shared by agent and phone |
| `crates/agent` | Windows agent: sensors, EcoQoS, adb watcher, tray, TCP server on `127.0.0.1:47800`. Two exes: `deck-agent` (console) and `deck-agentw` (no window, for autostart) |
| `crates/probe` | Test client: prints values and wire stats |
| `android` | Phone app: hand-written postcard decoder (`Proto.kt`), reconnecting client, history (`History.kt`), chart tiles (`ChartView.kt`), text list |

## Protocol

Framing is `u32 LE length + postcard body`.

1. Phone connects and sends `Subscribe { interval_ms }`.
2. Agent answers `Hello` with the metric catalog: `id, key, unit, scale` (real value = raw / scale).
3. Agent streams `Frame { t_ms, changes: [(id, raw)] }` holding only the values that changed.
4. `Pause` stops sampling entirely (phone screen off); `Subscribe` resumes.
5. Phone sends `Battery(BatteryInfo)` after `Hello` and on every Android battery change.
6. Agent sends `Actions([ActionDesc])` after `Hello`; phone sends `Invoke { id }`, agent answers
   `ActionDone { id, ok, error }`.
7. Agent sends `Media(Option<MediaInfo>)` on connect and on every change of what is playing.
8. Phone sends `GetAudio` (only while its mixer page is open), `SetVolume { pid, volume }`,
   `SetMute { pid, muted }`; agent answers each with `Audio(AudioState)`. `pid = u32::MAX` is the
   master volume, `pid = 0` the Windows system sounds.
9. Agent sends `Notifications(NotificationsState)`, a full snapshot of the action center (newest
   first, at most 30, each with the `actions` the agent found for it), on connect and on every
   change. Phone may send `DismissNotification { id }`, `NotificationAction { id, index }` (answered
   with `NotificationActionDone { id, ok, message }`) and `ClearNotifications`.

`Hello` carries `PROTOCOL_VERSION` (now 2). It is bumped on every change that is not purely
additive, and the phone refuses an agent with another version ("zaktualizuj agenta lub apkę")
instead of misreading its messages.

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

## Build & run

```powershell
cargo build --release
.\target\release\deck-agent.exe          # console run; --help lists the options
.\target\release\deck-agent.exe --bench  # per-sensor cost: [interval_ms=250] [rounds=40]
.\target\release\deck-probe.exe 500 10   # interval_ms, seconds, [--quiet] [--port N]
```

Agent options: `--port N`, `--adb PATH`, `--no-adb`, `--no-tray`, `--no-eco`, `--install`, `--uninstall`.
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
- `%LOCALAPPDATA%\PhoneDeck\deck.toml` (created with examples on first connect, re-read on every
  connect):

```toml
[[button]]
label = "Menedżer zadań"
hotkey = "ctrl+shift+esc"      # ctrl/shift/alt/win + a-z, 0-9, f1-f24, esc, enter, arrows, ...

[[button]]
label = "Kalkulator"
launch = "calc.exe"            # program, file, folder, shell:Downloads, https://..., steam://...
args = ""                      # optional
```

Hotkeys go through `SendInput`; Windows blocks them for windows running as administrator (UIPI)
and the phone shows the error. Launches use `ShellExecute` on their own thread. Every press and
its result is in the agent log.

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
- Layout fits the screen: one 40 dp top bar (tabs left, PC and phone battery right), chart text
  scales with the tile, deck buttons add columns until they all fit. Technical stats live on the
  *Lista* tab.

### Now playing and volume mixer

- **Now playing** comes from the Windows media session manager (the same data as the media flyout
  by the volume OSD): app, title, artist, play state, position and length. The agent hooks the
  session's events and sleeps until Windows reports a change; while a track plays the phone
  advances the progress bar itself, so nothing is sent every second. App ids are turned into the
  Start-menu name (`1758567194` -> "Przeglądarka Opera GX").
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

- `History` keeps the last 2400 samples (20 min at 500 ms) of every metric, keyed by metric name,
  so it survives reconnects and catalog changes. Missing samples are NaN and gaps over 3 s break
  the line (disconnect, app in the background).
- `ChartView` draws 8 tiles by hand on a Canvas (4×2 in landscape, 2×4 in portrait): CPU with
  per-core bars, RAM, GPU load, GPU temperature, GPU power, network, disk, phone battery. Paints
  and the Path are reused, so drawing allocates nothing per point.
- Tap the charts to switch the window (1 / 5 / 15 min); tap the header to switch to the text list.
- Cost on the POCO X6 5G: ~3.9% of one core at 2 frames/s (the text list was ~2.8%).

### How the agent keeps `adb reverse` alive

The agent talks to the adb server's own protocol on `127.0.0.1:5037` (`host:track-devices-l`), which
pushes the device list on every change, so it waits in a blocking read instead of polling. When a
phone turns `device` (plugged in, authorized, or the adb server restarted) it sends
`host:transport:<serial>` + `reverse:forward:tcp:47800;tcp:47800`. If no adb server is running it
starts one (`adb start-server`, at most once per 10 s). Measured: after `adb kill-server` the phone
is streaming again in ~7 s, ~5 s of which is adb starting up.
