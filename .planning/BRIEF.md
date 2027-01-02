# LlmManager

**One-liner**: A small Mac app (Rust + Dioxus) to see, start, find, test and clean up all local language models.

## Problem

Local models are spread over LM Studio (139 GB) and Ollama (7 GB), and running them depends on hand-edited
zsh scripts. It is hard to see what fits into 24 GB, what is broken, and whether a new model beats the current one.

## Success Criteria

- [x] Lists every model on disk with size, type, quantization and a 24 GB verdict, including incomplete ones (01-04, checked by the user)
- [x] Starts, switches and stops GGUF (llama.cpp) and MLX (LM Studio) models; shows status, free memory and swap (02-01, 02-02 and 02-05 with real models)
- [x] Finds a model on Hugging Face and downloads it with resume and checksum check, even if links expire (03-03 with a link that had really expired, 03-04 with two models by the user)
- [x] Runs the speed and tool-calling test and keeps results for comparison (04-02 and 04-03, four models by the user). Qwen3.6, Qwen4 and Qwen3.8 were not tested with it yet
- [x] Deletes models safely and shows the space freed (04-04 and 05-02, deleted and brought back by the user). Nobody has deleted a real model of Ollama with it yet
- [x] `llm-start`, `llm-stop` and `llm-status` keep working with the same model list (02-03; `llm-start -l` and `llm-status` again on 2026-12-27)
- [x] Interface switches between German and English without a restart (a test for every screen, and the user)

### v1.1: Splash

- [x] Starts and stops Qwen4 with Splash from the window and the menu bar, never next to another large model (06-02 and 06-03)
- [x] hermes finishes a task with several tool calls on it, with `splash hermes` and 64K context (06-03, six requests by the user, up to 43,183 tokens)
- [x] The Tests page compares Qwen4 in llama.cpp and in Splash (06-04, by the user)

## Constraints

- Rust, Dioxus 0.7 desktop, one window plus menu bar icon, macOS on Apple Silicon only
- The app owns the model list (`models.toml`) and generates `~/.local/bin/llm-models.zsh` from it
- Servers bind to 127.0.0.1 only; one large model loaded at a time
- hermes needs at least 64K context; Orion stays the default for hermes and opencode, the app never changes that
- No telemetry; the only outside service is Hugging Face, used without an account
- Splash only gets model files that are already on this Mac, and never downloads anything for the app

## Out of Scope (v1)

- Starting Ollama models (they are listed and can be deleted)
- Chat interface, fine-tuning, model conversion
- Remote servers such as Orion, gated Hugging Face models, other operating systems

## Out of Scope (v1.1)

- Other models than Qwen4-35B-A3B in Splash, MLX models in Splash
- Installing Splash, or starting it with `llm-start`
