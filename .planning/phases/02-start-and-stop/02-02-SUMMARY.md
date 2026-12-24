# Phase 2 Plan 2: MLX Models through LM Studio Summary

**MLX models start, switch, cancel and stop through LM Studio with the chosen context, and only one large model is loaded at a time, whichever program runs it**

## Accomplishments
- `Control` is the one place that knows llama-server, LM Studio and Ollama. Order: check, ask if needed, stop the old model, wait until its memory is free, load
- After an error or a cancellation nothing of the app stays loaded. A load that may still finish is watched for 15 s and unloaded if it appears
- Rule for "loaded by the app": the identifier starts with `llm-manager/`. Everything else in LM Studio is only unloaded after a yes. Ollama is only shown
- The same words and buttons for MLX and GGUF. "For other programs" shows address, model name and context with copy buttons
- After the first start, the MLX model gets an entry in `models.toml`; the rest of the file stays byte for byte, and `llm-models.zsh` is not touched

## Real Test (2026-12-24, after the user agreed)

| Step | Result |
|------|-------:|
| Start Qwen3-VL-8B, 65,536 context | 4.3 to 6.6 s |
| Cancel after 1 s and after 3 s | at once, nothing appeared within 12 s |
| Switch between Qwen3-VL-8B and Qwen3.5-9B, four times | 3.5 to 7.7 s, 251 looks, never both loaded |
| Model loaded by a request, start without a yes | asks, changes nothing |
| The same with a yes | unloaded first, then ready after 4.8 s |
| Stop | 0.3 to 0.9 s |

- Both models answered a short question correctly. Details about LM Studio are in FINDINGS.md
- The user had started and cancelled Qwen3-VL-8B in the window before; the entry was saved correctly. Asked for a verdict, the user answered "continue"

## Other Checks
- fmt and clippy with `-D warnings` pass, 216 tests pass, several repeats without a random failure
- Model files, scripts, LaunchAgent, hermes and opencode configs are the same before and after
- **Not checked:** a start while LM Studio is closed, a GGUF model loaded in LM Studio itself, real error texts for too little memory, VoiceOver

## Files Created/Modified
- `crates/core/src/control.rs` - Order of all starts and stops, questions, lock, late loads
- `crates/core/src/lm_studio.rs` - State over HTTP, load and unload with `lms`
- `crates/core/tests/support/fake_lm_studio.rs` - LM Studio and `lms` for tests
- `crates/app/src/server/{view,question}.rs`, `models/connection.rs` - What runs, question before unloading, address and name
- `crates/core/src/llama_server.rs`, `registry.rs`, `overview.rs`, other files of both crates, `main.css`

## Decisions Made
- LM Studio and Ollama are asked every 10 s, not every 2 s: LM Studio writes a line into its log each time
- Before loading, the exact key is looked up, because `lms load -y` also accepts similar names
- A context smaller than the chosen one counts as an error, a larger one is accepted and shown
- Embedding models under 2 GB never block a start

## Deviations from Plan

### Auto-fixed Issues

**1. [Rule 2 - Missing Critical] A cancelled load could meet the next start**
- **Found during:** Task 1
- **Fix:** The lock file keeps the cancelled load for 15 s, also for a second copy of the app and after a restart

**2. [Rule 1 - Bug] Double line and narrow spacing above "For other programs"**
- **Found during:** Review of the rendered screens
- **Fix:** CSS only

### Other Changes
- Shared types moved from `llama_server.rs` to `control.rs`
- The question appears above the list, not in the details, because it can come long after the click
- Extra buttons: "Load again with 64K context", and "Start with llama.cpp" for a GGUF model loaded in LM Studio

---

**Total deviations:** 2 auto-fixed (1 missing critical, 1 bug), 0 deferred
**Impact on plan:** No change in scope.

## Known Limits
- LM Studio with its server switched off cannot be seen
- `llm-start` or a request to LM Studio during an MLX load is not prevented, only shown afterwards
- If the app quits during a load, `lms` goes on; until it ends, another start says "busy"
- Run the core tests in the foreground: jobs started with `&` ignore SIGINT, and the cancel tests then fail

## Next Phase Readiness
Ready for 02-03-PLAN.md. What it needs to know:
- Everything that loads or unloads goes through `Control`
- App tests get their fakes through `TestApp::with_programs`
- `models.toml` can now have entries with `runner = "lm_studio"`, which must not end up in `llm-models.zsh`

---
*Phase: 02-start-and-stop*
*Completed: 2026-12-24*
