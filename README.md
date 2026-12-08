# Phone-Deck

Turn an old phone into a PC info & control panel: live metrics, notifications, media and app control.

The PC side is a tiny Rust agent that only **collects and forwards** data. Everything else
(rendering, charts, history, rules, layouts) runs on the phone, so the PC pays almost nothing.

## Status

- [x] Metrics agent (Windows): CPU total + per core, RAM, network, disk, NVIDIA GPU
- [x] Wire protocol (self-describing catalog + delta frames, postcard)
- [x] `deck-probe`: desktop client that stands in for the phone
- [x] Android app, basic: live text view of every metric (plain Kotlin, no AndroidX, minSdk 21)
- [ ] Android app UI (tiles, charts, layouts)
- [ ] Notifications, media control, per-app volume, macros

## Layout

| Crate | What it is |
|---|---|
| `crates/proto` | Wire protocol shared by agent and phone |
| `crates/agent` | Windows agent: sensors, EcoQoS, TCP server on `127.0.0.1:47800` |
| `crates/probe` | Test client: prints values and wire stats |
| `android` | Phone app: hand-written postcard decoder (`Proto.kt`), reconnecting client, text screen |

## Protocol

Framing is `u32 LE length + postcard body`.

1. Phone connects and sends `Subscribe { interval_ms }`.
2. Agent answers `Hello` with the metric catalog: `id, key, unit, scale` (real value = raw / scale).
3. Agent streams `Frame { t_ms, changes: [(id, raw)] }` holding only the values that changed.
4. `Pause` stops sampling entirely (phone screen off); `Subscribe` resumes.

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
| RAM, no phone connected | 38 MB WS / 29 MB private | **0.2 MB / 1.0 MB** |
| RAM, after the phone left | 38 MB / 29 MB | 0.5 MB / 1.7 MB |
| RAM, streaming | 38 MB / 29 MB | 26 MB / 22 MB (mostly NVML) |

~1 M cycles every 250 ms is about 0.1% of one core. Wire traffic is 60-100 B per frame.
The most expensive sensor left is network (`GetIfEntry2`, ~0.2 M cycles per adapter): Windows
has no cheaper public API for interface counters.

## Build & run

```powershell
cargo build --release
.\target\release\deck-agent.exe          # optional: port as first argument, --no-eco
.\target\release\deck-agent.exe --bench  # per-sensor cost: [interval_ms=250] [rounds=40]
.\target\release\deck-probe.exe 500 10   # interval_ms, seconds, [--quiet] [--port N]
```

### Phone app

Needs JDK 17 and the Android SDK (`local.properties` with `sdk.dir`, or `ANDROID_HOME`).

```powershell
cd android
.\gradlew.bat assembleDebug
adb install -r app\build\outputs\apk\debug\app-debug.apk
```

Phone over USB (USB debugging on):

```powershell
adb reverse tcp:47800 tcp:47800
```

The app connects to `127.0.0.1:47800` on the phone, which adb forwards to the agent. It reconnects
every 2 s, and disconnects when it goes to the background, so the agent releases its sensors.
`adb reverse` has to be set again after the phone is unplugged.
