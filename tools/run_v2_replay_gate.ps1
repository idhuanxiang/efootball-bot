$ErrorActionPreference = 'Stop'
$root = Split-Path -Parent $PSScriptRoot
$manifest = Join-Path $root 'v2/Cargo.toml'
$expected = @(
    'release_replay_real_frames_match_uncached_decisions',
    'release_replay_dialog_never_confirms_old_focus_or_repeats_while_waiting',
    'release_replay_settlement_is_recorded_once',
    'release_replay_weekly_setup_waits_for_the_activity_list',
    'release_replay_weekly_retries_are_bounded'
)

# Cargo considers a filter matching zero tests successful. Check each name
# before running so renaming/removing a required replay cannot bypass the gate.
$listing = @(& cargo test --locked --manifest-path $manifest -p v2-bot --lib release_replay_ -- --list)
if ($LASTEXITCODE -ne 0) { exit $LASTEXITCODE }
foreach ($name in $expected) {
    $pattern = '::' + [regex]::Escape($name) + ': test$'
    if (-not ($listing -match $pattern)) {
        throw "Required offline replay is missing: $name"
    }
}
& cargo test --locked --manifest-path $manifest -p v2-bot --lib release_replay_ -- --test-threads=1
exit $LASTEXITCODE
