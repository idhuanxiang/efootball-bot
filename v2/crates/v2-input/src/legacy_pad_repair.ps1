# Repair only the two obsolete login shims for the current Windows account.
# Never execute these scripts and never change a V2 task or delete a task.
$ErrorActionPreference = 'Stop'

function Get-StalePadShimTarget([string]$Source, [string]$Mode) {
    $lines = @($Source -split '\r?\n' | Where-Object { $_.Trim() })
    if ($lines.Count -ne 2 -or $lines[0] -notmatch "^' EfootballBot auto-generated launcher shim\b") { return }
    $pattern = '^CreateObject\("WScript\.Shell"\)\.Run """(?<exe>[A-Z]:\\(?:[^"\r\n]+\\)?(?:EfootballBot|efootball-bot)\.exe)"" --pad-config ' + [regex]::Escape($Mode) + '", 0, False$'
    if ($lines[1] -match $pattern) { return $Matches.exe }
}

# A normal installation on a clean system has neither file: do not enumerate its tasks.
$base = Join-Path ([Environment]::GetFolderPath('LocalApplicationData')) 'EfootballBot'
$broken = @()
foreach ($mode in @('pad-hide','pad-restore')) {
    $shim = Join-Path $base "pad-$mode.vbs"
    if (!(Test-Path -LiteralPath $shim -PathType Leaf)) { continue }
    $item = Get-Item -LiteralPath $shim
    if ($item.Length -gt 4096 -or ($item.Attributes -band [IO.FileAttributes]::ReparsePoint)) { continue }
    $target = Get-StalePadShimTarget (Get-Content -LiteralPath $shim -Raw) $mode
    if (!$target) { continue }
    $drive = [IO.DriveInfo]::new($target.Substring(0, 3))
    if ($drive.DriveType -eq [IO.DriveType]::Fixed -and !(Test-Path -LiteralPath $target -PathType Leaf)) { $broken += $shim }
}
if ($broken.Count -eq 0) { exit 0 }

$sid = [Security.Principal.WindowsIdentity]::GetCurrent().User.Value
$changed = 0
$failed = $false
foreach ($task in Get-ScheduledTask -TaskPath '\') {
    if ($task.TaskName -notmatch '^EfootballBot.*Pad(?:Hide|Restore)$' -or $task.TaskName -match '^EfootballBotV2') { continue }
    $actions = @($task.Actions)
    if ($actions.Count -ne 1 -or $actions[0].Execute -notmatch '(?i)(?:^|\\)wscript(?:\.exe)?$') { continue }
    $arg = [Environment]::ExpandEnvironmentVariables([string]$actions[0].Arguments).Trim()
    $matchesExactPath = $false
    foreach ($shim in $broken) {
        if ($arg -match ('^\s*(?://[A-Z]+\s+)*"?' + [regex]::Escape($shim) + '"?\s*$')) { $matchesExactPath = $true; break }
    }
    if (!$matchesExactPath -or !$task.Principal.UserId) { continue }
    try {
        $id = [string]$task.Principal.UserId
        $taskSid = if ($id -match '^S-1-') { $id } else {
            ([Security.Principal.NTAccount]::new($id)).Translate([Security.Principal.SecurityIdentifier]).Value
        }
        if ($taskSid -ne $sid) { continue }
        $triggers = @($task.Triggers)
        $logon = @($triggers | Where-Object { $_.CimClass.CimClassName -eq 'MSFT_TaskLogonTrigger' -and $_.Enabled })
        if ($logon.Count -eq 0) { continue }
        foreach ($trigger in $logon) { $trigger.Enabled = $false }
        Set-ScheduledTask -TaskPath $task.TaskPath -TaskName $task.TaskName -Trigger $triggers | Out-Null
        $changed++
    } catch { $failed = $true }
}
if ($failed) { exit 2 }
if ($changed -gt 0) { exit 10 }
exit 0
