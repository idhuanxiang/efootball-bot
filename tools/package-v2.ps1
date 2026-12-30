param(
    [Parameter(Mandatory=$true)][string]$Version,
    [string]$AssetsDir = 'release-v2',
    [switch]$ProxyAlreadyVerified
)
$ErrorActionPreference = 'Stop'
$Repo = Split-Path -Parent $PSScriptRoot
Set-Location $Repo
if ($Version -cnotmatch '^([2-9]|[1-9][0-9]+)\.(0|[1-9][0-9]*)\.(0|[1-9][0-9]*)(\.[0-9]+|-[0-9A-Za-z-]+(\.[0-9A-Za-z-]+)*)?$') {
    throw 'Expected a valid v2+ version'
}
$tauri = (Get-Content -LiteralPath 'v2/src-tauri/tauri.conf.json' -Raw | ConvertFrom-Json).version
$cargo = [regex]::Match((Get-Content -LiteralPath 'v2/src-tauri/Cargo.toml' -Raw), '(?m)^version\s*=\s*"([^"]+)"').Groups[1].Value
$lock = [regex]::Match((Get-Content -LiteralPath 'v2/Cargo.lock' -Raw), '(?m)^name = "efootball-bot"\r?\nversion = "([^"]+)"').Groups[1].Value
$uiPkg = (Get-Content -LiteralPath 'v2/ui/package.json' -Raw | ConvertFrom-Json).version
if ($tauri -cne $Version -or $cargo -cne $Version -or $lock -cne $Version -or $uiPkg -cne $Version) {
    throw "Version mismatch (requested=$Version, Tauri=$tauri, Cargo=$cargo, Cargo.lock=$lock, UI=$uiPkg)"
}
$code = [regex]::Escape("## v$Version")
$note = [regex]::Match((Get-Content -LiteralPath 'CHANGELOG.md' -Raw), "(?ms)^$code[ \t]*\r?\n(.*?)(?=^## |\z)")
if (!$note.Success -or !$note.Groups[1].Value.Trim()) { throw "Missing release notes for v$Version" }
$env:EFOOTBALL_APP_VERSION = $Version
$env:TAURI_CONFIG = @{version=$Version} | ConvertTo-Json -Compress
if (-not $env:EFOOTBALL_BUNDLE_DML -or -not $env:EFOOTBALL_BUNDLE_VIIPER) {
    throw 'Stage DirectML and official VIIPER resources before packaging'
}
if (-not (Test-Path -LiteralPath 'v2/ui/dist/index.html')) { throw 'Frontend build missing' }
if (-not $ProxyAlreadyVerified) {
    & ./tools/xinput-proxy/build-rust.ps1 -OutputDir ./tools/xinput-proxy
}
foreach ($name in 'xinput1_3.dll', 'xinput1_4.dll') {
    & ./tools/xinput-proxy/verify-dll.ps1 -Path "tools/xinput-proxy/$name"
    if ($LASTEXITCODE) { throw "Invalid proxy exports: $name" }
    $bytes = [IO.File]::ReadAllBytes((Resolve-Path -LiteralPath "tools/xinput-proxy/$name").Path)
    if (-not [Text.Encoding]::ASCII.GetString($bytes).Contains('EFOOTBALL_BOT_PROXY_RUST_V2')) {
        throw "Refusing to package non-Rust proxy: $name"
    }
}

$timer = [Diagnostics.Stopwatch]::StartNew()
& cargo build --locked --manifest-path v2/Cargo.toml --release -p efootball-bot
if ($LASTEXITCODE -ne 0) { throw 'Single release binary build failed' }
foreach ($name in 'xinput1_3.dll', 'xinput1_4.dll') {
    if ((Get-FileHash -LiteralPath "tools/xinput-proxy/$name").Hash -ne
        (Get-FileHash -LiteralPath "v2/src-tauri/resources/$name").Hash) {
        throw "Staged proxy differs from tested DLL: $name"
    }
}
Write-Host "Single host compile: $($timer.Elapsed.TotalSeconds) seconds"

$assets = (New-Item -ItemType Directory -Force -Path $AssetsDir).FullName
$base = (Get-Item 'v2/target/release/efootball-bot.exe').FullName
$portable = Join-Path $assets "EfootballBot-$Version.exe"
$timer.Restart()
& python tools/package_v2_portable.py --base $base --resources v2/src-tauri/resources --changelog CHANGELOG.md --out $portable
if ($LASTEXITCODE -ne 0) { throw 'Portable resource generation failed' }
if ((Get-Item -LiteralPath $portable).Length -lt 31457280) { throw 'Portable runtime size too small' }
Write-Host "Portable packaging: $($timer.Elapsed.TotalSeconds) seconds"

# Runtime check on the actual packaged EXE (no WebView, game or pad session).
# Verify the installer base has no embedded payload before NSIS bundling.
function Test-ResourceMode([string]$Exe, [int]$Expected) {
    $p = Start-Process -FilePath $Exe -ArgumentList '--verify-embedded-resources' -WindowStyle Hidden -PassThru
    try {
        if (-not $p.WaitForExit(90000)) {
            $p.Kill()
            throw "Resource smoke test timed out: $Exe"
        }
        if ($p.ExitCode -ne $Expected) { throw "Resource smoke test failed ($($p.ExitCode), expected $Expected): $Exe" }
    } finally {
        $p.Dispose()
    }
}
$oldLocal = $env:LOCALAPPDATA
$testRoot = Join-Path ([IO.Path]::GetTempPath()) ("ef-resource-smoke-" + [Guid]::NewGuid().ToString('N'))
try {
    New-Item -ItemType Directory -Path $testRoot | Out-Null
    $env:LOCALAPPDATA = $testRoot
    Test-ResourceMode $base 2
    Test-ResourceMode $portable 0
    $bundles = @(Get-ChildItem -LiteralPath (Join-Path $testRoot 'efootball-bot/bundles') -Directory)
    if ($bundles.Count -ne 1) { throw 'Expected one extracted portable resource cache' }
    foreach ($source in Get-ChildItem -Path 'v2/src-tauri/resources' -File -Recurse) {
        $relative = [IO.Path]::GetRelativePath((Get-Item 'v2/src-tauri/resources').FullName, $source.FullName)
        $extracted = Join-Path $bundles[0].FullName $relative
        if (-not (Test-Path -LiteralPath $extracted -PathType Leaf) -or
            (Get-FileHash -LiteralPath $source.FullName).Hash -ne (Get-FileHash -LiteralPath $extracted).Hash) {
            throw "Portable runtime resource differs: $relative"
        }
    }
    if ((Get-FileHash 'CHANGELOG.md').Hash -ne (Get-FileHash (Join-Path $bundles[0].FullName 'CHANGELOG.md')).Hash) {
        throw 'Portable runtime changelog differs'
    }
    Write-Host 'Verified actual portable runtime extracted every staged resource byte'
} finally {
    $env:LOCALAPPDATA = $oldLocal
    if (Test-Path -LiteralPath $testRoot) {
        Remove-Item -LiteralPath $testRoot -Recurse -Force
    }
}

$timer.Restart()
Push-Location v2
try {
    $overridePath = Join-Path ([IO.Path]::GetTempPath()) ("ef-tauri-bundle-" + [Guid]::NewGuid().ToString('N') + '.json')
    $cfg = Get-Content src-tauri/tauri.conf.json -Raw | ConvertFrom-Json -AsHashtable
    foreach ($asset in @("DirectML.dll","onnxruntime_providers_shared.dll","ONNXRuntime-LICENSE.txt","ONNXRuntime-ThirdPartyNotices.txt","DirectML-LICENSE.txt","DirectML-ThirdPartyNotices.txt","viiper.exe","VIIPER-LICENSE.txt","VIIPER-SOURCE.txt")) {
        $cfg.bundle.resources["resources/$asset"] = $asset
    }
    @{ build = @{ beforeBuildCommand = $null }; bundle = @{ resources = $cfg.bundle.resources }; version = $Version } | ConvertTo-Json -Depth 8 | Set-Content -Path $overridePath -Encoding utf8
    # Bundle the already-compiled thin executable, without a second cargo build.
    if ($env:EFOOTBALL_USE_CARGO_TAURI -eq '1') {
        & cargo tauri bundle --bundles nsis --config $overridePath --ci
    } else {
        & ./ui/node_modules/.bin/tauri.cmd bundle --bundles nsis --config $overridePath --ci
    }
    if ($LASTEXITCODE -ne 0) { throw 'NSIS bundle failed' }
    $installers = @(Get-ChildItem -Path 'target/release/bundle/nsis' -Filter '*-setup.exe' -File)
    if ($installers.Count -ne 1 -or $installers[0].Length -lt 31457280) { throw 'NSIS installer was not produced' }
    Copy-Item -LiteralPath $installers[0].FullName -Destination (Join-Path $assets "EfootballBot-$Version-x64-setup.exe")
    Write-Host "NSIS bundle-only: $($timer.Elapsed.TotalSeconds) seconds"
} finally {
    Pop-Location
    if ($overridePath -and (Test-Path -LiteralPath $overridePath)) { Remove-Item -LiteralPath $overridePath -Force }
}
