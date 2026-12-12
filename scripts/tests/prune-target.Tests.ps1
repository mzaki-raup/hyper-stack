<#
  Pester 5 tests for scripts/prune-target.ps1 against a made-up target
  folder. No cargo is needed: the version, the toolchain and the crate
  names are given, or come from stand-ins for cargo and rustc.

  Run:  Invoke-Pester scripts/tests
#>

BeforeAll {
  $script:Script = (Resolve-Path "$PSScriptRoot/../prune-target.ps1").Path
  $script:Pwsh = (Get-Process -Id $PID).Path
  # CI sets this to the runner's real build folder. Every call below names
  # its own folder, and a call that forgot to must not find the real one.
  $script:SavedTarget = $env:CARGO_TARGET_DIR
  Remove-Item Env:CARGO_TARGET_DIR -ErrorAction SilentlyContinue

  function New-File([string]$Path) {
    New-Item -ItemType Directory -Force (Split-Path $Path) | Out-Null
    Set-Content -LiteralPath $Path "x"
  }

  # Runs the script on $script:Target; returns @{ code; text }.
  function Invoke-Prune([string]$Version, [string]$Toolchain = "rustc 1.0.0", [string]$Crates = "hyperstack,hs-core") {
    $out = & $script:Pwsh -NoProfile -NonInteractive -File $script:Script `
      -TargetDir $script:Target -Version $Version -Toolchain $Toolchain -Crates $Crates 2>&1
    @{ code = $LASTEXITCODE; text = ($out | Out-String) }
  }

  # Every file under $Root, as paths from it with forward slashes, without
  # the script's own note.
  function Get-Kept([string]$Root = $script:Target) {
    @(Get-ChildItem -LiteralPath $Root -Recurse -File -Force |
        ForEach-Object { [System.IO.Path]::GetRelativePath($Root, $_.FullName).Replace('\', '/') } |
        Where-Object { $_ -ne "hs-prune.json" } | Sort-Object)
  }

  function Get-Note { Get-Content -LiteralPath (Join-Path $script:Target "hs-prune.json") -Raw | ConvertFrom-Json }
}

AfterAll {
  if ($script:SavedTarget) { $env:CARGO_TARGET_DIR = $script:SavedTarget }
}

Describe "prune-target.ps1" {
  BeforeEach {
    $script:Root = Join-Path ([System.IO.Path]::GetTempPath()) ("hs-pt-" + [guid]::NewGuid().ToString("N"))
    $script:Target = Join-Path $script:Root "target"
    # The workspace's own crates here are hyperstack and hs-core.
    $script:Own = @(
      "debug/build/hyperstack/aaaa/out/HyperStack-aaaa.exe"
      "debug/build/hs-core/bbbb/out/libhs_core-bbbb.rlib"
      "debug/incremental/hs_core-1abc/s-1/dep-graph.bin"
      "x86_64-pc-windows-msvc/release/build/hyperstack/dddd/out/HyperStack-dddd.exe"
    )
    # Crates it depends on, one of them named like one of its own.
    $script:Depended = @(
      "debug/build/serde/cccc/out/libserde-cccc.rlib"
      "debug/build/hs-core-macros/gggg/out/hs_core_macros-gggg.dll"
      "x86_64-pc-windows-msvc/release/build/serde/eeee/out/libserde-eeee.rlib"
    )
    # Never to be touched: the rest of a profile, the target folder's own
    # files, and folders that are not profiles (no lock file) however
    # much they look like one inside.
    $script:Other = @(
      "debug/.cargo-lock"
      "debug/.fingerprint/old-1234/invoked.timestamp"
      "debug/deps/libold.rlib"
      "debug/examples/example.exe"
      "debug/HyperStack.exe"
      "x86_64-pc-windows-msvc/release/.cargo-lock"
      "x86_64-pc-windows-msvc/release/HyperStack.exe"
      "x86_64-pc-windows-msvc/duckdb-sources/build/hyperstack/keep.txt"
      "duckdb-sources/build/hyperstack/keep.txt"
      "tmp/incremental/hs_core-9zzz/keep.txt"
      ".rustc_info.json"
      "CACHEDIR.TAG"
    )
    $script:All = @($script:Own + $script:Depended + $script:Other | Sort-Object)
    $script:All | ForEach-Object { New-File (Join-Path $script:Target $_) }
  }
  AfterEach { Remove-Item -Recurse -Force $script:Root -ErrorAction SilentlyContinue }

  It "notes the version on the first run and removes nothing" {
    $r = Invoke-Prune "1.0.0"
    $r.code | Should -Be 0
    $r.text | Should -Match "First run"
    Get-Kept | Should -Be $script:All
    (Get-Note).version | Should -Be "1.0.0"
  }

  It "takes a note it cannot read for a first run" {
    Set-Content -LiteralPath (Join-Path $script:Target "hs-prune.json") "{not json"
    $r = Invoke-Prune "1.0.1"
    $r.code | Should -Be 0
    $r.text | Should -Match "First run"
    Get-Kept | Should -Be $script:All
    (Get-Note).version | Should -Be "1.0.1"
  }

  It "removes nothing while the version and the toolchain stay" {
    Invoke-Prune "1.0.0" | Out-Null
    $r = Invoke-Prune "1.0.0"
    $r.code | Should -Be 0
    $r.text | Should -Match "nothing to prune"
    Get-Kept | Should -Be $script:All
  }

  It "removes the workspace's own sets in every profile when the version moves" {
    Invoke-Prune "1.0.0" | Out-Null
    $r = Invoke-Prune "1.0.1"
    $r.code | Should -Be 0
    $r.text | Should -Match "1\.0\.0 -> 1\.0\.1"
    $r.text | Should -Match "4 of 4 folders removed, in 2 profiles"
    Get-Kept | Should -Be @($script:Depended + $script:Other | Sort-Object)
    # The folders themselves stay for the build that follows.
    Test-Path (Join-Path $script:Target "debug/build") | Should -BeTrue
    Test-Path (Join-Path $script:Target "debug/incremental") | Should -BeTrue
    (Get-Note).version | Should -Be "1.0.1"
  }

  It "leaves the sets made after it alone on the next run" {
    Invoke-Prune "1.0.0" | Out-Null
    Invoke-Prune "1.0.1" | Out-Null
    New-File (Join-Path $script:Target "debug/build/hyperstack/ffff/out/HyperStack-ffff.exe")
    $r = Invoke-Prune "1.0.1"
    $r.text | Should -Match "nothing to prune"
    Get-Kept | Should -Contain "debug/build/hyperstack/ffff/out/HyperStack-ffff.exe"
  }

  It "removes every set when the toolchain moves, with the version or without" -ForEach @(
    @{ Next = "1.0.0" }, @{ Next = "1.0.1" }
  ) {
    Invoke-Prune "1.0.0" | Out-Null
    $r = Invoke-Prune $Next "rustc 1.1.0"
    $r.code | Should -Be 0
    $r.text | Should -Match "toolchain has moved"
    Get-Kept | Should -Be @($script:Other | Sort-Object)
    (Get-Note).toolchain | Should -Be "rustc 1.1.0"
    (Get-Note).version | Should -Be $Next
  }

  It "takes only names for crates" {
    Invoke-Prune "1.0.0" | Out-Null
    $r = Invoke-Prune "1.0.1" "rustc 1.0.0" "..,*,hs-core,../deps,serd?"
    $r.code | Should -Be 0
    $r.text | Should -Match "Not a crate name"
    $gone = @($script:Own | Where-Object { $_ -match '/hs-core/|/incremental/' })
    Get-Kept | Should -Be @($script:All | Where-Object { $_ -notin $gone } | Sort-Object)
  }

  It "reports a file it cannot remove, leaves it and still notes the version" -Skip:(-not $IsWindows) {
    Invoke-Prune "1.0.0" | Out-Null
    $held = Join-Path $script:Target "debug/build/hyperstack/aaaa/out/HyperStack-aaaa.exe"
    $stream = [System.IO.File]::Open($held, 'Open', 'Read', 'None')
    try { $r = Invoke-Prune "1.0.1" } finally { $stream.Dispose() }
    $r.code | Should -Be 0
    $r.text | Should -Match "could not be removed"
    $r.text | Should -Match "3 of 4 folders removed"
    Test-Path $held | Should -BeTrue
    Get-Kept | Should -Not -Contain "debug/build/hs-core/bbbb/out/libhs_core-bbbb.rlib"
    # Noted, so the next run does not take the new version's sets for old ones.
    (Invoke-Prune "1.0.1").text | Should -Match "nothing to prune"
  }

  It "never follows a junction into somebody else's folder" -Skip:(-not $IsWindows) {
    # Another target folder, reached through a junction in this one, and a
    # junction that leads nowhere.
    $other = Join-Path $script:Root "other"
    $theirs = @("debug/.cargo-lock", "debug/build/hyperstack/zzzz/out/theirs.exe", "debug/incremental/x-1/f")
    $theirs | ForEach-Object { New-File (Join-Path $other $_) }
    New-Item -ItemType Junction -Path (Join-Path $script:Target "elsewhere") -Target $other | Out-Null
    New-Item -ItemType Junction -Path (Join-Path $script:Target "debug/build/linked") -Target $other | Out-Null
    $gone = Join-Path $script:Root "gone"
    New-Item -ItemType Directory $gone | Out-Null
    New-Item -ItemType Junction -Path (Join-Path $script:Target "dangling") -Target $gone | Out-Null
    Remove-Item $gone

    Invoke-Prune "1.0.0" | Out-Null
    $r = Invoke-Prune "1.0.1" "rustc 1.1.0"
    $r.code | Should -Be 0
    $r.text | Should -Match "toolchain has moved"
    Get-Kept $other | Should -Be @($theirs | Sort-Object)
    Test-Path (Join-Path $script:Target "debug/build/serde") | Should -BeFalse
  }

  It "asks cargo and rustc when it is not told, whatever they say on the side" -Skip:(-not $IsWindows) {
    # Stand-ins first on PATH: cargo answers with two crates at 2.0.0 and a
    # warning on its error stream, rustc with two lines.
    $bin = Join-Path $script:Root "bin"
    New-Item -ItemType Directory $bin | Out-Null
    Set-Content (Join-Path $bin "meta.json") '{"packages":[{"name":"hyperstack","version":"2.0.0"},{"name":"hs-core","version":"2.0.0"}]}'
    Set-Content (Join-Path $bin "cargo.cmd") "@echo warning: unused workspace dependency 1>&2`r`n@type `"%~dp0meta.json`""
    Set-Content (Join-Path $bin "rustc.cmd") "@echo rustc 9.9.9`r`n@echo host: made-up"
    $savedPath = $env:PATH
    $env:PATH = "$bin;$env:PATH"
    try {
      $run = { & $script:Pwsh -NoProfile -NonInteractive -File $script:Script -TargetDir $script:Target 2>&1 | Out-String }
      (& $run) | Should -Match "First run"
      $LASTEXITCODE | Should -Be 0
      (Get-Note).version | Should -Be "2.0.0"
      (Get-Note).toolchain | Should -Be "rustc 9.9.9; host: made-up"
      Set-Content (Join-Path $bin "meta.json") '{"packages":[{"name":"hyperstack","version":"2.0.1"},{"name":"hs-core","version":"2.0.1"}]}'
      (& $run) | Should -Match "2\.0\.0 -> 2\.0\.1"
      $LASTEXITCODE | Should -Be 0
    } finally { $env:PATH = $savedPath }
    Get-Kept | Should -Be @($script:Depended + $script:Other | Sort-Object)
  }

  It "does nothing without a target folder" {
    Remove-Item -Recurse -Force $script:Target
    $r = Invoke-Prune "1.0.0"
    $r.code | Should -Be 0
    $r.text | Should -Match "nothing to prune"
  }
}
