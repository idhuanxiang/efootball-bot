param(
    [Parameter(Mandatory)][string]$Baseline,
    [Parameter(Mandatory)][string]$Candidate,
    [Parameter(Mandatory)][string]$OutputDirectory,
    [string]$BaselineModels,
    [ValidateRange(0,1000)][double]$MaxRegressionPercent = 0
)
$ErrorActionPreference = 'Stop'
$paths = @{base=(Resolve-Path $Baseline).Path; new=(Resolve-Path $Candidate).Path}
if ($paths.base -eq $paths.new) { throw 'Use two separate builds' }
# Keep the old-model engine comparison exact. The candidate also runs its
# deployed model in a separate semantic gate; its scores/coordinates may differ.
if (!$BaselineModels) { $BaselineModels = Join-Path $paths.base '../../../../src/EfootballBot/models' }
$BaselineModels = (Resolve-Path -LiteralPath $BaselineModels).Path
foreach ($required in 'yolo/yolo26n.onnx','yolo/classes.txt') {
    if (!(Test-Path -LiteralPath (Join-Path $BaselineModels $required) -PathType Leaf)) {
        throw "Missing baseline model resource: $required"
    }
}
$fixtureKeys = @(
    foreach ($frame in 'match_start_page.png','inmatch_user_1.png','inmatch_popup_tr.png','difficulty_1.png','itempage_inuse_1.png') {
        foreach ($pass in 1..12) { "$frame/$pass" }
    }
)
$dir = (New-Item -ItemType Directory -Path $OutputDirectory).FullName
$results = @()
foreach ($model in 'tiny','small','yolo','yolo-formal') {
    $detector = $model -like 'yolo*'
    $formal = $model -eq 'yolo-formal'
    $exe = if ($detector) { 'yolo_matrix.exe' } else { 'ocr_matrix.exe' }
    $options = @()
    if (!$detector) { $options = @($model, '2', 'all', '0', '4') }
    $references = @{}
    $samples = @{base=@(); new=@()}
    $index = 0
    foreach ($role in 'base','new','new','base') {
        $index++
        $out = Join-Path $dir "$model-$index-$role.csv"
        $runOptions = @($options)
        if ($detector -and $role -eq 'new') {
            $runOptions += '--semantic-gate'
            if (!$formal) { $runOptions += @('--models-dir', $BaselineModels) }
        }
        & (Join-Path $paths[$role] $exe) @runOptions > $out
        if ($LASTEXITCODE) { throw "Failed benchmark $out" }
        $rows = @(Import-Csv -LiteralPath $out)
        $expected = if ($detector) { 60 } else { 96 }
        if ($rows.Count -ne $expected) { throw "Incomplete matrix $out" }
        $seen = @{}
        foreach ($row in $rows) {
            if ($row.digest -cnotmatch '^[0-9a-f]{16}$') { throw "Invalid digest in $out" }
            if ($detector) {
                $key = "$($row.frame)/$($row.pass)"
                if ($key -cnotin $fixtureKeys -or $row.boxes -cnotmatch '^\d+$') {
                    throw "Unknown fixture/pass or invalid count in $out : $key"
                }
                $value = "$($row.boxes)/$($row.digest)"
                $ms = [double]$row.total
                $group = 'all'
            } else {
                if ($row.tier -ne $model -or $row.identical -ne 'true' -or
                    [int]$row.expected -lt 1 -or $row.hits -ne $row.expected) { throw "OCR parity failed in $out" }
                $key = "$($row.mode)/$($row.fixture)/$($row.pass)"
                $value = "$($row.expected)/$($row.digest)"
                $ms = [double]$row.total_us / 1000
                $group = $row.mode
            }
            if ($seen.ContainsKey($key) -or ![double]::IsFinite($ms) -or $ms -lt 0) { throw "Invalid row $key" }
            $seen[$key] = $value
            # OCR and same-weight YOLO compare across both engines. Formal
            # different-weight YOLO compares exact outputs within each model.
            $referenceKey = if ($formal) { $role } else { 'same-output' }
            if ($references.ContainsKey($referenceKey) -and $references[$referenceKey][$key] -cne $value) {
                throw "Output changed for $model $key in $out"
            }
            $samples[$role] += [pscustomobject]@{mode=$group; ms=$ms}
        }
        $references[$referenceKey] = $seen
    }
    foreach ($role in 'base','new') {
        foreach ($group in ($samples[$role] | Group-Object mode)) {
            $v = @($group.Group.ms | Sort-Object)
            $results += [pscustomobject]@{
                model=$model; mode=$group.Name; version=$role; frames=$v.Count
                mean_ms=[math]::Round(($v | Measure-Object -Average).Average,3)
                p50_ms=$v[[math]::Ceiling($v.Count * 0.50) - 1]
                p99_ms=$v[[math]::Ceiling($v.Count * 0.99) - 1]
                p95_ms=$v[[math]::Ceiling($v.Count * 0.95) - 1]
            }
        }
    }
}
$results | Export-Csv (Join-Path $dir 'summary.csv')
$results | Format-Table
# A threshold is opt-in so noisy runs can still be used for investigation.
$deltas = foreach ($new in $results | Where-Object version -eq 'new') {
    $base = $results | Where-Object { $_.version -eq 'base' -and $_.mode -eq $new.mode -and $_.model -eq $new.model }
    foreach ($metric in 'mean_ms','p95_ms','p99_ms') {
        if ($base.$metric -le 0) { continue }
        $change = 100 * ($new.$metric / $base.$metric - 1)
        [pscustomobject]@{model=$new.model;mode=$new.mode;metric=$metric;change_pct=[math]::Round($change,2)
            regression=($MaxRegressionPercent -gt 0 -and $new.frames -ge 20 -and $change -gt $MaxRegressionPercent)}
    }
}
$deltas | Export-Csv (Join-Path $dir 'deltas.csv')
if ($env:GITHUB_STEP_SUMMARY) {
    $report = @('### Vision comparison', '', 'YOLO: same-weight engine parity; yolo-formal: deployed-weight semantic gate and repeatability.', '', '| Model | Mode | Mean change | P95 change | P99 change |', '|---|---|---:|---:|---:|')
    foreach ($new in $results | Where-Object version -eq 'new') {
        $row = @($deltas | Where-Object { $_.model -eq $new.model -and $_.mode -eq $new.mode })
        if ($row.Count -ne 3) { continue }
        $report += "| $($new.model) | $($new.mode) | $($row[0].change_pct)% | $($row[1].change_pct)% | $($row[2].change_pct)% |"
        if ($new.frames -ge 20 -and ($row[0].change_pct -gt 10 -or $row[1].change_pct -gt 10)) {
            Write-Warning "Check $($new.model)/$($new.mode) latency against the baseline on the same host."
        }
    }
    $report | Add-Content -LiteralPath $env:GITHUB_STEP_SUMMARY
}
if ($deltas | Where-Object regression) { throw "Performance regression: inspect $dir/deltas.csv" }
