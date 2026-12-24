# Phase 2 Findings: How Models Start and Stop on This Mac

Checked on 2026-12-23 by reading only; no model was loaded. Items marked **open** must be checked by the plan that needs them.

## llama.cpp through launchd
- LaunchAgent in `~/Library/LaunchAgents`, `ProgramArguments[0]` = `~/.local/bin/llama-serve`, `RunAtLoad` false, log for both streams in `~/Library/Logs/llama-serve.log` (appended, about 1 MB)
- **The label contains the user's name. Do not write it into the code:** find the plist by its `ProgramArguments` (`plutil -convert json -o - <file>`) and read `Label` and `StandardErrorPath` from it
- `launchctl list <label>` shows `"PID"` only while it runs, and `"LastExitStatus"` (wait status: exit code 1 is 256). `launchctl print` calls its own output unstable
- Start: `launchctl kickstart gui/<uid>/<label>`, after the old server was stopped (not `-k`, see below). Stop: `launchctl kill SIGTERM gui/<uid>/<label>`, after 10 s `SIGKILL`. A stop does not restart it
- **`KeepAlive.Crashed` = true, `ThrottleInterval` 10 (30 until 2026-12-24):** if llama-server crashes, for example without memory, launchd starts it again and again. Exit code 1 (file missing, unknown flag) does not restart it
- **`ThrottleInterval` also delays every normal start** (measured in 02-01): `kickstart` waits until this time has passed since the last start (measured with 30 s). With `-k` and a stopped service it waits twice as long. A waiting start happens even if `launchctl` is ended, and `launchctl stop` or `kill` do not withdraw it. So wait before calling `kickstart`
- `llama-serve` reads `llm-models.zsh` and then the key in `~/.config/llm-serve/selected` (key plus newline). It adds `-m --alias --host 127.0.0.1 --port 8080 -ngl 99 -c --parallel 1 --jinja --cache-reuse 256`, then the extra flags, so these win (ISS-005)
- llama-server 1.2.0: `/health` gives `{"status":"ok"}`, and 503 "Loading model" while loading. `/v1/models` has the alias as `id`. `/props` has `model_path`; `/slots` is on by default
- **`qwen3.8` and `qwen3.8-mtp` have the same alias.** The alias alone does not say which entry runs; use the selected key if its alias fits, else the first entry with this alias
- The log has `Binary:`, `Modell: <key> (<alias>), ctx=<n>`, `model loaded`, `listening on`, and on a stop `cleaning up before exit...`. Errors of the script start with `✗`. **Open:** texts of llama-server 1.2.0 for a missing file, a damaged file, an unknown flag, a used port and too little memory. The first four can be provoked without loading a model, on a free port

## `llm-start` does more than start
- It waits up to 5 minutes for `/health`, warns if the GPU limit is below 20480, and checks a server of another project. The app only needs the first two
- Until 2026-12-24 it also wrote the context into the hermes settings, where it ended up in the Orion setting. Removed in 02-03 (ISS-010). The app must never call hermes

## LM Studio
- Runs in the background (`--run-as-service`), server on 127.0.0.1:1234, starts with LM Studio. `lms server status --json` gives `{"running":true,"port":1234}`
- Status without starting anything: `GET /api/v1/models` has `key`, `loaded_instances`, `max_context_length`, `format`. `/api/v0/models` has `state`. `lms ps --json` gives `[]` if nothing is loaded. **Open:** the fields of a loaded instance (context, identifier)
- `lms load <key> -c <n> --identifier <id> -y`, `lms unload <identifier>`. Without `-c` the context is 8192. Without `--ttl` the model stays loaded
- **`justInTimeModelLoading` is on:** a request to port 1234 that names a model that is not loaded makes LM Studio load it, with a 1 hour limit. So a second model can appear without the app
- `lms` may start LM Studio if it is not running. Ask the port first, and call `lms` only after a click by the user
- `lms_key` for all MLX models comes from the hub manifests (01-02). GGUF models without one get it from `lms ls --json` by `path`, but they start with llama.cpp anyway

## Memory
- `sysctl` prints numbers in the language of the user (`849,50M`). Set `LC_ALL=C`
- Free memory in percent: `kern.memorystatus_level`. Pressure: `kern.memorystatus_vm_pressure_level` (1 normal, 2 warning, 4 critical). Swap: `vm.swapusage`
- Memory of a process (`footprint`, `proc_pid_rusage`): needs no admin rights, but does not include the mapped weights, so it is not what a model needs. The growth of wired memory is
- Ollama: `GET 127.0.0.1:11434/api/ps` lists loaded models; the port is closed when Ollama is not running

## Dioxus 0.7.10
- `init_tray_icon` panics on errors and does not open the menu on a left click. Use `trayicon::TrayIconBuilder` with `with_icon_as_template(true)` and `with_menu_on_left_click(true)`, plus `Config::with_tray_icon_show_window_on_click(false)`
- Menu events: `use_tray_menu_event_handler`, `use_muda_event_handler`
- `Config::with_close_behaviour(WindowCloseBehaviour::WindowHides)` hides the window. **A click on the Dock icon does not bring it back:** Dioxus ignores `tao::event::Event::Reopen`. Handle it with `use_wry_event_handler` or `with_custom_event_handler`

## HTTP client
- `reqwest` 0.13 without default features plus `json`, and `no_proxy()`, because everything here is on this Mac. Phase 3 needs the same crate for downloads. The source is already in the cargo cache

## Decisions for the whole phase
- **The app looks, it does not remember.** The state always comes from launchd and the ports, so `llm-start` and `llm-stop` in the terminal show up in the app
- The server belongs to launchd: quitting the app does not stop a model
- One large model at a time. Something the app did not start (LM Studio, Ollama, another program on port 8080) is shown, and only stopped after the user agrees
- hermes, opencode and Orion stay untouched
- Real models are only loaded in checkpoints, after the user agrees

## LM Studio, measured with real models (02-02, 2026-12-24)

- A loaded instance in `/api/v1/models`: `{"id": "llm-manager/qwen3-vl-8b", "engine": "mlx-llm", "config": {"context_length": 65536, "parallel": 4}}`. One that a request loaded also has `"remaining_ttl_seconds": 3600`
- `-c 65536` is used exactly. An identifier with a slash works in `lms load`, `lms unload` and as a model name in requests. No time limit for models loaded with `lms load`
- Ending `lms load` with SIGINT really cancels: after 1 s and after 3 s of loading, nothing appeared within 12 s, and the memory was free again
- Qwen3-VL-8B: ready in 4.3 to 6.6 s, unloaded in under 1 s
- Switching MLX and GGUF four times: 3.5 to 7.7 s each, 251 looks, never both loaded, no wait for launchd
- A request with the plain key (`qwen/qwen3-vl-8b`) is answered by the instance of the app, no second copy. If nothing is loaded, it loads the model with 8192 context for 60 minutes
- A request with the name `llm-manager/...` after unloading: HTTP 400 "No models loaded", nothing is loaded
- Not tested with the real program: a start while LM Studio is closed, a GGUF model loaded in LM Studio, real error texts for too little memory

## Memory, measured with real models (02-04, 2026-12-24)

64K context, big apps closed, on battery, one prompt of 19,000 tokens each. GB = 10^9 bytes.

| Model | Estimate | Wired grew by | Estimate is higher by | Free while loaded | Swap before and after loading | Prompt / answer, tokens per second |
|-------|---------:|--------------:|----------------------:|------------------:|------------------------------:|-----------------------------------:|
| Qwen3.5-9B | 8.3 | 7.5 (8.0 resident) | 0.8 | 50 % | 1.1 / 1.1 | 492 / 20.0 |
| Qwen3.6 | 20.0 | 18.8 | 1.2 | 5 % | 1.1 / 3.1 | 754 / 32.8 |
| Qwen4 | 19.4 | 18.2 | 1.2 | 7 % | 3.4 / 3.4 | 471 / 33.1 |

- The estimates are 6 to 10 % too high for all three, which is the safe side. The formulas stay
- The long prompt changed the memory of the server by 0.2 GB at most. So one prompt does not show the context checkpoints of ISS-015; a long conversation with several turns was not measured
- With both large models the pressure is "high" the whole time, at full speed. So "high" alone is no reason for an alarm
- After stopping, wired memory is back at 2.7 to 2.9 GB within 6 s; the swap stays for a while
- CPU use of the app with the memory status: 0.24 s in 60 s after the start of the window

## Menu bar and hidden window (02-05, 2026-12-24)

- **The page of an invisible window falls asleep** (closed, minimized, covered, locked screen), after 15 seconds to 4 minutes. Dioxus sends each drawing to the page and runs no task of the app before the page has confirmed it. So everything stands still: icon, looks, starts from the menu. `evaluate_script_with_callback` wakes the page
- All menu events arrive as `MudaMenuEvent`, so `use_tray_menu_event_handler` is never called
- `TrayIcon::set_icon` forgets that the picture is a template, `set_icon_with_as_template` does not. `set_title(None)` changes nothing, an empty text does
- Dioxus hides the window after `CloseRequested`, whatever a handler does. To keep it open, show it again at `MainEventsCleared`
- Hiding a window in full screen leaves a black screen. Leave full screen first
- Quit from the Dock, logout and shutdown only cause `LoopDestroyed` in tao 0.34.8. No question is possible there
- `performActionForItemAtIndex` clicks an item of the real menu without a mouse; a gray item sends nothing
