# Phase 6 Plan 1: Splash in the Core Summary

**The core starts, watches and stops Qwen4 in Splash through launchd, and the model list can hold entries for it. On this Mac, Splash answers two to three times as fast as llama.cpp with the same file. The user decided to go on with `UD-IQ3_XXS`**

## Accomplishments
- `models.toml` can hold entries for Splash. No edit of `llm-models.zsh` can remove one, and `llm-start` never sees one. Before the first one is written, `models.toml.before-splash` keeps the old list, because version 1.0.0 cannot read the new one
- Start, state and stop, with a plist in the folder of the app and nothing in `~/Library/LaunchAgents`. Only reachable at 127.0.0.1. Files left over from an earlier run and process ids in use again do not count
- A Splash that somebody else has started is seen on every port and never stopped
- Flags that open the server, load another model, end Splash or hold a secret are refused, also shortened
- The app shows entries for Splash but cannot start them yet; the window does not offer it before 06-03
- The model test of the app works with a running Splash, for now only from the example programs `splash` and `trial`

## Checks
- fmt and clippy with `-D warnings` pass, 805 tests pass (548 core, 257 app; 14 ignored)
- **Measured with the real model**, after a yes of the user. The table is in FINDINGS.md: 112 to 117 instead of 34.5 tokens per second for a short answer, 10.6 instead of 42 s until the first token after 19,000 tokens, 10 of 10 tool cases, 3 of 3 jobs
- After the stop, the memory was back within 6 s and launchd did not know the service any more. `models.toml`, `llm-models.zsh`, the scripts and `~/Library/LaunchAgents` are unchanged
- A file that Splash refuses, through the real launchd: the reason arrives, nothing is left
- From its source, the log of Splash has counts and times but no prompts and no answers. The text of an unexpected crash was not checked
- **Not measured:** the second start, `--idle-release`, a lower `--max-memory`, and a conversation near 64K

## Files Created/Modified
- `crates/core/src/splash.rs`, `splash/{runtime,tests}.rs` - Start, state, stop, and what Splash writes about itself
- `crates/core/src/{registry,export_zsh,zsh_sync,draft,flags}.rs` - Entries and their flags
- `crates/core/src/{control,removal/plan,compare,overview,i18n,launchd,paths,scan,llama_server}.rs` - Every place that asks for the program
- `crates/core/src/trial.rs`, `trial/server.rs` - The model test with Splash
- `crates/core/examples/{splash,trial}.rs`, `crates/core/tests/support/fake_splash.rs`, `tests/fixtures/splash-serve-help.txt`
- `crates/app/src/{server,server/view,models/edit}.rs` and several tests

## Decisions Made
- **The user: stay with `UD-IQ3_XXS`.** `UD-Q4_K_M` was downloaded, but not loaded, because the memory is already tight. Both of its files are deleted
- While any Splash runs, nothing can be deleted. 06-02 makes this exact
- If Splash offers less context than the entry asks for, this is an error and not a silent change
- A file outside the folder of LM Studio is called `local/<key>`, not `local/<alias>`, because two entries can share an alias

## Deviations from Plan

### Auto-fixed Issues

**1. [Rule 2 - Missing Critical] More refused flags**
- **Issue:** `--revision`, `--draft-revision` and `--offline` would load something else than the file of the entry
- **Fix:** Refused in the form, and all flags are checked again at the start, because the list can be edited by hand

**2. [Rule 3 - Blocker] The model test with Splash came from 06-04**
- **Issue:** Without it, the speeds could not be compared with the stored results of llama.cpp
- **Fix:** `trial/server.rs` finds a Splash that runs. Counting, conditions and the window stay in 06-04

---

**Total deviations:** 2 auto-fixed (1 missing critical, 1 blocker)
**Impact on plan:** 06-04 gets a little smaller. Four measurements are open.

## Next Phase Readiness
Next: 06-02-PLAN.md. What it needs to know:
- With Qwen4 in Splash only 0.1 to 0.4 GB are free, so a second large model next to it is no option at all
- Splash stopped within a second while it had nothing to do

---
*Phase: 06-splash*
*Completed: 2027-01-01*
