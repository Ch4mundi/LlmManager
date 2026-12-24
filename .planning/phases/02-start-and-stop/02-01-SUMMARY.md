# Phase 2 Plan 1: Start and Stop GGUF Models Summary

**GGUF models start, switch, cancel and stop from the window through the existing LaunchAgent, and `llm-start`, `llm-stop` and `llm-status` always agree with the app**

## Accomplishments
- The state is read from launchd, port 8080 and the log every 2 seconds while the window is visible, never remembered
- Start checks everything first (file, flags, same values in `llm-models.zsh`), then stops the old model, then starts the new one. After an error or a cancellation nothing keeps running and `selected` has its former value, unless the terminal changed something in the meantime
- A model that crashes while loading is stopped instead of being restarted by launchd again and again
- Errors in one sentence with a remedy, log lines folded below; a model that is too big needs a second click
- Status of the server in the sidebar, on every screen. Title and buttons of the details stay at the top (ISS-008)

## Real Test (2026-12-23, after the user agreed)

| Step | First run | After the fix |
|------|----------:|--------------:|
| Start Qwen3.5-9B | 2.6 s | 2.6 s |
| Switch to Qwen3.6 | 57.1 s | 33.3 s (about 24 s of it waiting for launchd) |
| Cancel a start | 46.1 s | at once |
| Switch from Qwen3.6 to Qwen3.5 | - | 24.7 s (22 s of it waiting) |
| Stop | 0.2 s | 0.3 s |

- App, `llm-status` and launchd agreed each time they were compared. A short question was answered correctly by both models (22.6 and 40.0 tok/s)
- With Qwen3.6, free memory went down to 5-6 %, and swap grew from 0.8 to 2.3 GB in the first run
- `footprint` shows only 2.3 GB for Qwen3.5 and 1.6 GB for Qwen3.6: the weights are mapped files and not included. For 02-04
- The user then started Qwen4 from the window (ready after 13 s), closed the app and kept using the model until the next day. Asked for a verdict, the user answered "continue"

## Other Checks
- fmt and clippy with `-D warnings` pass, 173 tests pass, 12 repeats of all tests without a failure
- Model files, scripts, LaunchAgent, hermes and opencode configs are the same before and after
- CPU of the app: 0.12 s in 60 s, most of it with a hidden window
- **Not checked:** VoiceOver, the message for too little memory in a real run, whether the state updates at once when a covered window becomes visible again

## Files Created/Modified
- `crates/core/src/launchd.rs` - Finds the LaunchAgent by its program, process state, signals
- `crates/core/src/llama_server.rs` - State, start, switch, cancel, stop
- `crates/core/src/llama_log.rs` - Reasons and last lines from the log
- `crates/core/src/http.rs` - Small requests to ports of this Mac
- `crates/core/examples/server.rs` - The same control in the terminal: no argument, `start <key>`, `stop`
- `crates/core/tests/support/fake_launchd.rs` - launchd and llama-server for tests
- `crates/app/src/server.rs`, `server/tests.rs`, `models/start.rs` - State of the window, buttons
- `crates/core/src/scan.rs`, `ollama.rs`, `i18n.rs`, `import_zsh.rs`, `memory.rs`, `paths.rs`, other files of the app, `main.css`
- `Cargo.toml`, `Cargo.lock` - `reqwest` without TLS (17 more crates)

## Decisions Made
- The app stops the old server itself before it starts the new one, so the memory is free and the log lines stay apart
- SIGTERM only once per process: a second one makes llama-server crash
- `control.lock` in the app folder excludes a second start, also from a second copy of the app
- Start always uses the context of the entry. The window says so if another one is selected in the calculation

## Deviations from Plan

### Auto-fixed Issues

**1. [Rule 1 - Bug] Switching and cancelling took up to a minute**
- **Found during:** Task 3, real test
- **Issue:** launchd starts a service again only when `ThrottleInterval` (30 s) has passed since its last start. `kickstart -k` doubles that for a stopped service. And launchd never forgets a start that is waiting, even if `launchctl` is ended
- **Fix:** `kickstart` without `-k`. The app waits itself before it asks launchd, with a countdown, so a cancellation has an effect at once
- **Verification:** Measured with temporary services that only run `sleep`; two new tests; second real test

**2. [Rule 1 - Bug] "Busy" right after a start or stop**
- **Found during:** Task 1, repeated tests
- **Issue:** A child process can hold a copy of the lock file for a moment
- **Fix:** The lock is released explicitly

**3. [Rule 1 - Bug] `.DS_Store` files listed as "belongs to no model"**
- **Found during:** Task 3
- **Fix:** Left out if they belong to no model

**4. [Rule 2 - Missing Critical] Tests could reach Finder**
- **Found during:** Task 2. Early test runs opened Finder windows; the user was told
- **Fix:** Test builds cannot reach Finder or the clipboard

### Deferred Enhancements
- ISS-011: Once in nine starts, the window did not appear
- ISS-012: The wait between two starts could be shorter (needs a change to the user's LaunchAgent)

---

**Total deviations:** 4 auto-fixed (3 bugs, 1 missing critical), 2 deferred
**Impact on plan:** Extra modules `http` and `llama_log`. No change in scope.

## Known Limits
- If somebody else stopped the server within the last 30 seconds before the app saw it, launchd does the waiting, and a cancellation takes as long
- If the app quits while a model loads, nobody ends a crash loop
- After a crash, stopping can take about 35 seconds
- `qwen3.8` and `qwen3.8-mtp` are told apart only by `selected`

## Next Phase Readiness
Ready for 02-02-PLAN.md. What it needs to know:
- `http::get` works for any local port. Use the same `paths.control_lock()`; `Reason`, `Failure`, `Outcome`, `Phase` and `Cancel` can be shared
- `ServerState::view` only knows llama-server, and the buttons in `start.rs` only `Runner::LlamaCpp`. MLX models show the text `mlx_soon`
- Dioxus 0.7.10 reports an error for every `set_focus`, also if it has worked

---
*Phase: 02-start-and-stop*
*Completed: 2026-12-24*
