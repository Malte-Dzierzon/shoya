# install.ps1 — one-line installer for shoya (Windows).
# Usage: irm https://raw.githubusercontent.com/Malte-Dzierzon/shoya/main/install.ps1 | iex
# Installs shoya.exe plus the `sha` launcher into PREFIX (default %USERPROFILE%\.shoya\bin),
# registers PREFIX on the User PATH (session + persistent), and fails closed on
# unknown platform, failed download, or checksum mismatch.
param()

$Repo = 'Malte-Dzierzon/shoya'
$Version = 'latest'
$Prefix = Join-Path $env:USERPROFILE '.shoya\bin'
$Yes = $false
$DryRun = $false
$FromSource = $false

# Manual arg parsing so -Flag and --flag spellings both work under iex.
for ($i = 0; $i -lt $args.Count; $i++) {
  $a = [string]$args[$i]
  switch -regex ($a) {
    '^(-h|--help)$' {
      Write-Output 'Usage: install.ps1 [-Version TAG] [-Prefix DIR] [-Yes] [-DryRun] [-FromSource] [-Help]'
      Write-Output ''
      Write-Output '  -Version TAG  release tag to install (default: latest release)'
      Write-Output '  -Prefix DIR   install directory (default: %USERPROFILE%\.shoya\bin)'
      Write-Output '  -Yes/-Force   skip the overwrite prompt for existing files'
      Write-Output '  -DryRun       print what would happen; change and download nothing'
      Write-Output '  -FromSource   clone the repo at TAG and `cargo build --release --locked`'
      Write-Output '                instead of downloading a prebuilt archive (needs git + cargo)'
      Write-Output ''
      Write-Output 'Examples:'
      Write-Output '  irm https://raw.githubusercontent.com/Malte-Dzierzon/shoya/main/install.ps1 | iex'
      exit 0
    }
    '^(--?version)$' { $i++; $Version = [string]$args[$i]; if (-not $Version) { throw '--version needs TAG' } }
    '^(--?version=.*)$' { $Version = $a -replace '^(--?version=)', ''; if (-not $Version) { throw '--version needs TAG' } }
    '^(--?prefix)$' { $i++; $Prefix = [string]$args[$i]; if (-not $Prefix) { throw '--prefix needs DIR' } }
    '^(--?prefix=.*)$' { $Prefix = $a -replace '^(--?prefix=)', ''; if (-not $Prefix) { throw '--prefix needs DIR' } }
    '^(--?yes|--?force)$' { $Yes = $true }
    '^(--?dry-?run)$' { $DryRun = $true }
    '^(--?from-?source)$' { $FromSource = $true }
    default { throw "unknown option '$a'" }
  }
}

function Fail($msg) { Write-Error $msg; exit 1 }

# Target triple from the release.yml matrix; ARM64 falls back to x64 emulation
# note only when detection itself fails — an unknown arch aborts instead.
$rawArch = $env:PROCESSOR_ARCHITECTURE
if ($env:PROCESSOR_ARCHITEW6432) { $rawArch = $env:PROCESSOR_ARCHITEW6432 }
switch ($rawArch) {
  'AMD64' { $Target = 'x86_64-pc-windows-msvc' }
  'ARM64' { $Target = 'aarch64-pc-windows-msvc' }
  default { Fail "unsupported architecture '$rawArch' (x64 and ARM64 only)" }
}

function Get-LatestTag {
  try {
    $json = Invoke-WebRequest -UseBasicParsing -Uri "https://api.github.com/repos/$Repo/releases/latest" | ConvertFrom-Json
    if (-not $json.tag_name) { Fail 'could not parse the latest release tag from the GitHub API' }
    return $json.tag_name
  } catch { Fail "could not query the latest release (network or rate limit): $($_.Exception.Message)" }
}

if ($Version -eq 'latest') {
  if ($DryRun) { $Tag = 'latest' }  # dry-run downloads nothing, not even the API lookup
  else { $Tag = Get-LatestTag }
} else { $Tag = $Version }
$Archive = "shoya-$Target.zip"
$Base = "https://github.com/$Repo/releases/download/$Tag"

if ($DryRun) {
  if ($FromSource) {
    Write-Output "[dry-run] git clone --depth 1 --branch $Tag https://github.com/$Repo.git <tmp>"
    Write-Output "[dry-run] (cd <tmp> && cargo build --release --locked)"
  } else {
    Write-Output "[dry-run] download $Base/$Archive + shoya-$Target.sha256"
    Write-Output '[dry-run] verify checksum (fail closed on mismatch), extract, find shoya.exe'
    Write-Output "[dry-run] download https://raw.githubusercontent.com/$Repo/$Tag/sha"
  }
  Write-Output "[dry-run] install shoya.exe + sha + sha.cmd into $Prefix"
  Write-Output "[dry-run] write tag $Tag to $Prefix\.shoya-tag (sha web tag pin)"
  Write-Output "[dry-run] register $Prefix on User PATH (session + persistent)"
  if (-not (Get-Command python -ErrorAction SilentlyContinue)) {
    Write-Output '[dry-run] warn: python missing (sha web needs it); shoya TUI unaffected'
  }
  exit 0
}

function Confirm-Overwrite($paths) {
  if ($Yes) { return }
  foreach ($p in $paths) {
    if (Test-Path $p) {
      $ans = Read-Host "exists: $p — overwrite? [y/N]"
      if ($ans -notmatch '^(y|yes)$') { Fail 'aborted (re-run with -Yes to overwrite)' }
    }
  }
}

$Tmp = Join-Path ([IO.Path]::GetTempPath()) ('shoya-install-' + [Guid]::NewGuid().ToString('N'))
New-Item -ItemType Directory -Path $Tmp | Out-Null
try {
  if ($FromSource) {
    # Source mode: git + cargo are required (not optional) — they do the build.
    if (-not (Get-Command git -ErrorAction SilentlyContinue)) { Fail 'missing: git — manual: winget install Git.Git' }
    if (-not (Get-Command cargo -ErrorAction SilentlyContinue)) { Fail 'missing: cargo — manual: https://rustup.rs (rustup-init)' }
    Write-Output "cloning $Repo at $Tag"
    & git clone --depth 1 --branch $Tag "https://github.com/$Repo.git" "$Tmp\src"
    if ($LASTEXITCODE -ne 0) { Fail "git clone failed for tag '$Tag'" }
    Write-Output 'building (cargo build --release --locked)'
    Push-Location "$Tmp\src"; & cargo build --release --locked; $code = $LASTEXITCODE; Pop-Location
    if ($code -ne 0) { Fail 'cargo build failed' }
    $BinSrc = "$Tmp\src\target\release\shoya.exe"
    $LauncherSrc = "$Tmp\src\sha"
    if (-not (Test-Path $BinSrc)) { Fail 'build produced no shoya.exe' }
    if (-not (Test-Path $LauncherSrc)) { Fail 'source tree has no sha launcher' }
  } else {
    Write-Output "downloading $Archive ($Tag)"
    try {
      Invoke-WebRequest -UseBasicParsing -Uri "$Base/$Archive" -OutFile "$Tmp\$Archive"
    } catch { Fail "download failed for $Archive (check the tag exists: $Base)" }
    # Fail closed: the checksum sidecar has no archive suffix; a missing or
    # malformed sidecar aborts the install — never install unverified binaries.
    try {
      Invoke-WebRequest -UseBasicParsing -Uri "$Base/shoya-$Target.sha256" -OutFile "$Tmp\check.sha256"
    } catch { Fail "could not fetch the checksum for $Archive; refusing to install an unverified binary" }
    $Expected = ((Get-Content "$Tmp\check.sha256" -TotalCount 1) -split '\s+')[0].ToLower()
    if (($Expected.Length -ne 64) -or ($Expected -notmatch '^[0-9a-f]{64}$')) {
      Fail 'malformed checksum file — refusing to install an unverified binary'
    }
    $Actual = (Get-FileHash -Algorithm SHA256 -Path "$Tmp\$Archive").Hash.ToLower()
    if ($Actual -ne $Expected) { Fail "checksum mismatch — refusing to install (expected $Expected, got $Actual)" }
    Write-Output 'checksum ok'
    try { Expand-Archive -Path "$Tmp\$Archive" -DestinationPath "$Tmp\x" -Force }
    catch { Fail "could not extract $Archive: $($_.Exception.Message)" }
    $BinSrc = (Get-ChildItem -Path "$Tmp\x" -Filter 'shoya.exe' -Recurse | Select-Object -First 1).FullName
    if (-not $BinSrc) { Fail 'the downloaded archive did not contain a shoya.exe binary' }
    Write-Output "fetching the sha launcher at $Tag"
    try {
      Invoke-WebRequest -UseBasicParsing -Uri "https://raw.githubusercontent.com/$Repo/$Tag/sha" -OutFile "$Tmp\sha"
    } catch { Fail "could not fetch the sha launcher at tag '$Tag'" }
    $LauncherSrc = "$Tmp\sha"
  }

  Confirm-Overwrite @("$Prefix\shoya.exe", "$Prefix\sha", "$Prefix\sha.cmd")
  New-Item -ItemType Directory -Path $Prefix -Force | Out-Null
  Copy-Item $BinSrc "$Prefix\shoya.exe" -Force
  Copy-Item $LauncherSrc "$Prefix\sha" -Force
  # Tag pin for `sha web` self-provisioning: rewritten on every install, no prompt.
  Set-Content -Path "$Prefix\.shoya-tag" -Encoding Ascii -Value $Tag
  # Smallest workable `sha` shim: the POSIX launcher needs Git Bash `sh`.
  # WINDOWS-MANUAL-QA: native fallback below needs a Windows host check.
  Set-Content -Path "$Prefix\sha.cmd" -Encoding Ascii -Value '@echo off', 'where sh >nul 2>nul', 'if %errorlevel%==0 ( sh "%~dp0sha" %* & exit /b )', 'REM WINDOWS-MANUAL-QA: native fallback without sh; needs a Windows host check.', 'if /i "%~1"=="web" goto :nobash', 'if /i "%~1"=="stream" goto :nobash', 'if /i "%~1"=="debug" ("%~dp0shoya.exe" debug-monitor %2 & exit /b)', '"%~dp0shoya.exe" %*', 'exit /b %errorlevel%', ':nobash', 'echo sha: the web dashboard needs Git Bash and Python (see docs/getting-started.md)', 'exit /b 1'

  # `sha web` needs python+venv: bootstrap via winget when missing; a failed
  # bootstrap warns and continues (TUI unaffected).
  # WINDOWS-MANUAL-QA: bootstrap path needs a Windows host check.
  if (-not (Get-Command python -ErrorAction SilentlyContinue)) {
    if (Get-Command winget -ErrorAction SilentlyContinue) {
      Write-Output 'python not found — installing via winget (Python.Python.3)'
      & winget install -e --id Python.Python.3 --silent --accept-source-agreements --accept-package-agreements
      if ($LASTEXITCODE -ne 0) { Write-Warning 'automatic python install failed (sha web needs it; TUI unaffected) — manual: winget install Python.Python.3' }
    } else {
      Write-Warning 'missing: python (sha web needs it; TUI unaffected) — manual: winget install Python.Python.3'
    }
  }

  # Register PREFIX on PATH for this session and persistently (User scope).
  if ($env:Path -notlike "*$Prefix*") { $env:Path += ";$Prefix" }
  $userPath = [Environment]::GetEnvironmentVariable('Path', 'User')
  if ($userPath -notlike "*$Prefix*") {
    [Environment]::SetEnvironmentVariable('Path', "$userPath;$Prefix", 'User')
    Write-Output "added to User PATH (persistent): $Prefix"
  } else { Write-Output 'already on User PATH (persistent): nothing to do' }

  Write-Output "installed: $Prefix\shoya.exe + sha ($Tag)"
} finally {
  Remove-Item -Recurse -Force $Tmp -ErrorAction SilentlyContinue
}
