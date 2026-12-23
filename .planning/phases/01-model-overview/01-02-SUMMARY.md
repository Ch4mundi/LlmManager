# Phase 1 Plan 2: Model Scanner Summary

**`llm_core::scan` finds all 13 models on this Mac in about 0.05 s, names what is missing in the 2 incomplete ones, and assigns each of the 61 files to exactly one model**

## Accomplishments
- GGUF header reader for versions 2 and 3 that works for any architecture and treats the file as hostile: checked arithmetic, limits for header, keys, tensors, texts and nesting
- Scan of the LM Studio folder: split GGUF models, helper files, MLX folders, unfinished downloads, missing parts, damaged files
- Ollama models read from the manifests, also while Ollama is not running
- `cargo run --release -p llm-core --example scan [-- --json]` prints the list and checks that all sizes add up
- 41 new tests in `llm-core` (now 53). Every LM Studio and Ollama scan test also compares the list with a second, independent walk of the folder

## Real Scan (2026-12-23)

| Name | Source | Format | Quantization | Size (bytes) | Context | Status |
|------|--------|--------|--------------|-------------:|--------:|--------|
| Qwen4-35B-A3B (2 files) | LM Studio | GGUF | UD-IQ3_XXS | 28,735,222,048 | 1,048,576 | ready |
| Qwen3.6-35B-A3B | LM Studio | GGUF | UD-IQ4_XS | 17,730,509,792 | 262,144 | ready |
| Ornith-1.5-35B-A3B | LM Studio | GGUF | Q3_K_S | 16,883,204,096 | 262,144 | ready |
| Qwen3.8-27B | LM Studio | GGUF | UD-IQ4_XS | 15,622,436,640 | 262,144 | ready |
| gemma-4-12B-it | LM Studio | GGUF | Q4_K_M | 7,556,500,160 | 262,144 | ready |
| Qwen3.5-9B | LM Studio | GGUF | Q4_K_M | 6,548,748,736 | 262,144 | ready |
| gemma-4-E4B-it | LM Studio | GGUF | Q4_K_M | 6,326,841,504 | 131,072 | ready |
| gemma-4-26B-A4B-it-QAT-MLX-4bit | LM Studio | MLX | 4bit | 15,641,259,285 | 262,144 | ready |
| gpt-oss-20b-MXFP4-Q8 | LM Studio | MLX | MXFP4 | 12,104,215,835 | 131,072 | ready |
| Qwen3-VL-8B-Instruct-MLX-4bit | LM Studio | MLX | 4bit | 5,776,636,403 | 262,144 | ready |
| Qwen3.8-27B-MLX-4bit | LM Studio | MLX | 4bit | 16,054,541,599 | - | incomplete: config, tokenizer missing |
| Inkling-2-Mini-MLX-4bit | LM Studio | MLX | NVFP4 | 156,553 | 1,048,576 | incomplete: weights, tokenizer missing |
| gemma4:12b | Ollama | GGUF | Q4_K_M | 7,556,509,301 | 262,144 | ready, cannot be started in v1 |

- Sizes include helper files: 4 mmproj (Ornith, Qwen3.5-9B, gemma-4-12B, gemma-4-E4B) and 1 mtp (Qwen3.8-27B)
- Models 156,536,781,952 bytes + unassigned 0 = size of both folders; `find` with `stat` gives the same number
- Compared with FINDINGS: no difference (7 GGUF, 3 MLX, 2 incomplete, 1 Ollama, 5 helper files)
- Compared with `lms ls`, every size can be explained to the byte:
  - Models with a real path have the same size. Qwen3.8-27B is 1,369,590,656 bytes larger here, because its mtp file is included
  - Models with a virtual name (`google/...`) are 73 to 180 KB larger in `lms ls`, exactly the files in their hub folder
  - Only in `lms ls`: `mtp` (a helper file here) and the embedding model that LM Studio brings along in its own folder
  - Only here: the 2 incomplete models and the Ollama model
  - Architecture and context are the same for all. LM Studio drops the "UD" of Unsloth's quantizations

## Files Created/Modified
- `crates/core/src/gguf.rs` - Header reader, quantization names, builder for small test files
- `crates/core/src/model.rs` - `Model`, `Status`, `Missing`, `Helper`, `SharedFile`
- `crates/core/src/scan.rs` - `scan(&Paths) -> Scan`, folder walk, grouping, helper rule, LM Studio keys
- `crates/core/src/mlx.rs` - config.json, tokenizer check, JSON reading with a size limit
- `crates/core/src/ollama.rs` - Manifests and blobs
- `crates/core/examples/scan.rs` - Table, `--json` and size check
- `Cargo.toml`, `Cargo.lock`, `crates/core/Cargo.toml` - `serde_json`, the only new dependency
- `.planning/ISSUES.md`, `.planning/phases/01-model-overview/FINDINGS.md`, `.planning/ROADMAP.md`

## Decisions Made
- **One file, one model:** files are moved out of the list of found files when they are assigned. What is left is reported as unassigned
- **Helper files in a repo with several models:** the models with the same name without quantization use the helper. If no name matches (`mmproj-F16.gguf`), all GGUF models of the repo may need it. It belongs to the first one in the same folder, else to the first by id; the others are in `also_used_by`. **04-03 must not delete a file with entries in `also_used_by`**; the next scan gives it to a remaining model
- **Unknown files are never claimed:** only known texts and settings are assigned next to the model files. `pytorch_model.bin` or an ONNX folder stays unassigned
- **MLX:** one folder is one model, because it has one config.json. Subfolders with their own weights are separate models
- `size_bytes` only counts files that belong to the model, so the sum is the space on disk. `total_bytes()` adds shared files. For Ollama it also includes the config and the manifest (1,453 bytes)
- The id contains the path of the first part even if that part is missing or still downloading, so it does not change later
- `lms_key` is only set for complete models and only if the name means exactly one installed model. GGUF and MLX models without a hub manifest have none; 02-02 must take their key from `lms ls --json` (by path)
- "Downloading" means that there are files of an unfinished download. Files alone do not show whether it is still running

## Deviations from Plan

### Auto-fixed Issues

**1. [Rule 2 - Missing Critical] Cut-off GGUF files are recognized**
- **Found during:** Task 1
- **Issue:** The size of the last tensor "to the end of the file" is always plausible, so half a copy of Qwen4's second file (one single tensor) would be Ready
- **Fix:** The needed size is computed from tensor type and dimensions and compared with the file
- **Verification:** Test with every possible length of a small file; computed sizes match all 7,864 tensors on this Mac

**2. [Rule 2 - Missing Critical] More reasons for incomplete and unreadable models**
- **Found during:** Task 2
- **Issue:** Missing safetensors parts, a GGUF part that was renamed, and a GGUF file without architecture would have been Ready
- **Fix:** Part numbers in safetensors names, `split.count` from the header, and an error for a missing architecture
- **Verification:** Tests; the 4 complete and incomplete MLX models with parts are judged correctly

**3. [Rule 2 - Missing Critical] Fields that the plan does not list**
- **Found during:** Task 2
- **Issue:** Safe deletion needs to know about shared files, and 01-03 needs the header values
- **Fix:** `also_used_by`, `shared` and `gguf` in the model; `unassigned`, `problems` and `total_bytes` in the scan result. Problems are unreadable files or folders and ignored links
- **Verification:** The check in every scan test compares both directions of sharing

**4. [Rule 2 - Missing Critical] Other GGUF files that are not models**
- **Found during:** Task 2
- **Issue:** LoRA adapters and importance matrices also have the ending .gguf; old projectors have no `general.type`
- **Fix:** Every type other than `model` is a helper file, and so is the architecture `clip`
- **Verification:** Test with all kinds of helper files

### Deferred Enhancements

Logged to .planning/ISSUES.md for future consideration:
- ISS-003: A cut-off safetensors file is not noticed (discovered in Task 2)
- ISS-004: Other model folders are not found (discovered in Task 2)

---

**Total deviations:** 4 auto-fixed (4 missing critical), 2 deferred
**Impact on plan:** No extra files or dependencies. All four prevent a wrong status or a wrong deletion later.

## Issues Encountered
None. Not checked: the scan time right after a restart, when macOS has no file in its cache. The first run took 60 ms, later ones 20 to 50 ms.

## Next Phase Readiness
- Ready for 01-03-PLAN.md. No blockers
- `Model.gguf` has the values for the context cache. `head_count_kv` is a list for some models (gemma-4-12B): use the largest value for an upper bound
- `per_layer_token_embd` is 11,520,258,048 bytes for Qwen4 and 2,312,110,080 for gemma-4-E4B (below the 4 GiB limit of llama.cpp)
- For weights in memory, add up `files` (and the projector if it is used), not `size_bytes`

---
*Phase: 01-model-overview*
*Completed: 2026-12-23*
