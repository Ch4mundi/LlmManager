# Phase 6 Plan 4: Tests, Documents and v1.1 Summary

**Both programs were tested with the same file in one go: Splash answers 2.3 to 3.7 times as fast as llama.cpp, reads a long text in a quarter of the time, and did three of three jobs instead of two. The user uses `qwen4-splash` for hermes from now on**

## Accomplishments
- Splash on the Tests page: a button on both pages, a result with "Splash 1.9.3" as its engine, a row of its own, and a comparison that names both programs. It also says if one of them always thinks first
- A crash, a restart of the engine or too little memory during a test is an error with its reason and not a slow answer
- Memory that Splash has given back is loaded again before the speed is measured, and a question of another program is noticed
- README with Splash: what it needs, its files, hermes, and how to remove it. The two documents of the user are up to date, each with a backup `.bak.20270101`
- Version 1.1.0, installed

## Checks
- fmt and clippy with `-D warnings` pass, 845 tests pass (571 core, 274 app; 14 ignored)
- The seven results stored before read the same in the old and the new version, compared with one small program on a copy. Only comparisons with gpt-oss have one more line, that it always thinks first
- **With real models, started by the user**, recorded by Claude: `qwen4` and `qwen4-splash` one after the other, 337 and 111 seconds. The numbers are in FINDINGS.md
- Afterwards no model was loaded and launchd did not know the service. `models.toml`, `llm-models.zsh`, the selection and the settings of hermes and opencode are the same as before, with Orion as the default
- The paths and ports in the documents were compared with this Mac, and the new commands that only read were tried, while Splash was stopped
- **Different from the plan:** the test ran on battery and not on mains. llama.cpp was as fast as in two earlier tests, also on battery, and Splash was faster than on mains in 06-01

## Files Created/Modified
- `crates/core/src/trial.rs`, `trial/{server,chat,speed}.rs` - Tests in Splash
- `crates/core/src/{splash,compare,results,memory,i18n}.rs`
- `crates/core/tests/support/fake_splash.rs` - `/status`, crashes, released memory, the given model name
- `crates/app/src/models/start.rs`, `tests/{mod,table,compare}.rs`, `tests_state/{queue,view}.rs`
- `README.md`, `Cargo.toml`, `Cargo.lock`, `.planning/ISSUES.md`, `.planning/phases/06-splash/FINDINGS.md`
- Outside of git: `README.md` and `BETRIEB.md` of the user

## Decisions Made
- **By the user:** `qwen4-splash` with `splash hermes` for hermes. `qwen4` stays as the other way with the same file, and Orion stays the default. No setting had to change
- The test sets temperature 0 and a seed itself, so no sampling values had to be copied from `qwen4`. For everything else, both use the same ones
- The entry can only be tested after the first start has saved it. Before, a result would belong to nothing

## Deviations from Plan

**1. [Rule 1 - Bug] A Splash that crashed during a test stayed registered with launchd**
- **Fix:** Taking a start back also removes a service whose process has already ended
- **Verification:** A test with the fake Splash

**2. [Rule 1 - Bug] A Splash from the terminal would have refused every question of a test**
- **Issue:** It does not know the alias of the app and answers 404
- **Fix:** The test uses the id of the model, which every Splash knows

**3. [Rule 1 - Bug] The entry was hard to find**
- **Found by:** The user. It was the last row on the page, did not say "Splash", and "Tested with other settings" was wrong for another program
- **Fix:** Every row without a result names its program

**4. The plan expected several tokens per piece and other fields for the speed.** Splash 1.9.3 sends one token per piece and has the same fields as llama-server, so nothing had to be counted in another way

---

**Total deviations:** 3 auto-fixed, 1 wrong assumption, 3 logged (ISS-047, ISS-048, ISS-049)
**Impact on plan:** None

## Next Phase Readiness
Phase 6 and v1.1 are complete. The open issues are in `ISSUES.md`

---
*Phase: 06-splash*
*Completed: 2027-01-02*
