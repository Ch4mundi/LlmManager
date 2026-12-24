# Phase 3 Plan 2: Find Screen Summary

**From a word to "this version fits on this Mac" with two clicks: search on Hugging Face, sizes of all versions at once, memory verdict and recommendation some seconds later. Nothing is downloaded yet**

## Accomplishments
- Search with words, a pasted address or `owner/name`, as GGUF or MLX, sorted by downloads or date, with "Show more". Nothing is sent before the Return key or a click
- Versions of a model: size, memory with 64K context, verdict with the words and marks of the Models screen, "on this Mac" (same or other state). The recommended one is named at the top and marked in the list, those that are too big are folded away
- Details of a version: files, parts, lookup table on the SSD, exact estimate. Hints for a model that needs an account and for a type that llama.cpp probably does not know
- Results, position and a running check stay when the screen is changed. An answer that comes late never appears under another model
- Every error has a readable text and "Try again"
- A check ends when nobody waits for it any more (ISS-021)

## Checks
- fmt and clippy with `-D warnings` pass, 417 tests pass (278 core, 139 app; 2 ignored as before), run twice after the review
- App tests cannot reach the real Hugging Face: the address is only in `main.rs`, and a test makes sure that another one is refused
- Test by the user in the release version: approved. From its log:
  - 6 searches. The first contact with Hugging Face is the first search, 12 s after the start
  - 40 checks came to an end: 35 in less than 1 s, the others in 3.9 to 5.8 s. No question failed
  - Quick clicks from model to model: the checks that were left behind show nothing
- Settings, scripts and all 82 model files are the same as before phase 3
- Release program: 15,350,880 bytes, before 12,569,632 (version from 02-05)
- **Not visible in the log, so only covered by tests and by the general "approved":** changing the language in the middle, the link to the browser
- **Not tried in the real app:** a search without Wi-Fi (the log has no failed question), a real 429 or 5xx, VoiceOver. The terminal commands were not started, but their files have not changed

## Files Created/Modified
- `crates/app/src/find/{mod,state,results,versions}.rs`, `find/tests.rs`, `find/tests/` - The screen and its tests
- `crates/app/src/parts.rs` - Pieces that both screens use (verdict, calculation, files), moved out of `models/`
- `crates/core/src/offers.rs` - What is shown about the versions, and which one to take
- `crates/core/src/hugging_face.rs`, `hugging_face/verdict.rs` - `until(&cancel)`, page of a model, recommendation from the judgement that the user sees
- `crates/core/src/{overview,i18n,model}.rs` - `usual_judgement` for both screens, texts, `Format::ALL`
- `crates/app/src/{main,shell,testing}.rs`, `assets/main.css` - Connection of the screen, look

## Decisions Made
- The smallest version comes first. So nothing moves in the list when the verdicts arrive, because those that are too big disappear from the end
- For a model that is on this Mac, the verdict is the one of the Models screen, with the flags of its entry. Both screens use the same function
- If nothing leaves enough room, the box says which version barely fits, or that nothing fits, instead of recommending one
- The files of gated models are listed but not checked
- The window refuses every navigation (`with_navigation_handler`). Links open the default browser
- Signals of the Find screen belong to the root, because the answers arrive in tasks of the root

## Deviations from Plan

### Auto-fixed Issues

**1. [Rule 2 - Missing] The window could be led to another page**
- **Issue:** Dioxus sends `http` links to the browser, but `file:` and `data:` addresses were allowed in the window
- **Fix:** All navigation is refused, checked in the real app

### Other Changes
- ISS-021 is done here, because clicking from model to model would have shared a slow connection between several checks

### Deferred Enhancements
- ISS-024: Long warnings about signals in the log
- ISS-025: A finished check is forgotten
- ISS-026: Without any answer, a cancelled question ends late
- ISS-027: The recommendation does not lead to its version
- ISS-016 has a first clue: macOS had an older menu than the app, once, with a hidden window

---

**Total deviations:** 1 auto-fixed (missing), 4 deferred
**Impact on plan:** No change in scope.

## Next Phase Readiness
Next: 03-03-PLAN.md. What it needs to know:
- `RemoteFile` has no checksums yet (`lfs.oid`, `oid`), and the client has no ranges
- `HuggingFace::until(&cancel)` is only looked at between two pieces of an answer. A pause has to react sooner (ISS-026)
- Files of an `Installed::OtherState` model cannot go into the same folder

For 03-04:
- Places for a button: `recommendation(...)` for the box and `AboutVersion` for a row, both in `find/versions.rs`
- `FindState.opened` has the hit with its fixed `sha`, the versions, files and sizes. It is replaced with the next click, so a download needs a state of its own in `App`, with `spawn_forever` and signals from `new_in_scope(_, ScopeId::ROOT)`

---
*Phase: 03-find-download*
*Completed: 2026-12-24*
