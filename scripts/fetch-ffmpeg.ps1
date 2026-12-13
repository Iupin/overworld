<#
.SYNOPSIS
  Fetches the pinned ffmpeg build used as Overworld's Tauri sidecar, and its licence text.

.DESCRIPTION
  Downloads the pinned BtbN FFmpeg-Builds LGPL release asset, verifies the archive's
  SHA-256, extracts from that verified archive:
    - bin/ffmpeg.exe  -> src-tauri/binaries/ffmpeg-x86_64-pc-windows-msvc.exe
    - LICENSE.txt     -> src-tauri/resources/FFMPEG-LICENSE.txt
  and verifies each extracted file's SHA-256 before putting it in place.

  If the primary URL fails (download error or hash mismatch) and $MirrorUrl is set, the
  mirror is tried with the same hash check.

  Idempotent: if both targets already exist with the expected hashes, nothing is
  downloaded. Any hash mismatch stops the script with an error and leaves no partial file
  behind.

  Pinned build (see docs/research/2026-12-ffmpeg-capture.md, section 9):
    ffmpeg n9.1-7-gb19b76de55 (release/9.1 branch, commit b19b76de55), BtbN win64-lgpl-9.1,
    LGPL v3 (--enable-version3), built 2026-11-30.
    Source: https://github.com/FFmpeg/FFmpeg/tree/b19b76de5528db185d0887a931957afbb16d3194
    Build recipe: https://github.com/FFmpeg-Builds/FFmpeg-Builds (formerly BtbN/FFmpeg-Builds)
#>
[CmdletBinding()]
param()

Set-StrictMode -Version Latest
$ErrorActionPreference = 'Stop'

$Version   = 'n9.1-7-gb19b76de55-20261130'
$Url       = 'https://github.com/FFmpeg-Builds/FFmpeg-Builds/releases/download/autobuild-2026-11-30-12-45/ffmpeg-n9.1-7-gb19b76de55-win64-lgpl-9.1.zip'
# ---------------------------------------------------------------------------------------
# OPTIONAL MIRROR: a copy of the same zip in a location the project controls. Tried only
# when the primary URL fails; it must have the same SHA-256 ($ZipSha256). Empty = none.
$MirrorUrl = ''
# ---------------------------------------------------------------------------------------
$ZipSha256 = 'B6542FBB6D391BAB3C52F77210E2403B3804B90241C3099F8497D8F4CA772536'
$ArchiveRoot = 'ffmpeg-n9.1-7-gb19b76de55-win64-lgpl-9.1'
$ExeEntry  = "$ArchiveRoot/bin/ffmpeg.exe"
$ExeSha256 = '4924D3C588793824472614CAA2F081BDF59C76BCEC7FD9F2943B5A70858F6722'
$LicenseEntry  = "$ArchiveRoot/LICENSE.txt"
$LicenseSha256 = 'DA7EABB7BAFDF7D3AE5E9F223AA5BDC1EECE45AC569DC21B3B037520B4464768'

$repoRoot  = Split-Path -Parent $PSScriptRoot
$files = @(
    [pscustomobject]@{
        Entry  = $ExeEntry
        Sha256 = $ExeSha256
        Target = Join-Path $repoRoot 'src-tauri\binaries\ffmpeg-x86_64-pc-windows-msvc.exe'
    },
    [pscustomobject]@{
        Entry  = $LicenseEntry
        Sha256 = $LicenseSha256
        Target = Join-Path $repoRoot 'src-tauri\resources\FFMPEG-LICENSE.txt'
    }
)

function Get-Sha256([string]$Path) { (Get-FileHash -LiteralPath $Path -Algorithm SHA256).Hash.ToUpperInvariant() }

$needed = @()
foreach ($f in $files) {
    if (Test-Path -LiteralPath $f.Target) {
        $have = Get-Sha256 $f.Target
        if ($have -eq $f.Sha256) {
            Write-Host "Already present: $($f.Target)"
            continue
        }
        Write-Warning "Existing $($f.Target) has SHA-256 $have, expected $($f.Sha256); replacing it."
    }
    $needed += $f
}
if ($needed.Count -eq 0) {
    Write-Host "ffmpeg $Version and its licence are present."
    exit 0
}

# Downloads $From to $To and checks the archive hash; returns $true only for a verified file.
function Get-VerifiedArchive([string]$From, [string]$To) {
    Write-Host "Downloading $From"
    try {
        $oldProgress = $ProgressPreference
        $ProgressPreference = 'SilentlyContinue'   # the progress bar makes Invoke-WebRequest very slow in Windows PowerShell
        try { Invoke-WebRequest -Uri $From -OutFile $To -UseBasicParsing } finally { $ProgressPreference = $oldProgress }
    } catch {
        Write-Warning "Download failed: $($_.Exception.Message)"
        return $false
    }
    $zipHash = Get-Sha256 $To
    if ($zipHash -ne $ZipSha256) {
        Write-Warning "SHA-256 mismatch for $From`: got $zipHash, expected $ZipSha256. Not using it."
        Remove-Item -LiteralPath $To -Force -ErrorAction SilentlyContinue
        return $false
    }
    return $true
}

$work = Join-Path ([IO.Path]::GetTempPath()) ("overworld-ffmpeg-" + [Guid]::NewGuid().ToString('N'))
New-Item -ItemType Directory -Path $work | Out-Null
try {
    [Net.ServicePointManager]::SecurityProtocol = [Net.ServicePointManager]::SecurityProtocol -bor [Net.SecurityProtocolType]::Tls12
    $zip = Join-Path $work 'ffmpeg.zip'
    $sources = @($Url)
    if ($MirrorUrl) { $sources += $MirrorUrl }
    $verified = $false
    foreach ($source in $sources) {
        if (Get-VerifiedArchive $source $zip) { $verified = $true; break }
    }
    if (-not $verified) {
        throw "Could not get a verified copy of the pinned ffmpeg archive (SHA-256 $ZipSha256) from: $($sources -join ', ')."
    }

    Add-Type -AssemblyName System.IO.Compression.FileSystem
    $archive = [IO.Compression.ZipFile]::OpenRead($zip)
    try {
        $extracted = @()
        foreach ($f in $needed) {
            $entry = $archive.GetEntry($f.Entry)
            if ($null -eq $entry) { throw "Archive does not contain $($f.Entry)." }
            $tmp = Join-Path $work ([IO.Path]::GetFileName($f.Target))
            [IO.Compression.ZipFileExtensions]::ExtractToFile($entry, $tmp, $true)
            $hash = Get-Sha256 $tmp
            if ($hash -ne $f.Sha256) {
                throw "SHA-256 mismatch for extracted $($f.Entry): got $hash, expected $($f.Sha256). Refusing to install it."
            }
            $extracted += [pscustomobject]@{ Temp = $tmp; Target = $f.Target }
        }
    } finally { $archive.Dispose() }

    # Every file verified: put them in place.
    foreach ($x in $extracted) {
        New-Item -ItemType Directory -Force -Path (Split-Path -Parent $x.Target) | Out-Null
        Move-Item -LiteralPath $x.Temp -Destination $x.Target -Force
        Write-Host "Installed $($x.Target)"
    }
    Write-Host "ffmpeg $Version and its licence are in place."
}
finally {
    Remove-Item -LiteralPath $work -Recurse -Force -ErrorAction SilentlyContinue
}
