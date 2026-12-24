# Phase 2 Plan 3: One List for the App and the Terminal Summary

**The app owns `llm-models.zsh`: every change in the window reaches `llm-start` at once, edits from outside are noticed, and model settings have a form**

## Accomplishments
- Both lists are compared by the values that zsh reads. The app notices outside edits within 2 seconds and asks: take them over, or write its own list. Nothing is replaced silently
- Order of writing: temporary file, `zsh -n`, read it back through zsh and compare, backup, check again that nobody changed the file, replace
- Form for key, alias, context, extra flags, description, notes and default; add, move and remove entries. The memory estimate follows the typing
- Flags that open the server to the network, run tools, load other models or override fixed settings are refused in all spellings; unknown ones only warn
- `selected` follows a renamed key. A running model cannot be removed

## Take-over of the real file (2026-12-24, after the user agreed)
- All values identical before and after, `llm-start -l` prints the same
- 10 lines of general comments are only in the backup `llm-models.zsh.bak.20261224-122439`; it is identical to the original
- Also agreed: `llm-start` no longer writes the context into the hermes settings (ISS-010). Backup: `llm-start.bak.20261224`

## Checks by the user in the window
1. Description of `qwen3.8-mtp` corrected from 32K to 64K: `llm-start -l` shows it
2. File edited in the terminal: the app asked, the user took the change over
3. Ornith-1.5-35B added to the list and removed again; the model file stays

## Other Checks
- fmt and clippy with `-D warnings` pass, 276 tests pass, many repeats without a random failure after one fix in a test
- Commands typed into a description do not run: tested with quotes, `$(...)` and backticks on a copy with the real zsh
- Models, LaunchAgent, hermes, opencode and LM Studio settings are the same before and after
- **Not checked:** VoiceOver, renaming and restarting a model that runs for real, a real start with the changed `llm-start`

## Files Created/Modified
- `crates/core/src/zsh_sync.rs` - Compare, take over in both directions, backup
- `crates/core/src/flags.rs`, `draft.rs` - Check of flags and typed values
- `crates/core/examples/zsh_sync.rs` - State and differences in the terminal
- `crates/app/src/models/edit.rs`, `sync.rs` - Form, notice above the list
- `crates/core/src/{registry,control,llama_server,export_zsh,import_zsh,i18n}.rs`, other files of the app, `main.css`

## Decisions Made
- Backups only if the old content was not from the app, and if the text really changes
- Before the take-over, a change was only saved in the app, and the window said so
- `models.toml` keeps comments and formatting when the app changes it

## Deviations from Plan

### Auto-fixed Issues

**1. [Rule 2 - Missing Critical] A changed context alone was not noticed at the next start**
- **Fix:** `Control::restart`, and the running entry is found by its file and process, not only by the alias

**2. [Rule 1 - Bug] An MLX entry with an unusual context would have been reset to 64K**

**3. [Rule 1 - Bug] The question promised a copy even if the text of the file stays the same**
- **Found during:** Check by the user
- **Fix:** Own sentence for taking over values

### Deferred Enhancements
- ISS-013: Quitting the app loses changes in an open form
- ISS-014: Entries without a model file cannot be edited or removed in the window

---

**Total deviations:** 3 auto-fixed (2 bugs, 1 missing critical), 2 deferred
**Impact on plan:** Two more modules (`draft.rs`, `sync.rs`). No change in scope.

## Next Phase Readiness
Ready for 02-04-PLAN.md. What it needs to know:
- `models.edit(model_id, Some(key), Input::Flags)` opens the form at a field
- Every change of the list goes through `Control::edit`, never `Registry::save`
- `View.is_outdated`: the running model still has old settings
- Tests: `app.click("label")`, `type_into`, `press`; `home_with_entries()` starts in the taken-over state

---
*Phase: 02-start-and-stop*
*Completed: 2026-12-24*
