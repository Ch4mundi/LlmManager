# Project Issues Log

Enhancements discovered during execution. Not critical - address in future phases.

## Open Enhancements

### ISS-004: Other model folders are not found
- **Discovered:** Phase 1 Plan 2 Task 2 (2026-12-23)
- **Type:** UX
- **Description:** LM Studio can keep models elsewhere (`downloadsFolder` in its settings.json), Ollama too (`OLLAMA_MODELS`). `Paths` only knows the default folders, which this Mac uses
- **Impact:** Low (works correctly, this would enhance)
- **Effort:** Quick
- **Suggested phase:** Future

### ISS-009: VoiceOver was never tested
- **Discovered:** Phase 1 Plan 4 Task 3 (2026-12-23)
- **Type:** Testing
- **Description:** Roles and labels are set and covered by render tests, but nobody has listened to the app with VoiceOver
- **Impact:** Low (works correctly, this would enhance)
- **Effort:** Quick
- **Suggested phase:** 5 (05-03)
- **Since 05-03:** ten steps for it are in `phases/05-finish/VOICEOVER.md`. Stays open until somebody has listened

### ISS-011: Once, the window did not appear after the start
- **Discovered:** Phase 2 Plan 1 Task 2 (2026-12-23)
- **Type:** Robustness
- **Description:** In 1 of 9 starts from the terminal, the app ran without a window and without a log line until it was ended after 14 seconds. According to the system log, WebKit had received the page but did not run the script of Dioxus, and Dioxus shows the window only after that. No code of the app itself runs before this point. Five more starts in the same way were fine. The cause is not known, and nobody has checked whether earlier versions had it too. Watch for it; if it comes back, the app could load the page again if nothing is drawn after a few seconds
- **Impact:** Unknown, probably rare. Quitting and starting again helps
- **Effort:** Medium
- **Suggested phase:** 5 (05-02, together with the start without a window, or as soon as it happens again)
- **Since 05-02:** it did not come back in more than 30 starts, and the cause is still unknown. As a precaution, a timer of macOS wakes the page four times per second until its first drawing. Stays open to watch

### ISS-015: Context checkpoints may be missing in the estimate
- **Discovered:** Phase 2 Plan 4 Task 1 (2026-12-24)
- **Type:** Accuracy
- **Description:** The only sizes in the log of llama-server are two saved prompts of Qwen4: 681.9 MiB at 12,400 tokens and 1071.4 MiB at 18,007 tokens. The formula for the cache explains 242.2 and 351.7 MiB of them. The rest fits 11 and 18 blocks of about 40 MiB, which could be context checkpoints (`--ctx-checkpoints`, by default up to 32). This is a guess from two lines, not a measurement. If it is right, up to about 1.3 GB can be missing in the estimate for Qwen4 after long prompts. Compare with a long prompt (`measure prompt`)
- **Impact:** Unknown until it is measured
- **Effort:** Quick
- **Measured in 02-04:** one prompt of 19,000 tokens changed the memory of the server by 0.2 GB only. Not measured: a long conversation with many turns, for example through opencode
- **Suggested phase:** 4 (speed and tool test)
- **Since 04-03:** still open. It needs a conversation of ten turns with Qwen4, and Qwen4 has not been loaded since
- **After v1.0:** needs the yes of the user, power and about half an hour

### ISS-017: Critical memory is easy to miss with a hidden window
- **Discovered:** Phase 2 Plan 5 Task 1 (2026-12-24)
- **Type:** UX
- **Description:** With a hidden window, only the "!" next to the icon and its menu say that the memory is almost full. A notification of macOS would be seen, but needs a signed bundle
- **Impact:** Low (works correctly, this would enhance)
- **Effort:** Medium
- **Suggested phase:** Future. macOS asks for the permission, and without a certificate perhaps again after every new version

### ISS-019: The proxy in the settings of macOS is not used
- **Discovered:** Phase 3 Plan 1 Task 1 (2026-12-24)
- **Type:** Robustness
- **Description:** The client for Hugging Face only follows the proxy variables of the terminal. An app that is started from the Dock does not get them, so behind a proxy it would be offline. reqwest has the feature `system-proxy` for it, which needs one more crate. This Mac has no proxy
- **Impact:** Low (none on this Mac)
- **Effort:** Quick
- **Suggested phase:** Future

### ISS-022: Some versions of unusual repositories are not offered
- **Discovered:** Phase 3 Plan 1 Task 1 (2026-12-24)
- **Type:** UX
- **Description:** Left out without a word are versions that share their last part under another name (ISTA-DASLab/Qwen4-35B-A3B-GSQ-RCO-GGUF: 8 versions, only the two shared tables are listed), and files whose name is there again: the one closest to the main folder counts, and none if several are equally close, because all would get the same path on this Mac. The Find screen could at least say that there are more files
- **Impact:** Low. Of 45 popular GGUF repositories, 2 have versions with a shared part, and 2 have files with the same name in a deeper folder. Several equally close ones were not seen
- **Effort:** Medium
- **Suggested phase:** Future

### ISS-023: rustls marks its connection to ring as deprecated
- **Discovered:** Phase 3 Plan 1 Task 1 (2026-12-24)
- **Type:** Maintenance
- **Description:** Since 0.23.48, because ring has no protection against future quantum computers. It works, and only public data is loaded. A later version of rustls can remove it, then `http::client()` needs another provider; aws-lc is the usual one, with C code and a larger program
- **Impact:** Low today
- **Effort:** Quick
- **Suggested phase:** 5 (05-03, look at it again)
- **Looked at again in 05-03:** 0.23.49 is still the newest finished version, and it works. 0.24 is in development. Look again when it is there

### ISS-025: A finished check is forgotten
- **Discovered:** Phase 3 Plan 2 Task 2 (2026-12-24)
- **Type:** UX
- **Description:** Whoever compares two models and goes back to the first one waits for its check again, and the same 11 to 16 MB are loaded once more. The results could be kept until the app ends, under the name and the fixed state (`sha`) of the model
- **Impact:** Low (5 to 15 s each time)
- **Effort:** Quick
- **Suggested phase:** Future

### ISS-029: With an empty model list, the first downloaded model becomes the default of the terminal commands
- **Discovered:** Phase 3 Plan 4 Task 2 (2026-12-25)
- **Type:** UX
- **Description:** The app never makes a downloaded model its default. But `llm-models.zsh` needs a default, and if the app has none, the export takes the first entry for llama.cpp. On a Mac without any entry, that is the first downloaded model: Return selects it in the menu of `llm-start`, and `llama-serve` starts it if nobody has chosen a model yet. Somebody has to start the server for it. This Mac has six entries and a default
- **Impact:** Low (none on this Mac)
- **Effort:** Quick
- **Suggested phase:** Future

### ISS-030: Speeds differ without a visible reason
- **Discovered:** Phase 4 Plan 1, measurement (2026-12-25)
- **Type:** Accuracy
- **Description:** Two of three test runs in one evening were slower than earlier ones: reading by 8 to 19 %, answers after the long text by 25 to 34 %. For Qwen3.5 the result named only the battery, for Qwen3-VL-8B also more swap. Ruled out for Qwen3.5: heat that macOS reports, load on the processor just before, a fresh start of the server. Not looked at: how busy other programs and the GPU were, the charge of the battery, a test on power
- **Impact:** Medium (a comparison of two single runs can name the wrong model as faster)
- **Effort:** Medium
- **Suggested phase:** 4 (04-02 records how busy other programs are; 04-03 must not call a model faster because of a single run)
- **Since 04-02:** every result has the load of other programs. The first test with it was as fast as the best ones before (42 % of one core used by others), so the reason is still unknown
- **Since 04-03:** the comparison needs a third, or two results each that do not overlap. A run of Qwen3-VL-8B on 2026-12-26 was within about 3 % of the best run of the day before, with 0.8 GB more swap

### ISS-033: After a crash of the app during a test, its model stays loaded
- **Discovered:** Phase 4 Plan 2 (2026-12-26)
- **Type:** Robustness
- **Description:** If the app is killed or the power fails during a test, the model that it has started goes on running, and `selected` stays on it. The app shows the model with its stop button at the next start, but nobody puts the last used model back. A note on the disk about the test would be enough to do it then
- **Impact:** Low
- **Effort:** Quick
- **Suggested phase:** 5 or Future
- **After v1.0**

### ISS-034: LM Studio stays open after a test that had to open it
- **Discovered:** Phase 4 Plan 2 (2026-12-26)
- **Type:** UX
- **Description:** The model is unloaded, but the app LM Studio itself goes on running, as after a normal start and stop. A test should leave nothing behind
- **Impact:** Low
- **Effort:** Quick
- **Suggested phase:** Future

### ISS-036: With large models, swap often keeps the speeds out of the comparison
- **Discovered:** Phase 4 Plan 3, test by the user (2026-12-26)
- **Type:** Accuracy
- **Description:** From 0.25 GB more swap on, the speeds of a result are shown but not compared. Two of the first four real results are left out because of it: Gemma 4 26B (3.6 GB more, and other programs were busy) and Qwen3-VL-8B (0.8 GB more, although it was as fast as the day before). Qwen3.6 and Qwen4 need about 20 GB and push other programs out in any case, so their comparison may say nothing about the speed. Perhaps the limit has to be higher, or only swap during the answers counts
- **Impact:** Medium (the comparison is meant for exactly these models)
- **Effort:** Quick
- **Suggested phase:** 5 (05-02), with the results of Qwen3.6 and Qwen4 if they are there
- **Since 05-02:** the limit is 1 GB, so Qwen3-VL-8B counts and Gemma 4 26B does not. Nothing is known between 0.8 and 3.6 GB. Stays open until there are results of Qwen3.6 and Qwen4

### ISS-037: Small things on the Tests page
- **Discovered:** Phase 4 Plan 3 (2026-12-26)
- **Type:** UX
- **Description:** (1) The summary after several tests could have a "Compare" button. (2) If the model from before could not be started again, the summary could name it. (3) If the model from before crashes and is started again by macOS during the queue, the app takes this for somebody else. (4) If macOS ends the app while the model from before starts again, the app waits 8 s at most. (5) In English, the small line under the name of a model needs three lines at 860 px. (6) The stored results do not say whether they come from one queue
- **Impact:** Low (works correctly, this would enhance)
- **Effort:** Quick
- **Suggested phase:** 1 and 2 in 05-02, the rest Future
- **Since 05-02:** (1) and (2) are done

### ISS-038: Quitting waits while the own Ollama server starts
- **Discovered:** Phase 4 Plan 4 (2026-12-26)
- **Type:** UX
- **Description:** To delete a model of Ollama, the app may start a server of its own. If its start hangs, that takes up to 25 s, and a slow deletion up to 60 s. Quitting from the menu waits for it. During the start nothing is deleted yet, so quitting could cancel it
- **Impact:** Low (rare)
- **Effort:** Quick
- **Suggested phase:** Future

### ISS-039: A llama-server on another port is not noticed
- **Discovered:** Phase 4 Plan 4 (2026-12-26)
- **Type:** Safety
- **Description:** Before a deletion, the app only asks the llama-server at its own port. If somebody has started another one by hand with the same model, the app does not see it. The files only move to the Trash, so that server goes on working until its next start
- **Impact:** Low
- **Effort:** Quick
- **Suggested phase:** Future

### ISS-040: Notes of LM Studio about a model stay after its deletion
- **Discovered:** Phase 4 Plan 4 (2026-12-26)
- **Type:** UX
- **Description:** `~/.lmstudio/hub/models` keeps a small `manifest.json` for models of the LM Studio catalog. The app does not touch it. Whether LM Studio still shows such a model after its files are gone is not known
- **Impact:** Low
- **Effort:** Quick
- **Suggested phase:** 5 (05-03, look at it after the first real deletion that stays)
- **After v1.0:** no model has been deleted for good yet, so there is nothing to look at

### ISS-041: The load of other programs can be slightly off
- **Discovered:** Phase 5 Plan 2 (2026-12-27)
- **Type:** Accuracy
- **Description:** macOS counts the work of all cores only a few times per second, and its numbers can be up to a second old. In a short measurement, the share of other programs is therefore slightly wrong
- **Impact:** Low (the limit is two whole cores)
- **Effort:** Quick
- **Suggested phase:** Future

### ISS-042: One more test has a limit of a second
- **Discovered:** Phase 5 Plan 2 (2026-12-27)
- **Type:** Maintenance
- **Description:** `no_order_of_clicks_loads_two_models` could fail on a very busy Mac. It has not failed so far
- **Impact:** Low
- **Effort:** Quick
- **Suggested phase:** Future

### ISS-043: The finished program contains paths of the Mac that built it
- **Discovered:** Phase 5 Plan 1 (2026-12-27)
- **Type:** Privacy
- **Description:** The messages of the Rust libraries contain the full path of their source files, and so the name of the home folder. `--remap-path-prefix` would replace it
- **Impact:** None on this Mac. Matters only if the app is ever passed on
- **Effort:** Quick
- **Suggested phase:** Future, before the app is given to anybody

### ISS-044: The app cannot download the draft model of Splash
- **Discovered:** Planning of phase 6 (2027-01-01)
- **Type:** UX
- **Description:** Splash needs `incoai/Qwen4-35B-A3B-DFlash2` (790 MB) in the cache of Hugging Face. The download engine only writes into the folder of LM Studio, so the app can only say that it is missing. On this Mac it is there
- **Impact:** Low (works correctly, this would enhance)
- **Effort:** Medium
- **Suggested phase:** Future

### ISS-045: Files of Splash are not listed
- **Discovered:** Planning of phase 6 (2027-01-01)
- **Type:** UX
- **Description:** The draft in `~/.cache/huggingface/hub` and the cache of Splash on the SSD (up to 32 GB while it runs) do not appear in the list of models and not in the used space
- **Impact:** Low (works correctly, this would enhance)
- **Effort:** Medium
- **Suggested phase:** Future

### ISS-046: The memory shown belongs to the main entry, even while another one runs
- **Discovered:** Phase 6 Plan 3 (2027-01-01)
- **Type:** UX
- **Description:** If Qwen4 runs in Splash, its details still start with the calculation for the entry `qwen4` of llama.cpp. One click on `qwen4-splash (Splash)` shows the other one
- **Impact:** Low (the program stands next to each key)
- **Effort:** Quick
- **Suggested phase:** Future

### ISS-047: Nobody says that there is a new version of Splash
- **Discovered:** Phase 6 Plan 4 (2027-01-01)
- **Type:** UX
- **Description:** llama.cpp has a script of its own on this Mac that looks for updates. Splash has none, and the app does not say that one exists. The app reads `/status` and files of Splash 1.9.3, so after an update a start, a stop and a test are worth a try
- **Impact:** Low
- **Effort:** Quick
- **Suggested phase:** Future

### ISS-048: The terminal cannot start Splash
- **Discovered:** Phase 6 Plan 4 (2027-01-01)
- **Type:** UX
- **Description:** `llm-start` only knows the entries of llama.cpp. It and `llm-stop` end the Splash of the app, but only the app starts it
- **Impact:** Low (works as planned, this would enhance)
- **Effort:** Medium
- **Suggested phase:** Future

### ISS-049: Splash was never tried with a full context
- **Discovered:** Phase 6 Plan 4 (2027-01-01)
- **Type:** Measurement
- **Description:** The longest conversation with hermes had 43,183 of 65,536 tokens. Only 0.1 GB were free then and macOS reported raised pressure now and then. A lower `--max-memory` was not tried either
- **Impact:** Low to medium
- **Effort:** Quick
- **Suggested phase:** Future

## Closed Enhancements

### ISS-002: WebKit keeps its own folders outside the app support folder
- **Discovered:** Phase 1 Plan 1 Task 3 (2026-12-23)
- **Type:** Documentation
- **Description:** WebKit creates `~/Library/WebKit/llm-manager` and `~/Library/Caches/llm-manager` (under 1 MB). Dioxus 0.7.10 does not expose wry's incognito mode, which would avoid it. The names change once the app has a bundle identifier. Mention the folders in the docs under uninstalling
- **Impact:** Low (works correctly, this would enhance)
- **Effort:** Quick
- **Suggested phase:** 5 (05-03)
- **Closed:** 2026-12-27 in 05-03. The README names the folders of the installed app and how to remove them

### ISS-035: Some tests of the code depend on time
- **Discovered:** Phase 4 Plan 2 (2026-12-26)
- **Type:** Maintenance
- **Description:** `a_restarted_app_knows_the_cancelled_load` fails sometimes if four test programs run at once, also before 04-02. `lm_studio_only_opens_for_a_start` failed once in a normal run (LM Studio did not count as closed) and not again in 300 runs alone and 10 full runs. Perhaps another test had got the same port. `quitting_waits_for_a_load_that_was_cancelled` looked the same and was a real bug (ISS-032), so these deserve a look too
- **Impact:** Low
- **Effort:** Quick
- **Suggested phase:** 5 (05-02)
- **Since 04-03:** `a_check_that_nobody_waits_for_ends` fails too if four test programs run at once, also before 04-03. It should wait for the first request before the next step
- **Since 05-01:** with four test programs at once, these fail nearly every time, also before 05-01: `a_cancelled_load_that_goes_on_is_unloaded_later`, `a_load_that_never_ends`, `cancelling_a_load`, `the_next_start_waits_for_a_cancelled_load`, `quitting_waits_for_a_load_that_was_cancelled`. All of them are about a cancelled load. `work_is_seen_in_the_time_of_the_process_and_of_all_cores` failed once
- **Closed:** 2026-12-27 in 05-02. The app was right in all of them. Most failed because the simulated `lms` did not notice Control-C, the others had limits that were too short. 40 of 40 runs with four processes at once pass
- **Since 06-04:** `llama_server_is_stopped_replaced_or_crashes_in_the_middle` failed once right after compiling ("stopped" instead of "replaced"), and not again in 40 runs alone and 6 full ones. The reason is not known

### ISS-018: macOS adds English items to the Edit menu
- **Discovered:** Phase 2 Plan 5 Task 2 (2026-12-24)
- **Type:** UX
- **Description:** Writing Tools, AutoFill, Dictation and Emoji come from macOS and are English in both languages. Probably solved when the bundle names its languages (`CFBundleLocalizations`)
- **Impact:** Low (works correctly, this would enhance)
- **Effort:** Quick
- **Suggested phase:** 5 (05-01)
- **Closed:** 2026-12-27 in 05-01. With `CFBundleLocalizations`, all of them are German or English like the Mac. If the app is set to the other language, they should stay in the one of the Mac (not tried)

### ISS-014: Entries without a model file cannot be edited or removed in the window
- **Discovered:** Phase 2 Plan 3 Task 2 (2026-12-24)
- **Type:** UX
- **Description:** The buttons for an entry are in the details of its model. If the file is gone, there are no details, and the entry is only named below the list ("Entries in the model list without a file"). It can be removed in `models.toml`. A button next to the name would fix it, and `Edit::Remove` already works for such entries
- **Impact:** Low today, medium once the app deletes models
- **Effort:** Quick
- **Suggested phase:** 4 (04-03, together with deleting models)
- **Closed:** 2026-12-27 in 04-04. Such an entry has "Remove from list" with a question. The default entry has to stay as long as there are others

### ISS-020: The recommendation only looks at the size
- **Discovered:** Phase 3 Plan 1 Task 2 (2026-12-24)
- **Type:** UX
- **Description:** The largest version that needs at most 95 % of the limit is recommended. This can be an older type that is not better than a smaller one (Q4_0, Q4_1). Options: ignore these types if there are others, or prefer "Fits" for small models. Real tests in phase 4 will show what matters
- **Impact:** Low (works as planned, this would enhance)
- **Effort:** Quick
- **Suggested phase:** 4 (after the tests)
- **Closed:** 2026-12-26 in 04-03, stays as it is. The recommendation only compares versions of the same model, where the larger one is the more exact one, and no result shows a larger version doing worse. The older types do not get a rule of their own without a measurement

### ISS-031: The menu bar could stand still with a hidden window
- **Discovered:** Phase 4 Plan 2 (2026-12-26)
- **Type:** Bug
- **Description:** On a very busy Mac, the page of a hidden window could fall asleep before it had confirmed the last drawing. Then no task of the app ran any more until somebody opened the window
- **Closed:** 2026-12-26 in 04-02. A timer of macOS wakes the page every 10 s

### ISS-032: The app sometimes stayed open after "Cancel loading and quit"
- **Discovered:** Phase 4 Plan 2 (2026-12-26)
- **Type:** Bug
- **Description:** Only for models in LM Studio, if the cancelled load was cleaned up just before the app decided to quit
- **Closed:** 2026-12-26 in 04-02. The app looks again after such a load, before it decides

### ISS-016: The menu of the icon stood still in the finished app
- **Discovered:** Phase 2 Plan 5 Task 3 (2026-12-24), as "Once, a click on Stop arrived although nothing was running"
- **Type:** Bug
- **Description:** In the finished app, the icon in the menu bar and its menu only changed after a click on one of its items. The effect that brings changes to macOS read the new content only inside a `debug!` line. Dioxus switches these lines off in release builds, and their arguments are not evaluated then, so the effect never ran again. In debug builds, everything worked, and all runs with simulated servers used debug builds
- **Impact:** High (wrong state, no start or stop of new entries from the menu, no progress of downloads)
- **Found:** The log lines of 03-04 that name each old part showed the menu of the start 4 minutes later, in the test of the user (2026-12-25)
- **Resolved:** Phase 3 Plan 4 (2026-12-25). `use_shown` in `menu.rs` gives the new content to the menu as an argument. Its test runs without a log, as the finished app does, and fails with the old code. From now on, long runs use a release build

### ISS-005: Extra flags can override fixed settings
- **Discovered:** Phase 1 Plan 3 Task 2 (2026-12-23)
- **Type:** Robustness
- **Description:** `llama-serve` puts the extra flags last, so `-c`, `-m`, `--alias`, `--host` or `--port` in them win over the other fields. The memory estimate and the displayed context would then be wrong, and `--host` could open the server to the network. The form for model settings should refuse these flags
- **Impact:** Low (works correctly, this would enhance). The current list has none of them
- **Effort:** Quick
- **Suggested phase:** 2 (02-03)
- **Closed:** Phase 2 Plan 3 Task 2 (2026-12-24). The form refuses these flags in every spelling, also with `=`, `_`, capital letters or as an environment variable, together with flags that load other models, run tools, serve folders or only print a text. The list is in `crates/core/src/flags.rs`. An entry that somebody writes by hand into `models.toml` or `llm-models.zsh` is not checked until it is opened in the form

### ISS-006: Memory for old prompts is not shown
- **Discovered:** Phase 1 Plan 3 Task 1 (2026-12-23)
- **Type:** UX
- **Description:** llama-server keeps old prompts in normal memory, by default up to 8 GB (`--cache-ram`). This is not part of the GPU limit and therefore not of the verdict, but it can cause swapping on a 24 GB Mac. Only the entry `qwen4` limits it (1024 MB). The live status could show it, and new entries could get a limit
- **Impact:** Low (works correctly, this would enhance)
- **Effort:** Quick
- **Suggested phase:** 2 (02-04)
- **Closed:** Phase 2 Plan 4 Task 2 (2026-12-24). The details of a llama.cpp entry without `--cache-ram` say that the server keeps up to 8.6 GB of old prompts, and a button opens the form at the flags. New entries get a limit of 1024 MB since 02-03. The app does not change existing entries on its own, and the verdict does not count this memory

### ISS-008: The close button of the details scrolls away
- **Discovered:** Phase 1 Plan 4 Task 2 (2026-12-23)
- **Type:** UX
- **Description:** The details are longer than a small window, and their title with the close button scrolls with them. Escape also closes them. A title that stays at the top would fix it
- **Impact:** Low (works correctly, this would enhance)
- **Effort:** Quick
- **Suggested phase:** 2 (02-01, when the start button is added to the details)
- **Closed:** Phase 2 Plan 1 Task 2 (2026-12-23). The title, the close button and the buttons to start and stop stay at the top, only the part below scrolls

### ISS-012: The wait between two starts could be shorter
- **Discovered:** Phase 2 Plan 1 Task 3 (2026-12-23)
- **Type:** UX
- **Description:** The LaunchAgent of the user has `ThrottleInterval` 30, so launchd lets 30 s pass between two starts of the server. With 10 (the default of launchd), the wait is hardly noticeable, also for `llm-start`. A crashing model that was started in the terminal would then be tried again every 10 s instead of every 30 s. The change needs a backup of the plist and `bootout` plus `bootstrap`, which stops a running model. Do it only after the user agreed and while no model runs
- **Impact:** Low (works correctly, this would enhance)
- **Effort:** Quick
- **Suggested phase:** 2 (as soon as no model runs)
- **Closed:** 2026-12-24. The user agreed, `ThrottleInterval` is 10 now. Backup next to the plist: `.bak.20261224`

### ISS-010: `llm-start` writes the context of a local model into the hermes setting of Orion
- **Discovered:** Planning of phase 2 (2026-12-23)
- **Type:** Robustness
- **Description:** `llm-start` runs `hermes config set model.context_length <context>` after each start. That made sense while hermes used the local server. Now hermes uses Orion by default, so the value ends up in the Orion setting. Nothing happens today, because all entries and Orion have 65,536. An entry with another context would change it. The fix is to remove `sync_hermes_ctx` from the script, which is the user's decision; the app itself never calls hermes
- **Impact:** Low today, medium once an entry has another context
- **Effort:** Quick
- **Suggested phase:** 2 (02-03, ask the user)
- **Closed:** 2026-12-24 in 02-03. The user agreed, the step is removed from the script. Backup next to it: `llm-start.bak.20261224`

### ISS-007: Estimates were never compared with measured values
- **Discovered:** Phase 1 Plan 3 Task 1 (2026-12-23)
- **Type:** Testing
- **Description:** The estimates agree with the user's notes (about 19 GB for Qwen3.6 and Qwen4), but not with a measurement of each part. llama-server only logs the buffer sizes with more verbosity. Qwen4 is the least certain: its header has more attention values (`indexer`, `compress_ratios`) than the formula uses. Compare them when the app starts models itself
- **Impact:** Low (works correctly, this would enhance)
- **Effort:** Quick
- **Suggested phase:** 2 (02-04)
- **Closed:** 2026-12-24 in 02-04. Measured with Qwen3.5-9B, Qwen3.6 and Qwen4: the estimates are 6 to 10 % too high, the formulas stay

### ISS-001: Menu bar stays English
- **Discovered:** Phase 1 Plan 1 Task 3 (2026-12-23)
- **Type:** UX
- **Description:** The default Dioxus menu ("Window", "Edit" and their entries) is English in both languages and does not follow the usual macOS order. A custom menu with the same `PredefinedMenuItem`s and texts from `Texts` would fix both; copy and paste must keep working
- **Impact:** Low (works correctly, this would enhance)
- **Effort:** Medium
- **Suggested phase:** 2 (02-05, together with the menu bar icon)
- **Closed:** 2026-12-24 in 02-05. The app has its own menu in both languages, in the order of macOS and with copy and paste. What macOS adds itself: ISS-018

### ISS-013: Quitting the app loses changes in an open form
- **Discovered:** Phase 2 Plan 3 Task 2 (2026-12-24)
- **Type:** UX
- **Description:** Escape, the close button, Cancel and another model ask before changes in the form are lost. Closing the window or quitting with Command-Q does not. Quitting is a predefined entry of the default menu and ends the app without asking it. It needs the own menu of ISS-001
- **Impact:** Low (works correctly, this would enhance)
- **Effort:** Medium
- **Suggested phase:** 2 (02-05, together with ISS-001)
- **Closed:** 2026-12-24 in 02-05. Closing the window keeps the form, and Command-Q and the menus ask first. Quit from the Dock, logout and shutdown still end the app at once, which tao 0.34.8 does not let the app change

### ISS-021: A check cannot be stopped
- **Discovered:** Phase 3 Plan 1 Task 2 (2026-12-24)
- **Type:** UX
- **Description:** `check` and `check_version` load 11 to 16 MB. If the user has already clicked on another model, the old check goes on to its end and takes part of the slow connection. A flag that `Connection::next` looks at would be enough
- **Impact:** Low (4 to 5 s)
- **Effort:** Quick
- **Suggested phase:** 3 (03-02, or 03-03, which needs a way to stop anyway)
- **Closed:** 2026-12-24 in 03-02. `HuggingFace::until(&cancel)` ends a check with the next piece of an answer, also between two files. The Find screen does it for another model, a new search and closed details. Without any answer from the network, it still takes up to 20 s (ISS-026)

### ISS-003: A cut-off safetensors file is not noticed
- **Discovered:** Phase 1 Plan 2 Task 2 (2026-12-23)
- **Type:** Robustness
- **Description:** GGUF files are checked for their full length, safetensors files only by the part numbers in their names. An interrupted copy would show as Ready and fail in LM Studio. The header of a safetensors file names the end of its data (`data_offsets`), so a small check is possible. Unfinished downloads are not affected, they have other names
- **Impact:** Low (works correctly, this would enhance)
- **Effort:** Quick
- **Suggested phase:** 3 (03-03, together with the download checks)
- **Closed:** 2026-12-25 in 03-03. The scanner compares the end of the data in the header with the size of the file, only for files in the folder of the model itself. A cut-off file makes the model "unreadable" with both sizes. A header that nobody understands is no error, so a model that works never looks broken. The three MLX models on this Mac stay ready

### ISS-026: Without any answer, a cancelled question ends late
- **Discovered:** Phase 3 Plan 2 Task 2 (2026-12-24)
- **Type:** Robustness
- **Description:** `Cancel` is looked at between two pieces of an answer. If nothing arrives at all, for example without Wi-Fi, the question only ends after the time limit of 20 s. Nobody notices it in the Find screen, because late answers are ignored. A button that pauses a download has to react sooner
- **Impact:** Low today
- **Effort:** Quick
- **Suggested phase:** 3 (03-03)
- **Closed:** 2026-12-25 in 03-03. A question looks at `Cancel` every 0.1 s, also while nothing arrives. A pause of a download does not wait for the network at all

### ISS-024: Long warnings about signals in the log
- **Discovered:** Phase 3 Plan 2 Task 2 (2026-12-24)
- **Type:** Maintenance
- **Description:** Dioxus writes a warning of 35 lines into the log, also in the finished app, each time a task from `spawn_forever` uses a signal that was created in `App`. Nothing is wrong, because `App` lives as long as its tasks, but real problems are hard to find in between. `FindState` creates its signals with `new_in_scope(_, ScopeId::ROOT)`, which avoids it. The same change is missing in `server.rs`, `models/state.rs` and `models/sync.rs`
- **Impact:** Low (only the log)
- **Effort:** Quick
- **Suggested phase:** 3 (03-04, because the window watches the downloads in such a task) or 5
- **Closed:** 2026-12-25 in 03-04. `state::signal` and `state::value` create everything that a task of the app uses at the root, also in `server.rs`, `models/`, `status.rs` and `window.rs`. Runs of the real window have no such warning any more

### ISS-027: The recommendation does not lead to its version
- **Discovered:** Phase 3 Plan 2 Task 2 (2026-12-24)
- **Type:** UX
- **Description:** The box at the top names the recommended version. Its details are in the list below, where it has a mark, but in a long list the user has to scroll. A click on the name could open it there
- **Impact:** Low (works correctly, this would enhance)
- **Effort:** Quick
- **Suggested phase:** 3 (03-04, when the box gets a button)
- **Closed:** 2026-12-25 in 03-04. The name of the recommended version is a button. It opens the version in the list, scrolls there and moves the keyboard focus to it

### ISS-028: A pause loses the unfinished blocks
- **Discovered:** Phase 3 Plan 3 Task 2 (2026-12-25)
- **Type:** UX
- **Description:** After a pause, and after quitting, the four blocks that were not finished are loaded again from their start. That is at most 64 MB. In the real test at 3.3 MB/s, a pause went back from 156 to 117 MB, which is 12 s of loading; with a slow connection it can be some minutes, and the bar jumps back. A pause could write down how far each block is, after one more `sync_all`. This needs a new field in `downloads.toml`. Smaller blocks would be simpler, but every block costs a request and a sync
- **Impact:** Low (works correctly, this would enhance)
- **Effort:** Quick
- **Suggested phase:** 3 (03-04, if the jump is annoying in the window) or Future
- **Closed:** 2026-12-25 in 03-04. After a pause, a problem that stops the download, or an orderly quit, `downloads.toml` says how far each unfinished block is (`begun`), written after `sync_all`. The field is optional, so older files stay readable, and a wrong value costs a new download at worst, because the checksum of the whole file still decides. After a crash, the unfinished blocks are loaded again as before
