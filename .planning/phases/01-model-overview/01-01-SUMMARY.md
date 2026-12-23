# Phase 1 Plan 1: Project Setup and Window Shell Summary

**Rust workspace with a Dioxus 0.7.10 window: sidebar with four screens, German/English switch that applies at once and is saved in settings.toml**

## Accomplishments
- `cargo run -p llm-manager` opens the window "LlmManager" (1100x720, minimum 860x560) with Models, Find, Tests and Settings
- The language choice is saved atomically and read at the next start; without a file the macOS language decides
- A damaged settings file is kept as `settings.toml.broken`, and the window says so
- `llm-core` has no UI dependency; all home paths come from `Paths`, so tests only use temporary folders
- 15 tests: 12 in `llm-core`, 3 that render the shell without a window

## Files Created/Modified
- `Cargo.toml`, `Cargo.lock`, `rust-toolchain.toml` - Workspace, pinned versions, stable toolchain
- `crates/core/src/paths.rs` - `Paths::real()` and `Paths::under(root)`
- `crates/core/src/settings.rs` - `Settings` with load, save and handling of damaged files
- `crates/core/src/atomic_file.rs` - Write to a temporary file, then rename; reusable for models.toml
- `crates/core/src/i18n.rs` - `Language`, `Texts` (DE, EN), formatting of numbers and sizes
- `crates/app/src/main.rs` - Window configuration and start
- `crates/app/src/state.rs` - `AppState` signals provided through context
- `crates/app/src/shell.rs` - Sidebar, message area, placeholder screens, settings screen, render tests
- `crates/app/assets/main.css` - Light and dark colors as CSS variables, visible keyboard focus
- `.planning/ISSUES.md` - New, two entries
- `.planning/phases/01-model-overview/FINDINGS.md` - Corrected dx version, dx telemetry, WebKit folders

## Decisions Made
- `rust-toolchain.toml` uses channel `stable`, not `1.100.0`: the exact number would make rustup download a second copy
- System language comes from `/usr/bin/defaults read -g AppleLanguages`. `LANG` is not set for apps started from the Finder
- No settings file is written until the user changes something
- A settings file with missing or unknown fields is valid, so later versions can add settings
- The Models screen shows the same "comes in a later phase" text as Find and Tests until 01-04

## Deviations from Plan

### Auto-fixed Issues

**1. [Rule 3 - Blocking] dx 0.7.10 instead of 0.7.12**
- **Found during:** Task 1
- **Issue:** dx 0.7.12 reports "dx and dioxus versions are incompatible!" with dioxus 0.7.10 (the build still finished)
- **Fix:** As the plan foresees, installed dx 0.7.10 from its GitHub release, SHA-256 verified
- **Verification:** `dx --version` prints 0.7.10; `dx build` runs without the message

**2. [Rule 3 - Blocking] serde_json and tokio not added yet**
- **Found during:** Task 1
- **Issue:** Cargo 1.100 warns about dependencies nobody uses, in crates and in `[workspace.dependencies]`; the plan asks for a build without warnings
- **Fix:** Left both out. Add `serde_json` in 01-02 (config.json, manifests) and `tokio` when it is first used
- **Verification:** No warnings from this project's manifests or code

**3. [Rule 2 - Missing Critical] Messages for settings problems**
- **Found during:** Task 3
- **Issue:** The plan does not say what happens in the window when settings are damaged, unreadable or cannot be saved; silently losing the choice would be confusing
- **Fix:** Message bar above the screen, in both languages, that can be closed
- **Verification:** Render test for a failed save; start with a damaged file

**4. [Rule 2 - Missing Critical] Render tests for the language switch**
- **Found during:** Task 3
- **Issue:** The verify step covers reading the language at start, but not "changes all visible text at once and saves"
- **Fix:** Three tests render the app to HTML with `dioxus-ssr` (development dependency only)
- **Verification:** Tests switch every screen between both languages and read the saved file

### Deferred Enhancements

Logged to .planning/ISSUES.md for future consideration:
- ISS-001: Menu bar stays English (discovered in Task 3)
- ISS-002: WebKit keeps its own folders outside the app support folder (discovered in Task 3)

---

**Total deviations:** 4 auto-fixed (2 missing critical, 2 blocking), 2 deferred
**Impact on plan:** Small. One extra file in `llm-core` (atomic_file.rs) and one test dependency.

## Issues Encountered
- **"Nothing outside the project was changed" is not fully met:** starting the app makes macOS WebKit create `~/Library/WebKit/llm-manager` (676 KB) and `~/Library/Caches/llm-manager` (64 KB). Dioxus 0.7.10 has no setting to prevent this. See ISS-002
- **dx sends usage data by default**, including the command line. For this plan it ran with `DX_TELEMETRY_ENABLED=false`. To turn it off permanently: `dx config set disable-telemetry true` (writes to `~/.dx`, therefore not done here)
- Cargo prints a future-compatibility warning for `block 0.1.6`, a dependency of dioxus-desktop. Nothing to fix in this project
- Not checked: how the window looks, clicking and keyboard use, dark mode. The user checks this in 01-04

## Next Phase Readiness
- Ready for 01-02-PLAN.md. No blockers
- New labels go into `Texts`; new screens replace `Later` in `shell.rs`

---
*Phase: 01-model-overview*
*Completed: 2026-12-23*
