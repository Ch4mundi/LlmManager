# LlmManager

**One-liner**: A small Mac app (Rust + Dioxus) to see, start, find, test and clean up all local language models.

## Problem

Local models are spread over LM Studio (139 GB) and Ollama (7 GB), and running them depends on hand-edited
zsh scripts. It is hard to see what fits into 24 GB, what is broken, and whether a new model beats the current one.

## Success Criteria

- [ ] Lists every model on disk with size, type, quantization and a 24 GB verdict, including incomplete ones
- [ ] Starts, switches and stops GGUF (llama.cpp) and MLX (LM Studio) models; shows status, free memory and swap
- [ ] Finds a model on Hugging Face and downloads it with resume and checksum check, even if links expire
- [ ] Runs the speed and tool-calling test and keeps results for comparison
- [ ] Deletes models safely and shows the space freed
- [ ] `llm-start`, `llm-stop` and `llm-status` keep working with the same model list
- [ ] Interface switches between German and English without a restart

## Constraints

- Rust, Dioxus 0.7 desktop, one window plus menu bar icon, macOS on Apple Silicon only
- The app owns the model list (`models.toml`) and generates `~/.local/bin/llm-models.zsh` from it
- Servers bind to 127.0.0.1 only; one large model loaded at a time
- hermes needs at least 64K context; Orion stays the default for hermes and opencode, the app never changes that
- No telemetry; the only outside service is Hugging Face, used without an account

## Out of Scope (v1)

- Starting Ollama models (they are listed and can be deleted)
- Chat interface, fine-tuning, model conversion
- Remote servers such as Orion, gated Hugging Face models, other operating systems
