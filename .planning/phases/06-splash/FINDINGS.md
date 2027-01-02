# Phase 6 Findings: Splash as a Third Program

Checked on 2027-01-01 with Splash 1.9.3 (Homebrew, `incoai/tap/splash`), by reading its installed source, its help and its documents. No model was loaded for it. Items marked **open** must be checked by the plan that needs them.

## Why Splash, and why as its own program
- Splash is a server by Inco AI for Apple Silicon (M3 or newer, macOS 26.4 or newer). It drafts several tokens at once with a small second model (DFlash 2) and keeps experts that do not fit on the SSD
- **The Splash engine inside LM Studio is no way around this phase:** it only supports Qwen3.6-35B-A3B and Qwen3.8-27B and asks for 36 GB of memory (blog of LM Studio, 2026-09-18)
- The documents report Qwen4 `UD-Q4_K_M` with 57 to 72 tokens per second on a 24 GB **M6**. **There are no numbers for an M5 with 24 GB, and none for `UD-IQ3_XXS`.** llama.cpp reached 33.1 on this Mac (02-04)
- For 24 GB, the list in `install/suggested-models.tsv` suggests `UD-Q4_K_M` (37 GB to download), for 16 GB `UD-Q2_K_XL`. `UD-IQ3_XXS` is not in it, but it runs, see below

## What is already there
- The user ran Splash by hand on 2027-01-01, on ports 8001 and 8000, with `UD-IQ3_XXS` from the folder of LM Studio. Both runs got to `ready`. With which flags is not known
- The draft `incoai/Qwen4-35B-A3B-DFlash2` (790 MB) is in `~/.cache/huggingface/hub`
- `~/.hermes/profiles/splash` exists: `http://127.0.0.1:8000/v1`, context 65536, at most 16384 tokens per answer, no pictures. The default profile still uses Orion

## Start
- `splash serve --model <owner/repo[:variant]> --model-dir <file> --port 8000 --max-context 65536`. With `--model-dir`, `--model` is only the name in the API, and Splash does not ask Hugging Face
- `--model-dir` takes one part of a split GGUF file and finds the others next to it
- Without `--draft-model`, the draft comes from the cache of Hugging Face. **If it is missing, the start fails; nothing is downloaded**
- `--served-model-name <alias>` adds a second name. `/v1/models` still names the one from `--model` first, and `splash hermes` takes the first one
- Splash makes symbolic links to the model files in its own folder and copies nothing. So a deletion in the app really frees the space. The first start reads each file once for its checksum
- The first start after an update can take up to three minutes, because macOS compiles the GPU programs. So a fixed time limit for a start is wrong; the phases below say whether it goes on
- The launcher replaces itself with the server (`execve`), so **the process id of launchd is the one of the server**

## State
- `~/Library/Application Support/Splash/runtime/serve-<port>.json`: `{"pid":…,"phase":…}` with `starting`, `loading`, `warming` (plus `warmup.steps_done` and `steps`), `ready`, `recovering`, `failed` (plus `failure.kind` and `message`)
- **This file stays after the end.** Both files of 2027-01-01 say `ready`, and both processes are gone. It only counts while somebody holds the lock `serve-<port>.lock`
- `serve-<port>.lock` has `pid`, `model`, `port` and `host`. Splash itself finds out whether it is held with a shared `flock` that does not wait. The folder does not move with `SPLASH_DATA_DIR`
- Kinds of a failure: `configuration`, `model`, `device`, `internal`, `port`, `upgrade`, `install`, `stopped`. For too little memory there are also `bound`, `required_bytes`, `budget_bytes` and `plan_context_tokens`
- `GET /ready`: 200 or 503. `GET /health`: 200 also while nothing can be answered yet. `GET /v1/models`: `owned_by` is `splash`, plus `context_length`. `GET /status`: everything else, for example `memory_actual.current_bytes`, `memory_governor.limit_bytes`, `streamed_experts`, `disk.written_last_day_bytes`
- Exit codes: 0 stopped, 1 start failed, 2 wrong argument, 69 engine failed for good, 130 and 143 stopped before the server ran

## End
- SIGTERM: running requests get 5 s, then the engine ends. The documents say to wait 30 s before killing it
- Splash restarts its engine itself and gives up after six failures in a row. So launchd needs no `KeepAlive`

## launchd, tried with a harmless `sleep` and removed again
- `launchctl bootstrap gui/<uid> <file>` takes a plist from **any folder**. With `RunAtLoad`, this is the start. Outside of `~/Library/LaunchAgents`, nothing of it comes back after a login
- A second `bootstrap` with the same label fails with code 5. Call `bootout` first
- After SIGTERM, `launchctl list <label>` keeps `LastExitStatus` until `bootout`. Afterwards the code is 113
- `bootout` returns at once, also if the process is still ending. So wait until the lock of Splash is free. `ExitTimeOut` decides when launchd kills it

## Memory
- By default, Splash takes what the GPU limit allows, minus a margin, and leaves a tenth of the memory free. Experts get what 64K of context leaves over, the rest of them is read from the SSD. **So the formulas of `memory.rs` do not fit:** too little memory makes Splash slower, not impossible
- The N-gram table (11.5 GB) stays on the SSD, as with llama.cpp
- **After 10 minutes without a request, Splash frees the memory and keeps running** (`--idle-release`). The next request loads the model again; if the memory is not free within 30 s, it fails with `resource_timeout`. **Open:** the field of `/status` for it (`weights.released` in the source), and how long the loading takes
- If memory is short, old prompts go to the SSD: at most a quarter of the free space and 32 GB. `--max-cache-disk-writes` limits what is written per day

## hermes
- `splash hermes` needs a server that is ready. It only writes the section `model` in the profile `splash` (`splash-<port>` for another port than 8000) and starts hermes with it. Comments in this one `config.yaml` get lost. The default profile is not touched
- **So the app shows the command and never calls hermes itself**, as decided in phase 2

## Places in the code that a third program can slip through
The compiler only complains about a `match` without the new case. These ask with `matches!` or `if let` and would silently be wrong:
- `zsh_sync.rs`: `is_kept` and the default both mean "LM Studio". **A Splash entry would vanish from `models.toml` as soon as somebody edits `llm-models.zsh`**
- `removal/plan.rs`: whether a model is in use
- `app/src/server.rs`, `server/view.rs`, `server/question.rs`, `models/start.rs`, `models/state.rs`, `models/connection.rs`, `downloads/view.rs`, `menu_bar.rs`
- `Status::occupants(is_lm_studio: bool)`: two programs fit into a `bool`, three do not

LlmManager 1.0.0 cannot read a list with `runner = "splash"`. It reports an error and leaves the file alone.

## Decisions for the whole phase
- Port 8000, so that the profile of hermes fits. Only 127.0.0.1
- Splash belongs to launchd under the label `local.llm-manager.splash`, and quitting the app does not stop it. The plist is in the folder of the app
- One large model at a time, now with three programs. A Splash that the user started in the terminal is only stopped after a yes
- `qwen4` with llama.cpp stays in the list, next to the new entry
- Splash entries do not go into `llm-models.zsh`. `llm-start`, `llm-stop` and `llm-status` get to know the running Splash (agreed on 2027-01-01)
- Only Qwen4-35B-A3B (`general.architecture` = `qwen4exp`) in this phase
- Real models are only loaded after the user agrees

## Measured with Qwen4 `UD-IQ3_XXS` (06-01, 2027-01-01)

MacBook Air M5, 24 GB, on power, 64K context, the model test of the app (questions version 1). llama.cpp: the two stored results for the same file. GB = 10^9 bytes. Two values are two runs.

| | llama.cpp | Splash 1.9.3 |
|---|---:|---:|
| Short text, 2,546 tokens: prompt, tokens per second | 586 / 592 | 1,719 / 1,753 |
| Short text: answer, tokens per second | 34.4 / 34.6 | 112 / 117 |
| Long text, 19,107 tokens: seconds until the first token | 42.2 / 42.1 | 10.6 / 10.6 |
| Long text: answer, tokens per second | 33.2 / 33.5 | 83.9 / 75.1 |
| Next question to the long text: answer, tokens per second | 33.3 / 33.5 | 84.5 / 91.8 |
| Tool cases passed | 10 of 10 | 10 of 10 |
| Jobs done | 2 of 3, both times | 3 of 3, both times |
| Whole test, seconds | 336 / 336 | 112 / 109 |

- The first start took 19 s. Wired memory went from 3.2 to 21.3 GB, and 6 s after the stop it was back at 3.1 GB. Nothing was left in launchd
- 9,615 of 10,240 experts (94 %) are in memory. Only 0.1 to 0.4 GB were free the whole time. Swap went from 1.0 to 1.3 GB while loading and did not grow during the tests
- Both tests together wrote 1.5 GB to the SSD (old prompts) and read 33 GB of weights
- llama.cpp failed `close_tickets` because it was cut off after 4,000 tokens. One job is too little to call Splash the better one
- Splash itself says that answers can differ from run to run, also with temperature 0
- **`UD-Q4_K_M` was downloaded, never loaded and deleted again**: the user decided against it, because the memory is already this tight. Its first file has 23.7 GB instead of 17.2, more than the GPU limit, so many more experts would come from the SSD
- Later starts took 4 to 6 s (06-02), probably because the files were still in the memory of macOS
- **Open:** `--idle-release`, a lower `--max-memory`, a long conversation near 64K

## Three programs (06-02, 2027-01-01)
- **Every running Splash keeps a shared lock on `model.json` in the folder of its model** (`~/Library/Application Support/Splash/models/.resolved/<hash>/`), which names all files with their paths. Seen with the real one. So the files in use are known, whatever name somebody has given the model
- The process that launchd starts is the web server; the model is in its child `engine/splash serve-native`
- Splash does not log `/ready`, `/v1/models` and `/status`
- SIGTERM ended a Splash that was started by hand and had nothing to do in less than a second

## Splash in the window (06-03, 2027-01-01)
- **Memory rule**, from the plan of Splash itself (`memory_plan` in `/status`, 06-01): it stays 1 GiB below the GPU limit, or below `--max-memory`. From that go 1.84 GB working space and the cache of two full contexts (`int8`, 53.9 % of 16 bits). The rest is for the weights with the draft model; what has no room is read from the SSD
- For `UD-IQ3_XXS` this gives 16.85 GB of weights in memory, as in the plan of Splash, and 0.77 GB on the SSD (really 0.88 GB). Need "at most 20.4 GB"; 18.0 to 18.3 GB were measured. **The constants come from this one file and this Mac**, so this is no independent check, and other files of Qwen4 can be off
- A number is only shown for `qwen4exp`, if at most a third of the weights comes from the SSD and no flag changes the plan in an unknown way. Otherwise: "unknown"
- `/status` is the only place that says whether the memory is free (`weights.released`). It is long, so only the window asks for it, not every step of a start
- **The app does not keep Splash awake.** With the window of the app open and `/status` asked at every look, Splash freed its memory exactly 600 s after the last question: wired memory 21.1 to 3.0 GB. 38 minutes later the next question brought the weights back in 1.0 s, first token after 2.5 s, with 25,408 of 25,437 tokens still in the cache
- hermes with real work, 6 requests, up to 43,183 tokens: 62 to 81 tokens per second, first token after 0.3 to 7.4 s, no error in the log
- At most 21.5 GB wired and 0.1 GB free. Swap went from 1.0 to at most 2.5 GB, and macOS reported raised pressure in 54 of 1,648 looks (3 %). It fits, but it stays tight
- The start from the button took 4 s, the second one from the menu bar 3 s
- `splash hermes` uses the profile `splash`. hermes itself added a section `telemetry` there, with `enabled: false` and `send: false`. The app has nothing to do with it

## Splash on the Tests page (06-04, 2027-01-01)
- **The plan was wrong about the tokens.** Splash 1.9.3 sends one piece per token and has `timings` like llama-server. The clock of the app and the numbers of Splash agree within 0.1 % (111.485 and 111.487 tokens/s)
- **A crash can look like a slow answer:** Splash repeats a question once by itself after its engine has crashed. Only `transport.restarts` in `/status` tells it, so the test compares it and stops with a reason
- `requests.submitted` in `/status` counts each question once. So the test notices if another program asks something at the same time
- Splash works on up to 4 questions at once; llama-server with `--parallel 1` lets them wait
- **Thinking is the same in both:** the template of Qwen4 refuses `reasoning_effort: none`, and Splash then renders it without, which is what llama.cpp does with `enable_thinking: false`
- **Sampling is the same in both:** the test itself sends temperature 0 and a seed. For everything else, Splash uses temperature 1.0, top_p 0.95 and top_k 20 for Qwen4, as in the entry `qwen4`
- Too little memory has codes of its own: `capacity_exhausted`, `resource_timeout` (503) and `context_length_exceeded` (400)
- Splash refuses an unknown model name with 404. One from the terminal does not know the alias of the app, so the test uses the id of the model

### Both programs in one go (2027-01-02, by the user with version 1.1.0)
| | llama.cpp | Splash 1.9.3 |
|---|---|---|
| Answer, short text | 34.6 tokens/s | 126.9 tokens/s |
| First word after 19,107 tokens | 42.0 s | 10.6 s |
| Answer after the long text | 33.5 tokens/s | 75.7 tokens/s |
| First word of the next question | 0.29 s | 0.12 s |
| Tool calls | 10 of 10 | 10 of 10 |
| Jobs | 2 of 3 | 3 of 3 |
| The two jobs that both did | 53.0 s | 14.0 s |
| Whole test | 337 s | 111 s |
| Wired memory of the Mac, at most | 21.7 GB | 21.2 GB |
| Swap | 2.1 GB, at most 3.2 GB | level at 2.1 GB |
| Looks with raised memory pressure | 137 of 166 | 0 of 56 |

- The same file, 64K context, one after the other, **on battery** and not on mains as planned. Nothing points to an effect: llama.cpp was as fast as in the two tests before (also on battery), and Splash was faster than on mains in 06-01 (111.5 and 116.5)
- llama.cpp was cut off in `close_tickets` after 4,000 tokens, as in the two tests before. With a fixed seed it repeats itself, so this is one observation and not three. Splash passed it three out of three times
- `had_other_request` was `false` for Splash, so counting the questions works with the real one
- Splash was quiet here, but not with hermes and 43,183 tokens (06-03): then there was raised pressure in 3 % of the looks
- Afterwards no model was loaded, launchd did not know the service, and `models.toml`, `llm-models.zsh`, the selection and the settings of hermes and opencode were unchanged
- The user did not find `qwen4-splash` on the page: it was the last row below the table and did not say "Splash". Now every row without a result names its program
