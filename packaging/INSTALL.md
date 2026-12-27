# Installing Phone Deck

A release has three files: the phone app (`PhoneDeck-<version>.apk`), the Windows agent
(`PhoneDeck-agent-<version>-windows-x64.zip`) and `SHA256SUMS.txt`. Use the app and the agent of
the same release: the phone refuses an agent that speaks another protocol version.

## PC (Windows 10 or 11, 64-bit)

1. Install adb, the tool that talks to the phone over USB. In PowerShell:

   ```powershell
   winget install Google.PlatformTools
   ```

   (or unzip [platform-tools](https://developer.android.com/tools/releases/platform-tools) yourself).
2. Unzip the agent anywhere. Open a **new** PowerShell window in that folder and run:

   ```powershell
   .\deck-agent.exe --install
   ```

   It copies `deck-agentw.exe` to `%LOCALAPPDATA%\PhoneDeck\app`, starts it now and with every start of
   Windows; no administrator needed. Look for the Phone Deck icon by the clock. If it did not find
   adb, tell it where it is: `--install --adb "C:\path\to\adb.exe"`.

The beta is not code-signed, so Windows SmartScreen may ask before it runs the agent: *More info*,
*Run anyway*. To check that a download is intact, compare `Get-FileHash <file>` with `SHA256SUMS.txt`.

## Phone (Android 5.0 or newer)

1. Open the APK on the phone and allow installing from that source when asked.
2. Turn on USB debugging: Settings, About phone, tap *Build number* seven times, then Developer options.
   (Xiaomi, Redmi and POCO: tap *OS version*; the switch is under Additional settings.)
3. Connect the phone to the PC with a cable that carries data and allow debugging from this PC.

That is all: the agent sets up the connection, and the phone and the PC pair by themselves in a few
seconds.

## Windows notifications (optional)

Windows lets only packaged programs read notifications, so the agent needs a small package signed on
your own PC: see `packaging\README.md`. It takes the Windows SDK and one step as administrator.

## Update and remove

- Update: quit the agent from its icon by the clock, run the new `.\deck-agent.exe --install`, and
  install the new APK over the old one. Settings and chart history stay.
- Remove: quit the agent, run `.\deck-agent.exe --uninstall`, delete `%LOCALAPPDATA%\PhoneDeck`, and
  uninstall the app. If you made the notifications package, remove it as `packaging\README.md` says.

An app you built yourself (signed with your debug key) cannot be updated with the release APK:
uninstall it first. Its chart history and settings go with it.
