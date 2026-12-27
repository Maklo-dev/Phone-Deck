# Phone Deck: how it works inside

For people who want to change it. Using it is in [guide.md](guide.md).

```
Windows PC                                       Android phone
deck-agentw.exe  -- 127.0.0.1:47800 --  adb  ==USB==  adbd  -- 127.0.0.1:47800 --  Phone Deck app
sensors, buttons,                     (adb reverse)                             charts, history,
OBS, Resolve, ...                                                               layout, drawing
```

| Folder | What it is |
|---|---|
| `crates/proto` | Wire protocol shared by agent and phone |
| `crates/agent` | Windows agent: sensors, EcoQoS, adb watcher, tray, pairing (`auth.rs`), deck with app sections (`sections.toml`), app in front, microphone, OBS (`obs.rs` over a small WebSocket client, `ws.rs`), DaVinci Resolve's keys (`resolve.rs`), Wake-on-LAN target, TCP server on `127.0.0.1:47800`. Two exes: `deck-agent` (console) and `deck-agentw` (no window, for autostart) |
| `crates/probe` | Test client: prints values and wire stats; needs an agent started with `--no-auth` |
| `android` | Phone app: hand-written postcard decoder (`Proto.kt`), pairing (`Pairing.kt`), reconnecting client, history in memory (`History.kt`) and on disk (`HistoryStore.kt`), chart tiles (`Tiles.kt`, `ChartView.kt`), power button and Wake-on-LAN (`PowerView.kt`, `Wake.kt`), text list |
| `scripts` | `release.ps1` builds a release; `demo_agent.py` is a pretend agent with made-up data, for working on the app without Windows and for screenshots |
| `docs` | this documentation and the website |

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

| | first version | now |
|---|---|---|
| CPU per sample, every 250 ms | 2.6-3.0 M cycles | **~1.0 M cycles** |
| CPU per sample, every 1000 ms | 2.6-3.0 M cycles | ~1.5 M cycles |
| GPU sensor | 1.9 M cycles | 0.36-0.48 M |
| Disk sensor | 0.45 M cycles (PDH) | 0.04 M (ioctl) |
| RAM, no phone connected | 38 MB, 29 MB committed | **1.4 MB**, 2.4 MB committed |
| RAM, streaming | 38 MB, 29 MB committed | 24 MB, 26 MB committed (mostly NVML) |

The phone asks for a sample every 500 ms: about 1.1 M cycles each, so about 0.1% of one core. Wire
traffic is 60-100 B per frame.
The most expensive sensor left is network (`GetIfEntry2`, ~0.2 M cycles per adapter): Windows
has no cheaper public API for interface counters.

## Pairing

`adb reverse` opens the agent's port on the phone's localhost, and every app there may connect to it.
So before the agent says anything about the PC, or loads a sensor, it wants proof that it talks to the
Phone Deck app (`crates/agent/src/auth.rs`, `Pairing.kt`):

1. The phone subscribes; the agent answers with `Challenge { version, nonce }`, 16 random bytes.
2. The phone sends `Auth { proof }`: HMAC-SHA256 of the nonce with the pairing key. A right answer opens
   the session. A client that says nothing for 5 s is dropped, so it cannot keep the phone out.
3. On a wrong answer (a new phone, another PC) the agent sends the key to the app over adb and hangs up:
   `am broadcast -n dev.maklo.phonedeck/.PairReceiver --es key ...` in adb's shell, at most once in 10 s.
   The receiver takes broadcasts only from senders that hold `android.permission.DUMP`: adb's shell has
   it, apps cannot get it. The phone stores the key and connects again, about a second later.

The key is 32 random bytes in `%LOCALAPPDATA%\PhoneDeck\pairing.key`; delete the file to make a new one.
It never goes through the port, so an app that takes the port and plays the agent does not learn it.
What pairing does not cover: programs running on the PC as the same user, which can read the key file
(and everything else of yours) anyway, and whoever controls adb.

## Protocol

Framing is `u32 LE length + postcard body`.

1. Phone connects and sends `Subscribe { interval_ms }`; the agent asks for proof that it is the paired
   app (`Challenge`, answered with `Auth`: see [Pairing](#pairing)).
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

`Challenge` and `Hello` carry `PROTOCOL_VERSION` (now 4: pairing). It
is bumped on every change that is not purely additive, and the phone refuses an agent with another
version ("zaktualizuj agenta lub apkę") instead of misreading its messages.

Both ends skip a whole frame they cannot decode instead of dropping the connection, so a newer
app or agent with extra messages still works with an older peer.

### Keeping Rust and Kotlin in sync

The Android app decodes and encodes postcard by hand, so both ends are tested against the same
golden files in [`proto-vectors/`](../proto-vectors/README.md):

- `cargo test -p deck-proto` fails when the Rust encoding drifts from the files
  (regenerate with `UPDATE_VECTORS=1` when the change is intentional);
- `cd android; .\gradlew.bat testDebugUnitTest` decodes every `server_*` file and must encode every
  `client_*` file byte for byte.

The vectors cover every message and unit, non-ASCII host names, multi-byte varint ids, `i64::MIN/MAX`
values, the largest timestamp and negative battery readings. GitHub Actions runs both suites on every
push, plus a Windows build and test of the whole workspace.

## How the agent keeps `adb reverse` alive

The agent talks to the adb server's own protocol on `127.0.0.1:5037` (`host:track-devices-l`), which
pushes the device list on every change, so it waits in a blocking read instead of polling. When a
phone turns `device` (plugged in, authorized, or the adb server restarted) it sends
`host:transport:<serial>` + `reverse:forward:tcp:47800;tcp:47800`. If no adb server is running it
starts one (`adb start-server`, at most once per 10 s). Measured: after `adb kill-server` the phone
is streaming again in ~7 s, ~5 s of which is adb starting up.

## Crash reports

The windowless agent has no console, so a vectored exception handler and a panic hook write
crashes with a backtrace to `agent.log`. For function names, build with
`CARGO_PROFILE_RELEASE_DEBUG=line-tables-only CARGO_PROFILE_RELEASE_STRIP=none`.

## Making a release

Each [release](https://github.com/Maklo-dev/Phone-Deck/releases) has the phone app, the agent's zip and
`SHA256SUMS.txt`. Bump `version` in the root `Cargo.toml` (the APK takes the same version and derives its
`versionCode` from it), then:

```powershell
$env:JAVA_HOME = "C:\path\to\jdk-17"
.\scripts\release.ps1 -Keystore "$env:USERPROFILE\.android\phonedeck-release.jks"
gh release create v0.2.0 (Get-ChildItem dist).FullName --prerelease --title "Phone Deck 0.2.0" --notes-file notes.md
```

The script runs both test suites, builds the agent without the paths of the PC it is built on, zips it
with the install notes, the packaging scripts and the license, builds the release APK (R8), aligns and
signs it, and writes the checksums, all into `dist\`. `apksigner` asks for the keystore password itself
(unattended builds may set `PHONEDECK_KS_PASS`): it is never stored in the build, the script or the
repository, and keystores are git-ignored. Keep the keystore and its password safe: an update must be
signed with the same key, or phones have to uninstall the app first and lose its history and settings.
