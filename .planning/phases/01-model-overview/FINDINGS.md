# Findings: this Mac and its model files (checked 2026-12-23)

Facts read from the machine. Re-check anything marked (snapshot) before relying on it.

## Machine and tools
- MacBook Air M5, 24 GB, macOS 27.2; Rust 1.100; Command Line Tools only (no Xcode)
- Dioxus: library 0.7.10 stable. The CLI must have the same version: dx 0.7.12 reports 0.7.10 as incompatible, so dx 0.7.10 is installed
  (prebuilt `dx-aarch64-apple-darwin.tar.gz` + `.sha256` on GitHub release v0.7.10). 0.8 is alpha: do not use
- dx sends usage data unless `DX_TELEMETRY_ENABLED=false` is set
- Cargo 1.100 warns about unused dependencies, also in `[workspace.dependencies]`: add each one when it is first used
- Dioxus 0.7.10 desktop has `trayicon::init_tray_icon(menu, icon)`, `WindowCloseBehaviour::WindowHides`,
  `Config::with_tray_icon_show_window_on_click`; official example: `examples/08-apis/multiwindow_with_tray_icon.rs`

## Existing setup
- Scripts in `~/.local/bin`: `llm-start`, `llm-stop`, `llm-status`, `llama-serve`, model list `llm-models.zsh`
- List format: zsh arrays `LLM_GGUF, LLM_ALIAS, LLM_CTX, LLM_EXTRA, LLM_DESC` (by key), `LLM_ORDER`, `LLM_DEFAULT_KEY=qwen3.6`,
  `LLM_STATE_FILE=~/.config/llm-serve/selected`. Values use `$HOME` and helper variables. Comments hold useful notes
- Keys (snapshot): qwen3.5, qwen3.6, qwen4, qwen3.8, qwen3.8-mtp
- `llama-serve` splits LLM_EXTRA on spaces, so paths with spaces cannot work there
- LaunchAgent `com.chamundi.llama-serve` runs `llama-serve` on 127.0.0.1:8080, log `~/Library/Logs/llama-serve.log`
- `launchctl kickstart` can return 0 although nothing starts: only `/health` proves success
- launchd cannot open log files in ~/Documents (TCC): keep logs in ~/Library/Logs
- LM Studio: `~/.lmstudio/bin/lms`, server on port 1234, `lms ls|ps|server status --json`, `lms load <key> -c N`. Default context is only 8192

## Model files
- Folder layout `~/.lmstudio/models/<publisher>/<repo>/...`, sometimes one level deeper (`MTP/`)
- GGUF v3 headers are 11 to 16 MB because of tokenizer arrays: skip arrays, never load them
- Useful keys: `general.architecture|type|name|size_label|file_type`, `split.count`, and `<arch>.` + `block_count`, `context_length`,
  `full_attention_interval`, `attention.head_count_kv|key_length|value_length`, `expert_count`
- Qwen4 (arch `qwen4exp`) is 2 files; file 2 (11.52 GB) is the lookup table `per_layer_token_embd`, which llama.cpp reads from SSD when > 4 GiB
- Helper files are not models: `mmproj*` (general.type = mmproj), `mtp-*` (claims general.type = model but has 18 tensors for 65 blocks), `dflash*`, `dspark*`
- LM Studio names some models virtually (`google/gemma-4-26b-a4b-qat`). Map to folders through
  `~/.lmstudio/hub/models/<owner>/<name>/manifest.json` -> `dependencies[].sources[]` (`user`, `repo`)
- `lms ls` sizes: files plus mmproj; for virtual names also the files in the hub folder (README, thumbnail, up to 180 KB)
- `lms ls` lists `mtp-Qwen3.8-27B` as a model of its own, and an embedding model that LM Studio brings along
  (`~/.lmstudio/.internal/bundled-models`). It does not list incomplete models
- Do not judge MLX completeness by `model.safetensors.index.json`: Qwen3-VL-8B's index names 4 parts, 2 are there, and LM Studio lists it
- Ollama: manifests under `~/.ollama/models/manifests/registry.ollama.ai/library/<name>/<tag>`, data in `blobs/sha256-*`, shared between models

## Expected scan result (snapshot)
- GGUF, 7 models: Qwen4-35B-A3B (28,735,222,048 bytes, 2 files), Qwen3.6-35B-A3B, Qwen3.8-27B, Qwen3.5-9B, gemma-4-12B, gemma-4-E4B, Ornith-1.5-35B-A3B
- Helper files, 5: mmproj for Ornith, Qwen3.5-9B, gemma-4-12B, gemma-4-E4B; mtp for Qwen3.8-27B
- MLX, 3 usable: gpt-oss-20b, gemma-4-26B-A4B-QAT, Qwen3-VL-8B
- Incomplete, 0: the user had Qwen3.8-27B-MLX-4bit (weights only) and Inkling-2-Mini-MLX-4bit (config only) moved to the Trash after 01-02 on 2026-12-23. Earlier scan results still name them
- Ollama, 1: gemma4:12b
- Confirmed by the scanner in 01-02 without differences. LM Studio: 148,980,272,651 bytes in 55 files (the "139 GB" in the brief are GiB),
  Ollama: 7,556,509,301 bytes in 6 files, nothing unassigned

## Memory
- GPU limit: `sysctl -n iogpu.wired_limit_mb` = 20480 (raised by a LaunchDaemon). 0 means macOS default, about two thirds of RAM on a 24 GB Mac
- Measured with 64K context and big apps closed: Qwen4 and Qwen3.6 (about 19 GB) run, with 5-12 % memory left free
- Gemma 4 headers name the layers with a sliding window (`attention.sliding_window_pattern`) and their own `key_length_swa`; config.json has `layer_types`
- `mtp-Qwen3.8-27B` claims 65 blocks but contains only block 64, which uses full attention
- llama-server flags that change the need: `--cache-type-k|v` (also `...-draft`), `-md`, `--mmproj`, `--swa-full`, `--ubatch-size`, `--lazy-mode`
