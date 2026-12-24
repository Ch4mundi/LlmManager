# Phase 3 Plan 1: Hugging Face Client and Verdict Before a Download Summary

**The app can ask Hugging Face for models, list the complete versions of a repository and say for each one whether it fits, with the same calculation as for installed models. Nothing changes in the window yet**

## Accomplishments
- Search with words, format, order and pages. A pasted address or `owner/name` finds exactly this model
- File list at a fixed state, grouped into versions: parts together, helper files and incomplete versions left out, unsafe paths refused. MLX is one version with allowed files only
- Verdict from one remote header for all versions of a repository, or from the version's own headers. It is the same `Model` that the scanner finds later; there is no second formula
- Recommendation (largest version that fits and leaves some room), "already on this Mac" (same or other state), and whether llama.cpp knows the model type (yes, probably not, unknown)
- Errors as one enum: offline, not found, gated, too many requests with waiting time, server, other format, unreadable, unexpected
- Example `find` for the terminal

## Checks
- fmt and clippy with `-D warnings` pass, 375 tests pass (271 core, 104 app; 2 ignored as before), three runs in a row
- Without internet (all connections outside this Mac blocked with `sandbox-exec`): the same tests pass except `elapsed_time_of_a_process`. It needs `ps`, which macOS does not start in any sandbox, also not in an empty one
- Tests compare every header of the requests for searches, lists, redirections and files: only `accept`, `host` and `user-agent: reqwest`. No user name, project name or cookie
- Real runs, limit 21.5 GB, context 64K:

| Repository | Version | Before the download | Header of | Installed |
|---|---|---|---|---|
| unsloth/Qwen4-35B-A3B-GGUF | UD-IQ3_XXS | about 19.4 GB, Tight | other version, and own | about 19.4 GB, Tight |
| unsloth/Qwen3.6-35B-A3B-GGUF | UD-IQ4_XS | about 20.0 GB, Tight | other version | about 20.0 GB, Tight |
| unsloth/Qwen3.8-27B-GGUF | UD-IQ4_XS | about 19.4 GB, Tight | other version | about 19.3 GB, Tight (other state) |
| bartowski/Ornith-1.5-35B-A3B-GGUF | Q3_K_S | about 18.1 GB, Tight | other version | about 18.1 GB, Tight |
| lmstudio-community/Qwen3.5-9B-GGUF | Q4_K_M | about 8.3 GB, Fits | own | about 8.3 GB, Fits |
| lmstudio-community/gemma-4-12B-it-GGUF | Q4_K_M | at most 9.5 GB, Fits | own | at most 9.5 GB, Fits (other state) |
| lmstudio-community/gemma-4-E4B-it-GGUF | Q4_K_M | at most 7.8 GB, Fits | own | at most 7.8 GB, Fits (other state) |
| lmstudio-community/gemma-4-26B-A4B-it-QAT-MLX-4bit | 4bit | at most 18.4 GB, Tight | own | at most 18.4 GB, Tight |
| lmstudio-community/Qwen3-VL-8B-Instruct-MLX-4bit | 4bit | at most 15.9 GB, Fits | own | at most 15.9 GB, Fits |
| mlx-community/gpt-oss-20b-MXFP4-Q8 | MXFP4 | at most 14.4 GB, Fits | own | at most 14.4 GB, Fits |

- Recommended: UD-IQ3_XXS for Qwen4 (19.4 GB), UD-IQ4_NL for Qwen3.6 (20.3 GB), UD-IQ4_XS for Qwen3.8 (19.4 GB). For Qwen4 and Qwen3.8 these are the versions that are installed
- For one repository: about 12 MB and 3.5 to 6 s, MLX less than 0.1 MB and 0.2 s. **Gemma 4 needs 17 MB, more than the goal of 15 MB**: its header alone has 15.8 MB. The time (5 s) is within the goal of 10 s
- Later the same evening, at about 2 MB/s, the same check took 9 to 14 s. So the window has to show the sizes at once and the verdicts when they are there
- Release program: 14,443,888 bytes, before 12,569,632 (+1.9 MB). This is mostly the encryption; the window does not use the new client yet, so most of it is not in the program
- Making the client for a question to this Mac takes 2 µs
- **Not checked:** a real 429 or 5xx, the example with a gated repository, a proxy, a Mac without llama.cpp. Ornith, Qwen3.5-9B and E4B ran before the last changes to the reading of lookup tables, which they do not have

## Files Created/Modified
- `crates/core/src/hugging_face.rs` - Search, errors, addresses that are allowed
- `crates/core/src/hugging_face/files.rs` - File lists and versions
- `crates/core/src/hugging_face/verdict.rs` - Remote headers, verdict, recommendation, installed models
- `crates/core/src/llama_library.rs` - Model types that llama.cpp knows
- `crates/core/examples/find.rs` - The same in the terminal
- `crates/core/src/{gguf,scan,mlx,http}.rs` - Headers from any source, parts of the scanner for remote files, the encryption
- `crates/core/tests/support/fake_hugging_face.rs`, `crates/core/tests/fixtures/hugging_face/` - Local server and shortened real answers

## Decisions Made
- One header counts only for versions with the same name apart from the quantization. The others are `None` until `check_version` reads their own
- The header of the smallest version is read. If the lookup table is in a later part, that small header is read too, once for each size
- "Tight" is good enough for the recommendation, because the estimates are 6 to 10 % too high. But it needs at most 95 % of the limit (20.4 GB here): the largest measured model needs 93 %, and only 5 % of the memory were free with it (02-04)
- If a file name is there again in a deeper folder, the one closest to the main folder counts

## Deviations from Plan

### Auto-fixed Issues

**1. [Rule 1 - Bug] Too many headers for models with a lookup table**
- **Issue:** 22 headers of later parts one after another for Qwen4 (14 s), and 36 MB for Qwen3.8-Flash-Next
- **Fix:** Largest later part first, and the size of the table is remembered. Now 12 MB and 4.5 s for both

**2. [Rule 2 - Missing] Installed models were not recognized**
- **Issue:** 3 of the 7 installed GGUF models have the same file names on Hugging Face today, but other sizes
- **Fix:** `Installed::OtherState`

### Other Changes
- After the review: the 95 % for the recommendation. Before, it was the largest version up to the limit itself, for example Q4_0 with 21.2 of 21.5 GB for Qwen3.8
- `MXFP4_MOE` is known as a quantization now, and the scanner also treats files as helper files if only their name says `imatrix`

### Deferred Enhancements
- ISS-019: The proxy in the settings of macOS is not used
- ISS-020: The recommendation only looks at the size
- ISS-021: A check cannot be stopped
- ISS-022: Some versions of unusual repositories are not offered
- ISS-023: rustls marks its connection to ring as deprecated

---

**Total deviations:** 2 auto-fixed (1 bug, 1 missing), 5 deferred
**Impact on plan:** No change in scope. One goal is missed for Gemma 4 (17 instead of 15 MB).

## Next Phase Readiness
Next: 03-02-PLAN.md. What it needs to know:
- `HuggingFace::new(ADDRESS, Timing::default())`, then `search`, `versions`, `check`, `check_version`. All of them wait for the network: call them in `spawn_blocking`, and drop answers that come too late (ISS-021)
- `Page::hits` can be empty although `Page::next` exists. A single model can have another format than the chosen one
- `check` gives `None` for a version that was not checked. That is not an error: show the size and offer `check_version`
- `installed` has two answers. For `OtherState`, the new files cannot be in the same folder, which 03-03 has to solve
- Read `LlamaLibrary` once for each run of the app. "Probably not" is a hint and never blocks
- The app tests need a server of their own: `fake_hugging_face.rs` can be included with `#[path]`. Only the tests of the core refuse a real address
- 03-03: `RemoteFile` has no checksum yet (`lfs.oid`, `oid`), and the client has no ranges

---
*Phase: 03-find-download*
*Completed: 2026-12-24*
