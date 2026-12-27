# Phone Deck: the guide

How to install it, what every page does and how to make it yours. How it works inside is in
[internals.md](internals.md).

- [Install, update, remove](#install-update-remove)
- [Deck: buttons and tabs](#deck)
- [DaVinci Resolve](#davinci-resolve) and [OBS](#obs)
- [Now playing and volume](#now-playing-and-volume-mixer)
- [Notifications](#notifications)
- [Charts](#charts)
- [PC off: one power button](#pc-off-one-power-button)
- [The phone's screen and battery](#look-monochrome-for-an-always-on-oled)
- [When something does not work](#when-something-does-not-work)

## Install, update, remove

Step by step, for the PC and the phone: [packaging/INSTALL.md](../packaging/INSTALL.md) (the same file
is in the agent's zip).

The agent lives in `%LOCALAPPDATA%\PhoneDeck`: the program in `app`, and next to it `deck.toml` with your
buttons, `agent.log` and the pairing key. Its icon by the clock shows the phone and adb, opens the log and
quits the agent. `deck-agent.exe --help` lists every option. Only one agent runs at a time.

## Deck

Buttons are **defined on the PC**; the phone only gets the list and presses a button by its number.
It can never send keys or commands of its own.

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

### Tabs for apps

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

### DaVinci Resolve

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

### OBS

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

## Now playing and volume mixer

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

## Notifications

Windows notifications from the action center (any app, including phone notifications mirrored
by Phone Link) appear in the phone's *Powiadomienia* tab. Windows only lets apps with package
identity read them, so the agent is registered as a signed sparse package: see
[packaging/README.md](../packaging/README.md). Without it the phone shows why notifications are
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

## Charts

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

## PC off: one power button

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

## Look: monochrome for an always-on OLED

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
  charts page the time windows next to them). When the windows do not fit, they fold into the
  chosen one, which opens a menu; a phone held upright gets the bar on two lines, deck tabs on as
  many as they need and the mixer's names above their sliders.
  Connected shows just a dot; the PC's name is on the *Lista* tab. Chart text scales with the
  tile, deck buttons add columns until they all fit. Technical stats live on the *Lista* tab.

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

The top bar of the app shows level and temperature, white instead of grey while charging above 80%
and from 40 °C up. Status, voltage and current are on the *Lista* tab.

## When something does not work

| What you see | What to check |
|---|---|
| *brak połączenia* on the phone | Is the agent's icon by the clock? Its menu says what adb sees: *brak telefonu* means a cable without data lines or USB debugging off; *zezwól na debugowanie* means a prompt is waiting on the phone |
| *parowanie z PC…* and it stays | The agent could not hand the key to the app over adb. Keep the app open and plug the cable in again; the reason is in the log |
| *zaktualizuj agenta lub apkę* | The app and the agent come from different releases |
| A button does nothing in one program | That program runs as administrator: Windows does not let the agent send it keys |
| *Powiadomienia niedostępne* | The agent has no package identity yet: [packaging/README.md](../packaging/README.md) |
| GPU tiles show "–" | Only NVIDIA cards are read so far. Hold a finger on the charts to remove the tiles |
| OBS buttons say *WŁĄCZ WEBSOCKET* | OBS: *Narzędzia → Ustawienia serwera WebSocket* |

To report a problem, open an [issue](https://github.com/Maklo-dev/Phone-Deck/issues) with the version
(it is in the menu of the agent's icon), your phone and Android, and the end of `agent.log`. The log holds
no notification texts or codes, but read it before you post it: it names your phone, your network adapter
and the buttons you pressed.
