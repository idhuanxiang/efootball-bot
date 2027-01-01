# Isolated Windows-hosted Actions runner only. NSIS writes registry entries
# and shortcuts even with /D; a temp directory alone is NOT safe on a user PC.
param(
    [Parameter(Mandatory=$true)][string]$Version,
    [string]$AssetsDir='release-v2'
)
$ErrorActionPreference = 'Stop'
if ($env:GITHUB_ACTIONS -ne 'true' -or $env:RUNNER_ENVIRONMENT -ne 'github-hosted' -or
    $env:RUNNER_OS -ne 'Windows' -or -not $env:RUNNER_TEMP) {
    throw 'Installation smoke requires a disposable github-hosted Windows runner'
}
$repo = Split-Path -Parent $PSScriptRoot
Set-Location $repo
if ($Version -cnotmatch '^([0-9]+\.[0-9]+\.[0-9]+)(?:\.[0-9]+|-[0-9A-Za-z.-]+)?$' -or
    [Version]$Matches[1] -le [Version]'5.0.0') {
    throw 'Expected a release candidate later than baseline v5.0.0'
}
$root = Join-Path $env:RUNNER_TEMP ('efb-install-smoke-' + [Guid]::NewGuid().ToString('N'))
New-Item -ItemType Directory -Path $root | Out-Null
$reg = 'HKCU:\Software\Microsoft\Windows\CurrentVersion\Uninstall\eFootball Bot'
if (Test-Path -LiteralPath $reg) { throw 'Runner already has eFootball Bot installed; refusing to alter it' }
$oldSetup = Join-Path $root 'EfootballBot-5.0.0-x64-setup.exe'
$oldPortable = Join-Path $root 'EfootballBot-5.0.0.exe'
$baseUrl = 'https://github.com/idhuanxiang/efootball-bot/releases/download/v5.0.0'
function Get-VerifiedBaseline([string]$Url,[string]$Path,[string]$Hash) {
    & curl.exe -fsSL --proto '=https' --proto-redir '=https' --max-time 90 --retry 2 -o $Path $Url
    if ($LASTEXITCODE -ne 0 -or (Get-FileHash -LiteralPath $Path -Algorithm SHA256).Hash -ine $Hash) {
        throw "Published baseline SHA-256 check failed: $Path"
    }
}
Get-VerifiedBaseline "$baseUrl/EfootballBot-5.0.0-x64-setup.exe" $oldSetup 'ebe5704103ff38da0d8a303235fe9672ebb74a3a1e67bf293ed4988540061ae1'
Get-VerifiedBaseline "$baseUrl/EfootballBot-5.0.0.exe" $oldPortable '8dad4406c6652dffdf8410a733aeb468f34d7fbc8628cda6d59d39f5a6845c6e'
$candidateSetup = (Resolve-Path -LiteralPath (Join-Path $AssetsDir "EfootballBot-$Version-x64-setup.exe")).Path
$candidatePortable = (Resolve-Path -LiteralPath (Join-Path $AssetsDir "EfootballBot-$Version.exe")).Path
$thin = (Resolve-Path -LiteralPath 'v2/target/release/efootball-bot.exe').Path
function Run-Checked([string]$Exe,[string]$Arguments,[int]$Expected=0) {
    # NSIS may use a child process; -Wait tracks the tree. The resource verifier
    # itself is a single non-UI process and must finish within 90 seconds.
    if ($Arguments -eq '--verify-embedded-resources') {
        $process = Start-Process -FilePath $Exe -ArgumentList $Arguments -WorkingDirectory (Split-Path -Parent $Exe) -WindowStyle Hidden -PassThru
        if (-not $process.WaitForExit(90000)) {
            try { $process.Kill() } finally { $process.Dispose() }
            throw "Resource verification timed out: $Exe"
        }
    } else {
        $process = Start-Process -FilePath $Exe -ArgumentList $Arguments -WorkingDirectory (Split-Path -Parent $Exe) -WindowStyle Hidden -PassThru -Wait
    }
    try {
        if ($process.ExitCode -ne $Expected) {
            throw "Process exited $($process.ExitCode), expected $Expected : $Exe"
        }
    } finally { $process.Dispose() }
}
function Same-File([string]$Actual,[string]$Expected) {
    if (!(Test-Path -LiteralPath $Actual -PathType Leaf) -or
        (Get-FileHash -LiteralPath $Actual -Algorithm SHA256).Hash -ne
        (Get-FileHash -LiteralPath $Expected -Algorithm SHA256).Hash) {
        throw "File missing or SHA-256 differs: $Actual"
    }
}
# Tauri CLI 2.13.1 patches the first bundle-type token before making
# the NSIS archive and restores the original thin EXE afterward.
# See tauri-bundler/src/bundle.rs at tag tauri-cli-v2.13.1.
# Derive the exact expected binary without normalizing the installed file.
function Get-ExpectedNsisHash([byte[]]$Bytes) {
    $token = '__TAURI_BUNDLE_TYPE_VAR_UNK'
    $replacement = [Text.Encoding]::ASCII.GetBytes('__TAURI_BUNDLE_TYPE_VAR_NSS')
    $index = [Text.Encoding]::GetEncoding(28591).GetString($Bytes).IndexOf($token, [StringComparison]::Ordinal)
    if ($index -lt 0) { throw 'Thin EXE has no Tauri bundle-type marker' }
    $expected = [byte[]]$Bytes.Clone()
    [Array]::Copy($replacement, 0, $expected, $index, $replacement.Length)
    $sha = [Security.Cryptography.SHA256]::Create()
    try { [BitConverter]::ToString($sha.ComputeHash($expected)).Replace('-', '') }
    finally { $sha.Dispose() }
}
$expectedNsisHash = Get-ExpectedNsisHash ([IO.File]::ReadAllBytes($thin))
function Verify-Install([string]$InstallDir,[string]$ExpectedVersion,[bool]$Candidate) {
    $installed = Get-ItemProperty -LiteralPath $reg
    if ($installed.DisplayVersion -ne $ExpectedVersion -or
        [IO.Path]::GetFullPath(([string]$installed.InstallLocation).Trim('"')) -ine [IO.Path]::GetFullPath($InstallDir)) {
        throw "Unexpected install registry version/path: $($installed.DisplayVersion) $($installed.InstallLocation)"
    }
    $mainName = [string]$installed.MainBinaryName
    if ($mainName -notmatch '^[^/\\:]+\.exe$') { throw 'Invalid installed main binary name' }
    $exe = Join-Path $InstallDir $mainName
    if (!(Test-Path -LiteralPath $exe -PathType Leaf)) { throw 'Main executable missing' }
    if ($Candidate) {
        $actualHash = (Get-FileHash -LiteralPath $exe -Algorithm SHA256).Hash
        if ($actualHash -ne $expectedNsisHash) {
            throw "Installed EXE SHA-256 differs: expected NSIS-patched $expectedNsisHash, actual $actualHash ($exe)"
        }
        $staged = (Resolve-Path -LiteralPath 'v2/src-tauri/resources').Path
        foreach ($src in Get-ChildItem -LiteralPath $staged -File -Recurse) {
            Same-File (Join-Path $InstallDir ([IO.Path]::GetRelativePath($staged,$src.FullName))) $src.FullName
        }
        Same-File (Join-Path $InstallDir 'CHANGELOG.md') (Join-Path $repo 'CHANGELOG.md')
    }
    Run-Checked $exe '--verify-embedded-resources' 2
    $exe
}
function Seed-UserData([string]$AppRoot) {
    # Both v5.0.0 and the candidate resolve_data_dir choose an existing,
    # writable <exe parent>/data before cwd or APPDATA fallbacks. All three
    # test targets are writable per-user paths and we explicitly launch with
    # exe-parent working directory. This fixture tests that supported branch
    # only (not the read-only Program Files or legacy fallback).
    if (!(Test-Path -LiteralPath $AppRoot -PathType Container)) {
        throw "Application root missing: $AppRoot"
    }
    $data = Join-Path $AppRoot 'data'
    New-Item -ItemType Directory -Force -Path $data | Out-Null
    Set-Content -LiteralPath (Join-Path $data 'config.json') -Value '{"smoke":"config"}' -Encoding utf8
    Set-Content -LiteralPath (Join-Path $data 'daily-stats-v2.json') -Value '{"smoke":"stats"}' -Encoding utf8
    @(
        foreach ($file in 'config.json','daily-stats-v2.json') {
            $path = Join-Path $data $file
            [PSCustomObject]@{ Path=$path; Hash=(Get-FileHash -LiteralPath $path -Algorithm SHA256).Hash }
        }
    )
}
function Verify-UserData($Fixtures) {
    foreach ($entry in $Fixtures) {
        if (!(Test-Path -LiteralPath $entry.Path -PathType Leaf) -or
            (Get-FileHash -LiteralPath $entry.Path -Algorithm SHA256).Hash -ne $entry.Hash) {
            throw "Configuration/statistics changed or lost: $($entry.Path)"
        }
    }
}
function Wait-Uninstalled([scriptblock]$Observe,[int]$TimeoutMs=20000,[int]$IntervalMs=200) {
    # NSIS can self-copy to a temporary process. Even after the launcher
    # exits successfully, wait for the observable uninstall postconditions.
    # This is not a successful exit if a file or registry key remains.
    $watch = [Diagnostics.Stopwatch]::StartNew()
    $clean = 0
    do {
        $state = & $Observe
        if (!$state.RegistryPresent -and !$state.ExePresent -and !$state.UninstallerPresent) {
            $clean++
            if ($clean -ge 2) { return $watch.ElapsedMilliseconds }
        } else {
            $clean = 0
        }
        if ($watch.ElapsedMilliseconds -ge $TimeoutMs) {
            throw "Uninstall postconditions not met after $($watch.ElapsedMilliseconds)ms: registry=$($state.RegistryPresent), executable=$($state.ExePresent), uninstaller=$($state.UninstallerPresent)"
        }
        Start-Sleep -Milliseconds $IntervalMs
    } while ($true)
}
function Uninstall-Checked([string]$InstallDir,[string]$Exe,$Fixtures) {
    # No /DELETEAPPDATA. Check registry and exact executable removal as well
    # as preserved fixtures; leave runner cleanup to the disposable runner.
    $uninstaller = Join-Path $InstallDir 'uninstall.exe'
    $observe = {
        [PSCustomObject]@{
            RegistryPresent = Test-Path -LiteralPath $reg
            ExePresent = Test-Path -LiteralPath $Exe
            UninstallerPresent = Test-Path -LiteralPath $uninstaller
        }
    }
    try {
        Run-Checked $uninstaller '/S'
        $initial = & $observe
        Write-Host "Uninstall launcher exited: registry=$($initial.RegistryPresent), executable=$($initial.ExePresent), uninstaller=$($initial.UninstallerPresent)"
        $elapsed = Wait-Uninstalled $observe
    } catch {
        $state = & $observe
        Write-Host "Uninstall failed in $InstallDir registry=$($state.RegistryPresent), executable=$($state.ExePresent), uninstaller=$($state.UninstallerPresent)"
        if ($state.ExePresent) {
            try {
                $file = Get-Item -LiteralPath $Exe -Force
                Write-Host "Remaining file: $($file.FullName) size=$($file.Length) attributes=$($file.Attributes)"
                $stream = [IO.File]::Open($Exe, 'Open', 'Read', 'None')
                $stream.Dispose()
                Write-Host 'Exclusive read succeeded after uninstall failure'
            } catch {
                $reason = $_.Exception.GetBaseException()
                Write-Host "Remaining file probe: HRESULT=$($reason.HResult) $($reason.Message)"
            }
        }
        throw
    }
    Verify-UserData $Fixtures
    Write-Host "Uninstall postconditions verified in $($elapsed)ms"
}

$oldLocal = $env:LOCALAPPDATA
try {
    # Prevent portable extraction from touching the runner's default cache.
    $env:LOCALAPPDATA = Join-Path $root 'cache'
    New-Item -ItemType Directory -Path $env:LOCALAPPDATA | Out-Null
    $portableDir = Join-Path $root 'portable'
    New-Item -ItemType Directory -Path $portableDir | Out-Null
    $portable = Join-Path $portableDir 'EfootballBot.exe'
    Copy-Item -LiteralPath $oldPortable -Destination $portable
    Run-Checked $portable '--verify-embedded-resources'
    $portableData = Seed-UserData $portableDir
    # Full-package replacement of the same path. The actual updater's hash,
    # differential fallback and startup rollback are covered by Rust fixtures.
    Copy-Item -LiteralPath $candidatePortable -Destination $portable -Force
    Same-File $portable $candidatePortable
    Run-Checked $portable '--verify-embedded-resources'
    Verify-UserData $portableData
    Write-Host 'PASS actual baseline and candidate portable resources + full byte replacement data retention'
} finally { $env:LOCALAPPDATA = $oldLocal }

$installDir = Join-Path $root 'old to new'
# /D is intentionally last and unquoted (NSIS syntax).
Run-Checked $oldSetup "/S /D=$installDir"
$oldExe = Verify-Install $installDir '5.0.0' $false
$installedData = Seed-UserData $installDir
# No /D for upgrade: exercise RestorePreviousInstallLocation via the old
# quoted registry UninstallString, not a path override that could hide a bug.
Run-Checked $candidateSetup '/S'
$exe = Verify-Install $installDir $Version $true
Verify-UserData $installedData
Uninstall-Checked $installDir $exe $installedData
Write-Host 'PASS actual baseline installer, upgrade, all staged resources, uninstall + data retention'

$cleanInstallDir = Join-Path $root 'clean-install'
Run-Checked $candidateSetup "/S /D=$cleanInstallDir"
$exe = Verify-Install $cleanInstallDir $Version $true
$cleanData = Seed-UserData $cleanInstallDir
Uninstall-Checked $cleanInstallDir $exe $cleanData
Write-Host 'PASS clean candidate install, all staged resources, uninstall + data retention'
