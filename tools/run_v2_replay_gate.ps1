$ErrorActionPreference = 'Stop'
$root = Split-Path -Parent $PSScriptRoot
$manifest = Join-Path $root 'v2/Cargo.toml'
$expected = @(
    'engine::recovery::tests::release_replay_rebind_rejects_old_evidence_in_every_scenario',
    'engine::tests::release_replay_real_frames_match_uncached_decisions',
    'engine::tests::release_replay_dialog_never_confirms_old_focus_or_repeats_while_waiting',
    'engine::tests::release_replay_settlement_is_recorded_once',
    'scenarios::weekly::tests::release_replay_weekly_setup_waits_for_the_activity_list',
    'scenarios::weekly::tests::release_replay_weekly_retries_are_bounded'
)

# libtest can succeed with zero matches or ignored tests. Require one actual
# pass per mandatory test; a passing extra test cannot compensate for a skip.
$output = @()
& cargo test --locked --manifest-path $manifest -p v2-bot --lib release_replay_ -- --test-threads=1 --format pretty --color never |
    Tee-Object -Variable output |
    ForEach-Object { Write-Host $_ }
$testExit = $LASTEXITCODE
if ($testExit -ne 0) { exit $testExit }

$notPassed = @(
    foreach ($name in $expected) {
        $pattern = '^test ' + [regex]::Escape($name) + ' \.\.\. ok\s*$'
        if (@($output -cmatch $pattern).Count -ne 1) { $name }
    }
)
if ($notPassed.Count -ne 0) {
    throw "Required offline replays did not pass exactly once (missing, skipped, or duplicate): $($notPassed -join ', ')"
}
