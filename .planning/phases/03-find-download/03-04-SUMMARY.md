# Phase 3 Plan 4: Downloads in Window and Menu Bar Summary

**From the search to a running model without the terminal: a button next to each version, progress in the window, the sidebar and the menu bar, and a finished GGUF model is in the model list and in `llm-start` by itself. Tried with a real GGUF and a real MLX model**

## Accomplishments
- "Download" next to each version. It asks first only if the version is too big or llama.cpp probably does not know its type. Too little space: says how much is missing and does not start
- List of downloads on the Find screen with pause, continue, cancel (with a question) and hide. One line in the sidebar of every screen and one in the menu bar, which changes at most every 10 s, but at once for a new phase
- Downloads belong to the app, not to a component, so they go on while the window is hidden
- Quitting asks once, in its own step after an open form and a loading model. "Quit" in the Dock saves the state too
- A finished GGUF model gets an entry at the end of the list, exactly once (`settled` in `downloads.toml`), never as the default. If the list cannot be changed, "Add now" is offered
- MLX models without a manifest get their name from `lms ls --json`, only if LM Studio answers already. The names are kept in `lm-studio-names.toml`
- The Models screen shows an unfinished download of the app as such, without a start button
- A pause and an orderly quit keep everything that is loaded (ISS-028)
- **The menu of the icon is up to date in the finished app** (ISS-016, see below)

## Checks
- fmt and clippy with `-D warnings` pass, 519 tests pass (337 core, 182 app; 5 ignored), several runs in a row
- Two real windows with simulated servers, 10 minutes hidden (closed and minimized): 60 and 61 changes of the menu line, no warning, the entries came while the window was hidden. **These were debug builds, so they could not show ISS-016**
- Quit as from the Dock, then SIGKILL: at most the unfinished blocks since the last pause are loaded again, right checksum, one entry
- **Test by the user with the real Hugging Face** (`unsloth/Qwen3.5-4B-GGUF`, `Q4_K_M`, 2.74 GB), from the log:
  - The first download was cancelled after some seconds and leaves nothing behind. The second one ran to the end
  - Quit at about 39 %: one question, four unfinished blocks (44 MB) saved, and it went on at 39 %
  - Lid closed during the download, 107 s of sleep: went on by itself, without any message
  - Checksum in 1 s, entry `qwen3.5-4b` 0.1 s after the end, also in `llm-models.zsh`. The default is still `qwen3.6`
  - Started two times from the window (2.1 and 1.1 s until ready) and stopped
  - The menu of the icon was old at every click: the bug below
- The fix of ISS-016 in a release build with an empty home folder: two updates of the menu in the first second, without a click
- hermes, opencode and LM Studio settings are the same as before phase 3
- **The same with MLX** (`mlx-community/Qwen3.5-2B-4bit`, 11 files, 1.75 GB): 9.5 minutes, most of it with a hidden window. "Don't quit" let it go on. All checksums right, the name `qwen3.5-2b` came from the real LM Studio, ready 5 s after "Start", entry in the list after that
- Afterwards, both models went to the Trash, and the list, the last used model and all 82 model files are the same as before phase 3
- **Not checked:** a locked screen, the fixed menu during a real download (both tests ran in the version before the fix), a full disk, VoiceOver (ISS-009)

## Files Created/Modified
- `crates/app/src/downloads.rs`, `downloads/{view,entry}.rs`, `downloads/tests/` - State, views, what follows a finished download
- `crates/core/src/lm_studio_names.rs` - Names of MLX models
- `crates/core/src/download/{journal,transfer,queue,job}.rs` - Unfinished blocks, `settle`, `end`
- `crates/core/src/registry.rs` - `Edit::AddDownloaded`
- `crates/app/src/{window,menu,menu_bar,desktop}.rs` - Quitting, menu line, `use_shown`
- `crates/app/src/find/versions.rs`, `models/`, `state.rs`, `crates/core/src/i18n.rs`, `assets/main.css`

## Decisions Made
- What becomes of a download is only in its card on the Find screen, not above other screens
- If a download finishes while its quit question is open, the question disappears and the app stays open
- "Hide" only appears after the entry is written or has failed
- With a hidden window, the list is drawn every 10 s or with a new phase

## Deviations from Plan

### Auto-fixed Issues

**1. [Rule 1 - Bug] The menu of the icon stood still in the finished app (ISS-016, since 02-05)**
- **Issue:** The effect that updates it read its content only inside a `debug!` line, which release builds skip
- **Found by:** The new log lines, in the test of the user
- **Fix:** `use_shown` gives the content as an argument. Its test fails with the old code

**2. [Rule 1 - Bug] A pause could make the list of downloads unreadable**
- **Issue:** If the disk reported an error at the end of a block and worked again right after it, a whole block was noted as unfinished, and the next start refused the list. Found in the review, never seen
- **Fix:** Only what the list accepts is noted (`note_begun`)

**3. [Rule 2 - Missing] No question before the check was done**
- **Issue:** A click in the first seconds started a version that is too big without asking
- **Fix:** Until then, the size of the files is compared with the limit

**4. [Rule 1 - Bug] Three tests waited for a percentage that could be skipped**
- **Issue:** 7 of 400 runs failed
- **Fix:** They wait until something is loaded. 1200 runs without an error

### Other Changes
- ISS-016, 024, 027 and 028 are done
- `sha2` is a dev-dependency of the app now. It was in the lock file already

### Deferred Enhancements
- ISS-029: With an empty model list, the first downloaded model becomes the default of the terminal commands

---

**Total deviations:** 4 auto-fixed (3 bugs, 1 missing), 1 deferred
**Impact on plan:** No change in scope.

## Next Phase Readiness
- **Long runs and checks of the real window have to use a release build.** Nothing that matters may be inside of a `debug!` line
- Next step: plan phase 4 (tests, clean up)

---
*Phase: 03-find-download*
*Completed: 2026-12-25*
