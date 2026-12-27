<#
.SYNOPSIS
  Builds a Phone Deck release into dist\: the signed phone app, the Windows agent as a zip,
  and SHA256SUMS.txt.

.DESCRIPTION
  1. Agent: runs the Rust tests, builds release binaries and zips deck-agentw.exe,
     deck-agent.exe, packaging\ (notifications identity), INSTALL.md and LICENSE. The build is
     its own (target\dist): it leaves out the paths of this PC, which name its user.
  2. Phone: runs the Kotlin tests, builds the release APK (R8, unsigned), aligns it and signs it
     with -Keystore. apksigner asks for the keystore password itself, so it never passes through
     this script or its arguments. Unattended builds (CI) may set PHONEDECK_KS_PASS instead.
  3. Writes SHA256SUMS.txt.

  The version is the workspace's, in Cargo.toml; the APK gets the same one.
  Needs JAVA_HOME (JDK 17) and the Android SDK (ANDROID_HOME, or sdk.dir in android\local.properties).

.EXAMPLE
  .\scripts\release.ps1 -Keystore "$env:USERPROFILE\.android\phonedeck-release.jks"
#>
param(
    [Parameter(Mandatory)] [string]$Keystore,
    [string]$Alias = 'phonedeck'
)
$ErrorActionPreference = 'Stop'
$root = Split-Path $PSScriptRoot
Set-Location $root

function Step([string]$what) { Write-Host "`n== $what" -ForegroundColor Cyan }
function Check([string]$what) { if ($LASTEXITCODE) { throw "$what failed ($LASTEXITCODE)" } }

if (-not (Test-Path $Keystore)) { throw "keystore not found: $Keystore" }
if (-not $env:JAVA_HOME) { throw 'JAVA_HOME is not set (JDK 17)' }
$sdk = $env:ANDROID_HOME
if (-not $sdk) {
    $props = Join-Path $root 'android\local.properties'
    if (Test-Path $props) {
        $line = Select-String -Path $props -Pattern '^sdk\.dir=(.+)$' | Select-Object -First 1
        if ($line) { $sdk = $line.Matches[0].Groups[1].Value -replace '\\\\', '\' -replace '\\:', ':' }
    }
}
if (-not $sdk) { throw 'Android SDK not found: set ANDROID_HOME' }
$tools = Get-ChildItem (Join-Path $sdk 'build-tools') -Directory | Sort-Object { [version]$_.Name } | Select-Object -Last 1
if (-not $tools) { throw "no build-tools in $sdk" }
$apksigner = Join-Path $tools.FullName 'apksigner.bat'
$zipalign = Join-Path $tools.FullName 'zipalign.exe'

$version = (Select-String -Path (Join-Path $root 'Cargo.toml') -Pattern '^version\s*=\s*"(\d+\.\d+\.\d+)"' |
    Select-Object -First 1).Matches[0].Groups[1].Value
$dist = Join-Path $root 'dist'
if (Test-Path $dist) { Remove-Item $dist -Recurse -Force }
New-Item -ItemType Directory $dist | Out-Null
Write-Host "Phone Deck $version -> $dist"

Step 'agent: tests and release build'
cargo test -q --workspace; Check 'cargo test'
# Panic messages hold source paths, "C:\Users\<name>\.cargo\..." among them: replace what they start with.
$cargoHome = if ($env:CARGO_HOME) { $env:CARGO_HOME } else { Join-Path $env:USERPROFILE '.cargo' }
$remap = @("$env:USERPROFILE=~", "$cargoHome=cargo", "$root=phone-deck") | ForEach-Object { "--remap-path-prefix=$_" }
$env:CARGO_ENCODED_RUSTFLAGS = $remap -join [char]0x1f
try {
    cargo build -q --release -p deck-agent --target-dir target\dist; Check 'cargo build'
} finally { Remove-Item Env:CARGO_ENCODED_RUSTFLAGS }
$programs = 'deck-agentw.exe', 'deck-agent.exe' | ForEach-Object { "target\dist\release\$_" }
foreach ($p in $programs) {
    $latin = [Text.Encoding]::GetEncoding(28591).GetString([IO.File]::ReadAllBytes((Join-Path $root $p)))
    if ($latin.Contains($env:USERPROFILE)) { throw "$p still holds the path $env:USERPROFILE" }
}

Step 'agent: zip'
$stage = Join-Path $dist "PhoneDeck-agent-$version"
New-Item -ItemType Directory $stage, (Join-Path $stage 'packaging') | Out-Null
Copy-Item $programs $stage
Copy-Item packaging\AppxManifest.xml, packaging\package.ps1, packaging\README.md (Join-Path $stage 'packaging')
Copy-Item packaging\INSTALL.md, LICENSE $stage
$zip = Join-Path $dist "PhoneDeck-agent-$version-windows-x64.zip"
# Entry by entry: Windows PowerShell's Compress-Archive and ZipFile write "packaging\..." names,
# which break the zip format everywhere but Windows.
Add-Type -AssemblyName System.IO.Compression, System.IO.Compression.FileSystem
$fs = [IO.File]::Open($zip, [IO.FileMode]::CreateNew)
$archive = New-Object IO.Compression.ZipArchive($fs, [IO.Compression.ZipArchiveMode]::Create)
try {
    Get-ChildItem $stage -Recurse -File | ForEach-Object {
        $name = $_.FullName.Substring($stage.Length + 1).Replace('\', '/')
        [IO.Compression.ZipFileExtensions]::CreateEntryFromFile($archive, $_.FullName, $name, 'Optimal') | Out-Null
    }
} finally {
    $archive.Dispose()
    $fs.Dispose()
}
Remove-Item $stage -Recurse -Force

Step 'phone: tests and release build (R8)'
Push-Location android
try {
    .\gradlew.bat -q testDebugUnitTest assembleRelease; Check 'gradle'
} finally { Pop-Location }
$unsigned = Get-ChildItem android\app\build\outputs\apk\release\*-unsigned.apk | Select-Object -First 1
if (-not $unsigned) { throw 'no unsigned release APK' }

Step "phone: align and sign with $Keystore ($Alias)"
$aligned = Join-Path $dist 'aligned.apk'
$apk = Join-Path $dist "PhoneDeck-$version.apk"
& $zipalign -f -p 4 $unsigned.FullName $aligned; Check 'zipalign'
$pass = if ($env:PHONEDECK_KS_PASS) { @('--ks-pass', 'env:PHONEDECK_KS_PASS') } else { @() }
& $apksigner sign --ks $Keystore --ks-key-alias $Alias @pass --out $apk $aligned; Check 'apksigner sign'
Remove-Item $aligned
Remove-Item "$apk.idsig" -ErrorAction SilentlyContinue
& $apksigner verify --print-certs $apk; Check 'apksigner verify'

Step 'checksums'
$sums = Get-ChildItem $dist -File | Where-Object Name -ne 'SHA256SUMS.txt' | ForEach-Object {
    '{0}  {1}' -f (Get-FileHash $_.FullName -Algorithm SHA256).Hash.ToLower(), $_.Name
}
# LF line endings: `sha256sum -c` (Linux, macOS, Git Bash) would read a CR as part of the file name.
[IO.File]::WriteAllText((Join-Path $dist 'SHA256SUMS.txt'), (($sums -join "`n") + "`n"))
Get-ChildItem $dist | ForEach-Object { Write-Host ('{0,10}  {1}' -f $_.Length, $_.Name) }
Write-Host "Done. Publish with: gh release create v$version (Get-ChildItem dist).FullName --prerelease --title `"Phone Deck $version`" --notes-file <notes>"
