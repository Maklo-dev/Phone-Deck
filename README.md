# Phone Deck

![A phone lying next to the keyboard, showing charts of the PC](docs/img/phone-charts.png)

Phone Deck turns an old Android phone into a control panel for your Windows PC: live charts, buttons for
your programs, OBS, DaVinci Resolve, volume and notifications. It runs over a USB cable, with no account
and no cloud.

**[Website](https://maklo-dev.github.io/Phone-Deck/)** ·
**[Strona po polsku](https://maklo-dev.github.io/Phone-Deck/pl/)** ·
**[Download](https://github.com/Maklo-dev/Phone-Deck/releases)** ·
[Guide](docs/guide.md) · [How it works inside](docs/internals.md)

> **Early beta.** It was built and tested on one PC and one phone. The app is in Polish for now.
> [Tell us what broke](https://github.com/Maklo-dev/Phone-Deck/issues).

## What it does

- **Charts** of CPU (every core), RAM, NVIDIA graphics, network, disks and the phone's battery, from one
  minute to 30 days. The history is kept on the phone.
- **A deck of buttons** with a tab for Discord, the browser, Steam, OBS, DaVinci Resolve, Spotify and
  Windows. The tab of the program in front opens by itself. Your own buttons go into one text file.
- **OBS** live: recording and streaming with their time, scenes under their own names, a mute button for
  every sound source.
- **DaVinci Resolve** with the shortcuts you have set there, your own keyboard preset included.
- **Volume** per program, and one button that mutes the microphone everywhere.
- **Windows notifications**: read them, copy a login code to the PC, open a link there.
- **Power**: lock, sleep, restart, shut down; and one button that wakes the PC when it is off.
- **Kind to the PC and the phone**: about 0.1% of one CPU core, 1.4 MB of memory while no phone is
  connected; a black, dimming, slowly shifting screen that does not burn in.

![The OBS tab: recording, replay buffer on, four scenes](docs/img/phone-obs.png)

## Install

You need Windows 10 or 11, a phone with Android 5.0 or newer and a USB cable.

1. PC: `winget install Google.PlatformTools`, unzip `PhoneDeck-agent-...-windows-x64.zip` from
   [Releases](https://github.com/Maklo-dev/Phone-Deck/releases), and in that folder, in a new PowerShell
   window, run `.\deck-agent.exe --install`.
2. Phone: install `PhoneDeck-....apk`, turn on USB debugging, connect the cable and allow this PC.

The two pair by themselves. Every step in detail, updating and removing:
[packaging/INSTALL.md](packaging/INSTALL.md).

## Privacy and safety

- Nothing leaves your desk: the PC and the phone talk over the cable. No server, no account, no
  statistics.
- Only the Phone Deck app gets in. Other apps on the phone can reach the same port, so the app has to
  prove it holds a key that the PC gave it over adb ([how](docs/internals.md#pairing)).
- The phone presses buttons by number and never sends keys or commands; what a button does is defined on
  the PC.
- USB debugging lets a PC you allow do a lot with the phone. Allow only your own, and turn it off when
  you stop using Phone Deck.

## Known limits

- The interface is in Polish.
- Graphics charts need an NVIDIA card; AMD and Intel are not read yet.
- Windows notifications need [one more setup step](packaging/README.md).
- Sleep, restart, shutdown and waking the PC from the phone have not been tried on a real PC yet.
  Waking a PC that is off also needs a network cable and usually a BIOS setting.
- The programs are not code-signed, so Windows may warn before it runs them.

## Build it yourself

The agent needs [Rust](https://rustup.rs) with the MSVC tools; the app needs JDK 17 and the Android SDK
(`ANDROID_HOME`, or `sdk.dir` in `android/local.properties`).

```powershell
cargo build --release
.\target\release\deck-agent.exe            # runs in the console; --help lists the options

cd android
.\gradlew.bat installDebug                  # builds the app and puts it on the connected phone
```

Tests: `cargo test --workspace` and `.\gradlew.bat testDebugUnitTest`. No Windows at hand?
`python scripts/demo_agent.py` pretends to be a PC with made-up data, enough to work on the app.

| Folder | What it is |
|---|---|
| `crates/agent` | the Windows agent |
| `crates/proto`, `proto-vectors` | the protocol, and golden files both sides are tested against |
| `crates/probe` | a test client for the console |
| `android` | the phone app: Kotlin, no libraries |
| `packaging`, `scripts` | install notes, the notifications package, making a release |
| `docs` | [guide](docs/guide.md), [internals](docs/internals.md) and the website |

Bug reports, ideas and pull requests are welcome. For a bigger change, please open an issue first.

## License

[MIT](LICENSE) © Maklo. Phone Deck is not affiliated with OBS, Blackmagic Design, Discord, Valve,
Spotify, NVIDIA or Microsoft; their names belong to them.
