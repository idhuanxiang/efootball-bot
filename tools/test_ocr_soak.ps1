# Offline OCR only. Build the ocr_regression release example first.
param(
    [Parameter(Mandatory)][string]$OutputDirectory,
    [ValidateRange(1,86400)][int]$Seconds = 86400
)
$ErrorActionPreference = 'Stop'
. (Join-Path $PSScriptRoot 'ocr_resource_guard.ps1')
$root = Split-Path -Parent $PSScriptRoot
$exe = Join-Path $root 'v2/target/release/examples/ocr_regression.exe'
if (!(Test-Path -LiteralPath $exe)) { throw "Build ocr_regression with cargo build --release --locked --manifest-path v2/Cargo.toml -p v2-vision --example ocr_regression" }
if (!$env:ORT_DYLIB_PATH) { $env:ORT_DYLIB_PATH = Join-Path $root 'v2/vendor/onnxruntime.dll' }
$out = (New-Item -ItemType Directory -Force -Path $OutputDirectory).FullName
$latency = Join-Path $out 'latency.csv'
$resources = Join-Path $out 'resources.csv'
$status = Join-Path $out 'status.txt'
if (Test-Path -LiteralPath $status) { throw 'Use a new output directory for each run.' }
$start = Get-Date
$proc = Start-Process -FilePath $exe -ArgumentList @('soak', $Seconds) -WindowStyle Hidden -PassThru -RedirectStandardOutput $latency -RedirectStandardError (Join-Path $out 'engine.log')
"running pid=$($proc.Id) start=$($start.ToString('o')) duration_s=$Seconds" | Set-Content $status
try {
    $guard = @{}
    $progressState = @{}
    $lastCpu = 0.0
    $lastTime = $start
    do {
        $proc.Refresh()
        if ($proc.HasExited) { break }
        $now = Get-Date
        $cpu = $proc.TotalProcessorTime.TotalSeconds
        $interval = ($now - $lastTime).TotalSeconds
        $sample = [pscustomobject]@{
            time = $now.ToString('o')
            seconds = [int]($now - $start).TotalSeconds
            private_bytes = $proc.PrivateMemorySize64
            working_set = $proc.WorkingSet64
            threads = $proc.Threads.Count
            handles = $proc.HandleCount
            cpu_seconds = $cpu
            cpu_percent = if ($interval -gt 1) { [math]::Round(100 * ($cpu - $lastCpu) / $interval / [Environment]::ProcessorCount, 2) }
        }
        $sample | Export-Csv -Append -Path $resources -NoTypeInformation -WarningAction SilentlyContinue
        Test-OcrResourceSample -State $guard -Sample $sample
        Test-OcrReplayProgress -State $progressState -Seconds $sample.seconds -LastRow (Get-Content $latency -Tail 1)
        $lastCpu = $cpu
        $lastTime = $now
        if (($now - $start).TotalSeconds -gt $Seconds + 120) { throw 'OCR replay timeout' }
    } until ($proc.WaitForExit(30000))
    $proc.WaitForExit()
    if ($proc.ExitCode -ne 0 -or (Get-Content $latency -Tail 1) -notmatch ',complete$') {
        throw "Replay did not complete. Exit code $($proc.ExitCode)"
    }
    Test-OcrReplayProgress -State $progressState -Seconds $Seconds -LastRow (Get-Content $latency -Tail 1) -RequiredDuration $Seconds
    "completed at $((Get-Date).ToString('o'))" | Add-Content $status
} catch {
    "failed: $_" | Add-Content $status
    throw
} finally {
    if (!$proc.HasExited) { $proc.Kill() }
    $proc.Dispose()
}
