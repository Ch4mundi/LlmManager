# Phase 1 Plan 3: Memory Verdict and Model List Summary

**`llm_core::memory` gives all 11 models on this Mac a verdict from their headers, and the 5 entries of `llm-models.zsh` can be imported into `models.toml` and generated back with identical variables**

## Accomplishments
- Memory estimate from weights, context cache and working space, for llama.cpp, MLX and Ollama models. Every number is an `Estimate`: about, at most, at least or unknown. There is no way to read it without that word
- `models.toml` with strict checks, one-time import through zsh, and a generator for `llm-models.zsh`
- `cargo run --release -p llm-core --example models [-- <folder>]` shows both for the real files and writes only to the given or a temporary folder
- 41 new tests in `llm-core` (now 94)

## Verdicts (2026-12-23, context 65,536, limit 21,474,836,480 bytes = 20480 MB)

| Model | Weights in memory | Cache | Working space | Need | Of limit | Verdict |
|-------|------------------:|------:|--------------:|-----:|---------:|---------|
| Qwen4-35B-A3B | 17,214,964,000 (+ 11,520,258,048 on SSD) | 1,342,177,280 | 860,748,200 | 19,417,889,480 | 90 % | Tight |
| Qwen3.6-35B-A3B | 17,730,509,792 | 1,342,177,280 | 886,525,489 | 19,959,212,561 | 93 % | Tight |
| Ornith-1.5-35B-A3B | 15,983,920,800 | 1,342,177,280 | 799,196,040 | 18,125,294,120 | 84 % | Tight |
| Qwen3.8-27B, no flags | 14,252,845,984 | 4,294,967,296 | 712,642,299 | 19,260,455,579 | 90 % | Tight |
| - entry `qwen3.8` (q8_0 cache) | 14,252,845,984 | 2,281,701,376 | 712,642,299 | 17,247,189,659 | 80.3 % | Tight |
| - entry `qwen3.8-mtp` (with draft model) | 15,622,436,640 | at most 2,550,136,832 | 781,121,832 | at most 18,953,695,304 | 88 % | Tight |
| Qwen3.5-9B | 5,627,044,256 | 2,147,483,648 | 500,000,000 | 8,274,527,904 | 39 % | Fits |
| gemma-4-12B-it | 7,381,384,864 | at most 1,577,058,304 | 500,000,000 | at most 9,458,443,168 | 44 % | Fits |
| gemma-4-E4B-it | 5,335,289,664 | at most 1,952,448,512 | 500,000,000 | at most 7,787,738,176 | 36 % | Fits |
| gemma-4-26B-A4B-it-QAT-MLX-4bit | 15,641,259,285 | at most 1,971,322,880 | 782,062,964 | at most 18,394,645,129 | 86 % | Tight |
| gpt-oss-20b-MXFP4-Q8 | 12,104,215,835 | at most 1,664,090,112 | 605,210,791 | at most 14,373,516,738 | 67 % | Fits |
| Qwen3-VL-8B-Instruct-MLX-4bit | 5,776,636,403 | at most 9,663,676,416 | 500,000,000 | at most 15,940,312,819 | 74 % | Fits |
| gemma4:12b (Ollama) | 7,556,509,301 | at most 1,577,058,304 | 500,000,000 | at most 9,633,567,605 | 45 % | Fits |

- All hand-calculated reference values match. A second calculation in Python gives the same values for all 11 models without flags
- `qwen3.8` misses "Fits" by 67 MB. That is within the error of the estimate

## Import of the Real List
- 5 entries in the order qwen3.5, qwen3.6, qwen4, qwen3.8, qwen3.8-mtp; default qwen3.6; all 65,536 context; no file missing; no notices
- All comments above and inside the entries are in the notes. Only the comments about the file format are replaced by the new header
- Original and generated list: all 134 compared fields (types, keys, values, order, split flags) are identical, `zsh -n` passes
- A copy of the real `llm-start -l` prints the same with both lists
- A second import leaves `models.toml` unchanged (checksum and time). The real `models.toml` was not created
- Checksums of all files in `~/.local/bin` are the same before and after

## Files Created/Modified
- `crates/core/src/memory.rs` - `Setup`, `MemoryEstimate`, `Estimate`, `Verdict`, `MemoryLimit`
- `crates/core/src/registry.rs` - `Registry`, `Entry`, `Runner`; `models.toml`
- `crates/core/src/import_zsh.rs` - `open(&Paths)`: loads the list or imports it once
- `crates/core/src/export_zsh.rs` - `generate` and `write` for `llm-models.zsh`
- `crates/core/examples/models.rs` - Verdicts and import for the real files
- `crates/core/tests/fixtures/llm-models.zsh` - Copy of the real list, without personal data
- `crates/core/src/gguf.rs`, `mlx.rs`, `model.rs`, `scan.rs`, `ollama.rs` - More header values, `Model.mlx`
- `crates/core/src/paths.rs` - `home`, `models_file`, `zsh_list`, `selected_file`
- `crates/core/src/i18n.rs` - `Language::estimate`, for example "etwa 19,4 GB"
- `.planning/ISSUES.md`, `.planning/ROADMAP.md`, `.planning/phases/01-model-overview/FINDINGS.md`

## Decisions Made
- **Verdict from a range:** TooBig needs the lower end above the limit, Fits and Tight need the upper end below it. If only an upper bound is above the limit, the verdict is Unknown
- **MLX is "at most"** unless config.json lists the type of every layer and all are full or linear attention
- Missing `key_length` and `head_count_kv` are not "unknown" if the GGUF specification defines a replacement (embedding length / heads)
- **A damaged `models.toml` is an error and stays where it is**, unlike settings.toml. Renaming it would start a new import and lose the user's changes. Unknown fields are refused as well, because saving would drop them
- Keys must start with a letter or digit: `llm-start -l` lists the models
- `LLM_STATE_FILE` is not stored in `models.toml`. `Paths::selected_file` is the only source; an unusual value in the zsh list gives a notice
- If the default model runs in LM Studio, the generated zsh list uses the first llama.cpp entry as default, because llama-serve falls back to it

## Deviations from Plan

### Auto-fixed Issues

**1. [Rule 1 - Bug] A useful upper bound for sliding windows**
- **Found during:** Task 1
- **Issue:** Counting all layers with the whole context gives 44 GB of cache for gemma-4-12B (7 GB), so no Gemma model would have a verdict
- **Fix:** The header and config.json name the layers with a sliding window. These count with window + batch size; the result stays "at most". Without this list, the simple bound applies
- **Files modified:** gguf.rs, mlx.rs, model.rs, scan.rs, memory.rs
- **Verification:** Tests with the values of gemma-4-12B and gemma-4-26B

**2. [Rule 2 - Missing Critical] Files named in the extra flags count**
- **Found during:** Task 1
- **Issue:** `qwen3.8-mtp` also loads a draft model of 1.4 GB, and `--mmproj` would load a projector. The mtp file claims 65 blocks but contains one
- **Fix:** `Setup::from_flags` reads these files once; the draft cache uses the blocks that are really in the file. A missing file makes the verdict Unknown
- **Files modified:** memory.rs, gguf.rs
- **Verification:** Test with a draft file, a projector and missing files

**3. [Rule 2 - Missing Critical] Incomplete and shared models**
- **Found during:** Task 1
- **Issue:** An incomplete model has few bytes and would "fit". Ollama models can share their weights with another entry and would weigh almost nothing
- **Fix:** Models that are not ready are never Fits or Tight; shared Ollama files count
- **Files modified:** memory.rs
- **Verification:** Tests for every status and for shared files

**4. [Rule 2 - Missing Critical] Import errors and notices**
- **Found during:** Task 2
- **Issue:** The plan does not say what happens if the list hangs, prints text, or contradicts itself
- **Fix:** 10 s limit that also stops programs started by the list, output of the list kept apart from the values, errors with the message of zsh. Entries missing in `LLM_ORDER` are added at the end; everything not taken over as it is gives a `Notice`
- **Files modified:** import_zsh.rs
- **Verification:** Tests, including a list that hangs with a background program

### Deferred Enhancements

Logged to .planning/ISSUES.md for future consideration:
- ISS-005: Extra flags can override the context and other fixed settings (discovered in Task 2)
- ISS-006: Memory for old prompts is not shown (discovered in Task 1)
- ISS-007: Estimates were never compared with measured values (discovered in Task 1)

---

**Total deviations:** 4 auto-fixed (1 bug, 3 missing critical), 3 deferred
**Impact on plan:** More files changed than listed, because the scanner did not provide all values. No new dependencies.

## Issues Encountered
- The first manual comparison of the two real lists reported "identical" although the script had failed. It was repeated with the script from the tests, which compares 134 fields
- The safety tests were checked with a deliberately broken generator: with double quotes, three tests fail and code runs. That generator was not kept

## Next Phase Readiness
Ready for 01-04-PLAN.md. No blockers. What it needs to know:
- **`import_zsh::open` creates the real `models.toml` on the first start.** It starts zsh and may take up to 10 s, so it belongs in `spawn_blocking`, like `scan`, `MemoryLimit::read` and `Setup::from_flags`. `Setup::estimate` is only arithmetic and can run on every change of the context
- Show numbers with `Language::estimate`. For sorting, use `Estimate::kind`
- A model can have several entries with different flags and verdicts (`Registry::entries_for`). Models without an entry use `Setup::default()`
- Start with `default_context(model)`, which is lower than 65,536 if the model allows less
- `Unknown` has several reasons: missing values, an incomplete model, a missing draft file, or an upper bound above the limit
- Errors and notices still need texts in both languages; the messages in the error types are English details. If the list cannot be opened, the models must still be shown

---
*Phase: 01-model-overview*
*Completed: 2026-12-23*
