param(
    [Parameter(Mandatory = $true, Position = 0)]
    [string]$Path,
    [ValidateSet('tiny', 'small', 'both')]
    [string]$Tier = 'both',
    [string]$ModelsDir = ''
)

$ErrorActionPreference = 'Stop'
$repoRoot = Resolve-Path (Join-Path $PSScriptRoot '..')
$ortDll = Join-Path $repoRoot 'v2\vendor\onnxruntime.dll'
if (-not (Test-Path $ortDll)) {
    throw "未找到 ONNX Runtime: $ortDll"
}
$resolved = (Resolve-Path -LiteralPath $Path).Path
if (-not $ModelsDir) {
    $ModelsDir = (Join-Path $repoRoot 'src\EfootballBot\models')
}

$tempDir = $null
$prevOrt = $env:ORT_DYLIB_PATH
try {
    if ($resolved.ToLowerInvariant().EndsWith('.zip')) {
        $tempDir = Join-Path ([System.IO.Path]::GetTempPath()) ("diag-replay-" + [guid]::NewGuid().ToString('N'))
        New-Item -ItemType Directory -Path $tempDir | Out-Null
        Expand-Archive -LiteralPath $resolved -DestinationPath $tempDir -Force
        $target = $tempDir
    } else {
        $target = $resolved
    }

    $env:ORT_DYLIB_PATH = $ortDll
    $manifest = Join-Path $repoRoot 'v2\Cargo.toml'
    & cargo run --release --manifest-path $manifest -p v2-bot --example diag_replay -- $target --models $ModelsDir --tier $Tier
    if ($LASTEXITCODE -ne 0) {
        exit $LASTEXITCODE
    }
} finally {
    if ($null -eq $prevOrt) {
        Remove-Item Env:ORT_DYLIB_PATH -ErrorAction SilentlyContinue
    } else {
        $env:ORT_DYLIB_PATH = $prevOrt
    }
    if ($tempDir -and (Test-Path -LiteralPath $tempDir)) {
        Remove-Item -LiteralPath $tempDir -Recurse -Force
    }
}
