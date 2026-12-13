<#
.SYNOPSIS
  Fetches the pinned ffmpeg build used as Overworld's Tauri sidecar.

.DESCRIPTION
  Downloads the pinned BtbN FFmpeg-Builds LGPL release asset, verifies the archive's
  SHA-256, extracts bin/ffmpeg.exe, verifies its SHA-256 and writes it to
  src-tauri/binaries/ffmpeg-x86_64-pc-windows-msvc.exe.

  Idempotent: if the target already exists with the expected hash, nothing is downloaded.
  Any hash mismatch stops the script with an error and leaves no partial file behind.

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
$ZipSha256 = 'B6542FBB6D391BAB3C52F77210E2403B3804B90241C3099F8497D8F4CA772536'
$ExeEntry  = 'ffmpeg-n9.1-7-gb19b76de55-win64-lgpl-9.1/bin/ffmpeg.exe'
$ExeSha256 = '4924D3C588793824472614CAA2F081BDF59C76BCEC7FD9F2943B5A70858F6722'

$repoRoot  = Split-Path -Parent $PSScriptRoot
$targetDir = Join-Path $repoRoot 'src-tauri\binaries'
$target    = Join-Path $targetDir 'ffmpeg-x86_64-pc-windows-msvc.exe'

function Get-Sha256([string]$Path) { (Get-FileHash -LiteralPath $Path -Algorithm SHA256).Hash.ToUpperInvariant() }

if (Test-Path -LiteralPath $target) {
    $have = Get-Sha256 $target
    if ($have -eq $ExeSha256) {
        Write-Host "ffmpeg $Version already present: $target"
        exit 0
    }
    Write-Warning "Existing $target has SHA-256 $have, expected $ExeSha256; replacing it."
}

New-Item -ItemType Directory -Force -Path $targetDir | Out-Null
$work = Join-Path ([IO.Path]::GetTempPath()) ("overworld-ffmpeg-" + [Guid]::NewGuid().ToString('N'))
New-Item -ItemType Directory -Path $work | Out-Null
try {
    $zip = Join-Path $work 'ffmpeg.zip'
    Write-Host "Downloading $Url"
    [Net.ServicePointManager]::SecurityProtocol = [Net.ServicePointManager]::SecurityProtocol -bor [Net.SecurityProtocolType]::Tls12
    $oldProgress = $ProgressPreference
    $ProgressPreference = 'SilentlyContinue'   # the progress bar makes Invoke-WebRequest very slow in Windows PowerShell
    try { Invoke-WebRequest -Uri $Url -OutFile $zip -UseBasicParsing } finally { $ProgressPreference = $oldProgress }

    $zipHash = Get-Sha256 $zip
    if ($zipHash -ne $ZipSha256) {
        throw "SHA-256 mismatch for downloaded archive: got $zipHash, expected $ZipSha256. Refusing to use it."
    }

    Add-Type -AssemblyName System.IO.Compression.FileSystem
    $tmpExe = Join-Path $work 'ffmpeg.exe'
    $archive = [IO.Compression.ZipFile]::OpenRead($zip)
    try {
        $entry = $archive.GetEntry($ExeEntry)
        if ($null -eq $entry) { throw "Archive does not contain $ExeEntry." }
        [IO.Compression.ZipFileExtensions]::ExtractToFile($entry, $tmpExe, $true)
    } finally { $archive.Dispose() }

    $exeHash = Get-Sha256 $tmpExe
    if ($exeHash -ne $ExeSha256) {
        throw "SHA-256 mismatch for extracted ffmpeg.exe: got $exeHash, expected $ExeSha256. Refusing to install it."
    }

    Move-Item -LiteralPath $tmpExe -Destination $target -Force
    Write-Host "Installed ffmpeg $Version to $target"
}
finally {
    Remove-Item -LiteralPath $work -Recurse -Force -ErrorAction SilentlyContinue
}

