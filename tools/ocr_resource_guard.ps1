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
    if ($State.cpuHigh -ge 3) { throw 'CPU >= 85% for three consecutive samples' }
    if ($State.threadHigh -ge 3) { throw 'Thread count exceeded warm baseline by more than 16 for three consecutive samples' }
}
