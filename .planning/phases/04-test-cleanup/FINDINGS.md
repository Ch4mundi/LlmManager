# Phase 4 Findings: Testing and Deleting Models

Checked on 2026-12-25. No model was loaded and no real model was touched. Items marked **open** are checked in 04-01 with real models, after the user agrees.

## What the tests were so far (2026-12-23, by hand in Python)
- Short prompt with code (256 tokens of answer), follow-up turn, 6 tool cases, and a log of about 19,000 tokens with one odd line in it
- Speeds with big apps closed and on power, tokens per second:

| Model | Short: prompt / answer | 19K: prompt / answer | 19K follow-up: answer | Tools |
|-------|-----------------------:|---------------------:|----------------------:|------:|
| Qwen3.6 | 780 / 39.7 | 526 / 28.0 | 22.5 | 6/6 |
| Qwen4 | 531 / 32.7 | 442 / 31.6 | 30.8 | 6/6 |

- **6/6 for both: the six cases are too easy to compare good models.** Harder ones are needed
- The tool cases ran with the usual temperature of the server, so a second run could give another result. Use temperature 0 and a fixed seed
- 600 tokens were allowed for each tool case. A model that thinks for long can be cut off, which is not the same as a wrong call
- Swap decides about the speed: 3.1 instead of 7.85 tokens per second with about 10 GB of swap (Qwen3.8, August)

## Talking to the models
- Both runners have `/v1/chat/completions` with `tools`, `tool_calls` and streaming. This is also what hermes and opencode use
- llama-server adds `timings` to each answer (`prompt_n`, `prompt_per_second`, `cache_n`, `predicted_n`, `predicted_per_second`). `chat_template_kwargs: {"enable_thinking": false}` switches the thinking off
- LM Studio, from its docs: `/v1/chat/completions` has no speeds, only `usage`. `/api/v0/chat/completions` has `stats.tokens_per_second` and `stats.time_to_first_token`, but tools are not documented there. `/api/v1/chat` has `stats` and `reasoning: "off"|"low"|"medium"|"high"|"on"`, but no tools of the caller
- **So measure with the app's own clock on the stream, the same way for both runners.** The values of the servers are only for comparison
- If LM Studio cannot read a tool call, it ends up in `message.content`. That counts as failed, as it would for hermes
- `/api/v1/models` of LM Studio has `capabilities.trained_for_tool_use` and `capabilities.reasoning` (`allowed_options`, `default`). gpt-oss-20b cannot switch it off (low, medium, high); Qwen3-VL-8B has no thinking
- A request to LM Studio with a model that is not loaded makes LM Studio load it with 8192 context. Always use the identifier `llm-manager/...` of the app, which gives an error instead (02-02)
- An old prompt in the cache of the server would make the next test look faster. A random number at the start of the prompt prevents it
- `--parallel 1`: a request from hermes or opencode waits for the test, and the other way round. `/slots` of llama-server says if something is running
- Thinking with MLX (2026-12-26): in the questions about the speed, Gemma 4 26B did not think, and gpt-oss-20b did, because it cannot switch it off. Both passed all ten tool cases and two of three jobs, so their tool calls over several steps work

## Conditions that change a result
- Without a fan, heat counts: `NSProcessInfo.thermalState`. Also `isLowPowerModeEnabled`, both in objc2-foundation with the feature that is already in use. Battery or power: `pmset -g batt`
- `mac::stay_awake` keeps the Mac awake with a hidden window (03-03)

## Moving to the Trash
- `NSFileManager.trashItemAtURL` works for whole folders, needs no rights and returns the new place. If the name is taken in the Trash, macOS adds the time to it. Moving it back from the returned place works
- The space is free only after the Trash is emptied. The app never empties it
- An app from the terminal can move its own items back from the Trash, although it may not list the Trash. **Open:** whether that is the same for an app that was started from the Finder (05-01), and whether "Put Back" of the Finder works for these items

## Which files belong to a model
- `Model.files` and `Model.helpers`, but none with entries in `also_used_by`. After the scan each file belongs to exactly one model
- Files that no model uses are in `Scan.unassigned`, files of unfinished downloads have `downloading`
- An entry can name files of another model in its flags (`-md`, `--mmproj`, `--lora`)
- Two entries can use one model (`qwen3.8` and `qwen3.8-mtp`)
- `~/.lmstudio/hub/models` keeps a small `manifest.json` for models of the LM Studio catalog. After "Undo", LM Studio lists the model as before. **Open:** whether LM Studio shows a model whose files are gone (ISS-040)
- If the last used model (`selected`) is no longer in the list, `llama-serve` starts the default. If only its file is missing, it ends with an error

## Ollama
- Deleting is final, there is no Trash. `DELETE /api/delete` with `{"model": "<name>"}`: 200, or 404 if it does not exist. Files that another model needs stay (tried with two made-up models with a shared file)
- It needs a running server. `ollama rm` asks the same server (`OLLAMA_HOST` in its help); not tried without one
- **Without opening the Ollama app:** `/usr/local/bin/ollama serve` with `OLLAMA_HOST=127.0.0.1:<free port>`, delete, end it with SIGTERM (exit code 0). Tried with an empty home folder
- **`ollama serve` connects to the internet right after its start** (recommended models). With `OLLAMA_NO_CLOUD=1`, no connection was seen in 6 seconds. The brief allows only Hugging Face, so this is required
- `OLLAMA_NOPRUNE=1`, else Ollama deletes files it no longer needs at its start, also some the user was not asked about
- On this Mac: one model, `gemma4:12b`

## Measured with real models (04-01, 2026-12-25, on battery)

| | Qwen3.5-9B (llama.cpp) | Qwen3-VL-8B (LM Studio, MLX) |
|---|---:|---:|
| Short text: read / answer, tokens per second | 542 / 22.4 | 724 to 762 / 25.5 |
| 19,000 tokens: seconds until the first token | 39.2 to 39.5 | 32.4 to 33.0 |
| Answer after it, tokens per second | 18.4 to 19.8 | 17.0 to 17.1 |
| Next question: seconds until the first token | 1.1 | 0.6 |
| Odd line found | yes | yes |
| Tool cases | 10 of 10 | 10 of 10 |
| Whole test | 3.4 to 4.3 min | 2.5 to 3.1 min |

- The clock of the app and `timings` of llama-server differ by less than 1 %, also in the last part of a stream. The tool results were the same in all four tests of Qwen3.5. The answer to the next question had 150 tokens three times and 200 once, because the random number at the start changes the text a little
- **Heat decides about the speed, not chance.** Without pauses, two tests differed by 15 to 20 %. The same 3,000 tokens: 534 to 538 per second when cool, 496 right after a long text, 444 in the second test, 533 after 60 s of rest. macOS said "fair" at most. Now each text waits until the Mac was cool for 30 s (at most 3 min), and two tests differ by less than 1 % for reading and 7 % for answers after the long text
- **Ten of ten for two small models: the tool cases show that a model can do it, but not which one is better**
- Old prompts in memory: the server of Qwen3.5 grew from 2.4 to 8.7 GB (without the weights) in four tests, because its entry has no `--cache-ram`. LM Studio grew from 6.6 to 10.7 GB. So a test of a model that keeps running leaves its prompts behind
- Cancel while the long text is read: the app is done in under 0.1 s. llama-server finishes its block and stops after 3.2 s, LM Studio within 2 s (load of the GPU)
- LM Studio sends `usage` in the stream. `/api/v0/chat/completions` names the engine and its version. `lms ps --json` has `status` and `queued`
- No connection to anywhere but this Mac during a test

### The three jobs, and speeds that differ without a visible reason (same evening, on battery)

| | Qwen3.5-9B, first wording | Qwen3.5-9B, final wording | Qwen3-VL-8B, final wording |
|---|---:|---:|---:|
| Limit for one job, tokens | 6000 | 4000 | 4000 |
| Service with the most errors | done, 218 s, 6 steps | done, 134 s, 6 steps | not done, 17 s, 6 steps |
| Change the port | cut off, 435 s, 11 steps | done, 123 s, 5 steps | not done, 9 s, 4 steps |
| Close the tickets | done, 92 s, 5 steps | done, 108 s, 5 steps | wrong, 40 s, 11 steps |
| Tool cases | 10 of 10 | 10 of 10 | 10 of 10 |
| Short text: read / answer, tokens per second | 458 / 19.8 | 532 / 22.9 | 665 / 22.2 |
| 19,000 tokens: seconds until the first token | 46.5 | 39.8 | 40.0 |
| Answer after it, tokens per second | 13.1 | 19.8 | 12.8 |
| Whole test | 16.9 min | 9.7 min | 5.3 min |

- **The jobs separate the two models, the tool cases do not.** One valid run for each model, so this is a first sign and not a proof
- What Qwen3-VL-8B did, from the log of LM Studio: it searched for "2026-03-14 ERROR", which is in no line, and concluded that there are no errors, without opening a file. It changed one of three files with the port and said that all is done. It closed the right tickets, but also listed 1044, which was closed before
- "gets the port 8443 instead of 8080" was not clear: Qwen3.5 took 8443 for the old value and thought until its tokens were used. The two jobs whose text stayed the same needed exactly the same number of tokens in both runs, so the new wording is the likely reason for the different result
- The jobs take 1 min (Qwen3-VL-8B) to 6 min (Qwen3.5-9B, which thinks before each step)
- **Open: speeds that differ without a visible reason.** Compared with the best earlier runs, the first run of Qwen3.5 was 15 % slower in reading and 34 % slower in answers after the long text, and the test only named the battery. The run of Qwen3-VL-8B was 8 to 19 % slower in reading and 25 % slower in answers after the long text. It named more swap, but an earlier run with more swap was not slow. Not the reason for Qwen3.5: heat that macOS reports, the pause after load on the processor (525 to 530 per second after 30 s), a fresh start of the server. Until this is understood, a difference of less than about a third between two single runs says nothing

## Three MLX models (04-03, 2026-12-26, by the user from the window, on battery)
- All numbers are in 04-03-SUMMARY.md. Ten of ten tool cases for all, again only the jobs separate the models
- gpt-oss-20b read the long text in 11.8 s, the others needed 32 to 39 s. It counts the same text as 13,950 tokens and the others as about 19,000, so tokens per second are not quite the same measure for all models. The seconds are
- Closing the tickets is the hardest job: gpt-oss-20b had a wrong result, Gemma 4 26B was cut off at 4,000 tokens while it thought about whether "waiting" is "open", Qwen3-VL-8B had a wrong result. Only Qwen3.5-9B has done it
- Gemma 4 26B: up to 8.8 GB of swap, and only 14 % of the memory was free at the end
