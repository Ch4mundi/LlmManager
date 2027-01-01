# Phase 6 Plan 3: Splash in the Window Summary

**Qwen4 starts with Splash from the window and the menu bar, and hermes works with it through one copied command. Tried by the user with real work, and approved**

## Accomplishments
- Two buttons for Qwen4, "Start with llama.cpp" and "Start with Splash". The first start that works adds the entry `qwen4-splash` with 64K context. `qwen4` and the default stay
- If Splash or its draft model is missing, the button is gray, with the reason and a command to copy. The app installs and downloads nothing
- Window and menu bar show loading, the steps of the warm-up, running, freed memory, a restart after an error, a failure with its reason, and a Splash from the terminal, which only ends after a question
- Address, model name and `splash hermes` to copy as soon as Splash answers, and a warning below 64K
- Memory: "Fits, partly on SSD" and at most 20.4 GB, from a rule of its own. Without a measurement it says "unknown"
- The form knows the flags of Splash and refuses the ones that would open the network

## Checks
- fmt and clippy with `-D warnings` pass, 835 tests pass (564 core, 271 app; 14 ignored)
- Release build with fake servers and a closed window, 30 minutes: all 35 changes reached icon and menu, the slowest after 9.9 s, no warning. This was before the separate words for a server that ends while it runs
- **With the real Splash, by the user**, recorded by Claude: start from the button, hermes with six requests of up to 43,183 tokens, freed memory after 600 s, back again in 1.0 s, stop and start from the menu bar. Approved
- At most 21.5 GB wired; swap from 1.0 to at most 2.5 GB; raised pressure in 3 % of the looks; never two programs with a model
- `~/.hermes/config.yaml`, `llm-models.zsh`, `~/Library/LaunchAgents` and the output of `llm-start -l` are the same as before. `models.toml` has one more entry, all others are unchanged
- In the profile `splash`, hermes itself has added the section `telemetry`, with everything off. The plan had expected a change in `model`
- **Not checked by Claude:** that plain `hermes` still talks to Orion. Its settings are unchanged, and it was part of what the user approved

## Files Created/Modified
- `crates/app/src/server/splash.rs` - What a look finds out about Splash, and its rows
- `crates/app/src/server/tests/splash.rs` - Tests and pages for every state
- `crates/app/src/server.rs`, `server/{view,question}.rs`, `menu_bar.rs`, `parts.rs`
- `crates/app/src/models/{start,edit,details,connection,list,removal}.rs`
- `crates/core/src/{memory,splash,overview,registry,i18n,control}.rs`

## Decisions Made
- The memory rule only speaks for what was measured: this architecture, known flags, and at most a third of the weights from the SSD
- The first entry has 64K context and not the one chosen for the calculation, because hermes needs 64K
- No test button for Splash before 06-04

## Deviations from Plan

**1. [Rule 1 - Bug] Messages about something else disappeared**
- **Issue:** Any change of Splash would have closed an open message, and a failure that was closed would have come back
- **Fix:** Only a new process or a new failure changes the message
- **Verification:** A test with the fake Splash

**2. [Rule 1 - Bug] "Start failed" for a model that was running**
- **Found by:** The 30 minutes with the closed window
- **Fix:** "Ended unexpectedly", with its own message

---

**Total deviations:** 2 auto-fixed, 1 logged (ISS-046)
**Impact on plan:** None

## Next Phase Readiness
Next: 06-04-PLAN.md. What it needs to know:
- `Candidate::is_splash` keeps Splash away from the test button and from `ModelsState::testable`
- `ModelsState::need` calculates for llama-server only
- The installed app still calls itself 1.0.0. The version before this one is in `dist.noindex/LlmManager-1.0.0-before-splash.zip`, and its list is `models.toml.before-splash`

---
*Phase: 06-splash*
*Completed: 2027-01-01*
