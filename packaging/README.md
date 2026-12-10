# Package identity (for Windows notifications)

Windows lets an app read notifications (`UserNotificationListener`) only when it has **package
identity**. The agent gets it from a *sparse package* ("packaging with external location"): a
signed MSIX that contains no program files and only says "the `deck-agentw.exe` in
`%LOCALAPPDATA%\PhoneDeck\app` belongs to package `PhoneDeck.Agent`". Everything else in the agent
works without it. The exe sits in its own `app` folder because that folder becomes the package's
install location; the log and `deck.toml` live one level up.

Run these steps from your own terminal, not from a terminal inside another packaged app: such a
process inherits that app's file virtualization, and the files would never reach the real folder.

Pieces:

| File | Role |
|---|---|
| `AppxManifest.xml` | Package identity, the `userNotificationListener` capability, `AllowExternalContent` |
| `../crates/agent/deck-agentw.manifest` | Embedded into `deck-agentw.exe` by `build.rs`; names the package |
| `package.ps1` | Builds, signs and (with `-Register`) registers the package |

`Publisher` / `publisher` in both manifests must equal the certificate subject `CN=PhoneDeck Local Dev`.

## Setup (once per machine)

```powershell
cargo build --release
.\target\release\deck-agent.exe --install --adb <path to adb.exe>
.\packaging\package.ps1
```

The script creates a self-signed code-signing certificate in `CurrentUser\My` with a
**non-exportable** private key, signs the package and exports the public part to
`target\package\PhoneDeck.cer`. Windows installs a package only if its certificate is trusted, so
once, **in PowerShell run as administrator**:

```powershell
Import-Certificate -FilePath 'W:\...\Phone-Deck\target\package\PhoneDeck.cer' -CertStoreLocation Cert:\LocalMachine\TrustedPeople
```

Then, as your normal user:

```powershell
.\packaging\package.ps1 -Register
```

Quit the agent from the tray and start it again. The log shows `running as package PhoneDeck.Agent_...`.
Windows asks for consent to read notifications, or use Settings → Privacy & security →
Notifications.

To check the whole path, let the installed agent post a sample notification under its own
identity (with a code and a link, so all actions show up on the phone):

```powershell
& "$env:LOCALAPPDATA\PhoneDeck\app\deck-agentw.exe" --test-notification
```

Clicking that notification on the PC starts the agent again; the second copy sees the port taken
and exits at once.

Updating the agent later needs no re-signing: the package does not contain the exe. After a change
to `AppxManifest.xml`, bump its `Version`: Windows reuses an already staged package of the same
version and silently ignores the new manifest.

## Security notes

- The private key never leaves your user account (non-exportable). Anyone who can run code as you
  could still sign with it, and the machine trusts what it signs. Remove the trust when you stop
  using Phone Deck:
  `Get-ChildItem Cert:\LocalMachine\TrustedPeople | ? Subject -eq 'CN=PhoneDeck Local Dev' | Remove-Item` (admin),
  and `Get-ChildItem Cert:\CurrentUser\My | ? Subject -eq 'CN=PhoneDeck Local Dev' | Remove-Item`.
- Unregister the package: `Get-AppxPackage PhoneDeck.Agent | Remove-AppxPackage`.
