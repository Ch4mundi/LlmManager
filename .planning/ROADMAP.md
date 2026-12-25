# Roadmap: LlmManager

## Overview

First make everything on disk visible, then control it, then add new models, then compare and clean up, and
finally ship a proper app. Every phase ends with something usable.

## Phases

- [x] **Phase 1: Model overview** - Window listing all models with a 24 GB verdict; own model list imported
- [x] **Phase 2: Start and stop** - Control llama.cpp and LM Studio, live status, menu bar icon
- [ ] **Phase 3: Find and download** - Hugging Face search, memory verdict before download, robust downloads
- [ ] **Phase 4: Test and clean up** - Speed and tool-calling tests with history, safe deletion
- [ ] **Phase 5: Finish** - Installed .app, docs, v1.0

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
**Depends on**: Phase 3
**Plans**: 3 plans

Plans:
- [ ] 04-01: Test runner in Rust: short and 19K-token prompts, follow-up turn, 6 tool-calling cases, swap
- [ ] 04-02: Result history and side-by-side comparison
- [ ] 04-03: Deletion: Trash for files, `ollama rm` for Ollama (shared blobs); never a running or default model

### Phase 5: Finish
**Goal**: A finished app in the Applications folder.
**Depends on**: Phase 4
**Plans**: 2 plans

Plans:
- [ ] 05-01: Icon, .app bundle, local signing, install, single instance, optional start at login
- [ ] 05-02: Update ~/Documents/llm-serving docs, full check on this Mac, tag v1.0

## Progress

| Phase | Plans Complete | Status | Completed |
|-------|----------------|--------|-----------|
| 1. Model overview | 4/4 | Complete | 2026-12-23 |
| 2. Start and stop | 5/5 | Complete | 2026-12-24 |
| 3. Find and download | 4/4 | Built, one check open (MLX with the real LM Studio) | - |
| 4. Test and clean up | 0/3 | Not started | - |
| 5. Finish | 0/2 | Not started | - |
