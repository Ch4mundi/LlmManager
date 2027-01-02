# Milestones

## v1.1 (2027-01-02)

**Qwen4 also runs with Splash, ready for hermes**

- **Phases:** 6, 4 plans, 2027-01-01 to 2027-01-02
- **Tests:** 845
- **What it can do:** start, watch, switch and stop Qwen4-35B-A3B in Splash from the window or the menu bar; one large model at a time with three programs, also for the commands of the terminal; `splash hermes` to copy; test both programs and compare them
- **Measured on this Mac (M5, 24 GB):** 127 instead of 35 tokens per second, and 11 instead of 42 seconds until the first word after 19,000 tokens
- **Known limits:** only Qwen4-35B-A3B, tried with one file; the memory is tight; Splash and its draft model have to be installed by hand
- **Next:** the open issues in `ISSUES.md`

## v1.0 (2026-12-27)

**A Mac app to see, start, find, test and clean up all local language models**

- **Phases:** 1 to 5, 20 plans, 2026-12-23 to 2026-12-27
- **Tests:** 779
- **What it can do:** list the models of LM Studio and Ollama with a verdict for this Mac; start, switch and stop them from the window or the menu bar; search Hugging Face and download with resume and checksums; measure speed, tool calls and small jobs and compare the results; delete with undo; German and English; open at login
- **Known limits:** signed only for the Mac that built it, only tried on macOS 27, Ollama models cannot be started, VoiceOver was never tested
- **Next:** the open issues in `ISSUES.md`
