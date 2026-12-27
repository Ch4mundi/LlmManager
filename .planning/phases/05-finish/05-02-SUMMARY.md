# Phase 5 Plan 2: Open at Login Summary

**A switch in the settings opens LlmManager after the login with only its icon in the menu bar, and never starts a model. Several tests lead straight to their comparison, and the tests of the code do not depend on time any more. Installed and approved by the user; a real login was not tried yet**

## Accomplishments
- "Open at login", off by default. The app writes and removes one file, `~/Library/LaunchAgents/local.llm-manager.plist`, and never talks to launchd: macOS reads the file at the next login
- The switch shows what the file and macOS say: on, off, switched off in System Settings, leads to another copy or to no app, foreign file, cannot be read or written. A file with any other text is never touched
- Only offered for an app below `/Applications` or `~/Applications`
- Start without a window: the page runs invisibly and creates the icon and the menu. Without an icon, the window opens. If the app is already open, a start at login changes nothing
- "Compare" in the summary after two to four models with a result. The summary also names a model that had to make room and that the app cannot start again, because it does not know how it was started
- 1 GB more swap instead of 0.25 GB keeps the speeds out of the comparison (ISS-036), with the numbers next to the limit

## Checks
- fmt and clippy with `-D warnings` pass, 778 tests pass (522 core, 256 app; 13 ignored), and 40 of 40 runs of each with four processes at once
- **Start without a window**, release build of a patched copy with simulated servers: 10 of 10 with the final code, all with the screen off and locked. With the screen on only an earlier build: 9 of 10, in the last one somebody chose Quit in the menu of the test icon
- **Installed on 2026-12-27:** signature valid, a start with `--without-window` next to the open app ends quietly, list, settings, results, scripts and model files unchanged
- **By the user:** the switch was turned on, and its file is exactly what the app should write. A model was deleted and brought back from the installed app, so an app from the Finder may use the Trash (open since 05-01)
- **Not checked: a real login.** The app that was open during the check is still the one from the installation, and launchd does not know the entry yet. The switch is on, so the next login or restart shows it
- **Not checked:** the final code without a window and with the screen on; whether the app notices when the entry is switched off in System Settings; VoiceOver; the effect of `disableRelaunchOnLogin`

## Files Created/Modified
- `crates/core/src/login.rs`, `login/tests.rs` - The LaunchAgent of the app
- `crates/app/src/login.rs`, `login/tests.rs` - The switch
- `crates/app/src/{desktop,main,shell,window}.rs`, `assets/main.css` - Start without a window
- `crates/core/src/instance.rs` - A second copy that only has to be there ends without a word
- `crates/core/src/{i18n,lib,llama_server,mac,paths}.rs`, `trial/{conditions,queue}.rs`
- `crates/app/src/tests/queue.rs`, `tests_state/queue.rs` - "Compare" in the summary
- `crates/core/tests/support/fake_{launchd,lm_studio}.rs` and several tests - ISS-035

## Decisions Made
- `/usr/bin/open -n -g`: without `-n`, macOS would bring up the window of an app that is already open
- The entry is not loaded at once, because this would only open the app a second time
- "Own file" means equal letter by letter. Whoever changes the text later has to go on recognizing the old one
- Whether the user has switched the entry off is read with `SMAppService.statusForLegacyURL`, without special rights

## Deviations from Plan

### Auto-fixed Issues

**1. [Rule 1 - Bug] The Tests page was taller than the window**
- **Issue:** Hidden texts for screen readers further down made the whole page longer, also before this plan
- **Fix:** `.scroll` and `.sidebar` hold them

**2. [Rule 1 - Bug] The switch was missing behind a locked screen**
- **Issue:** It waited until the window counted as seen
- **Fix:** The first look does not wait, with a test

### Reason behind ISS-035
The app was right in all of these tests. In most of them, the simulated `lms` was wrong: a shell script that is started in the background ignores Control-C, and `/bin/sh` sometimes loses the signal. It is a small Perl script now. The other tests had limits of one or two seconds, or trusted counters of macOS that can be a second old.

---

**Total deviations:** 2 auto-fixed (2 bugs)
**Impact on plan:** No change in scope. The login by the user is still open.

## Next Phase Readiness
Next: 05-03-PLAN.md, the last one. What it needs to know:
- The switch is on, so `~/Library/LaunchAgents` has one more file than before phase 5, on purpose
- The document of the user about operation should mention it, also how to switch it off without the app
- The first real login belongs to the last check

---
*Phase: 05-finish*
*Completed: 2026-12-27*
