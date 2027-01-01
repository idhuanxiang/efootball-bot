# Compile only the main-file removal block. No installer, registry or app is involved.
param([Parameter(Mandatory)][string]$MakeNsis)
$ErrorActionPreference = 'Stop'
$template = Get-Content -LiteralPath (Join-Path $PSScriptRoot '../v2/src-tauri/nsis/installer.nsi') -Raw -Encoding utf8
$section = ($template -split '(?m)^Section Uninstall\r?$', 2)[1]
$block = [regex]::Match($section, '(?ms)^  !insertmacro CheckIfAppIsRunning[^\n]*\n(.*?)^  ; Delete resources')
if (!$block.Success) { throw 'Main file removal block missing' }
$root = Join-Path ([IO.Path]::GetTempPath()) ("efb uninstall test " + [guid]::NewGuid().ToString('N'))
New-Item -ItemType Directory -Path $root | Out-Null
$source = Join-Path $root 'fixture.nsi'
$program = Join-Path $root 'fixture.exe'
$file = Join-Path $root 'dummy.exe'
$marker = Join-Path $root 'cleanup-started'
$head = @'
Unicode true
RequestExecutionLevel user
SilentInstall silent
OutFile "fixture.exe"
!define MAINBINARYNAME "dummy"
Section
  StrCpy $INSTDIR "$EXEDIR"
'@
$tail = @'
  FileOpen $0 "$EXEDIR\cleanup-started" w
  FileClose $0
SectionEnd
'@
Set-Content -LiteralPath $source -Encoding utf8 -Value ($head, $block.Groups[1].Value, $tail)
& $MakeNsis /V2 /INPUTCHARSET UTF8 $source
if ($LASTEXITCODE -ne 0) { throw 'NSIS fixture compilation failed' }
foreach ($case in 'absent', 'normal', 'transient', 'held', 'retry', 'readonly', 'retry-readonly') {
    if ($case -in 'normal','transient','held') {
        [IO.File]::WriteAllText($file, 'fixture')
    }
    $lock = $null
    $proc = $null
    try {
        if ($case -eq 'readonly') {
            [IO.File]::WriteAllText($file, 'fixture')
            [IO.File]::SetAttributes($file, 'ReadOnly')
        }
        if ($case -in 'transient','held') {
            $lock = [IO.File]::Open($file, 'Open', 'Read', 'Read')
        }
        $proc = Start-Process -FilePath $program -WorkingDirectory $root -WindowStyle Hidden -PassThru
        if ($case -eq 'transient') {
            Start-Sleep -Milliseconds 750
            $lock.Dispose()
        }
        if (!$proc.WaitForExit(20000)) { throw "$case timed out" }
        $expected = switch ($case) { 'held' { 32 } 'readonly' { 5 } default { 0 } }
        $failed = $expected -ne 0
        if ($proc.ExitCode -ne $expected -or [IO.File]::Exists($file) -ne $failed -or
            [IO.File]::Exists($marker) -eq $failed) {
            throw "$case exit=$($proc.ExitCode) remaining=$([IO.File]::Exists($file)) cleanup=$([IO.File]::Exists($marker))"
        }
        if (!$failed) { Remove-Item -LiteralPath $marker }
        Write-Host "PASS $case exit=$($proc.ExitCode)"
    } finally {
        if ($lock) { $lock.Dispose() }
        if ($case -eq 'readonly' -and [IO.File]::Exists($file)) { [IO.File]::SetAttributes($file, 'Normal') }
        if ($proc) { $proc.Dispose() }
    }
}
Remove-Item -LiteralPath $source,$program
[IO.Directory]::Delete($root)
