# Phase 4 Plan 1: Test Engine Summary

**One command measures the running model the same way in llama.cpp and in LM Studio: speed, a text of 19,000 tokens, ten questions with tools, and three small jobs with several steps. The jobs separate two models that both pass all ten questions. Speeds of single runs can still differ by up to a third without a visible reason (ISS-030). Nothing changes in the window yet**

## Accomplishments
- `llm_core::trial`: `Control::try_model` tests the model that runs, with progress and cancel, keeps the Mac awake, and ends with a clear message if the model is stopped or replaced
- Speed on the clock of the app: a short text (about 2,500 tokens), a log of about 19,000 tokens with one odd line, and a second question to the same log. Before both texts it waits until the Mac was cool for 30 s, at most 3 minutes
- Ten tool cases, checked by code. Everything but "passed" keeps what the model did
- Three jobs with six tools on files that exist only in memory: find the service with the most errors, change a port in three of five files, close the right three of nine tickets and list them. Only the files at the end decide. A changed or deleted file that has nothing to do with the job is `Harm`
- Conditions before, during and after: power, low power mode, heat, memory, swap, memory of the server, other requests, downloads. `doubts()` names what makes a result hard to compare
- Example `trial` for the terminal. It starts and stops nothing

## Checks
- fmt and clippy with `-D warnings` pass, 585 tests pass (403 core, 182 app; 5 ignored as before). The tests of the engine pass eight times in a row and in four processes at once
- **Real models, on battery.** All numbers are in FINDINGS.md

| | Qwen3.5-9B (llama.cpp) | Qwen3-VL-8B (LM Studio, MLX) |
|---|---:|---:|
| Tool cases | 10 of 10 in all six runs | 10 of 10 in all three runs |
| Jobs, final wording, one run | 3 of 3 | 0 of 3 |
| Time for the jobs | 6 min | 1 min |
| Whole test | 10 min | 5 min |

- The clock of the app and the numbers of llama-server differ by less than 1 %
- Cancel while the long text is read: the app is done in under 0.1 s, llama-server stops after 3.2 s, LM Studio within 2 s
- No connection to anywhere but this Mac during a test (checked before the jobs were added; they use the same client)
- Afterwards no model was loaded, and `selected`, the scripts, all settings and the 82 model files were the same
- **Success criterion "two runs give nearly the same speeds, or the difference is explained": only partly reached.** Two runs with cooling differed by less than 1 % for reading and 7 % for answers after the long text. In the evening, two of three runs were slower, by up to 34 % for answers after the long text, and the reason is not known. Approved by the user with this open point
- **Not checked:** MLX models that think (switching it off, thinking that is sent back), other models than these two, the jobs more than once with the final wording, a test on power

## Files Created/Modified
- `crates/core/src/trial.rs`, `trial/{chat,speed,tools,jobs,conditions,server}.rs` - The engine
- `crates/core/src/trial/tests.rs`, `crates/core/tests/support/fake_chat.rs` - Whole runs against a simulated model in the form of both servers
- `crates/core/examples/trial.rs` - Program for the terminal, also with `--simulated` and `--json`
- `crates/core/src/http.rs` - Answers in pieces, with a cancel that closes the connection
- `crates/core/src/{control,llama_server,mac,paths,system,lib}.rs` - Heat, low power mode, crash of the server, `trial.lock`

## Decisions Made
- No overall score. Speed, tool cases and jobs stand next to each other
- Jobs are judged by the files at the end, not by the way or by the last sentence. Spaces and new extra files do not matter
- 4,000 tokens and 30 answers at most for one job. Jobs are left out below 24,000 tokens of context
- The model thinks as it always does in tool cases and jobs, like in an agent. For the speed, thinking is off where that is possible
- `QUESTIONS` is still 1, because no result was kept before the last change of the questions. From 04-02 on, every change of a question, a tool or a rule needs a new number

## Deviations from Plan

### Auto-fixed Issues

**1. [Rule 1 - Bug] Heat made the second of two tests 15 to 20 % slower**
- **Issue:** macOS says "fair" at most, and the code took that for "nothing slower yet"
- **Fix:** Pause before each text, `Part::CoolingDown`, `started_warm`, and a doubt if it was still warm

**2. [Rule 2 - Missing] Much swap from before the test was not mentioned**
- **Fix:** `Doubt::MuchSwap` from 4 GB on

### Added with the user's agreement
- The three jobs, because both small models passed all ten tool cases

### Changed after a real run
- The text of the port job was not clear, and Qwen3.5 took the new port for the old one. The limit for one job went from 6,000 to 4,000 tokens

### Deferred Enhancements
- ISS-030: Speeds differ without a visible reason

---

**Total deviations:** 2 auto-fixed (1 bug, 1 missing), 1 addition agreed with the user, 1 deferred
**Impact on plan:** A test takes longer than planned: 5 to 10 minutes instead of about 4.

## Next Phase Readiness
Next: 04-02-PLAN.md. What it needs to know:
- `Control::try_model(&entry, &model, &options, &cancel, &progress)` blocks for minutes, so it belongs in `spawn_blocking`. `Ok(None)` means cancelled
- `Part::Job` has a `step`, but nobody knows how many steps there will be. The jobs are more than half of the time for a model that thinks
- `Report.jobs` is empty if the context is too small. `jobs_done()` counts, `JobProblem` says what was wrong
- `CoolingDown` can take 3 minutes. The window has to say why nothing happens
- Every part of `Report` can be read from older and newer lines. New fields need `#[serde(default)]`

---
*Phase: 04-test-cleanup*
*Completed: 2026-12-25*
