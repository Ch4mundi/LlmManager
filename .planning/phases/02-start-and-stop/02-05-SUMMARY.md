# Phase 2 Plan 5: Menu Bar Icon and Window Summary

**An icon in the menu bar shows the state and starts, switches and stops models. Closing the window hides it, quitting asks before something is lost, and all menus are in German and English**

## Accomplishments
- Icon with three forms (empty, half full, full with a play sign) as a template image, "!" next to it if something needs the user, tooltip with the model
- Its menu: status, models with a check mark, Stop or Cancel, Open, "Stop the model and quit" while a model runs, Quit. It uses the same state, questions and lock as the window
- Closing hides the window (explained once), a click on the Dock icon or "Open" brings it back
- Quitting asks about unsaved changes and a model that is loading, and says once that a running model stays
- Own app menu with shortcuts, in both languages (ISS-001); no change in a form is lost by Command-Q (ISS-013)
- Slower looks while nobody can see the window: every 10 s, LM Studio and Ollama every 60 s

## Checks
- fmt and clippy with `-D warnings` pass, 343 tests pass, three runs in a row
- Real app with simulated servers, 10 minutes each with the window closed, minimized and open: every step in time
- CPU of the app with its WebKit processes: 0.42 % visible, 0.15 % hidden
- The user tried it with real models and approved it. In the log: the window was opened from the menu after 7:50 minutes closed, Qwen3.5 stopped from the menu in 0.3 s, Qwen4 asked before the start, Qwen3-VL-8B started from the menu in 6 s and unloaded in the window
- hermes, opencode, LM Studio settings, LaunchAgent, scripts and all 82 model files unchanged. `llm-status` and `llm-start -l` agree with the app; `llm-start <key>` and `llm-stop` were not run again, their files are the same
- **Not seen in the log of the user's test:** a stop from the menu directly after more than 5 minutes closed, the language switch, quitting with unsaved changes. The tests cover the rules for them
- **Not checked:** closing from full screen, VoiceOver, critical memory with a hidden window in real life

## Files Created/Modified
- `crates/app/src/menu.rs` - Menus as data, and the one place that makes real ones
- `crates/app/src/{menu_bar,app_menu}.rs` - What the two menus contain
- `crates/app/src/window.rs` - Closing, quitting and the questions about them
- `crates/app/src/desktop.rs` - Connection to macOS
- `crates/app/assets/menu-bar.py`, `menu-bar-*.rgba` - The pictures and how they are drawn
- `crates/core/src/{settings,control,i18n}.rs`, other files of the app, two new test files

## Decisions Made
- `wake_page`: macOS puts the page of an invisible window to sleep, and Dioxus then runs no task any more. A trivial question to the page after each round wakes it (see FINDINGS)
- Raw pixels instead of PNG: the decoder would have made the program 3 MB larger
- Quit from the Dock, logout and shutdown end the app without a question. tao does not offer more, and a logout must not be blocked

## Deviations from Plan

### Auto-fixed Issues

**1. [Rule 1 - Bug] Icon and menu stood still with a hidden window**
- **Fix:** `wake_page`, checked in real runs only, because no unit test can reach it

### Other Changes
- More files than planned, so the decisions can be tested without a window
- After the user's test: a log line for a click that does nothing (ISS-016), checked with real menu clicks

### Deferred Enhancements
- ISS-016: A click on Stop arrived although nothing was running
- ISS-017: A notification for critical memory while the window is hidden
- ISS-018: macOS adds its own items to the Edit menu in English

---

**Total deviations:** 1 auto-fixed (1 bug), 3 deferred
**Impact on plan:** No change in scope.

## Next Phase Readiness
Phase 2 is complete. Next: plan phase 3. What it needs to know:
- A download must not belong to a component: `spawn_forever` and state at the level of the app, like the actions of the server
- Quitting during a download needs its own step in `WindowState::next` and a `Question`
- New messages belong into the order of `Front::now()`, progress in the menu bar into `menu_bar::describe` (limit how often the text changes)
- Try long work with the window closed for more than 5 minutes and with a locked screen
- `LLM_MANAGER_STEPS="5 close, 60 open, 70 quit"` clicks in the menus of a debug build

---
*Phase: 02-start-and-stop*
*Completed: 2026-12-24*
