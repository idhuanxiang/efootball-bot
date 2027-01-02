# Local Regression Sample Manifest

The following ignored integration tests require real, private game-window screenshots that are not committed to Git:

| Test | Env Var | Expected Files |
|---|---|---|
| `league_postmatch_history::local_small_settlement_controls` | `EFB_SMALL_SETTLEMENT` | Optional private directory with `standings.png` and `ratings.png` (852×478). Run this ignored test directly for both OCR tiers at native, 1280×720 and 640×360. |
| `engine::tests::local_loan_notice_confirms_only_once` | `EFB_LOAN_NOTICE` | Use `<Root>/loan-notice` with two diagnostic frames (`before-1.png`, `screenshot.png`) and the original `1440p.png`. Both OCR tiers must close the loan news once and wait on a repeated frame. |
| `engine::tests::ladder_fix_local_frames` | `EFB_LADDER_FRAMES` | The private runner sets this to `<Root>/ladder`. Store `promotion.png` (promotion banner, Match focused) and `hub.png` (activity art, ladder to the right) for Tiny and Small. |
| `league_difficulty::restricted_five_row_key_match` | `KEY_DIFFICULTY_FRAME` | Single screenshot: 5 difficulty choices, Legend checked, Confirm focused |
| `league_difficulty::local_league_stadium_after_difficulty` | `EFB_LEAGUE_STADIUM` | `stadium-preview/before-1.png`, `stadium-preview/screenshot.png`: confirmed Legend and real low-green stadium preview; both OCR tiers plus the recorded clipped footer. |
| `weekly_ocr::local_weekly_reward_chain` | `WEEKLY_POINTS`, `WEEKLY_REWARD`, `WEEKLY_TRACK` | 1280×759 window screenshots |
| `weekly_ocr::local_weekly_settings` | `WEEKLY_FRAMES` | Difficulty, expanded list, auto control, flexible window screenshots |
| `weekly_ocr::local_weekly_routes` | `WEEKLY_FRAMES` | Tour intro, team, contract, missions |
| `weekly_ocr::local_login_reward_grid_tiny_and_small` | `EFB_LOGIN_GRID` | Full-screen checked login reward grid with centered Continue. Run this ignored test separately with the original screenshot. |
| `weekly_ocr::local_next_footer` | `WEEKLY_FRAMES` | Campaign game window with bottom-right Next |
| `weekly_ocr::local_plan_notice` | `PLAN_NOTICE` | Weekly entry game-window screenshot |
| `engine::tests::local_ladder_rating_receipt` | `EFB_RATING_SAMPLE` | Original `rating.jpeg` rating settlement screenshot |
| `engine::tests::local_ladder_rating_history` | `EFB_RATING_HISTORY` | Original `rating-history/01.jpg` through `21.jpg`, `22.png` in order; 21 bright OK frames and one genuine dim fade-in frame (05), including increases, decreases and unchanged scores |
| `league_postmatch_history::local_gdi_ratings` | `EFB_GDI_RATINGS` | Framed 1298×767 GDI ratings page with a 1280×720 client at (9,38). |
| `league_postmatch_history::local_league_postmatch_history` | `EFB_LEAGUE_POSTMATCH_HISTORY` | Six original historical league post-match screenshots, standings, two matchday results, two populated overview frames, one empty overview transition; source SHA256 indexed privately |
| `weekly_ocr::local_inbox_fullscreen` | `WEEKLY_INBOX` | Fullscreen activity inbox reward screenshot |
| `item_scroll` / `shop_pad_replay` | `ITEM_FRAMES` | Directory containing `first.png`, `three.png`, `four.png` |
| `local_challenge_notice::local_challenge_notice_replay` | `EFB_CHALLENGE_DIAG` | Four diagnostic frames: before-3/before-2 next-opponent, before-1/screenshot loan-player notice |
| `local_annotated` | (local corpus) | Local annotated screenshot corpus |

Store private fixtures in a stable local directory (never `%TEMP%`) and pass the corresponding environment variables when running individual ignored tests. The three WEEKLY_FRAMES groups require different file lists. Run `tools/run_private_replay.ps1 -Root <private-directory>` from the repository root to isolate their inputs. Use `-RequireAll` to fail on missing groups.
User originals under `%LOCALAPPDATA%\eFootball Bot\data` are strictly read-only and must never be auto-deleted or uploaded.
