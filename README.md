# LlmManager

A small Mac app to see, start, find, test and clean up all local language models. Written in Rust with [Dioxus](https://dioxuslabs.com). In German and English.

- **Models:** every model of LM Studio and Ollama on this Mac, with its size, type and quantization, and whether it fits into the memory. Also incomplete ones
- **Start and stop:** GGUF models with llama.cpp, MLX models with LM Studio, in the window or in the menu bar. One large model at a time
- **Find:** search Hugging Face and download a version that fits. Downloads continue after a break and are checked at the end
- **Tests:** speed, tool calls and three small jobs for agents. Results are kept and can be compared
- **Delete:** into the Trash, with "Undo". Models of Ollama are deleted for good

There is no telemetry. The only outside service is Hugging Face, without an account, and only for a search or a download. All servers listen on 127.0.0.1.

## What it needs

- A Mac with Apple Silicon. `Info.plist` asks for macOS 13, but only macOS 27 was ever tried
- Rust, see `rust-toolchain.toml`
- For GGUF models: llama.cpp from Homebrew, and a script `~/.local/bin/llama-serve` with a LaunchAgent that runs it. **Both are not part of this repository.** The script reads `~/.local/bin/llm-models.zsh`, which the app writes, and starts `llama-server` on port 8080
- For MLX models: LM Studio with its command line tool `lms`

Without one of them, the app still shows and deletes models, but cannot start this kind.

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
| `~/Library/WebKit/local.llm-manager/`, `~/Library/Caches/local.llm-manager/`, `~/Library/Preferences/local.llm-manager.plist` | written by macOS for the window, nothing important |

The models stay where LM Studio and Ollama keep them.

## Remove

1. Switch off "Open at login" in the settings and quit the app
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
