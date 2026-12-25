# Phase 3 Plan 3: Download Engine Summary

**The core can download a version so that a lost connection, an expired link or the end of the app costs at most one block for each connection, and a file only gets its final name when the whole model is complete and checked. Nothing changes in the window yet**

## Accomplishments
- `llm_core::download`: a queue with add, continue, pause and cancel, on a thread of its own that does not need the window. One download runs, the others wait
- Blocks of 16 MB over four connections. Only an answer with exactly the wanted range, length and size is written. First the block is on the disk, then `downloads.toml` says so
- Links are renewed before the hour is over and after every refusal, once for all connections. Without a connection, the engine goes on trying with waits of up to 60 s. Time during which the Mac sleeps counts
- SHA-256 or git SHA-1 for every file. Then all files get their names with `RENAME_EXCL`, which never replaces anything. If the app ends in between, the next start finishes it without the network
- An older state of the same version, a `.part` file of another program, a symbolic link in the way, a missing folder, too little space, an unsuitable disk (exFAT) and a second copy of the app are errors of their own, before anything is loaded
- One value for the window (`watch`): phase, bytes, speed, remaining time, reason. The Mac stays awake while something loads
- Cut-off MLX weights are noticed by the scanner (ISS-003), and a cancelled question ends at once, also without any answer (ISS-026)
- Example `download` for the terminal. It needs both folders as arguments and refuses the real ones

## Checks
- fmt and clippy with `-D warnings` pass, 468 tests pass (329 core, 139 app; 5 ignored, before 2), three runs in a row. The download tests also pass in five processes at once, after some of their time limits were made longer
- Without internet (all connections outside this Mac blocked with `sandbox-exec`): all core tests pass except `elapsed_time_of_a_process`, as in 03-01
- In the tests, a second process is ended with SIGKILL five times and loads at most four blocks more for each end
- **Real download** into the scratchpad: 180,104,224 bytes (11 blocks) from a public GGUF repository

| Run | End | Blocks done | Shown before the end | Loaded again later |
|---|---|---|---|---|
| 1 | SIGKILL after 20 s | 2 | 63 MB | about 31 MB |
| 2 | SIGKILL after 27 s | 5 | 122 MB | about 39 MB |
| 3 | Ctrl-C after 22 s, ended after 0.3 s | 7 | 156 MB | about 39 MB |
| 4 | SIGKILL after 16 s | 9 | 167 MB | about 21 MB |
| 5 | finished after 11 s | 11 | | |

- The SHA-256 of the file is the same from the engine, from `shasum -a 256` and from Hugging Face
- Loaded again: about 130 MB, at most four blocks (67 MB) for each end. All traffic together about 322 MB (calculated from the numbers that were shown, not measured in the network)
- 3.3 MB/s, the same as one connection had before. 2.5 % of one CPU core, 16 to 18 MB of memory
- Checksum: 2.9 GB/s (SHA-256) and 2.8 GB/s (SHA-1) with a file of 4 GB, so about 6 s for 17 GB
- Link refused by the real server (403): with a changed signature as the first link, the engine got a new one by itself and loaded the last block (12 MB). `pmset -g assertions` showed the request to stay awake only during this time
- exFAT, on a small disk image: refused before the first request
- All 82 model files are the same as before phase 3, no `.part` file is left there. The three MLX models are still ready with the new check
- **Link that has really expired:** saved at 00:48:39, used at 01:50. The link alone: 403. With it as the first link, the engine got a new one by itself, loaded the last block again (12 MB), and the checksum is right. Together about 335 MB of traffic
- **Not checked:** real sleep, a closed lid, a change of the network, a loss of power, a disk that is really full, external and network disks, a real 429 or 5xx, a real model with several parts, a real MLX model, LM Studio with a running download. All of these except LM Studio, the external disks and the loss of power are simulated in tests

## Files Created/Modified
- `crates/core/src/download.rs` - Commands, state, errors
- `crates/core/src/download/{queue,job,transfer}.rs` - Order of the downloads, steps of one download, connections and links
- `crates/core/src/download/{journal,place,check}.rs` - `downloads.toml`, everything that creates, renames or deletes files, checksums
- `crates/core/src/download/tests.rs`, `download/tests/queue.rs` - Tests against a local server
- `crates/core/src/hugging_face/pieces.rs` - Exact pieces of files
- `crates/core/src/hugging_face.rs`, `hugging_face/files.rs` - Same rules for both clients, checksums, end of a cancelled question
- `crates/core/src/{mlx,scan}.rs` - Cut-off weights
- `crates/core/src/{mac,control,disk,paths,model}.rs` - Stay awake, second lock, small additions
- `crates/core/examples/download.rs`, `crates/core/tests/support/fake_hugging_face.rs`
- `Cargo.toml`: `sha1` 0.11 is new, `sha2` 0.11 instead of 0.10 (0.10 stays in the lock file for others). `objc2` and `objc2-foundation` were part of the program already

## Decisions Made
- What arrives is written at once, not collected in memory. An unfinished block counts as missing after a restart, but a broken connection goes on inside of it
- Every start looks at the disk first. So there is no special case for an end between two final names
- Whether a `.part` file belongs to a download is decided by its inode and the time of its creation, not by its name
- `sync_all` for each block, not every few seconds: with 16 MB it costs nothing that can be measured here
- A list that is damaged or from a newer app stops all downloads and is never replaced
- `NSProcessInfo.beginActivity` through `objc2-foundation`, without `unsafe`. The activity ends when it is dropped

## Deviations from Plan

### Auto-fixed Issues

**1. [Rule 1 - Bug] Cancelled questions of the Find screen waited for the network**
- **Issue:** ISS-026, up to 20 s without any answer
- **Fix:** Looks at the flag every 0.1 s, and does not wait for a name that is still being looked up

**2. [Rule 2 - Missing] Disks that cannot rename safely**
- **Issue:** exFAT has no `RENAME_EXCL`. That would only have been noticed after hours, at the end
- **Fix:** Tried with the empty `.part` file, before anything is loaded

### Other Changes
- More files than planned (`job.rs`, `place.rs`, `pieces.rs`), so everything that touches the model folder is in one of them
- Errors in the first version of this code, found by its tests and the review: several links instead of one after an expiry, numbers of cancelled downloads used again, too little proof that a `.part` file is the own one on disks without exact times

### Deferred Enhancements
- ISS-028: A pause loses the unfinished blocks (at most 64 MB)
- ISS-024 and ISS-027 belong to the window, so they are suggested for 03-04 now

---

**Total deviations:** 2 auto-fixed (1 bug, 1 missing), 1 deferred
**Impact on plan:** No change in scope.

## Next Phase Readiness
Next: 03-04-PLAN.md. What it needs to know:
- `Downloads::open(&paths, HuggingFace::new(ADDRESS, Timing::default()), Options::default())` once for the whole app. `OpenError::Busy`: another copy has them. `OpenError::Journal`: the list is damaged or newer, and nothing can be downloaded
- `watch()` gives the state now and after each change, about three times per second at most. `Order::new(&hit, &version)` for a new download
- `add` and `resume` read the disk, so call them in `spawn_blocking`. `pause` and `cancel` return at once. A finished download stays in the list until `cancel` removes it; its files stay
- After a start, everything is paused. Only a download that was complete and checked finishes by itself
- `loaded_bytes` becomes less after a pause (ISS-028)
- `Problem::OtherContent` is the case `Installed::OtherState`. Usually `add` says it. If only the content is different and not the size, it comes a few seconds later as `Phase::Failed`
- `Problem::DiskFull`: `needed` has the 10 GB for macOS and the waiting downloads in it. `NotPossible` and `System` have English texts
- `Download.model_id` is the `id` that the scanner gives to the unfinished and to the finished model. Compare without upper and lower case
- Dropping `Downloads` ends it, in the tests in less than 0.5 s, and it never waits longer than 3 s. If the window library ends the process without dropping it, nothing is damaged, but it is the same as SIGKILL. Not tried in the app

---
*Phase: 03-find-download*
*Completed: 2026-12-25*
