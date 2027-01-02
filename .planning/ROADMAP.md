# Roadmap: LlmManager

## Overview

First make everything on disk visible, then control it, then add new models, then compare and clean up, and
finally ship a proper app. Every phase ends with something usable.

## Phases

- [x] **Phase 1: Model overview** - Window listing all models with a 24 GB verdict; own model list imported
- [x] **Phase 2: Start and stop** - Control llama.cpp and LM Studio, live status, menu bar icon
- [x] **Phase 3: Find and download** - Hugging Face search, memory verdict before download, robust downloads
- [x] **Phase 4: Test and clean up** - Speed and tool-calling tests with history, safe deletion
- [x] **Phase 5: Finish** - Installed .app, docs, v1.0
- [x] **Phase 6: Splash** - Qwen4 with Splash as a third program, ready for hermes, v1.1

## Phase Details

### Phase 1: Model overview
**Goal**: Open the app and see every model, whether it fits, and what is broken. Read-only for existing files.
**Depends on**: Nothing (first phase)
**Plans**: 4 plans

Plans:
- [x] 01-01: Project setup, window shell, language switch
- [x] 01-02: Model scanner (GGUF, MLX, Ollama, incomplete downloads)
- [x] 01-03: Memory verdict and app-owned model list (import from llm-models.zsh)
- [x] 01-04: Model list and details view (ends with a visual check)

### Phase 2: Start and stop
**Goal**: Switch models from the window or menu bar; terminal commands stay in sync.
**Note**: Every plan ends with a check by the user. Real models are only loaded after the user agrees.
**Depends on**: Phase 1
**Plans**: 5 plans

Plans:
- [x] 02-01: llama.cpp control via the existing LaunchAgent (start, switch, stop, readable errors), buttons in the window
- [x] 02-02: MLX control via LM Studio (explicit context length), only one large model at a time
- [x] 02-03: Take over llm-models.zsh (backup, atomic write, detect outside edits) and edit model settings
- [x] 02-04: Live status: running model, free memory, swap, warning before loading; estimates compared with measurements
- [x] 02-05: Menu bar icon with status, quick start/stop, window hides on close, app menu in both languages

### Phase 3: Find and download
**Goal**: From search to a startable model without the terminal.
**Note**: Facts about Hugging Face are in FINDINGS.md of this phase. Models are only downloaded or loaded for tests after the user agrees; the exception is one file of at most 500 MB in 03-03, outside of the model folder.
**Depends on**: Phase 2
**Plans**: 4 plans

Plans:
- [x] 03-01: Hugging Face client: search, versions, sizes, verdict from the remote GGUF header
- [x] 03-02: Find screen: search, versions, recommendation for this Mac (ends with a check by the user)
- [x] 03-03: Download engine: resume after any break, renew expired links (403), checksums, queue, disk check
- [x] 03-04: Downloads in the window and the menu bar, new models in the list and ready to start (ends with a check by the user)

### Phase 4: Test and clean up
**Goal**: Decide with numbers which models to keep, and free the space.
**Still open**: The tests of Qwen3.6, Qwen4 and Qwen3.8 on the Tests page, and with them the decision which one stays (ISS-015, ISS-036). No code is missing for it.
**Note**: Facts about the runners, the Trash and Ollama are in FINDINGS.md of this phase. Real models are only loaded after the user agrees, and only the user chooses what is deleted.
**Depends on**: Phase 3
**Plans**: 4 plans

Plans:
- [x] 04-01: Test engine: speed with short and 19K-token prompts, follow-up turn, 10 tool cases, 3 jobs with several steps, conditions (ends with a measurement)
- [x] 04-02: Test from the window and the menu bar, results are kept (ends with a check by the user)
- [x] 04-03: Side-by-side comparison, several tests in one go (tried with three MLX models; Qwen3.6, Qwen4 and Qwen3.8 are still to be tested)
- [x] 04-04: Deletion: Trash with undo for files, final for Ollama; never a running or default model (ends with a check by the user)

### Phase 5: Finish
**Goal**: A finished app in the Applications folder.
**Note**: What works without an Apple certificate is in FINDINGS.md of this phase. The app is only for this Mac.
**Depends on**: Phase 4
**Plans**: 3 plans

Plans:
- [x] 05-01: Icon, .app bundle, local signing, install, only one copy (ends with a check by the user)
- [x] 05-02: Optional start at login, loose ends of the tests (ends with a logout and login by the user)
- [x] 05-03: Update ~/Documents/llm-serving docs, full check on this Mac, tag v1.0

### Phase 6: Splash
**Goal**: Start Qwen4 with Splash from the window or the menu bar and use it with `splash hermes`.
**Note**: Facts about Splash are in FINDINGS.md of this phase. After the measurement in 06-01, the user decides whether the phase goes on. Real models are only loaded after the user agrees. The app never calls hermes and never changes its settings.
**Depends on**: Phase 5
**Plans**: 4 plans

Plans:
- [x] 06-01: Splash entries, start, state and stop in the core (ends with a measurement and a decision)
- [x] 06-02: One large model at a time with three programs, deletion, `llm-start`, `llm-stop` and `llm-status` (ends with a check by the user)
- [x] 06-03: "Start with Splash" in the window and the menu bar, command for hermes (ends with a check by the user)
- [x] 06-04: Splash on the Tests page, comparison with llama.cpp, docs, tag v1.1 (ends with a check by the user)

## Progress

| Phase | Plans Complete | Status | Completed |
|-------|----------------|--------|-----------|
| 1. Model overview | 4/4 | Complete | 2026-12-23 |
| 2. Start and stop | 5/5 | Complete | 2026-12-24 |
| 3. Find and download | 4/4 | Complete | 2026-12-25 |
| 4. Test and clean up | 4/4 | Complete, tests of the large models open | 2026-12-27 |
| 5. Finish | 3/3 | Complete | 2026-12-27 |
| 6. Splash | 4/4 | Complete | 2027-01-02 |
