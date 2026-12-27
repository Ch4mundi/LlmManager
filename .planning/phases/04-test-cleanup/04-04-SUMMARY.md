# Phase 4 Plan 4: Deletion Summary

**A model can be deleted from its details. Files of LM Studio go to the Trash and come back with "Undo", together with their entries in the model list. Ollama deletes for good, and the question says so. If the app cannot tell whether a model is in use, the answer is no. Tried and approved by the user with a real model**

## Accomplishments
- `llm_core::removal`: first a plan, then the deletion. The plan is made again right before it, under the lock of `Control`. If anything is different from what the user has agreed to, nothing happens and the new plan is shown
- Whole model folder if everything in it belongs to the model, else single files. Never through a link, never the folder of a publisher or of all models. After an error in the middle, everything goes back
- "Undo" brings back files, entries at their old place with the comments around them, and the last used model. It works until the next deletion, until the Trash is emptied, or until the app ends
- Ollama: through its API. If it does not run, the app starts a server of its own for this moment, without a connection to the outside, and ends it in every case, also if the app crashes
- Every reason against a deletion has its own text that says what helps
- Also for incomplete and unreadable models and for files that belong to no model. Entries without a file have "Remove from list" (ISS-014)

## When a deletion is not possible
- The model runs or loads in llama-server, LM Studio or Ollama. The file is compared, not only the key
- One of these programs runs, but does not say what is loaded. "Not running" means: the port is closed, and there is no such process
- A test or a queue runs, a download of the app uses the files, or another start, stop or change is not finished
- It is the default model, or another entry names one of its files or their folder in any flag
- The model list cannot be read
- Unfinished or unreadable files have changed in the last 10 minutes

## Checks
- fmt and clippy with `-D warnings` pass, 742 tests pass (497 core, 245 app; 11 ignored). The new tests also pass many times in a row and in four processes at once
- Real Trash with made-up models: delete, undo, delete again, undo again, from a test and from a release build with a real window. Files, `models.toml`, the zsh list and `selected` were byte for byte as before
- Real Ollama program with made-up models and an empty home folder: it only listened on 127.0.0.1, and no process was left
- Plans for all eleven real models, without deleting anything: the right files for each, both entries of Qwen3.8 together, Qwen3.6 refused as the default
- **Test by the user (2026-12-27):** approved. The folder of `gemma-4-12B-it` was changed at 09:02 and has all its files again. Afterwards all model files have the same size and time as before phase 4, LM Studio lists the model, and scripts, model list, `selected` and the settings of hermes, opencode and LM Studio are unchanged
- **Not known:** whether "Put Back" of the Finder was used, or only "Undo"
- **Not checked with real models:** a deletion of a model with entries, a deletion in Ollama, an app that was started from the Finder (macOS may treat its access to the Trash differently), VoiceOver

## Files Created/Modified
- `crates/core/src/removal.rs`, `removal/{plan,files,ollama,tests}.rs` - Plan, deletion, undo
- `crates/core/tests/support/fake_ollama.rs` - Simulated Ollama
- `crates/app/src/models/removal.rs`, `removal/{view,tests}.rs` - Question, message, undo in the window
- `crates/core/src/{control,download,http,i18n,mac,paths,registry,scan,trial,zsh_sync}.rs`, `download/place.rs`
- `crates/app/src/{desktop,main,status,testing,tests_state,window}.rs`, `models/{details,edit,mod,state}.rs`, `tests/mod.rs`, `assets/main.css`

## Decisions Made
- There is no default for the Trash and for the list of running programs, so no test can reach the real ones by accident
- Any flag of another entry that names the file counts, not a fixed list of flags
- `llm-start` commands are only named for entries of llama.cpp
- A default entry without a file can be removed if it is the only one
- Unused files of Ollama get a hint and no button, because Ollama cleans them up itself

## Deviations from Plan

### Auto-fixed Issues

**1. [Rule 1 - Bug] The app could wait forever for an Ollama that did not start**
- **Issue:** One of its child processes kept the log open, and quitting waited for it
- **Fix:** It waits 1 s for the rest of the log

**2. [Rule 2 - Missing] A dropped deletion said nothing**
- **Issue:** If the plan changed just as the user left the details, nothing was deleted and nobody was told
- **Fix:** A message

**3. [Rule 2 - Missing] Two quantizations of a model had the same name in the question**
- **Fix:** The name includes the quantization

**4. [Rule 1 - Bug] A long question hid its own title**
- **Fix:** It scrolls to its start, and the answers stay visible

### Deferred Enhancements
- ISS-038: Quitting waits while the own Ollama server starts
- ISS-039: A llama-server on another port is not noticed
- ISS-040: Notes of LM Studio about a model stay after its deletion

---

**Total deviations:** 4 auto-fixed (2 bugs, 2 missing), 3 deferred
**Impact on plan:** No change in scope.

## Next Phase Readiness
All plans of phase 4 are done. Next: write the plans for phase 5. What it needs to know:
- Still to do with real models: test Qwen3.6, Qwen4 and Qwen3.8 (then ISS-036), and ten turns with Qwen4 (ISS-015). No code is missing for it
- 05-01: try "Undo" once from the installed app, because it does not start from the terminal then
- 05-01: two copies of the app are possible today. The locks keep them from disturbing each other, but "Undo" only knows the deletion of its own copy

---
*Phase: 04-test-cleanup*
*Completed: 2026-12-27*
