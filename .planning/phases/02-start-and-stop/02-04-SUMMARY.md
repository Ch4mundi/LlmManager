# Phase 2 Plan 4: Live Memory and Warnings Summary

**The window shows free memory, pressure and swap live, asks before a start that does not fit next to the open apps, and the estimates are confirmed by measurements**

## Accomplishments
- Free memory, pressure as a word and swap at the bottom of the sidebar, plus context and running time of the model. Read with system calls (5 µs, no process), every 2 s, or every 10 s while hidden
- One question before a start combines: too big for the GPU, short memory with the missing amount, a model in Ollama, and what would be unloaded
- One notice at critical pressure with Close and Stop. Nothing is stopped automatically
- Entries without `--cache-ram` get a hint with a button that opens the form at the flags (ISS-006)
- Example `measure` for the terminal: one look, `watch`, and `prompt`

## Measurement (2026-12-24, after the user agreed, 64K context, prompt of 19,000 tokens)

| Model | Estimate | Measured (wired memory) | Difference |
|-------|---------:|------------------------:|-----------:|
| Qwen3.5-9B | 8.3 GB | 7.5 GB | 0.8 GB too high |
| Qwen3.6 | 20.0 GB | 18.8 GB | 1.2 GB too high |
| Qwen4 | 19.4 GB | 18.2 GB | 1.2 GB too high |

- The estimates are on the safe side, so the formulas stay (ISS-007 closed). Details in FINDINGS.md
- Both large models run with "high" pressure at full speed, so only "critical" raises a notice

## Other Checks
- fmt and clippy with `-D warnings` pass, 308 tests pass, many repeats without a random failure
- Values equal to `memory_pressure`, `vm_stat`, `sysctl` and `llm-status` at the same moment
- Models, scripts, LaunchAgent, hermes, opencode and LM Studio settings unchanged; no model loaded and `selected` as before after the measurement
- CPU use of the app: 0.24 s in 60 s
- Asked for a verdict, the user answered "continue"
- **Not checked:** the notice at critical pressure in real life, CPU use with a hidden window, a long conversation with many turns, VoiceOver

## Files Created/Modified
- `crates/core/src/mac.rs` - Questions to the kernel, the only own `unsafe` code
- `crates/core/src/system.rs` - Sample, room for a model, thresholds
- `crates/core/src/measure.rs`, `examples/measure.rs` - Measuring in the terminal
- `crates/app/src/status.rs` - Memory in the sidebar, notice
- `crates/core/src/{control,memory,flags,http,i18n}.rs`, other files of the app, `main.css`

## Decisions Made
- A start asks if more than 3 GB are missing. Half of the memory of open apps counts as available, because macOS compresses it (measured 2.15 to 1)
- Order of notices: question of a start or stop, memory almost full, failed start and notice about the lists
- `libc` is a direct dependency now (was in the lock file before)

## Deviations from Plan

### Auto-fixed Issues

**1. [Rule 1 - Bug] The notice could appear while a model was still loading**
- **Fix:** Only while a model runs

### Other Changes
- sysctl values are read in binary form, so the language of the user does not matter
- The question for a model that is too big moved from the details to the common question above the list

### Deferred Enhancements
- ISS-015: Context checkpoints may be missing in the estimate. One long prompt showed nothing of it

---

**Total deviations:** 1 auto-fixed (1 bug), 1 deferred
**Impact on plan:** No change in scope.

## Next Phase Readiness
Ready for 02-05-PLAN.md. What it needs to know:
- `ServerState::use_watcher` returns whether the window is visible. While it is hidden, only the memory is read; a menu bar icon needs its own rule
- `MemoryState` has the sample and the alarm. With a hidden window nobody sees the notice
- `Front::now()` decides which notice shows; a question on quitting belongs into this order
- `View::end()` says what Stop would do

---
*Phase: 02-start-and-stop*
*Completed: 2026-12-24*
