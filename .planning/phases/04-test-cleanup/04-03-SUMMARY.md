# Phase 4 Plan 3: Comparison Summary

**The Tests page shows all results in a table, puts two to four models next to each other, and tests several models in one go. It only calls a model better if the results can carry that. Tried by the user with three MLX models. Qwen3.6 and Qwen4 are not tested with it yet, so the decision between them is still open**

## Accomplishments
- Table with one row for each model and setting, sorted by any column. Models without a result are below, with "Test". Older results as a list with dates, each can be removed. Results of deleted models stay and are marked
- Comparison of two to four models: values next to each other, the better one marked with a word, tool cases and jobs one by one, differences in the settings. No overall score. The rules are at the top of `compare.rs`
- Several tests in one go: all questions and the expected time come first, a failed model does not end the queue, "Cancel" ends one test or all, and the model from before runs again at the end
- Hint before the start on battery below 30 % or in low power mode

## Checks
- fmt and clippy with `-D warnings` pass, 694 tests pass (466 core, 228 app; 8 ignored)
- Release build with simulated servers and a hidden window, twice: queue of three models, one of them fails, the model from before ran again. This was before the last small changes of the review
- **Three real models, tested by the user with the finished build, on battery (2026-12-26, 20:32 to 20:51):**

| | Qwen3.5-9B (15:41) | Qwen3-VL-8B | gpt-oss-20b | Gemma 4 26B-A4B |
|---|---:|---:|---:|---:|
| Program | llama.cpp | LM Studio | LM Studio | LM Studio |
| Size on disk | 5.6 GB | 5.8 GB | 12.1 GB | 15.6 GB |
| Short text: read / answer, tokens per second | 540 / 22.1 | 761 / 25.1 | 938 / 41.4 | 860 / 39.3 |
| Long text: seconds until the first token | 39.0 | 32.5 | 11.8 | 36.1 |
| Answer after it, tokens per second | 20.2 | 17.0 | 39.1 | 24.0 |
| Next question: seconds until the first token | 0.8 | 0.5 | 1.0 | 1.4 |
| Tool cases | 10 of 10 | 10 of 10 | 10 of 10 | 10 of 10 |
| Jobs | 3 of 3 | 0 of 3 | 2 of 3 | 2 of 3 |
| Time for the jobs | 296 s | 35 s | 57 s | 340 s |
| Most swap, and how much it grew | 2.1 GB, 0 | 2.9 GB, 0.8 | 2.9 GB, 0 | 8.8 GB, 3.6 |
| Speeds are compared | yes | no (swap) | yes | no (swap, other programs) |

- Afterwards no model was loaded, and `selected`, the scripts, all settings and the model files were as before
- The comparison code with these four results: gpt-oss-20b is faster than Qwen3.5-9B in answers and with the long text, and nothing is said about the speeds of the other two. This is what the rules ask for
- Qwen3-VL-8B gave the same as in the best run of the day before: speeds within about 3 %, 10 of 10 tool cases, 0 of 3 jobs
- **Success criterion "the user can say which model to keep, and why": not reached yet.** Qwen3.6 and Qwen4 have to be tested first
- **Success criterion "ISS-015 closed, ISS-020 decided": half reached.** ISS-020 is decided. ISS-015 needs Qwen4 for ten turns
- **Not known:** whether the three tests ran as one queue or one by one. The stored results do not say it
- **Not checked with real models:** llama.cpp in a queue, a model from before that starts again, cancelling or quitting in the middle of a queue, VoiceOver and a real keyboard

## Files Created/Modified
- `crates/core/src/compare.rs` - Rows, order, rules of the comparison
- `crates/core/src/trial/queue.rs`, `trial/tests/queue.rs` - Several tests in one go
- `crates/app/src/tests/{mod,table,queue,compare,app_tests}.rs` - The page
- `crates/app/src/tests_state/queue.rs`, `tests_state/tests/queue.rs` - State of the queue
- `crates/core/src/{control,i18n,llama_server,mac,results,trial}.rs`, `trial/{conditions,whole}.rs`
- `crates/app/src/{main,server,shell,testing,tests_state,window}.rs`, `models/{mod,start}.rs`, `server/question.rs`, `assets/main.css`

## Decisions Made
- A third counts as a difference. Ten percent is enough only with two results for both, and if every run of the better model beats every run of the other
- The model that runs is tested first. If somebody else starts a model during the queue, that turn is left out and the model from before is not started again
- The first test of a model is estimated at 5 to 17 minutes
- ISS-020: the recommendation stays as it is. It only compares versions of the same model, and no result shows a larger version doing worse

## Deviations from Plan

### Auto-fixed Issues

**1. [Rule 1 - Bug] The rule of the plan could name the wrong model as faster**
- **Issue:** With two results each, 10 % between the medians was enough. One slow run decides then (ISS-030)
- **Fix:** The runs must not overlap. Test `one_slow_run_does_not_make_the_other_model_faster`

**2. [Rule 1 - Bug] "Cancel this test" between two tests was lost**
- **Fix:** `QueueCancel` remembers a click that came just before the next test

**3. [Rule 2 - Missing] The comparison showed another speed than the table without a reason**
- **Issue:** The newest result was left out because of a doubt, and nothing said so
- **Fix:** "1 more not compared" next to the number of results

### Other Changes
- `asked_context` in `test-results.jsonl`, optional, so older lines stay readable
- `the_empty_tests_screen_leads_to_the_models` was changed, because the screen has a table now

### Deferred Enhancements
- ISS-036: With large models, swap often keeps the speeds out of the comparison
- ISS-037: Small things on the Tests page

---

**Total deviations:** 3 auto-fixed (2 bugs, 1 missing), 2 deferred
**Impact on plan:** The test of Qwen3.6, Qwen4 and Qwen3.8 is still to do. It needs no more code, and 04-04 does not depend on it. Before a model is deleted, it should be done.

## Next Phase Readiness
Next: 04-04-PLAN.md. What it needs to know:
- Results of deleted models stay and get the mark "no longer on this Mac" by themselves
- `TestsState` keeps the chosen models. A deleted one has to leave the choice
- A queue holds the lock of the tests the whole time, so a deletion has to say no then

---
*Phase: 04-test-cleanup*
*Completed: 2026-12-26*
