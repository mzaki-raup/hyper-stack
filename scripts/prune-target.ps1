<#
.SYNOPSIS
  Removes the build sets in a Cargo target folder that no build will read
  again, so the folder stops growing with every release.

.DESCRIPTION
  Cargo keeps what it builds for a crate in
  <target>/<profile>/build/<crate>/<hash>/, and the hash covers the
  crate's version and the toolchain. So:

  - every release moves the workspace version, and each of the
    workspace's own crates gets a new set in every profile;
  - every toolchain update gives every crate a new set.

  The sets before are never read again and Cargo never removes them. On
  the CI runner, whose target folder is kept between jobs, they reached
  831 GB and a job failed for lack of space (docs/GOTCHAS.md).

  This script keeps a note of the version and the toolchain it saw last
  (<target>/hs-prune.json). Run before a build:

  - the version has moved: it removes every build set of the workspace's
    own crates, and the incremental data, in every profile. The crates
    the workspace depends on are left; their sets are still the ones in
    use.
  - the toolchain has moved: it removes every build set.
  - neither has moved, or there is no note yet (the first run): it
    removes nothing.

  It goes by version and toolchain, not by age: Cargo writes nothing to a
  set it finds up to date, so a set's dates say when it was built, not
  when it was last used.

  What it removes is of another version or toolchain than the build that
  follows, which makes its own sets either way. (The release job builds
  the next version after this has run; those sets go at the next run,
  and nothing would have read them again.) Housekeeping never fails a
  job: a file that cannot be removed, a folder that cannot be listed or
  a note that cannot be written is reported and left, and the script
  exits 0. Only cargo or rustc not answering fails it, as the build
  would.

  A profile is a folder under the target folder, or under a target
  triple's folder in it, that holds one of Cargo's lock files
  (`.cargo-lock`); nothing else in the target folder is touched, and a
  junction or link is never followed.

.EXAMPLE
  pwsh -File scripts/prune-target.ps1
  # the folder in CARGO_TARGET_DIR, else ./target; run from the repository

.EXAMPLE
  pwsh -File scripts/prune-target.ps1 -TargetDir C:\hs-ci\target
#>
param(
  [string]$TargetDir = $(if ($env:CARGO_TARGET_DIR) { $env:CARGO_TARGET_DIR } else { "target" }),
  # The three below are asked from cargo and rustc when not given; the
  # tests give them.
  [string]$Version = "",
  [string]$Toolchain = "",
  # The workspace's own crates, comma-separated.
  [string]$Crates = ""
)

$ErrorActionPreference = "Stop"

if (-not $TargetDir -or -not (Test-Path -LiteralPath $TargetDir -PathType Container)) {
  Write-Host "No target folder at '$TargetDir'; nothing to prune."
  exit 0
}
$TargetDir = (Resolve-Path -LiteralPath $TargetDir).ProviderPath

if (-not $Version -or -not $Crates) {
  $meta = cargo metadata --no-deps --format-version 1 | ConvertFrom-Json
  if ($LASTEXITCODE -ne 0 -or -not $meta) { throw "cargo metadata failed" }
  if (-not $Version) { $Version = ($meta.packages.version | Sort-Object -Unique) -join "," }
  if (-not $Crates) { $Crates = ($meta.packages.name | Sort-Object -Unique) -join "," }
}
if (-not $Toolchain) {
  $Toolchain = (rustc -Vv) -join "; "
  if ($LASTEXITCODE -ne 0 -or -not $Toolchain) { throw "rustc -Vv failed" }
}
# Names only: each becomes a folder name under build/.
$own = @()
foreach ($c in ($Crates -split "," | ForEach-Object { $_.Trim() } | Where-Object { $_ })) {
  if ($c -match '^[A-Za-z0-9_-]+$') { $own += $c } else { Write-Warning "Not a crate name, left out: '$c'" }
}

$notePath = Join-Path $TargetDir "hs-prune.json"
$note = $null
if (Test-Path -LiteralPath $notePath) {
  try { $note = Get-Content -LiteralPath $notePath -Raw | ConvertFrom-Json } catch { $note = $null }
}
function Save-Note {
  try {
    @{ version = $Version; toolchain = $Toolchain } | ConvertTo-Json | Set-Content -LiteralPath $notePath -Encoding utf8
  } catch {
    Write-Warning "The note $notePath could not be written ($($_.Exception.Message)); the next run will prune again."
  }
}

if ($note -isnot [pscustomobject] -or -not $note.version -or -not $note.toolchain) {
  Save-Note
  Write-Host ("First run on {0}: noted version {1}; nothing removed." -f $TargetDir, $Version)
  exit 0
}
$toolchainMoved = $note.toolchain -ne $Toolchain
$versionMoved = $note.version -ne $Version
if (-not $toolchainMoved -and -not $versionMoved) {
  Write-Host ("Version {0} and the toolchain are as before; nothing to prune in {1}." -f $Version, $TargetDir)
  exit 0
}

# The real folders in one folder: never a junction or a link, whose target
# is somebody else's, and never an error for one that cannot be listed.
function Get-Folders([string]$Path) {
  @(Get-ChildItem -LiteralPath $Path -Directory -Force -ErrorAction SilentlyContinue |
      Where-Object { -not ($_.Attributes -band [System.IO.FileAttributes]::ReparsePoint) })
}
function Test-Profile([string]$Path) {
  foreach ($lock in ".cargo-lock", ".cargo-build-lock", ".cargo-artifact-lock") {
    if (Test-Path -LiteralPath (Join-Path $Path $lock) -PathType Leaf) { return $true }
  }
  $false
}

# Profiles: <target>/<profile> and <target>/<triple>/<profile>.
$profileDirs = @()
foreach ($d in Get-Folders $TargetDir) {
  if (Test-Profile $d.FullName) { $profileDirs += $d.FullName; continue }
  foreach ($e in Get-Folders $d.FullName) {
    if (Test-Profile $e.FullName) { $profileDirs += $e.FullName }
  }
}

# What goes: whole crate folders under build/, and all of incremental/.
$doomed = @()
foreach ($p in $profileDirs) {
  $build = Join-Path $p "build"
  if ($toolchainMoved) {
    $doomed += @(Get-Folders $build | ForEach-Object { $_.FullName })
  } else {
    $names = @(Get-Folders $build | ForEach-Object { $_.Name })
    foreach ($c in $own) {
      if ($names -contains $c) { $doomed += (Join-Path $build $c) }
    }
  }
  $doomed += @(Get-Folders (Join-Path $p "incremental") | ForEach-Object { $_.FullName })
}

function Get-FreeGb {
  try { [System.IO.DriveInfo]::new([System.IO.Path]::GetPathRoot($TargetDir)).AvailableFreeSpace / 1GB } catch { $null }
}
$freeBefore = Get-FreeGb
$left = @()
foreach ($dir in $doomed) {
  Remove-Item -LiteralPath $dir -Recurse -Force -ErrorAction SilentlyContinue
  if (Test-Path -LiteralPath $dir) { $left += $dir }
}
Save-Note

$why = if ($toolchainMoved) { "the toolchain has moved: every build set" } else { "version {0} -> {1}: the workspace's own build sets" -f $note.version, $Version }
$freeAfter = Get-FreeGb
$space = if ($null -ne $freeBefore -and $null -ne $freeAfter) { " The drive has {0:N0} GB free, {1:N1} GB more than before." -f $freeAfter, ($freeAfter - $freeBefore) } else { "" }
Write-Host ("Pruned {0}, {1}. {2} of {3} folders removed, in {4} profiles.{5}" -f $TargetDir, $why, ($doomed.Count - $left.Count), $doomed.Count, $profileDirs.Count, $space)
if ($left.Count) {
  Write-Warning "$($left.Count) folder(s) could not be removed whole (a file in use, or not this account's) and were left:"
  $left | Select-Object -First 20 | ForEach-Object { Write-Warning "  $_" }
}
exit 0
