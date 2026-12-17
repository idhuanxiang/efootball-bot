$ErrorActionPreference = 'Stop'
. (Join-Path $PSScriptRoot 'ocr_resource_guard.ps1')

function Send-OcrTestSample($state, $seconds, $cpu, $threads, $memory, $handles = 150) {
    Test-OcrResourceSample -State $state -Sample ([pscustomobject]@{
        seconds=$seconds; cpu_percent=$cpu; threads=$threads; private_bytes=$memory; handles=$handles
    })
}
$handlesState = @{}
foreach ($count in 150,279,279,278,279,279) {
    Send-OcrTestSample $handlesState 300 10 40 500MB $count
}
try {
    Send-OcrTestSample $handlesState 480 10 40 500MB 279
    throw 'Missing handle alarm'
} catch {
    if (!$_.Exception.Message.StartsWith('Handle count')) { throw }
}
Write-Output 'Handle guard passed'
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

$progressState = @{}
Test-OcrReplayProgress $progressState 0 ''
Test-OcrReplayProgress $progressState 60 '59,60,10,20,30,running'
Test-OcrReplayProgress $progressState 120 '119,120,10,20,30,running'
Test-OcrReplayProgress $progressState 359 '119,120,10,20,30,running'
foreach ($case in @(
    @{row='119,120,10,20,30,running'; duration=0; reason='no progress'},
    @{row='120,119,10,20,30,running'; duration=0; reason='regressed'},
    @{row='360,120,10,20,30,running'; duration=360; reason='completion'},
    @{row='359,120,,,,complete'; duration=360; reason='completion'}
)) {
    try {
        Test-OcrReplayProgress $progressState 360 $case.row $case.duration
        throw 'Missing expected replay alert'
    } catch {
        if (!$_.Exception.Message.Contains($case.reason)) { throw }
    }
}
Test-OcrReplayProgress $progressState 360 '360,360,,,,complete' 360
Write-Output 'Replay progress and completion guards passed'
$growth = @{}
$plateau = @{}
for ($i = 0; $i -le 11; $i++) {
    Send-OcrTestSample $plateau (300 + 30*$i) 5 8 (500MB + [Math]::Min(1,$i)*200MB)
    if ($i -lt 11) { Send-OcrTestSample $growth (300 + 30*$i) 5 8 (500MB + $i*14MB) }
}
try {
    Send-OcrTestSample $growth 630 5 8 654MB
    throw 'Missing memory growth alarm'
} catch {
    if (!$_.Exception.Message.StartsWith('Sustained private')) { throw }
}
Write-Output 'Sustained growth and stable plateau checks passed'
