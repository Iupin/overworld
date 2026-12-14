<#
.SYNOPSIS
  Collects the files of an Overworld release into release\v<version>\ and writes its
  updater manifest, latest.json.

.DESCRIPTION
  Run after a signed build (`npm run tauri build` with TAURI_SIGNING_PRIVATE_KEY set; see
  docs/release-checklist.md). The script:
    1. reads the version from src-tauri/tauri.conf.json and checks package.json and
       src-tauri/Cargo.toml say the same;
    2. finds the installer Overworld_<version>_x64-setup.exe and its updater signature
       (.sig) in src-tauri/target/release/bundle/nsis, and checks the signature was made for
       this file and this version (its trusted comment);
    3. copies both to release\v<version>\ (git-ignored) and writes latest.json there:
         version    the app version
         notes      the text of docs/releases/v<version>.md
         pub_date   now, RFC 3339 (UTC)
         platforms  windows-x86_64: signature (the .sig file's text), url (the GitHub
                    download address of the uploaded installer) and size (bytes; read by
                    Overworld's update panel, ignored by the updater plugin)
    4. reads latest.json back and validates it;
    5. verifies the installer's signature cryptographically against the public key in
       src-tauri/tauri.conf.json, the way the app will (the ignored cargo test
       release_files_verify_with_our_public_key), and fails if it does not verify (an
       installer rebuilt over an older .sig, for example);
    6. prints the files to upload with their sizes and SHA-256.

  It never reads, prints or needs the updater's private key: the signature is already in the
  .sig file the build wrote.

  The installer's name has only letters, digits, dots, underscores and hyphens, so GitHub
  serves the uploaded asset under exactly that name (GitHub rewrites spaces and some other
  characters), and the address in latest.json matches it.

.PARAMETER Version
  The release version. Default: `version` in src-tauri/tauri.conf.json.
.PARAMETER BundleDir
  Where the build put the installer. Default: src-tauri\target\release\bundle\nsis.
.PARAMETER OutDir
  Where the release files go. Default: release\v<version>.
.PARAMETER NotesFile
  The release notes. Default: docs\releases\v<version>.md.
.PARAMETER Repository
  owner/name on GitHub. Default: Iupin/overworld.
.PARAMETER NoSourceChecks
  Skip the check that package.json and Cargo.toml carry the version (for tests).
.PARAMETER NoSignatureCheck
  Skip step 5 (for the script's own unit tests, whose signatures are fake). Never for a
  release: the release checklist requires the signature check.
.PARAMETER CargoExe
  The cargo executable step 5 runs. Default: cargo (a stand-in only for the script's own
  unit tests). Step 5 passes only if exactly the test release_files_verify_with_our_public_key
  ran and passed.

.EXAMPLE
  powershell -ExecutionPolicy Bypass -File scripts\make-release.ps1
#>
[CmdletBinding()]
param(
    [string]$Version,
    [string]$BundleDir,
    [string]$OutDir,
    [string]$NotesFile,
    [string]$Repository = 'Iupin/overworld',
    [switch]$NoSourceChecks,
    [switch]$NoSignatureCheck,
    # Not `$Cargo: PowerShell names ignore case, and step 1 reads Cargo.toml into `$cargo.
    [string]$CargoExe = 'cargo'
)
$SignatureTest = 'updater::tests::release_files_verify_with_our_public_key'

Set-StrictMode -Version Latest
$ErrorActionPreference = 'Stop'

$repoRoot = Split-Path -Parent $PSScriptRoot
$utf8 = New-Object System.Text.UTF8Encoding($false)

function Read-Text([string]$path) {
    return [System.IO.File]::ReadAllText($path, $utf8)
}

$conf = Read-Text (Join-Path $repoRoot 'src-tauri\tauri.conf.json') | ConvertFrom-Json
if (-not $Version) { $Version = $conf.version }
if ($Version -notmatch '^\d+\.\d+\.\d+(-[0-9A-Za-z.-]+)?$') {
    throw "Version '$Version' is not a version like 1.0.0."
}
if (-not $NoSourceChecks) {
    if ($conf.version -ne $Version) {
        throw "src-tauri/tauri.conf.json says $($conf.version), not $Version."
    }
    $package = Read-Text (Join-Path $repoRoot 'package.json') | ConvertFrom-Json
    if ($package.version -ne $Version) { throw "package.json says $($package.version), not $Version." }
    $cargo = Read-Text (Join-Path $repoRoot 'src-tauri\Cargo.toml')
    if ($cargo -notmatch "(?m)^version = `"$([regex]::Escape($Version))`"") {
        throw "src-tauri/Cargo.toml does not say version = `"$Version`"."
    }
}
if ($Repository -notmatch '^[A-Za-z0-9_.-]+/[A-Za-z0-9_.-]+$') { throw "Repository '$Repository' is not owner/name." }

if (-not $BundleDir) { $BundleDir = Join-Path $repoRoot 'src-tauri\target\release\bundle\nsis' }
if (-not $OutDir) { $OutDir = Join-Path $repoRoot "release\v$Version" }
if (-not $NotesFile) { $NotesFile = Join-Path $repoRoot "docs\releases\v$Version.md" }

$installerName = "Overworld_${Version}_x64-setup.exe"
# GitHub keeps these characters in asset names as they are; anything else may be rewritten.
if ($installerName -notmatch '^[A-Za-z0-9._-]+$') {
    throw "The installer name '$installerName' has characters GitHub would rewrite."
}
$installer = Join-Path $BundleDir $installerName
$sigPath = "$installer.sig"
if (-not (Test-Path -LiteralPath $installer -PathType Leaf)) { throw "No installer $installer. Build first (see docs/release-checklist.md)." }
if (-not (Test-Path -LiteralPath $sigPath -PathType Leaf)) { throw "No updater signature $sigPath. Build with TAURI_SIGNING_PRIVATE_KEY set." }
if (-not (Test-Path -LiteralPath $NotesFile -PathType Leaf)) { throw "No release notes $NotesFile." }

# The .sig file: base64 of a minisign signature whose trusted comment names the file and
# the version it was signed for (the updater rejects a mismatch).
$signature = (Read-Text $sigPath).Trim()
try {
    $sigText = $utf8.GetString([Convert]::FromBase64String($signature))
} catch {
    throw "$sigPath is not a base64 updater signature."
}
$trusted = ($sigText -split "`n" | Where-Object { $_ -like 'trusted comment:*' } | Select-Object -First 1)
if (-not $trusted) { throw "$sigPath has no trusted comment." }
$fields = ($trusted -replace '^trusted comment:\s*', '').Trim() -split "`t"
if ($fields -notcontains "version:$Version") { throw "$sigPath was not signed for version $Version ($trusted)." }
if ($fields -notcontains "file:$installerName") { throw "$sigPath was not signed for $installerName ($trusted)." }

$notes = (Read-Text $NotesFile) -replace "`r`n", "`n"
$notes = $notes.Trim()
if (-not $notes) { throw "$NotesFile is empty." }

New-Item -ItemType Directory -Force -Path $OutDir | Out-Null
foreach ($name in @($installerName, "$installerName.sig", 'latest.json')) {
    $old = Join-Path $OutDir $name
    if (Test-Path -LiteralPath $old) { Remove-Item -LiteralPath $old -Force }
}
Copy-Item -LiteralPath $installer -Destination (Join-Path $OutDir $installerName)
Copy-Item -LiteralPath $sigPath -Destination (Join-Path $OutDir "$installerName.sig")

$size = (Get-Item -LiteralPath $installer).Length
$url = "https://github.com/$Repository/releases/download/v$Version/$installerName"
$manifest = [ordered]@{
    version   = $Version
    notes     = $notes
    pub_date  = (Get-Date).ToUniversalTime().ToString("yyyy-MM-dd'T'HH:mm:ss'Z'", [Globalization.CultureInfo]::InvariantCulture)
    platforms = [ordered]@{
        'windows-x86_64' = [ordered]@{
            signature = $signature
            url       = $url
            size      = $size
        }
    }
}
$latest = Join-Path $OutDir 'latest.json'
[System.IO.File]::WriteAllText($latest, ($manifest | ConvertTo-Json -Depth 6), $utf8)

# Read it back and check it says what it should.
$check = Read-Text $latest | ConvertFrom-Json
$entry = $check.platforms.'windows-x86_64'
$problems = @()
if ($check.version -ne $Version) { $problems += 'version' }
if ((($check.notes -replace "`r`n", "`n").Trim()) -ne $notes) { $problems += 'notes' }
if ($check.pub_date -notmatch '^\d{4}-\d{2}-\d{2}T\d{2}:\d{2}:\d{2}Z$') { $problems += 'pub_date' }
if ($entry.signature -ne $signature) { $problems += 'signature' }
if ($entry.url -ne $url -or -not $entry.url.EndsWith("/$installerName")) { $problems += 'url' }
if ([int64]$entry.size -ne $size) { $problems += 'size' }
if ($problems.Count -gt 0) { throw "latest.json failed its check: $($problems -join ', ')." }

# The signature, checked with the public key the installed app uses.
if ($NoSignatureCheck) {
    Write-Warning "Signature check skipped (-NoSignatureCheck): these files are not checked for release."
} else {
Write-Host "Verifying the installer's signature with the public key in tauri.conf.json..."
$env:OVERWORLD_RELEASE_DIR = (Resolve-Path -LiteralPath $OutDir).Path
$cargoLog = Join-Path ([System.IO.Path]::GetTempPath()) ("overworld-make-release-{0}.log" -f [guid]::NewGuid())
$savedPreference = $ErrorActionPreference
try {
    # cargo prints its build progress on stderr (which must not stop the script); only the
    # test output (stdout) is parsed.
    $ErrorActionPreference = 'Continue'
    $testOutput = & $CargoExe test --manifest-path (Join-Path $repoRoot 'src-tauri\Cargo.toml') --lib `
        $SignatureTest -- --ignored --exact $SignatureTest 2>$cargoLog
    $exitCode = $LASTEXITCODE
} finally {
    $ErrorActionPreference = $savedPreference
    Remove-Item Env:OVERWORLD_RELEASE_DIR -ErrorAction SilentlyContinue
}
$testOutput | ForEach-Object { Write-Host "  $_" }
$text = ($testOutput | Out-String)
# Exactly this test, and it passed: a renamed or moved test runs zero tests and exits 0.
$ranOnce = $text -match ('(?m)^test ' + [regex]::Escape($SignatureTest) + ' \.\.\. ok\s*$') -and
    $text -match 'test result: ok\. 1 passed; 0 failed'
if ($exitCode -eq 0 -and -not $ranOnce) {
    throw "The signature test $SignatureTest did not run (renamed or moved?). The signature was NOT verified; fix the script before uploading anything."
}
if ($exitCode -ne 0 -and (Test-Path -LiteralPath $cargoLog)) {
    Get-Content -LiteralPath $cargoLog | Select-Object -Last 15 | ForEach-Object { Write-Host "  $_" }
}
Remove-Item -LiteralPath $cargoLog -ErrorAction SilentlyContinue
if ($exitCode -ne 0) {
    throw "The installer's signature does not verify with the public key in tauri.conf.json. Do not upload these files; rebuild with the right key."
}
Write-Host "Signature verified."
}

Write-Host ""
Write-Host "Release v$Version is ready in $OutDir"
Write-Host ""
Write-Host "Upload exactly these files to the GitHub release v$Version (names unchanged):"
foreach ($name in @($installerName, "$installerName.sig", 'latest.json')) {
    $file = Get-Item -LiteralPath (Join-Path $OutDir $name)
    $hash = (Get-FileHash -LiteralPath $file.FullName -Algorithm SHA256).Hash.ToLowerInvariant()
    Write-Host ("  [ ] {0}  ({1:N0} bytes)" -f $name, $file.Length)
    Write-Host ("      SHA-256 {0}" -f $hash)
}
Write-Host ""
Write-Host "Release body: the text of $NotesFile"
Write-Host "Installer address in latest.json: $url"
Write-Host "After publishing, check: https://github.com/$Repository/releases/latest/download/latest.json"
