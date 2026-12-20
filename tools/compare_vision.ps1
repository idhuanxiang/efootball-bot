param(
    [Parameter(Mandatory)][string]$Baseline,
    [Parameter(Mandatory)][string]$Candidate,
    [Parameter(Mandatory)][string]$OutputDirectory
)
$ErrorActionPreference = 'Stop'
$paths = @{base=(Resolve-Path $Baseline).Path; new=(Resolve-Path $Candidate).Path}
if ($paths.base -eq $paths.new) { throw 'Use two separate builds' }
$dir = (New-Item -ItemType Directory -Path $OutputDirectory).FullName
$results = @()
foreach ($model in 'tiny','small','yolo') {
    $detector = $model -eq 'yolo'
    $exe = if ($detector) { 'yolo_matrix.exe' } else { 'ocr_matrix.exe' }
    $options = @()
    if (!$detector) { $options = @($model, '2', 'all', '0', '4') }
    $reference = $null
    $samples = @{base=@(); new=@()}
    $index = 0
    foreach ($role in 'base','new','new','base') {
        $index++
        $out = Join-Path $dir "$model-$index-$role.csv"
        & (Join-Path $paths[$role] $exe) @options > $out
        if ($LASTEXITCODE) { throw "Failed benchmark $out" }
        $rows = @(Import-Csv -LiteralPath $out)
        $expected = if ($detector) { 60 } else { 96 }
        if ($rows.Count -ne $expected) { throw "Incomplete matrix $out" }
        $seen = @{}
        foreach ($row in $rows) {
            if ($row.digest -cnotmatch '^[0-9a-f]{16}$') { throw "Invalid digest in $out" }
            if ($detector) {
                $key = "$($row.frame)/$($row.pass)"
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
            if ($null -ne $reference -and $reference[$key] -cne $value) { throw "Output changed for $model $key in $out" }
            $samples[$role] += [pscustomobject]@{mode=$group; ms=$ms}
        }
        $reference = $seen
    }
    foreach ($role in 'base','new') {
        foreach ($group in ($samples[$role] | Group-Object mode)) {
            $v = @($group.Group.ms | Sort-Object)
            $results += [pscustomobject]@{
                model=$model; mode=$group.Name; version=$role; frames=$v.Count
                mean_ms=[math]::Round(($v | Measure-Object -Average).Average,3)
                p95_ms=$v[[math]::Ceiling($v.Count * 0.95) - 1]
            }
        }
    }
}
$results | Export-Csv (Join-Path $dir 'summary.csv') -NoTypeInformation
$results | Format-Table
