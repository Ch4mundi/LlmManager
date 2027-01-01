# Phase 6 Plan 2: Three Programs Summary

**llama.cpp, LM Studio and Splash take turns, in the app and in the terminal. Two large models were never loaded at the same time, and a Splash that somebody has started by hand only ends after a yes**

## Accomplishments
- `Control` has Splash as its third program: same lock, same order (check, ask, stop, wait for the memory, start), also for restarts, tests and taking a start back
- `Occupant::Splash` for a Splash from the terminal, on any port. After a yes it gets SIGTERM, if it is still the same process with the same lock. Never SIGKILL: if it does not end, the start fails and says so
- The window asks with the name of the model and the port. It looks at Splash as often as at llama-server
- Deletion knows the exact files that any Splash uses, also if it was started by hand or has put its model aside
- `llm-start` stops the Splash of the app first, `llm-stop` stops both, `llm-status` has a line for Splash while it runs

## Checks
- fmt and clippy with `-D warnings` pass, 813 tests pass (556 core, 257 app; 14 ignored)
- **With real models**, after a yes of the user: all six changes between Qwen4 in Splash, Qwen3.5-9B in llama.cpp and Qwen3-VL-8B in LM Studio, twice. In the first run the watcher did not recognize Splash, so only the second one counts: 104 looks, one every half second, never two programs with a model. At most 20.9 GB wired
- Swap: 1.1 to 1.5 GB in the first run, when LM Studio was opened; level in the second
- `llm-status`, `llm-start qwen3.5` and `llm-stop` with a real Splash, run by Claude: Splash was stopped first, and the selection stayed the same
- Splash by hand on port 8001: a start is refused without a yes and leaves it alone; with a yes it ends before the new model loads
- The three commands with fake programs: the same output as before in ten cases without Splash; Splash that ends slowly or never, another program on port 8000
- Afterwards no model is loaded, launchd does not know the service, and port 1234 is free. LM Studio was closed before; its background process, which the test had started, did not react to SIGTERM or a normal quit and was left running (0.2 GB, no model, server stopped). `models.toml`, `llm-models.zsh`, `llama-serve` and `~/Library/LaunchAgents` are unchanged
- **Not checked with a real model:** a Splash that has put its model aside after ten minutes

## Files Created/Modified
- `crates/core/src/control.rs` - Start, stop, questions and undo with three programs
- `crates/core/src/splash.rs`, `splash/runtime.rs` - Ending a foreign Splash, files in use, which entry runs
- `crates/core/src/{system,paths,i18n}.rs`, `removal/plan.rs`, `trial/queue.rs`
- `crates/core/examples/{server,splash,trial,measure}.rs`, `crates/core/tests/support/fake_splash.rs`
- `crates/app/src/{main,server,testing}.rs`, `server/{question,view}.rs`
- Outside of git: `~/.local/bin/{llm-start,llm-stop,llm-status}`, each with a backup `.bak.20270101`

## Decisions Made
- Files in use come from the lock of Splash itself and not from names or links, because the links stay for long after the last use
- launchd is only asked about Splash if the app has ever written its plist. If that file is missing, a running Splash counts as a foreign one and is asked for
- `llm-start` does not stop a Splash of the terminal, it only warns. There is no question in a script

## Deviations from Plan

None that change the plan. The list of models in the window has no row for Splash yet; that is 06-03.

---

**Total deviations:** 0
**Impact on plan:** None

## Next Phase Readiness
Next: 06-03-PLAN.md. What it needs to know:
- **The installed version 1.0.0 does not know Splash.** Until the new one is installed, it would load a model next to it
- `Views` has to show `Target::Splash` and `Target::OtherSplash`, and `can_start` still says no to entries for Splash
- `Splash::entry` tells which entry runs
- The model test takes any Splash with the same model, also one of the terminal, which does not know the alias (06-04)

---
*Phase: 06-splash*
*Completed: 2027-01-01*
