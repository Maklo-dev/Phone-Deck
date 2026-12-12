# Phone Deck: installing a release

A release has three files: the phone app (`PhoneDeck-<version>.apk`), the Windows agent
(`PhoneDeck-agent-<version>-windows-x64.zip`) and `SHA256SUMS.txt`. Use the app and the agent of
the same release: the phone refuses an agent that speaks another protocol version.

## PC (Windows 10/11, x64)

1. Install Android platform-tools if you do not have `adb.exe`:
   <https://developer.android.com/tools/releases/platform-tools>
2. Unzip the agent anywhere, then in PowerShell, in that folder:

   ```powershell
   .\deck-agent.exe --install --adb "C:\path\to\platform-tools\adb.exe"
   ```

   It copies `deck-agentw.exe` to `%LOCALAPPDATA%\PhoneDeck\app`, starts it with Windows and starts
   it now: look for the Phone Deck icon in the tray. Buttons for the deck are in
   `%LOCALAPPDATA%\PhoneDeck\deck.toml`, created with examples on the first connection.
3. Optional, for Windows notifications on the phone: the agent needs package identity, see
   `packaging\README.md` (needs the Windows SDK and one step as administrator).

To update, quit the agent from the tray and run the new `deck-agent.exe --install`. To remove it:
`.\deck-agent.exe --uninstall`, then delete `%LOCALAPPDATA%\PhoneDeck`.

## Phone (Android 5.0 or newer)

1. Copy the APK to the phone and open it (allow installing from this source when asked).
2. Turn on USB debugging (Settings → About phone → tap Build number 7 times → Developer options).
3. Connect the phone to the PC with a cable and allow the PC when the phone asks. The agent sets up
   the connection itself; the app shows the PC within a few seconds.

An app installed from a build of your own (signed with your debug key) cannot be updated with the
release APK: uninstall it first. Its chart history and settings go with it.
