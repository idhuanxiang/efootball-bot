$ErrorActionPreference = 'Stop'
. (Join-Path $PSScriptRoot 'ocr_resource_guard.ps1')

function Send-OcrTestSample($state, $seconds, $cpu, $threads, $memory) {
    Test-OcrResourceSample -State $state -Sample ([pscustomobject]@{
        seconds=$seconds; cpu_percent=$cpu; threads=$threads; private_bytes=$memory
    })
}
foreach ($case in @('CPU','Thread','Private memory')) {
    $state = @{}
    Send-OcrTestSample $state 299 100 200 2GB
    if ($state.Count) { throw 'Warmup sample was used' }
    Send-OcrTestSample $state 300 1 40 500MB
    Send-OcrTestSample $state 330 100 80 500MB
    Send-OcrTestSample $state 360 100 80 500MB
    Send-OcrTestSample $state 390 1 56 1012MB
    $cpu = if ($case -eq 'CPU') { 85 } else { 1 }
    $threads = if ($case -eq 'Thread') { 57 } else { 40 }
    $memory = if ($case -eq 'Private memory') { 1013MB } else { 500MB }
    Send-OcrTestSample $state 420 $cpu $threads 500MB
    Send-OcrTestSample $state 450 $cpu $threads 500MB
    try {
        Send-OcrTestSample $state 480 $cpu $threads $memory
        throw "Missing resource alarm for $case"
    } catch {
        if (!$_.Exception.Message.StartsWith($case)) { throw }
    }
    Write-Output "$case guard passed"
}
