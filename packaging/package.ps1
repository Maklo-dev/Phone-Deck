<#
.SYNOPSIS
  Builds and signs the Phone Deck sparse package, optionally registers it.

.DESCRIPTION
  1. Packs AppxManifest.xml + a generated logo into target\package\PhoneDeck.msix (makeappx).
  2. Reuses or creates the signing certificate "CN=PhoneDeck Local Dev" in CurrentUser\My.
     The private key is created NON-EXPORTABLE: it cannot be copied off this account.
  3. Signs the package (signtool) and exports the public certificate to PhoneDeck.cer.
  4. With -Register: registers the package for %LOCALAPPDATA%\PhoneDeck (no admin needed),
     provided the certificate is already trusted (one-time admin step, printed below).

.EXAMPLE
  .\packaging\package.ps1 -Register
#>
param([switch]$Register)
$ErrorActionPreference = 'Stop'

$subject = 'CN=PhoneDeck Local Dev'   # must match AppxManifest.xml and crates/agent/deck-agentw.manifest
$root = Split-Path $PSScriptRoot
$out = Join-Path $root 'target\package'
$content = Join-Path $out 'content'
$msix = Join-Path $out 'PhoneDeck.msix'
$cer = Join-Path $out 'PhoneDeck.cer'
New-Item -ItemType Directory -Force $content | Out-Null
Copy-Item (Join-Path $PSScriptRoot 'AppxManifest.xml') $content -Force

# Logo required by the manifest: a plain generated tile.
Add-Type -AssemblyName System.Drawing
$bmp = New-Object System.Drawing.Bitmap 150, 150
$g = [System.Drawing.Graphics]::FromImage($bmp)
$g.Clear([System.Drawing.Color]::FromArgb(30, 58, 95))
$font = New-Object System.Drawing.Font 'Segoe UI', 48, ([System.Drawing.FontStyle]::Bold)
$fmt = New-Object System.Drawing.StringFormat; $fmt.Alignment = 'Center'; $fmt.LineAlignment = 'Center'
$g.DrawString('PD', $font, [System.Drawing.Brushes]::White, (New-Object System.Drawing.RectangleF 0, 0, 150, 150), $fmt)
$bmp.Save((Join-Path $content 'logo.png'), [System.Drawing.Imaging.ImageFormat]::Png)
$g.Dispose(); $bmp.Dispose()

# Windows SDK tools.
$tool = Get-ChildItem "${env:ProgramFiles(x86)}\Windows Kits\10\bin\*\x64\makeappx.exe" -ErrorAction SilentlyContinue |
    Sort-Object FullName | Select-Object -Last 1
if (-not $tool) { throw 'Windows SDK (makeappx.exe, signtool.exe) not found.' }
$makeappx = $tool.FullName
$signtool = Join-Path $tool.DirectoryName 'signtool.exe'

# /nv: a sparse package has no executable inside, which normal validation would reject.
& $makeappx pack /o /nv /d $content /p $msix | Out-Null
if ($LASTEXITCODE) { throw "makeappx failed ($LASTEXITCODE)" }

$cert = Get-ChildItem Cert:\CurrentUser\My | Where-Object { $_.Subject -eq $subject -and $_.HasPrivateKey } |
    Sort-Object NotAfter | Select-Object -Last 1
if (-not $cert) {
    $cert = New-SelfSignedCertificate -Type Custom -Subject $subject `
        -FriendlyName 'Phone Deck package signing (local only)' `
        -KeyUsage DigitalSignature -KeyExportPolicy NonExportable `
        -CertStoreLocation Cert:\CurrentUser\My -NotAfter (Get-Date).AddYears(5) `
        -TextExtension @('2.5.29.37={text}1.3.6.1.5.5.7.3.3', '2.5.29.19={text}')
    Write-Host "created signing certificate $($cert.Thumbprint) (private key non-exportable)"
}
Export-Certificate -Cert $cert -FilePath $cer | Out-Null

& $signtool sign /q /fd SHA256 /sha1 $cert.Thumbprint /s My $msix
if ($LASTEXITCODE) { throw "signtool failed ($LASTEXITCODE)" }
Write-Host "signed $msix with $($cert.Thumbprint)"

$trusted = Get-ChildItem Cert:\LocalMachine\TrustedPeople | Where-Object Thumbprint -eq $cert.Thumbprint
if (-not $trusted) {
    Write-Host ''
    Write-Host 'ONE-TIME STEP, in PowerShell run as administrator:'
    Write-Host "  Import-Certificate -FilePath '$cer' -CertStoreLocation Cert:\LocalMachine\TrustedPeople"
    if ($Register) { exit 2 }
    return
}

if ($Register) {
    # The exe's folder (deck-agent --install puts it there). Not the data folder above it:
    # a packaged app may not write to its own install location (log, deck.toml).
    $external = Join-Path $env:LOCALAPPDATA 'PhoneDeck\app'
    if (-not (Test-Path (Join-Path $external 'deck-agentw.exe'))) { throw "run 'deck-agent --install' first ($external\deck-agentw.exe missing)" }
    Get-AppxPackage -Name 'PhoneDeck.Agent' | Remove-AppxPackage
    Add-AppxPackage -Path $msix -ExternalLocation $external
    Write-Host "registered PhoneDeck.Agent for $external"
    Write-Host 'restart the agent (tray icon -> Zakoncz, then run deck-agent --install) to pick up the identity'
}
