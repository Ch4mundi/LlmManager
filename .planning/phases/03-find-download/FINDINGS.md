# Phase 3 Findings: Hugging Face and Downloads

Checked on 2026-12-24 with public requests without an account. Items marked **open** must be checked by the plan that needs them. Corrected and extended in 03-01.

## Search
- `GET https://huggingface.co/api/models?search=<words>&filter=gguf&sort=downloads&limit=20`. `filter=mlx` for MLX. `search` looks for all words in the name; a full name `owner/repo` works too
- The answer is JSON; the next page is in the header `link: <...>; rel="next"`
- More fields only with `expand[]=`, and then only the ones that are named: `author`, `gated`, `lastModified`, `sha`, `downloads`, `likes`, `tags`, `gguf`, `safetensors`, `pipeline_tag`, `library_name`. An unknown name gives HTTP 400 for the whole request
- `gguf` has `total` (**number of parameters, not bytes**), `architecture`, `context_length` and the whole chat template (several KB). `total` counts a lookup table too: 56.4 billion for Qwen4 35B. `gguf.totalFileSize` is the size of only one of the versions, so it is no help. `safetensors.totalFileSize` has the bytes of an MLX model, but `safetensors` can be missing (Qwen3-VL-8B)
- `filter=mlx` also finds GGUF repositories that carry the tag. An MLX model has safetensors files and no GGUF files
- The license is a tag (`license:apache-2.0`), the original model too (`base_model:...`)

## Files
- `GET /api/models/<repo>/tree/<revision>?recursive=true&limit=1000`: `type`, `path`, `size`, `oid`. Large files have `lfs.oid` = SHA-256. **Small files only have `oid` = SHA-1 of `blob <size>\0` plus content (like git)**. So every file can be checked
- `sha` of the repository pins the version: use it instead of `main` in every address, else the parts of a file can come from two versions
- Repositories differ: `unsloth/Qwen3.6-35B-A3B-GGUF` has 23 versions as single files plus `BF16/` with two parts; `unsloth/Qwen4-35B-A3B-GGUF` has one folder for each version, with two parts each. Helper files are next to them (`mmproj-*`, `MTP/mtp-*`, `MTP/dflash-*`, `imatrix*.gguf_file`)
- Qwen4: in all 23 versions the last part is the lookup table with a small header (192 bytes in UD-IQ3_XXS). It has four sizes: 11,520,258,240 bytes (15 versions), 15,360,344,256 (Q5), 21,760,487,616 (Q6 and Q8) and 40,960,917,696 (BF16). BF16 of Qwen3.8-Flash-Next has it in the third of eight parts, so only the headers say where it is
- File names are less tidy elsewhere: several models, LoRA adapters or experiments in one repository, the same name again in another folder, quantization in the middle of the name or of an unknown type (`PQ2_0`, `SMX4_L`). Seen in the file lists of 45 popular GGUF repositories
- MLX repositories can have folders that belong to the model (`tokenizer-compat/`) and others with another model
- Repositories change without notice: 3 of the 7 GGUF models on this Mac have the same file names there today, but other sizes
- A renamed repository, or another case in the name: 307 to the right name
- Missing repository: HTTP 401, not 404. Missing file: 404 with `x-error-code: EntryNotFound`. **A gated repository lists its files, only the download fails**: 401 with `x-error-code: GatedRepo`; `gated` is not `false`

## Download
- `GET /<repo>/resolve/<revision>/<path>` answers 302 to `https://us.aws.cdn.hf.co/...` (large) or 307 to a path on the same host (small). `x-linked-size` and `x-linked-etag` (SHA-256 or SHA-1) are in this answer
- **The link is valid for exactly 3600 s** (`Expires` in the address). Afterwards 403 "Auth failed: credentials expired". With the download of Qwen4 on 2026-12-23, this ended aria2 after hours
- Ranges work (206 with `content-range`). Beyond the end: 416. The `etag` of the CDN is not the SHA-256
- Limits without an account: 500 API requests and 3000 links in 300 s, in the header `ratelimit: "api";r=<left>;t=<seconds>`
- Speed: 3.3 MB/s today with 1, 4, 8 and 16 connections, no difference. On 2026-12-23 with weaker Wi-Fi: 0.65 MB/s with two connections, 1.4 MB/s with eight more. So a few connections help sometimes and never hurt; more than 4 are not worth it. A model of 17 GB takes 1.5 to 5 hours, so breaks are normal: sleep, closed lid, change of network

## The download engine (measured on 2026-12-25)
- A range on the link of a large file: 206 with the exact `content-range` and `content-length`. Small files too, after a 307 to `/api/resolve-cache/...` on the same host. Beyond the end: 416 without `content-range`
- Four connections: 3.3 MB/s, the same as with one on 2026-12-24. 2.5 % of one CPU core, 16 to 18 MB of memory for the whole example program
- SHA-256 and SHA-1 with the instructions of the CPU: 2.8 to 2.9 GB/s for 4 GB from the SSD, so about 6 s for 17 GB. `sha2` 0.10 only uses them on a Mac with an extra crate in assembler, 0.11 by itself
- `File::sync_all` is `F_FULLFSYNC` on macOS. It also works for folders
- `renamex_np` with `RENAME_EXCL`: works on APFS, "not supported" on **exFAT**. A rename to the same name always works, also on exFAT, so it is no test. Another case of the same name is one. The engine tries this with the empty `.part` file and refuses the disk before anything is loaded
- exFAT gives a file another inode after the disk was connected again
- An activity of `NSProcessInfo` ends when its object is dropped; `endActivity` is not needed. `pmset -g assertions` shows it with its reason, so the reason must not name the model
- `Instant` stands still while a Mac sleeps, and so does every timer of tokio. The engine compares with the clock on the wall every 0.5 s

## GGUF header from the network
- Qwen3.6: 10,990,035 bytes, of which 10.9 MB are tokenizer lists. The needed values are in the first 2 KB, but the table of tensors (blocks, lookup table) comes after the lists. The other GGUF models on this Mac have about 11 MB too, only Gemma 4 has 15.8 MB. So 3.5 to 5 s for each header
- All versions of one model have the same layout. One header plus the file sizes gives a verdict for every version. Later parts have small headers without tokenizer (Qwen4: 173 bytes)
- The connection can be closed as soon as the header is complete. About 1 MB more than the header arrives

## Does llama.cpp know the model type?
- The names are in the library as texts: `strings libllama*.dylib` contains `qwen4exp`, `qwen35moe`, `gemma4`, and not an invented name. The library is next to the real path of `llama-server` in `../lib`. This is a hint, not a promise

## LM Studio and new files
- It finds new files in `~/.lmstudio/models/<owner>/<repo>/` by itself and ignores `*.part`. The scanner of the app shows `*.part` as "Downloading"
- GGUF files in a folder below the repository get a wrong name in LM Studio (`mtp`, publisher `Qwen3.8-27B-GGUF`). So put GGUF files directly into the folder of the repository
- `lms ls --json` has `path` and `modelKey` for every model. `/api/v1/models` has no path. Models from the LM Studio hub have the name of the hub as `path`, the others the path of the file
- **An MLX model that the app downloads has no manifest in the hub.** Its name comes from `lms ls --json`, where `path` is its folder below the model folder: `mlx-community/Qwen3.5-2B-4bit` has the `modelKey` `qwen3.5-2b` (seen on 2026-12-25, two seconds after the download). Call `lms` only if port 1234 answers, because it can start LM Studio

## Links and the window (Dioxus 0.7.10)
- A click on `<a href>` never reaches the page: Dioxus catches it and opens the address in the default browser. `target` and `rel` are not needed
- The window itself could still be led to another page, for example by a script or a form: `http`, `https` and `mailto` go to the browser, but `file:`, `data:` and others are allowed. `Config::with_navigation_handler(|_| false)` refuses all of them. Checked in the real app: `location.href` with `data:` and `file:` changes nothing
- A form needs `event.prevent_default()` in `onsubmit`
- Signals for tasks from `spawn_forever` should belong to the root (`new_in_scope(_, ScopeId::ROOT)`), else Dioxus fills the log with warnings (ISS-024)

## The Find screen in the real app (2026-12-24)
- Search 0.5 s, list of versions 0.2 s, check of the 23 versions of Qwen4 10 s
- The number of parameters counts everything in the file: 56 billion for Qwen4-35B, because of its lookup table

## Downloads in the real app (2026-12-25)
- 2.74 GB in the window with one quit and 107 s of sleep with a closed lid: right checksum, nothing to repair by hand. 3.2 to 3.4 MB/s without the sleep
- LM Studio lists the new GGUF model by itself, as `qwen3.5-4b`
- **Release builds skip `debug!` completely, also its arguments.** An effect that reads its signal only there never runs again. So test the real window with a release build

## Encryption
- `reqwest` with `rustls-no-provider`, and `rustls` with `ring`: no C code of AWS, and the certificates of macOS (`rustls-platform-verifier`). The program is 1.9 MB larger
- Without a chosen provider, reqwest panics for every client, also for one that only asks this Mac. `http::client()` chooses it
- rustls marks `ring::default_provider` as deprecated since 0.23.48, because it has no protection against future quantum computers (ISS-023)
- The proxy in the settings of macOS is not used (ISS-019)

## Decisions for the whole phase
- Only huggingface.co and its download hosts (`*.hf.co`, `*.huggingface.co`), only https. No account, no cookies, a User-Agent that names neither user nor project
- Nothing is sent before the user presses Enter or clicks. No pictures from the network. Texts from Hugging Face are shown as plain text
- Names, sizes and paths from the network are not trusted
- MLX: only files the model needs (safetensors, JSON, tokenizer, chat template, README). Never Python files or pickle weights (`.bin`, `.pt`)
- One download at a time, the others wait. After quitting, a download is paused and continues with a click, so nothing large is loaded unasked, for example through a phone
- A file gets its final name only when all files of the model are complete and checked. Nothing that exists is ever overwritten
- Files for images and drafts (`mmproj`, `mtp`) are not offered in v1
