# Local Regression Sample Manifest

The following ignored integration tests require real, private game-window screenshots that are not committed to Git:

| Test | Env Var | Expected Files |
|---|---|---|
| `league_difficulty::restricted_five_row_key_match` | `KEY_DIFFICULTY_FRAME` | Single screenshot: 5 difficulty choices, Legend checked, Confirm focused |
| `weekly_ocr::local_weekly_reward_chain` | `WEEKLY_POINTS`, `WEEKLY_REWARD`, `WEEKLY_TRACK` | 1280×759 window screenshots |
| `weekly_ocr::local_weekly_settings` | `WEEKLY_FRAMES` | Difficulty, expanded list, auto control, flexible window screenshots |
| `weekly_ocr::local_weekly_routes` | `WEEKLY_FRAMES` | Tour intro, team, contract, missions |
| `weekly_ocr::local_next_footer` | `WEEKLY_FRAMES` | Campaign game window with bottom-right Next |
| `weekly_ocr::local_plan_notice` | `PLAN_NOTICE` | Weekly entry game-window screenshot |
| `weekly_ocr::local_weekly_inbox` | `WEEKLY_INBOX` | Fullscreen activity inbox reward screenshot |
| `item_scroll` / `shop_pad_replay` | `ITEM_FRAMES` | Directory containing `first.png`, `three.png`, `four.png` |
| `local_annotated` | (local corpus) | Local annotated screenshot corpus |

Store private fixtures in a stable local directory (never `%TEMP%`) and pass the corresponding environment variables when running `cargo test -p v2-bot -- --ignored`.
User originals under `%LOCALAPPDATA%\eFootball Bot\data` are strictly read-only and must never be auto-deleted or uploaded.
