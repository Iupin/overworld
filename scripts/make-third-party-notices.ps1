<#
.SYNOPSIS
  Regenerates src-tauri/resources/THIRD-PARTY-NOTICES.txt: the licence notices of every
  third-party Rust crate and npm package compiled into Overworld.

.DESCRIPTION
  Rust: `cargo metadata --locked --offline` for the Windows target (x86_64-pc-windows-msvc).
  Starting from the overworld package it follows normal dependencies only. Build
  dependencies, dev dependencies and proc-macro crates (and what only they use) run at
  compile time and are not in the program, so they are not listed. The licence files are
  read from each crate's source in the local cargo registry (no network).

  npm: the packages reachable from package.json "dependencies" (the code bundled into the
  UI), resolved through package-lock.json; licence files from node_modules.

  Licence files are the files in a package's root named LICENSE*, LICENCE*, COPYING*,
  NOTICE*, UNLICENSE*, COPYRIGHT* (or the manifest's license-file). A package without one
  stops the script with an error, unless it is listed in $KnownNoLicenceFile with where its
  licence is stated instead. Identical licence texts are printed once, at the end, and
  referenced by number.

  The file records SHA-256 hashes of Cargo.lock and package-lock.json (with LF line
  endings). src/thirdPartyNotices.test.ts fails when either lock file changes and this
  script has not been re-run.

  Run: powershell -ExecutionPolicy Bypass -File scripts\make-third-party-notices.ps1
  Needs: cargo, and node_modules installed (npm ci).
#>
[CmdletBinding()]
param()

Set-StrictMode -Version Latest
$ErrorActionPreference = 'Stop'

$repoRoot = Split-Path -Parent $PSScriptRoot
$tauriDir = Join-Path $repoRoot 'src-tauri'
$outFile  = Join-Path $tauriDir 'resources\THIRD-PARTY-NOTICES.txt'
$target   = 'x86_64-pc-windows-msvc'

# Packages that ship no licence file in their published package. For each: a note, and
# where the licence text comes from instead. 'Url' files are fetched anonymously from the
# crate's own repository at the commit its .cargo_vcs_info.json records, and cached in the
# git-ignored release/cache/licences. 'FromCrate' reuses a licence file another crate in the
# registry ships (used for the standard MPL-2.0 text, which carries no copyright line).
$KnownNoLicenceFile = @{
    'webview2-com' = @{
        Note = 'The crate declares MIT; its repository (wravery/webview2-rs, commit edc2caf) has the LICENSE file.'
        Files = @(@{ Name = 'LICENSE'; Url = 'https://raw.githubusercontent.com/wravery/webview2-rs/edc2caf886175ccaebe86078c9cfe1ae2a187328/LICENSE' })
    }
    'webview2-com-sys' = @{
        Note = 'The crate declares MIT; its repository (wravery/webview2-rs, commit edc2caf) has the LICENSE file.'
        Files = @(@{ Name = 'LICENSE'; Url = 'https://raw.githubusercontent.com/wravery/webview2-rs/edc2caf886175ccaebe86078c9cfe1ae2a187328/LICENSE' })
    }
    'alloc-stdlib' = @{
        Note = 'The crate declares BSD-3-Clause; its repository (dropbox/rust-alloc-no-stdlib, commit 0a81fd6) has the LICENSE file.'
        Files = @(@{ Name = 'LICENSE'; Url = 'https://raw.githubusercontent.com/dropbox/rust-alloc-no-stdlib/0a81fd6928ea3b33c8cd484aa4575d50ffb98012/LICENSE' })
    }
    'profiling' = @{
        Note = 'The crate declares MIT OR Apache-2.0; its repository (aclysma/profiling, commit 8271551) has the licence files.'
        Files = @(
            @{ Name = 'LICENSE-MIT'; Url = 'https://raw.githubusercontent.com/aclysma/profiling/8271551172eb6fa4cba47369aedd93790c623df9/LICENSE-MIT' },
            @{ Name = 'LICENSE-APACHE'; Url = 'https://raw.githubusercontent.com/aclysma/profiling/8271551172eb6fa4cba47369aedd93790c623df9/LICENSE-APACHE' })
    }
    'zune-inflate' = @{
        Note = 'The crate declares MIT OR Apache-2.0 OR Zlib; Overworld uses it under Zlib, whose text is in its repository (etemesi254/zune-image, commit 69502ce).'
        Files = @(@{ Name = 'LICENSE-ZLIB'; Url = 'https://raw.githubusercontent.com/etemesi254/zune-image/69502ce83fdfecdd0beefd677e2abb3781b29d98/LICENSE-ZLIB' })
    }
    'selectors' = @{
        Note = 'The crate declares MPL-2.0 and states it in each source file''s header; it ships no licence file. The standard MPL-2.0 text is reproduced (the copy shipped by cssparser).'
        Files = @(@{ Name = 'LICENSE (MPL-2.0)'; FromCrate = 'cssparser'; File = 'LICENSE' })
    }
}
$cacheDir = Join-Path $repoRoot 'release\cache\licences'

# Extra lines printed under a package's heading.
$Notes = @{
    'nnnoiseless' = 'A Rust port of RNNoise (Xiph.Org Foundation, Jean-Marc Valin), including its built-in model. Used for microphone noise suppression.'
}

$licenceName = '^(LICEN[CS]E|COPYING|NOTICE|UNLICENSE|COPYRIGHT)([-._].*)?$'

function Get-LfText([string]$Path) {
    $t = [IO.File]::ReadAllText($Path)
    $t = $t -replace "`r`n", "`n" -replace "`r", "`n"
    if ($t.Length -gt 0 -and $t[0] -eq [char]0xFEFF) { $t = $t.Substring(1) }
    $t
}
function Get-LfSha256([string]$Path) {
    $bytes = [Text.Encoding]::UTF8.GetBytes((Get-LfText $Path))
    $sha = [Security.Cryptography.SHA256]::Create()
    try { -join ($sha.ComputeHash($bytes) | ForEach-Object { $_.ToString('x2') }) } finally { $sha.Dispose() }
}

# Licence files for a package listed in $KnownNoLicenceFile, as objects with Name and FullName.
function Get-FallbackLicenceFiles([string]$Crate) {
    foreach ($f in $KnownNoLicenceFile[$Crate].Files) {
        if ($f.ContainsKey('Url')) {
            New-Item -ItemType Directory -Force -Path $cacheDir | Out-Null
            $cached = Join-Path $cacheDir (($f.Url -replace '^https://', '') -replace '[^A-Za-z0-9._-]+', '_')
            if (-not (Test-Path -LiteralPath $cached)) {
                Write-Host "Downloading $($f.Url)"
                $old = $ProgressPreference; $ProgressPreference = 'SilentlyContinue'
                try { Invoke-WebRequest -Uri $f.Url -OutFile "$cached.tmp" -UseBasicParsing } finally { $ProgressPreference = $old }
                Move-Item -LiteralPath "$cached.tmp" -Destination $cached -Force
            }
            [pscustomobject]@{ Name = $f.Name; FullName = $cached }
        } else {
            $donor = @($meta.packages | Where-Object { $_.name -eq $f.FromCrate } | Sort-Object { [version]($_.version -replace '[-+].*$', '') } -Descending) | Select-Object -First 1
            if (-not $donor) { throw "Crate $($f.FromCrate) (licence text for $Crate) is not in the dependency graph any more." }
            $p = Join-Path (Split-Path -Parent $donor.manifest_path) $f.File
            if (-not (Test-Path -LiteralPath $p)) { throw "$p not found (licence text for $Crate)." }
            [pscustomobject]@{ Name = $f.Name; FullName = $p }
        }
    }
}

function Get-LicenceFiles([string]$Dir, [string]$ExtraFile) {
    $files = @(Get-ChildItem -LiteralPath $Dir -File | Where-Object { $_.Name -match $licenceName } | Sort-Object Name)
    if ($ExtraFile) {
        $p = Join-Path $Dir $ExtraFile
        if ((Test-Path -LiteralPath $p) -and -not ($files | Where-Object { $_.FullName -eq (Resolve-Path -LiteralPath $p).Path })) {
            $files += Get-Item -LiteralPath $p
        }
    }
    $files
}

# ---------------------------------------------------------------------------- Rust crates
Write-Host 'Reading cargo metadata...'
Push-Location $tauriDir
try {
    $json = cargo metadata --locked --offline --format-version 1 --filter-platform $target
    if ($LASTEXITCODE -ne 0) { throw 'cargo metadata failed.' }
} finally { Pop-Location }
$meta = ($json -join "`n") | ConvertFrom-Json

$pkgById = @{}
foreach ($p in $meta.packages) { $pkgById[$p.id] = $p }
$nodeById = @{}
foreach ($n in $meta.resolve.nodes) { $nodeById[$n.id] = $n }

function Test-ProcMacro($pkg) { [bool]($pkg.targets | Where-Object { $_.kind -contains 'proc-macro' }) }

$rootId = $meta.resolve.root
$seen = @{}
$queue = New-Object System.Collections.Generic.Queue[string]
$queue.Enqueue($rootId)
while ($queue.Count -gt 0) {
    $id = $queue.Dequeue()
    foreach ($d in $nodeById[$id].deps) {
        $normal = @($d.dep_kinds | Where-Object { $null -eq $_.kind }).Count -gt 0
        if (-not $normal) { continue }
        if ($seen.ContainsKey($d.pkg)) { continue }
        if (Test-ProcMacro $pkgById[$d.pkg]) { continue }
        $seen[$d.pkg] = $true
        $queue.Enqueue($d.pkg)
    }
}

$entries = New-Object System.Collections.Generic.List[object]
$missing = @()
foreach ($id in $seen.Keys) {
    $p = $pkgById[$id]
    if ($p.source -notlike 'registry+*') {
        throw "Crate $($p.name) $($p.version) does not come from crates.io ($($p.source)); add its notice by hand and extend this script."
    }
    $dir = Split-Path -Parent $p.manifest_path
    $files = @(Get-LicenceFiles $dir $p.license_file)
    $key = "$($p.name)@$($p.version)"
    $noFileNote = ''
    if ($files.Count -eq 0) {
        if ($KnownNoLicenceFile.ContainsKey($p.name)) {
            $files = @(Get-FallbackLicenceFiles $p.name)
            $noFileNote = $KnownNoLicenceFile[$p.name].Note
        } else {
            $missing += "$key ($($p.license)) in $dir"
        }
    }
    $spdx = if ($p.license) { $p.license } elseif ($p.license_file) { "see $($p.license_file)" } else { 'NOT DECLARED' }
    $src = "https://crates.io/crates/$($p.name)/$($p.version)"
    $entries.Add([pscustomobject]@{
        Kind = 'Rust crate'; Name = $p.name; Version = "$($p.version)"; Licence = $spdx
        Source = $src; Repository = $(if ($p.repository) { $p.repository } else { '' })
        Files = $files; NoFileNote = $noFileNote
    })
}

# ---------------------------------------------------------------------------- npm packages
Write-Host 'Reading package-lock.json...'
$lockPath = Join-Path $repoRoot 'package-lock.json'
# JavaScriptSerializer, because Windows PowerShell's ConvertFrom-Json rejects the lock file's "" key.
Add-Type -AssemblyName System.Web.Extensions
$jsSer = New-Object System.Web.Script.Serialization.JavaScriptSerializer
$jsSer.MaxJsonLength = [int]::MaxValue
$lock = $jsSer.DeserializeObject((Get-LfText $lockPath))
$pkgs = $lock['packages']
function Get-LockEntry([string]$Path) { if ($pkgs.ContainsKey($Path)) { $pkgs[$Path] } else { $null } }
function Get-Field($Dict, [string]$Key) { if ($Dict.ContainsKey($Key)) { $Dict[$Key] } else { $null } }

function Resolve-NpmDep([string]$FromPath, [string]$Name) {
    # Node resolution: nearest node_modules walking up from the requiring package.
    $base = $FromPath
    while ($true) {
        $candidate = if ($base) { "$base/node_modules/$Name" } else { "node_modules/$Name" }
        if (Get-LockEntry $candidate) { return $candidate }
        if (-not $base) { return $null }
        $i = $base.LastIndexOf('/node_modules/')
        $base = if ($i -ge 0) { $base.Substring(0, $i) } else { '' }
    }
}

$npmSeen = @{}
$npmQueue = New-Object System.Collections.Generic.Queue[object]
$rootPkg = $jsSer.DeserializeObject((Get-LfText (Join-Path $repoRoot 'package.json')))
$rootDeps = Get-Field $rootPkg 'dependencies'
if ($rootDeps) {
    foreach ($dn in $rootDeps.Keys) { $npmQueue.Enqueue(@('', $dn, $false)) }
}
while ($npmQueue.Count -gt 0) {
    $item = $npmQueue.Dequeue()
    $path = Resolve-NpmDep $item[0] $item[1]
    if (-not $path) {
        if ($item[2]) { continue }   # an optional dependency that is not installed
        throw "npm package $($item[1]) (required from '$($item[0])') is not in package-lock.json."
    }
    if ($npmSeen.ContainsKey($path)) { continue }
    $npmSeen[$path] = $true
    $e = Get-LockEntry $path
    foreach ($field in @('dependencies', 'optionalDependencies')) {
        $deps = Get-Field $e $field
        if ($deps) {
            foreach ($dn in $deps.Keys) { $npmQueue.Enqueue(@($path, $dn, ($field -eq 'optionalDependencies'))) }
        }
    }
}
foreach ($path in $npmSeen.Keys) {
    $e = Get-LockEntry $path
    $name = $path.Substring($path.LastIndexOf('node_modules/') + 'node_modules/'.Length)
    $version = Get-Field $e 'version'
    $dir = Join-Path $repoRoot ($path -replace '/', '\')
    if (-not (Test-Path -LiteralPath $dir)) { throw "$dir is missing: run npm ci first." }
    $files = @(Get-LicenceFiles $dir $null)
    $lic = Get-Field $e 'license'
    if (-not $lic) { $lic = 'NOT DECLARED' }
    if ($files.Count -eq 0) { $missing += "npm $name@$version ($lic) in $dir" }
    $entries.Add([pscustomobject]@{
        Kind = 'npm package'; Name = $name; Version = "$version"; Licence = $lic
        Source = "https://www.npmjs.com/package/$name/v/$version"; Repository = ''
        Files = $files; NoFileNote = ''
    })
}

if ($missing.Count -gt 0) {
    throw "These packages ship no licence file. Find their licence text (for a crate: in its repository at the commit in .cargo_vcs_info.json) and add an entry to `$KnownNoLicenceFile:`n  $($missing -join "`n  ")"
}

# ---------------------------------------------------------------------------- write
$sorted = @($entries | Sort-Object Kind, Name, Version)
$textIds = @{}           # normalised text -> number
$texts = New-Object System.Collections.Generic.List[string]
function Get-TextId([string]$Text) {
    $norm = (($Text -split "`n") | ForEach-Object { $_.TrimEnd() }) -join "`n"
    $norm = $norm.Trim("`n")
    if (-not $textIds.ContainsKey($norm)) { $texts.Add($norm); $textIds[$norm] = $texts.Count }
    $textIds[$norm]
}

$sb = New-Object System.Text.StringBuilder
function Add-Line([string]$s = '') { [void]$sb.Append($s).Append("`n") }

$rustCount = @($sorted | Where-Object { $_.Kind -eq 'Rust crate' }).Count
$npmCount = @($sorted | Where-Object { $_.Kind -eq 'npm package' }).Count
Add-Line 'Third-party notices for Overworld'
Add-Line '================================='
Add-Line
Add-Line "Overworld's own code is under the MIT licence (LICENSE.txt). This file lists the"
Add-Line 'third-party code compiled into Overworld: Rust crates in the program and npm packages'
Add-Line 'in its user interface, with their licences and licence texts. ffmpeg.exe is a separate'
Add-Line 'program under its own licence and is not covered here.'
Add-Line
Add-Line "Rust crates: $rustCount (normal dependencies for $target; build-time-only crates are not in"
Add-Line "the program and are not listed). npm packages: $npmCount."
Add-Line
Add-Line 'Crates under MPL-2.0: their source code, including any MPL-covered files, is available'
Add-Line 'unmodified from the crates.io URL given for each, and from the repository shown.'
Add-Line
Add-Line 'Generated by scripts/make-third-party-notices.ps1. Do not edit by hand.'
Add-Line "Cargo.lock SHA-256 (LF): $(Get-LfSha256 (Join-Path $tauriDir 'Cargo.lock'))"
Add-Line "package-lock.json SHA-256 (LF): $(Get-LfSha256 $lockPath)"
Add-Line
Add-Line 'Summary'
Add-Line '-------'
foreach ($e in $sorted) { Add-Line ("{0} {1} ({2}): {3}" -f $e.Name, $e.Version, $e.Kind, $e.Licence) }
Add-Line

$mpl = @($sorted | Where-Object { $_.Licence -match 'MPL' })
if ($mpl.Count -gt 0) {
    Add-Line 'MPL-2.0 source code'
    Add-Line '-------------------'
    foreach ($e in $mpl) {
        Add-Line "$($e.Name) $($e.Version): $($e.Source)$(if ($e.Repository) { " ($($e.Repository))" })"
    }
    Add-Line
}

Add-Line 'Packages'
Add-Line '--------'
foreach ($e in $sorted) {
    Add-Line
    $head = "$($e.Name) $($e.Version)"
    Add-Line $head
    Add-Line ('~' * $head.Length)
    Add-Line "$($e.Kind). Licence: $($e.Licence)"
    Add-Line "Source: $($e.Source)"
    if ($e.Repository) { Add-Line "Repository: $($e.Repository)" }
    if ($Notes.ContainsKey($e.Name)) { Add-Line $Notes[$e.Name] }
    if ($e.NoFileNote) { Add-Line "Licence statement: $($e.NoFileNote)" }
    foreach ($f in $e.Files) {
        $id = Get-TextId (Get-LfText $f.FullName)
        Add-Line "$($f.Name): licence text [$id] below"
    }
}
Add-Line
Add-Line 'Licence texts'
Add-Line '-------------'
for ($i = 0; $i -lt $texts.Count; $i++) {
    Add-Line
    Add-Line "[$($i + 1)]"
    Add-Line '----'
    Add-Line $texts[$i]
}

New-Item -ItemType Directory -Force -Path (Split-Path -Parent $outFile) | Out-Null
[IO.File]::WriteAllText($outFile, $sb.ToString(), (New-Object Text.UTF8Encoding($false)))
Write-Host "Wrote $outFile ($rustCount crates, $npmCount npm packages, $($texts.Count) distinct licence texts)."
