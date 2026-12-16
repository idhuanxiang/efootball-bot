# Evaluate 30-second samples after warmup. Keep the original hard memory limit.
function Test-OcrResourceSample {
    param(
        [Parameter(Mandatory)][hashtable]$State,
        [Parameter(Mandatory)]$Sample
    )
    if ($Sample.seconds -lt 300) { return }
    if (!$State.ContainsKey('baseline')) {
        $State.baseline = $Sample
        $State.cpuHigh = 0
        $State.threadHigh = 0
        $State.handleHigh = 0
        return
    }
    if ($Sample.private_bytes -gt $State.baseline.private_bytes + 512MB) {
        throw 'Private memory grew over 512 MiB after warmup'
    }
    if ($null -ne $Sample.cpu_percent -and $Sample.cpu_percent -ge 85) {
        $State.cpuHigh++
    } else { $State.cpuHigh = 0 }
    if ($Sample.threads -gt $State.baseline.threads + 16) {
        $State.threadHigh++
    } else { $State.threadHigh = 0 }
    # A rising handle count may precede visible private memory growth.
    if ($null -ne $Sample.handles -and $null -ne $State.baseline.handles -and
        $Sample.handles -gt $State.baseline.handles + 128) {
        $State.handleHigh++
    } else { $State.handleHigh = 0 }
    if ($State.handleHigh -ge 3) { throw 'Handle count exceeded warm baseline by more than 128 for three consecutive samples' }
    if ($State.cpuHigh -ge 3) { throw 'CPU >= 85% for three consecutive samples' }
    if ($State.threadHigh -ge 3) { throw 'Thread count exceeded warm baseline by more than 16 for three consecutive samples' }
}

# The replay reports once per 60 frames. CPU use alone cannot distinguish
# a stalled worker from an idle one. Keep this independent of the warmup.
function Test-OcrReplayProgress {
    param(
        [Parameter(Mandatory)][hashtable]$State,
        [Parameter(Mandatory)][int]$Seconds,
        [string]$LastRow,
        [int]$RequiredDuration = 0
    )
    if ($LastRow -match '^(\d+),(\d+),\d*,\d*,\d*,(running|complete)$') {
        $elapsed = [long]$Matches[1]
        $frames = [long]$Matches[2]
        $complete = $Matches[3] -eq 'complete'
        if ($frames -lt [long]$State.frames) { throw 'OCR frame count regressed' }
        if ($frames -gt [long]$State.frames) {
            $State.frames = $frames
            $State.advanced = $Seconds
        }
        if ($RequiredDuration -gt 0 -and $complete -and $elapsed -ge $RequiredDuration -and $frames -gt 0) {
            return
        }
    }
    if ($RequiredDuration -gt 0) { throw 'OCR replay missing full-duration completion record' }
    if ($Seconds - [int]$State.advanced -ge 240) { throw 'OCR replay made no progress for 240 seconds' }
}
