# Phase 5 Plan 1: App Bundle Summary

**LlmManager is an app in the Applications folder with an icon of its own, and there is only one copy at a time. A second start brings the open window to the front. Installed and approved by the user**

## Accomplishments
- Icon: a white chip with a play sign on slate blue, drawn by a script, with a simpler drawing for small sizes
- `scripts/bundle.sh` builds `dist.noindex/LlmManager.app` without a network and signs it without a certificate. `scripts/install.sh` puts it into `/Applications` or replaces the version there. It refuses while the app runs, and the former version comes back if something fails
- One copy for each home folder, also between the installed app and one from the terminal. A lock decides, and macOS frees it after every kind of end. The second copy asks over a socket that only the same user may open, and "open your window" is all that can be said there
- If the first copy does not react for 5 s, the second one says so in a small window. The first one never opens its window later because of the old question
- The items of macOS in the Edit menu follow the language of the Mac (ISS-018)

## Checks
- fmt and clippy with `-D warnings` pass, 754 tests pass (509 core, 245 app; 12 ignored). The new tests also pass in 100 processes, four at a time
- `install.sh` in test folders: first installation, update, foreign app with the same name, running app, no right to write, folder with spaces, failure and SIGKILL in the middle
- Test bundles with simulated servers and a home folder of their own, started with `open`: second start with the window closed and minimized, in every combination of bundle and program; 36 second starts while the first copy was quitting; a copy that hangs
- **App Nap, 30 minutes with a closed window:** after about 7 minutes macOS slows the app down. The line in the menu bar still followed every change within 1 to 10 s. A download and a test ran to their end without a slowdown, because the app keeps the Mac awake for them. So nothing was changed
- **Installed on 2026-12-27:** signature valid, `Info.plist` as built, only one copy after a second start, Spotlight finds one LlmManager, model list, settings, results, scripts and model files unchanged
- **Not checked:** "Undo" and "Show Trash" from the installed app. The user approved, but no model folder has changed since the installation. The app has another place in the system now than one from the terminal, so macOS could refuse to bring something back from the Trash. To be tried with made-up models in 05-02
- **Not checked:** a model started from the installed app, Hugging Face from a bundle, App Nap on battery, any macOS before 27

## Files Created/Modified
- `crates/app/assets/{app-icon.py,AppIcon.icns,Info.plist}` - Icon and description of the app
- `scripts/{bundle,install}.sh`
- `crates/core/src/instance.rs`, `instance/tests.rs` - Only one copy
- `crates/app/src/already_open.rs` - The message of the second copy
- `crates/app/src/{main,desktop}.rs`, `crates/core/src/{i18n,lib,paths,settings}.rs`
- `Cargo.toml`, `crates/app/Cargo.toml` - `objc2-app-kit` directly, it was part of the program before

## Decisions Made
- Identifier `local.llm-manager`. The version comes only from `Cargo.toml`
- At least macOS 13, because the style sheet needs Safari 16. Only macOS 27 was ever tried
- The window is opened through macOS and not through a task of Dioxus, because none runs while the page sleeps
- The bundle is in `dist.noindex`, because Spotlight skips folders with this ending

## Deviations from Plan

### Auto-fixed Issues

**1. [Rule 1 - Bug] The window could be opened twice**
- **Issue:** If the first copy had already closed the connection, macOS refused a time limit for reading, and the answer was lost
- **Fix:** It reads what is still there, with a test

**2. [Rule 2 - Missing] Spotlight found three copies**
- **Issue:** The new bundle and an old one from phase 1 in `target/dx`
- **Fix:** `dist.noindex` instead of `dist`, and the old one was removed

### Other Changes
- After a successful update, the former version is deleted and not put into the Trash

---

**Total deviations:** 2 auto-fixed (1 bug, 1 missing)
**Impact on plan:** No change in scope.

## Next Phase Readiness
Next: 05-02-PLAN.md. What it needs to know:
- A program that starts inside of the bundle knows its place from `current_exe`. The LaunchAgent has to open the app with `open`, so it stays one copy
- `desktop::open_for` opens the window without Dioxus. A start without a window needs the same before the first drawing
- `scripts/install.sh` refuses while the app runs, so the user has to quit it before each update

---
*Phase: 05-finish*
*Completed: 2026-12-27*
