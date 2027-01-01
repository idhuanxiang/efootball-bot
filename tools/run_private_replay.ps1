# Read private screenshots locally. Do not stage, upload or rewrite fixtures.
param([Parameter(Mandatory)][string]$Root, [switch]$RequireAll)
$ErrorActionPreference = 'Stop'
$rootPath = (Resolve-Path -LiteralPath $Root).Path
$cases = [ordered]@{
    restricted_five_row_key_match = @{KEY_DIFFICULTY_FRAME='key.png'}
    local_league_stadium_after_difficulty = @{EFB_LEAGUE_STADIUM=@('stadium-preview/before-1.png','stadium-preview/screenshot.png')}
    local_weekly_reward_chain = @{WEEKLY_POINTS='points.png'; WEEKLY_REWARD='reward.png'; WEEKLY_TRACK='track.png'}
    local_weekly_settings = @{WEEKLY_FRAMES=@('difficulty.png','expanded.png','auto.png','flexible.png')}
    local_weekly_routes = @{WEEKLY_FRAMES=@('intro.png','team.png','contract.png','missions.png')}
    local_next_footer = @{WEEKLY_FRAMES='track.png'}
    local_plan_notice = @{PLAN_NOTICE='plan.png'}
    local_ladder_rating_receipt = @{EFB_RATING_SAMPLE='rating.jpeg'}
    ladder_fix_local_frames = @{EFB_LADDER_FRAMES=@('ladder/promotion.png','ladder/hub.png')}
    local_loan_notice_confirms_only_once = @{EFB_LOAN_NOTICE=@('loan-notice/before-1.png','loan-notice/screenshot.png','loan-notice/1440p.png')}
    local_ladder_rating_history = @{EFB_RATING_HISTORY=@('rating-history/01.jpg','rating-history/02.jpg','rating-history/03.jpg','rating-history/04.jpg','rating-history/05.jpg','rating-history/06.jpg','rating-history/07.jpg','rating-history/08.jpg','rating-history/09.jpg','rating-history/10.jpg','rating-history/11.jpg','rating-history/12.jpg','rating-history/13.jpg','rating-history/14.jpg','rating-history/15.jpg','rating-history/16.jpg','rating-history/17.jpg','rating-history/18.jpg','rating-history/19.jpg','rating-history/20.jpg','rating-history/21.jpg','rating-history/22.png')}
    local_league_postmatch_history = @{EFB_LEAGUE_POSTMATCH_HISTORY=@('league-postmatch-history/standings.jpg','league-postmatch-history/matchday-01.jpg','league-postmatch-history/matchday-02.jpg','league-postmatch-history/overview-01.jpg','league-postmatch-history/overview-02.jpg','league-postmatch-history/overview-03.jpg')}
    local_gdi_ratings = @{EFB_GDI_RATINGS='league-postmatch-history/gdi-ratings.png'}
    local_inbox_fullscreen = @{WEEKLY_INBOX='inbox.png'}
    local_league_purchase_then_replace = @{LEAGUE_PURCHASE_WINDOW='purchase.png';LEAGUE_REPLACE_WINDOW='replace.png'}
    local_popup_matrix = @{LEAGUE_PURCHASE_WINDOW='purchase.png';LEAGUE_REPLACE_WINDOW='replace.png';WEEKLY_INBOX='inbox.png'}
    r1_real_weekly_event_main_reward_done_tiny_and_small = @{EFB_WEEKLY_SAMPLE='home.png'}
    league_item_scroll = @{ITEM_FRAMES=@('first.png','three.png','four.png')}
    delayed_scroll_does_not_repeat_the_direction_or_confirm_3x = @{ITEM_FRAMES=@('first.png','three.png','four.png')}
}
$missing = @()
$passed = 0
foreach ($test in $cases.Keys) {
    $saved = @{}
    try {
        $absent = @()
        foreach ($key in $cases[$test].Keys) {
            $paths = foreach ($file in $cases[$test][$key]) {
                $path = Join-Path $rootPath $file
                if (!(Test-Path -LiteralPath $path -PathType Leaf)) { $absent += $file }
                $path
            }
            $saved[$key] = [Environment]::GetEnvironmentVariable($key)
            $value = switch ($key) {
                'ITEM_FRAMES' { $rootPath }
                'EFB_LADDER_FRAMES' { Join-Path $rootPath 'ladder' }
                'EFB_LOAN_NOTICE' { Join-Path $rootPath 'loan-notice' }
                default { $paths -join [IO.Path]::PathSeparator }
            }
            [Environment]::SetEnvironmentVariable($key, $value)
        }
        if ($absent.Count) {
            $missing += $test
            Write-Warning "Skipped $test ($($absent -join ', '))"
            continue
        }
        $log = cargo test --locked --manifest-path v2/Cargo.toml -p v2-bot --lib --tests -- --ignored --test-threads=1 $test
        $hits = @($log | Select-String "^test (?:.*::)?$test \.\.\. ok$")
        if ($LASTEXITCODE -ne 0 -or !$hits.Count) {
            $log | Select-Object -Last 20 | Write-Host
            throw "Failed or missing private replay $test"
        }
        $passed += $hits.Count
        Write-Host "PASS $test ($($hits.Count))"
    } finally {
        foreach ($key in $saved.Keys) { [Environment]::SetEnvironmentVariable($key, $saved[$key]) }
    }
}
if ($missing.Count) {
    Write-Host "Passed $passed. Missing groups $($missing.Count): $($missing -join ', ')"
} else {
    Write-Host "Passed $passed. Missing groups 0."
}
if (!$passed -or ($RequireAll -and $missing.Count)) { throw "Incomplete private replay" }
