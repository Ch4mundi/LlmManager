# Phase 4 Plan 2: Test from the Window Summary

**One click in the details of a model tests it, also with a closed window, and the result stays there in plain words. A model that did not run before is stopped again, and the last used model stays the same. Tried by the user with Qwen3.5-9B**

## Accomplishments
- `test-results.jsonl`: one line for each finished test, only ever added at the end. Lines that cannot be read stay where they are and block nothing. A result belongs to the path, the size and the quantization of the file, not to the key
- `Control::test`: starts the model with the same questions as always, tests it, stores the result, stops it and restores `selected`. A model that ran before goes on running. What somebody else starts or stops meanwhile stays as it is
- "Test" next to "Start", with the usual time from earlier results. The current part and "Cancel test" in the details, one line in the sidebar and in the menu bar
- Starting, stopping or quitting during a test asks first. If another model has to make room, the question says that it is not started again
- Result in words first and numbers second. Failed questions and jobs can be opened. A model that changed something it should have left alone gets a warning of its own
- How busy other programs keep the processor during the questions about the speed (ISS-030), with a doubt from two full cores on. One look takes about 1 ms, every 2 s
- The Tests screen says where a test starts and leads there, until 04-03 replaces it

## Checks
- fmt and clippy with `-D warnings` pass, 634 tests pass (432 core, 202 app; 7 ignored). The tests of server, window and menu bar also pass 24 times under load
- Release build with simulated servers and a hidden window, 14 minutes, screen locked: every line of the menu changed without a click, the result was kept, also after a restart
- **Test by the user with Qwen3.5-9B from the window, on battery:** 503 s, 540 / 22.1 tokens per second, 39.0 s until the answer to the long text and 20.2 tokens per second after it, next question 0.8 s, 10 of 10 tool cases, 3 of 3 jobs. Other programs: 42 % of one core. Stored, model stopped, `selected`, scripts, settings and 82 model files unchanged. The window was closed for the last 1.5 minutes, and the user opened the result from the menu
- **Not checked with a real model:** cancelling from the window, a test of a model that runs already, MLX, quitting during a test. All of these are tested with simulated servers
- **Not checked:** keyboard and VoiceOver in the real window (ISS-009)

## Files Created/Modified
- `crates/core/src/results.rs` - Stored results
- `crates/core/src/trial/{whole,load}.rs` - The whole test, load of other programs
- `crates/core/src/{control,llama_server,mac,model,paths,i18n}.rs`, `trial/conditions.rs`
- `crates/app/src/tests_state.rs`, `tests_state/{view,tests}.rs` - State and views
- `crates/app/src/{server,window,desktop,menu,menu_bar,shell}.rs`, `server/question.rs`, `models/{start,details}.rs`

## Decisions Made
- Another model that has to make room is not started again after a single test
- The hint that programs take turns is always there if the model runs, because the app cannot know who has used it
- The GPU is left out: there is no documented way to ask how busy it is

## Deviations from Plan

### Auto-fixed Issues

**1. [Rule 1 - Bug] The menu bar could stand still for good (ISS-031, since phase 2)**
- **Issue:** Dioxus runs no task before the page has confirmed the last drawing. With a hidden window on a very busy Mac, the page could fall asleep before that, and nothing woke it up again
- **Found by:** The long run with a hidden window
- **Fix:** A timer of macOS wakes the page every 10 s. With a drawing that was 25 s late, the old build stood still for good and the new one went on

**2. [Rule 1 - Bug] The app sometimes stayed open after "Cancel loading and quit" (ISS-032, since phase 2)**
- **Issue:** LM Studio finishes a cancelled load, and the app unloads it. If that ended just before the decision to quit, the app still knew the model as running, asked what to do with it, dropped the question and stayed open
- **Found by:** `quitting_waits_for_a_load_that_was_cancelled`, which failed in 69 of 400 runs under heavy load. It was taken for a fault of the test at first
- **Fix:** `ServerState::may_show_late_load`: after such a load, the app looks again before it decides. 600 runs without a failure

**3. [Rule 2 - Missing] The Tests screen was a dead end**
- **Issue:** The user looked for the test there first
- **Fix:** It says where a test starts and has a button

### Other Changes
- `dispatch2` for the timer, `serde_json` for the tests of the app. Both were in the lock file already
- An old test could lock itself forever (`a_crash_loop_is_ended`), and test runs that start together could use the same ports

### Deferred Enhancements
- ISS-033: After a crash of the app during a test, its model stays loaded
- ISS-034: LM Studio stays open after a test that had to open it
- ISS-035: Two tests of the code depend on time

---

**Total deviations:** 3 auto-fixed (2 bugs, 1 missing), 3 deferred
**Impact on plan:** No change in scope.

## Next Phase Readiness
Next: 04-03-PLAN.md. What it needs to know:
- `Results::load`, `of(model)` (newest first), `usual_seconds`, `results::remove`. No button removes a result yet
- `TestsState` has the results of the app, also those that could not be stored. `start(self.wish(..))` tests one model and does nothing while something runs
- `Control::test` stops the model that it has started. A queue has to remember what ran before by itself
- `ServerState::test` is what other parts look at: starting, stopping and quitting ask because of it
- `doubts()` of a result says what makes it hard to compare

---
*Phase: 04-test-cleanup*
*Completed: 2026-12-26*
