# Phase 1 Plan 4: Models Screen Summary

**The window lists all 11 models of this Mac with search, filters, sorting and a 24 GB verdict, and the details show how the memory need is calculated for each context length and model list entry**

## Accomplishments
- List with source, format, quantization, verdict and size; own section for incomplete or damaged models; files that belong to no model are listed below
- Details with verdict, context selector, calculation, model list entries, model facts and files; "Show in Finder" and "Copy path"
- "Unknown" always gives its reason, and calculated values always say "about", "at most" or "at least"
- Scanning and importing run in the background; the models appear without waiting for the import, and results of an outdated scan are ignored
- The first start created the real `models.toml` with 5 entries and default qwen3.6
- 27 new tests (now 105 in `llm-core`, 19 in the app)

## Verification
- fmt and clippy with `-D warnings` pass, all 124 tests pass. One more test is ignored on purpose: it writes previews (`LLM_MANAGER_PREVIEW=<folder> cargo test -p llm-manager preview -- --ignored`)
- The app and the scan example both report 11 models and 140,482,083,800 bytes. No error or panic in the log
- Later starts leave `models.toml` unchanged (checksum)
- Layout measured in an invisible WebKit view at 860x560, 1100x720 and 1600x1000: no horizontal scrolling, no overlapping, lowest text contrast 5.18:1 (text in the filter menus was not measured)
- Model files, `~/.local/bin`, and the hermes and opencode configs are the same before and after
- **Visual check:** the user looked at the running app on 2026-12-23 and answered "looks fine"
- **Not checked:** VoiceOver, and each button in the running app one by one

## Files Created/Modified
- `crates/core/src/overview.rs` - Every model with its verdict; search, filters, sorting
- `crates/core/src/disk.rs` - Free disk space
- `crates/app/src/models/` - `mod.rs` (screen), `state.rs` (signals), `list.rs`, `details.rs`, `files.rs`, `actions.rs` (Finder, clipboard), `tests.rs`
- `crates/app/src/testing.rs` - The app without a window and with a temporary home folder, for tests
- `crates/core/src/i18n.rs`, `memory.rs`, `model.rs`, `paths.rs`, `scan.rs`, `lib.rs`, `examples/scan.rs`
- `crates/app/src/main.rs`, `shell.rs`, `assets/main.css`
- `Cargo.toml`, `Cargo.lock`, `crates/*/Cargo.toml` - `rustix` and `tokio`
- `.planning/ROADMAP.md`, `.planning/ISSUES.md`

## Decisions Made
- The verdict in the list uses the flags of the model's entry. With several entries, the default model's entry counts, otherwise the first one
- Estimates from 50 MB to 1 GB are shown as "about 0.9 GB", because "860.7 MB" looks measured
- "Copied" is only shown after the clipboard was read back

## Deviations from Plan

### Auto-fixed Issues

**1. [Rule 2 - Missing Critical] Reasons for "Unknown", unreadable and unassigned files**
- **Found during:** Task 1
- **Issue:** Without them, something could be missing from the screen without a hint
- **Fix:** Each has its own text or section
- **Verification:** Render tests

**2. [Rule 2 - Missing Critical] Keyboard use**
- **Found during:** Task 2
- **Issue:** The Tab key of WebKit skips buttons and radio buttons
- **Fix:** Explicit `tabindex`, also in the sidebar and the settings
- **Verification:** Tab order in an invisible WebKit view; arrow keys and Escape with simulated events

**3. [Rule 3 - Blocking] Two direct dependencies**
- **Found during:** Task 1
- **Issue:** Free disk space and `spawn_blocking` need `rustix` and `tokio`
- **Fix:** Added; both were already in the lock file through Dioxus

**4. [Rule 1 - Bug] Flags broke in the middle**
- **Found during:** Review before the visual check
- **Issue:** `--top-p` was split into `--` and `top-p` at the end of a line
- **Fix:** Each flag stays on one line unless it is wider than the panel
- **Verification:** Render test and preview

### Deferred Enhancements

Logged to .planning/ISSUES.md for future consideration:
- ISS-008: The close button of the details scrolls away (discovered in Task 2)
- ISS-009: VoiceOver was never tested (discovered in Task 3)

---

**Total deviations:** 4 auto-fixed (1 bug, 2 missing critical, 1 blocking), 2 deferred
**Impact on plan:** More files than listed. No change in scope.

## Issues Encountered
- **A test overwrote the user's clipboard.** `pbcopy` uses the normal clipboard for every pasteboard name it does not know. The pasteboard is now an enum, and tests only use the "ruler" pasteboard. The user was told

## Next Phase Readiness
Phase 1 is complete. Phase 2 has to be planned in detail first. What it needs to know:
- `models.toml` exists now and is what the app shows. Until 02-03, changes in `llm-models.zsh` do not reach it, so 02-03 must compare both before it takes the file over
- ISS-005 (flags that override fixed settings), ISS-006 (memory for old prompts) and ISS-007 (measure the estimates) are meant for phase 2

---
*Phase: 01-model-overview*
*Completed: 2026-12-23*
