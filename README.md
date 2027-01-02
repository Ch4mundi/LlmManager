# LlmManager

A small Mac app to see, start, find, test and clean up all local language models. Written in Rust with [Dioxus](https://dioxuslabs.com). In German and English.

- **Models:** every model of LM Studio and Ollama on this Mac, with its size, type and quantization, and whether it fits into the memory. Also incomplete ones
- **Start and stop:** GGUF models with llama.cpp, MLX models with LM Studio, and Qwen4-35B-A3B also with [Splash](https://github.com/incoai/splash), in the window or in the menu bar. One large model at a time
- **Free memory:** a list of the open programs with their sizes, to close the ones that are not needed right now. Nothing is closed without a yes, and nothing is forced: an app can still ask whether to save something
- **Find:** search Hugging Face and download a version that fits. Downloads continue after a break and are checked at the end
- **Tests:** speed, tool calls and three small jobs for agents. Results are kept and can be compared
- **Delete:** into the Trash, with "Undo". Models of Ollama are deleted for good

There is no telemetry. The only outside service is Hugging Face, without an account, and only for a search or a download. All servers listen on 127.0.0.1.

## What it needs

- A Mac with Apple Silicon. `Info.plist` asks for macOS 13, but only macOS 27 was ever tried
- Rust, see `rust-toolchain.toml`
- For GGUF models: llama.cpp from Homebrew, and a script `~/.local/bin/llama-serve` with a LaunchAgent that runs it. **Both are not part of this repository.** The script reads `~/.local/bin/llm-models.zsh`, which the app writes, and starts `llama-server` on port 8080
- For MLX models: LM Studio with its command line tool `lms`
- For Qwen4-35B-A3B in Splash, which is optional: an M3 or newer, macOS 26.4 or newer, Splash, and its draft model (0.8 GB) in the cache of Hugging Face. The app only says what is missing and never installs it:

  ```sh
  brew install incoai/tap/splash
  brew install hf && hf download incoai/Qwen4-35B-A3B-DFlash2
  ```

Without one of them, the app still shows and deletes models, but cannot start this kind.

## Qwen4 in Splash

Splash is another server for the same GGUF file. The first start from the app adds an entry of its own to the model list, with 64K context, next to the one for llama.cpp. It listens on `http://127.0.0.1:8000/v1` and goes on running when the app is closed. After ten minutes without a question it gives its memory back, and loads the model again with the next one.

For [hermes](https://hermes-agent.nousresearch.com), run `splash hermes` in the terminal while the model is running. It uses a profile of its own, so the normal settings of hermes stay. The app shows this command, but never calls it. hermes needs at least 64K context.

Only Qwen4-35B-A3B was tried, with one file (`UD-IQ3_XXS`) on one Mac (M5, 24 GB). How much memory it needs is a calculation from that.

## Build and install

```sh
cargo fetch --locked   # once, needs the internet
scripts/bundle.sh      # builds dist.noindex/LlmManager.app, without the internet
scripts/install.sh     # puts it into /Applications, or into the folder given as an argument
```

To update, quit the app and run both scripts again. The app is signed without a certificate, so it is meant for the Mac that has built it.

During development, `cargo run` opens the app from the terminal. There is only one copy at a time for each user, also together with the installed app.

## Where it keeps its files

| Path | What |
|---|---|
| `~/Library/Application Support/LlmManager/` | model list (`models.toml`), settings, test results |
| `~/.local/bin/llm-models.zsh` | the model list for commands of the terminal, written by the app |
| `~/.config/llm-serve/selected` | the model that `llama-serve` starts |
| `~/Library/LaunchAgents/local.llm-manager.plist` | only if "Open at login" is switched on |
| `~/Library/Application Support/LlmManager/splash.plist` | how launchd starts Splash, only after the first start in it. Nothing starts by itself after a login |
| `~/Library/Logs/LlmManager/splash.log` | what Splash says |
| `~/Library/WebKit/local.llm-manager/`, `~/Library/Caches/local.llm-manager/`, `~/Library/Preferences/local.llm-manager.plist` | written by macOS for the window, nothing important |

The models stay where LM Studio and Ollama keep them. Splash has a folder of its own, `~/Library/Application Support/Splash/`, which the app only reads.

Version 1.0 cannot read a model list with an entry for Splash. The list from before the first one stays in `models.toml.before-splash`.

## Remove

1. Stop the model, switch off "Open at login" in the settings and quit the app
2. Move `LlmManager.app` into the Trash
3. If the model list and the test results are not needed any more, delete the folders above. `llm-models.zsh` has to stay as long as `llama-serve` is used

## Tests

```sh
cargo fmt --all --check
cargo clippy --workspace --all-targets -- -D warnings
cargo test --workspace
```

They use simulated servers and folders of their own. They never load a model and never touch the files above. Tests that need more than that are marked as ignored.

`crates/core` has all the logic, `crates/app` the window and the menu bar. The plans and decisions behind it are in `.planning`.

## License

Copyright 2026 Ch4mundi. Licensed under the [Apache License, Version 2.0](LICENSE). The libraries in the program have their own licenses, see `Cargo.lock`.
