<#
.SYNOPSIS
    在 Windows 上跑 VisionProbe 的 YOLO A/B：同一帧对比「进程内 YOLO」与「Rust 侧车 YOLO」。

.DESCRIPTION
    一键完成：
      1) 检查 dotnet SDK，构建 tools\VisionProbe（增量，可用 -NoBuild 跳过）
      2) 定位 / 构建 rust\bin\vision-svc.exe（可用 -SidecarPath 指定现成 exe）
      3) 为侧车准备 ORT_DYLIB_PATH（侧车从 rust\bin 启动，自身找不到 onnxruntime.dll）
      4) 选基准帧：-Frame 指定 → 自动找最新采样帧 → 截取主屏兜底
      5) 执行 VisionProbe --yolo-ab，屏幕输出同时落一份日志，便于贴回分析

.PARAMETER Frame
    当基准帧的 PNG 绝对/相对路径。省略时自动找最新采样帧，找不到就截屏。

.PARAMETER Configuration
    Release（默认）或 Debug。

.PARAMETER NoBuild
    跳过 dotnet build，直接用已有产物（产物不存在时仍会报错提示）。

.PARAMETER SidecarPath
    已编译好的 vision-svc.exe。本机没装 Rust 时用；会被复制到探针目录下供 Locator 找到。

.PARAMETER SkipSidecarBuild
    找不到 rust\bin\vision-svc.exe 时不自动执行 rust\build.bat（只测进程内那两项）。

.EXAMPLE
    pwsh tools\run-visionprobe.ps1

.EXAMPLE
    pwsh tools\run-visionprobe.ps1 -Frame .\docs\shot.png -Configuration Debug

.EXAMPLE
    pwsh tools\run-visionprobe.ps1 -Mode breakdown    # 每帧耗时分解（往返/预处理/推理/后处理）

.EXAMPLE
    pwsh tools\run-visionprobe.ps1 -SidecarPath D:\build\vision-svc.exe
#>
[CmdletBinding()]
param(
    [string]$Frame = '',
    [ValidateSet('Release', 'Debug')]
    [string]$Configuration = 'Release',
    [switch]$NoBuild,
    [string]$SidecarPath = '',
    [switch]$SkipSidecarBuild,
    # yolo-ab = 进程内 vs 侧车；breakdown = 每帧耗时分解（往返/预处理/推理/后处理）
    [ValidateSet('yolo-ab', 'breakdown')]
    [string]$Mode = 'yolo-ab'
)

$ErrorActionPreference = 'Stop'
$repo = Split-Path -Parent $PSScriptRoot
$probeProject = Join-Path $repo 'tools\VisionProbe\VisionProbe.csproj'

function Step([string]$msg) { Write-Host "`n=== $msg ===" -ForegroundColor Cyan }
function Warn([string]$msg) { Write-Host "  [警告] $msg" -ForegroundColor Yellow }
function Info([string]$msg) { Write-Host "  $msg" }

Write-Host "仓库：$repo"

# ---------- 1. dotnet ----------
Step '1/5 检查 dotnet SDK'
$dotnet = Get-Command dotnet -ErrorAction SilentlyContinue
if (-not $dotnet) {
    throw '未找到 dotnet。请先安装 .NET 10 SDK（仓库 global.json 要求 10.0.401，latestPatch 前滚）。'
}
$sdkList = (& dotnet --list-sdks) -join "`n"
$need = '10.0.4'
if ($sdkList -notmatch [regex]::Escape($need)) {
    Warn "本机 SDK 列表里没看到 $need（global.json 要求 10.0.401）。若构建失败请先装对应 SDK。"
}
Info ($sdkList -split "`n" | Select-Object -First 3 | Out-String).Trim()

# ---------- 2. 侧车 ----------
Step '2/5 准备 vision-svc.exe'
$probeOut = $null
$sidecarInProbe = $null
$sidecar = $null

if ($SidecarPath) {
    if (-not (Test-Path -LiteralPath $SidecarPath)) { throw "指定的侧车不存在：$SidecarPath" }
    $sidecar = (Resolve-Path -LiteralPath $SidecarPath).Path
    Info "使用指定侧车：$sidecar（稍后复制到探针目录）"
} else {
    $built = Join-Path $repo 'rust\bin\vision-svc.exe'
    if (Test-Path -LiteralPath $built) {
        $sidecar = $built
        Info "使用已有产物：$sidecar"
    } elseif ($SkipSidecarBuild) {
        Warn 'rust\bin\vision-svc.exe 不存在且已 -SkipSidecarBuild：侧车两项会显示「未找到」。'
    } else {
        $buildBat = Join-Path $repo 'rust\build.bat'
        if (-not (Get-Command cargo -ErrorAction SilentlyContinue)) {
            Warn '未找到 cargo（Rust 工具链），跳过侧车构建：只能测「进程内」两项。'
            Warn '装上 Rust 后重跑，或用 -SidecarPath 指定别人编好的 vision-svc.exe。'
        } elseif (-not (Test-Path -LiteralPath $buildBat)) {
            Warn "缺少 $buildBat，跳过侧车构建。"
        } else {
            Info '执行 rust\build.bat（cargo build --release，首次较慢）...'
            & cmd.exe /c "`"$buildBat`""
            if ($LASTEXITCODE -ne 0) {
                Warn "rust\build.bat 失败（exit=$LASTEXITCODE）：侧车两项会显示「未找到」，其余照常。"
            } elseif (Test-Path -LiteralPath $built) {
                $sidecar = $built
                Info "构建完成：$sidecar"
            }
        }
    }
}

# ---------- 3. 构建探针 ----------
Step "3/5 构建 VisionProbe（$Configuration）"
if ($NoBuild) {
    Info '已 -NoBuild，跳过构建'
} else {
    & dotnet build $probeProject -c $Configuration -v minimal
    if ($LASTEXITCODE -ne 0) { throw "dotnet build 失败（exit=$LASTEXITCODE）" }
}

$probeExe = Get-ChildItem -Path (Join-Path $repo "tools\VisionProbe\bin\$Configuration") -Filter 'VisionProbe.exe' -Recurse -File -ErrorAction SilentlyContinue |
    Sort-Object LastWriteTime -Descending | Select-Object -First 1
if ($probeExe) {
    $probeOut = $probeExe.DirectoryName
    Info "探针：$($probeExe.FullName)"
}

# ---------- 4. 运行环境（ORT 原生库 / 侧车 / 模型） ----------
Step '4/5 准备运行环境'
if ($probeOut) {
    if ($sidecar) {
        $sidecarInProbe = Join-Path $probeOut 'vision-svc.exe'
        if ((Resolve-Path -LiteralPath $sidecar).Path -ne $sidecarInProbe) {
            Copy-Item -LiteralPath $sidecar -Destination $sidecarInProbe -Force
        }
        Info "侧车已就位：$sidecarInProbe"
    }

    # 侧车用 ort 的 load-dynamic，必须显式告诉它 onnxruntime.dll 在哪；
    # 探针自己是自包含输出，目录里就有该 DLL，直接指过去。
    if (-not $env:ORT_DYLIB_PATH) {
        $ort = Join-Path $probeOut 'onnxruntime.dll'
        if (-not (Test-Path -LiteralPath $ort)) {
            $ort = Get-ChildItem -Path (Join-Path $repo 'src\EfootballBot\bin') -Filter 'onnxruntime.dll' -Recurse -File -ErrorAction SilentlyContinue |
                Sort-Object LastWriteTime -Descending | Select-Object -First 1 -ExpandProperty FullName
        }
        if ($ort) {
            $env:ORT_DYLIB_PATH = $ort
            Info "ORT_DYLIB_PATH = $ort"
        } else {
            Warn '没找到 onnxruntime.dll：侧车可能因加载 ORT 失败而无法推理。请先 dotnet build 主工程。'
        }
        if (-not (Test-Path -LiteralPath (Join-Path $probeOut 'DirectML.dll'))) {
            Info '提示：输出目录没有 DirectML.dll（本项目 ORT 包是 CPU 版），侧车 DML 会回落 CPU，属预期。'
        }
    } else {
        Info "沿用已有 ORT_DYLIB_PATH = $env:ORT_DYLIB_PATH"
    }

    $yolo = Join-Path $probeOut 'models\yolo\yolo26n.onnx'
    if (Test-Path -LiteralPath $yolo) { Info "模型：$yolo" } else { Warn "探针目录缺少 models\yolo\yolo26n.onnx：YOLO 两项会报「找不到 yolo 模型」。" }
}

# ---------- 5. 选帧并运行 ----------
Step '5/5 选基准帧并执行 --yolo-ab'
$framePath = ''
if ($Frame) {
    if (-not (Test-Path -LiteralPath $Frame)) { throw "指定帧不存在：$Frame" }
    $framePath = (Resolve-Path -LiteralPath $Frame).Path
} else {
    $candidates = @(
        (Join-Path $repo 'data'),
        (Join-Path $repo "src\EfootballBot\bin\$Configuration"),
        (Join-Path $repo 'docs'),
        (Join-Path $repo 'training')
    ) | Where-Object { Test-Path -LiteralPath $_ }
    if ($candidates) {
        $png = Get-ChildItem -Path $candidates -Filter '*.png' -Recurse -File -ErrorAction SilentlyContinue |
            Sort-Object LastWriteTime -Descending | Select-Object -First 1
        if ($png) { $framePath = $png.FullName; Info "自动选用最新 PNG：$framePath" }
    }
    if (-not $framePath) {
        # 兜底：截主屏（内容不影响 ms，反正都会被 letterbox 到 640x640）
        $tmpDir = Join-Path $env:TEMP 'visionprobe'
        New-Item -ItemType Directory -Force -Path $tmpDir | Out-Null
        $framePath = Join-Path $tmpDir 'screen.png'
        Add-Type -AssemblyName System.Drawing
        Add-Type -AssemblyName System.Windows.Forms
        $bounds = [System.Windows.Forms.Screen]::PrimaryScreen.Bounds
        $bmp = New-Object System.Drawing.Bitmap $bounds.Width, $bounds.Height
        $g = [System.Drawing.Graphics]::FromImage($bmp)
        try {
            $g.CopyFromScreen($bounds.Location, [System.Drawing.Point]::Empty, $bounds.Size)
            $bmp.Save($framePath, [System.Drawing.Imaging.ImageFormat]::Png)
        } finally {
            $g.Dispose(); $bmp.Dispose()
        }
        Info "未给 -Frame 且没找到采样帧，已截屏：$framePath"
    }
}

$logDir = Join-Path $env:TEMP 'visionprobe'
New-Item -ItemType Directory -Force -Path $logDir | Out-Null
$log = Join-Path $logDir ("yolo-ab-" + (Get-Date -Format 'yyyyMMdd-HHmmss') + '.log')

Write-Host ''
Info "帧：$framePath（内容不影响 ms：都会 letterbox 到 640×640）"
Info "日志：$log"

$probeSwitch = if ($Mode -eq 'breakdown') { '--frame-breakdown' } else { '--yolo-ab' }
if ($probeExe) {
    & $probeExe.FullName $probeSwitch $framePath 2>&1 | Tee-Object -FilePath $log
} else {
    Warn '未找到 VisionProbe.exe，回退到 dotnet run（会再走一次构建检查）'
    & dotnet run --project (Join-Path $repo 'tools\VisionProbe') -c $Configuration -- $probeSwitch $framePath 2>&1 |
        Tee-Object -FilePath $log
}
$code = $LASTEXITCODE

Write-Host ''
if ($code -eq 0) {
    Write-Host '完成。判读要点：' -ForegroundColor Green
    Write-Host '  · 只输出「进程内 + 侧车」两行 = 当前 Program.cs 是旧版对照；新版会打四组合表（进程内/侧车 × GPU/CPU）'
    Write-Host '  · 侧车 CPU ≈ 进程内 CPU  → 瓶颈在 CPU 推理本身，不是 Rust/侧车开销'
    Write-Host '  · 侧车 DML ≈ 进程内 GPU  → 主因是执行后端（EP），换 DML/CUDA 原生包才有收益'
    Write-Host '  · 侧车 DML 行出现「DirectML 初始化失败…回落 CPU」→ 随包是 CPU 版 onnxruntime.dll，属预期'
    Write-Host "  · 完整输出已保存：$log"
} else {
    Write-Host "VisionProbe 退出码 $code，日志：$log" -ForegroundColor Red
}
exit $code
