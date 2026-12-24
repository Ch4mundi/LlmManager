# Phase 3 Findings: Hugging Face and Downloads

Checked on 2026-12-24 with public requests without an account. Items marked **open** must be checked by the plan that needs them.

## Search
- `GET https://huggingface.co/api/models?search=<words>&filter=gguf&sort=downloads&limit=20`. `filter=mlx` for MLX. `search` looks for all words in the name; a full name `owner/repo` works too
- The answer is JSON; the next page is in the header `link: <...>; rel="next"`
- More fields only with `expand[]=`, and then only the ones that are named: `author`, `gated`, `lastModified`, `sha`, `downloads`, `likes`, `tags`, `gguf`, `safetensors`, `pipeline_tag`, `library_name`. An unknown name gives HTTP 400 for the whole request
- `gguf` has `total` (**number of parameters, not bytes**), `architecture`, `context_length` and the whole chat template (several KB). `safetensors.totalFileSize` has the bytes of an MLX model. There are no file sizes for GGUF in the search
- `filter=mlx` also finds GGUF repositories that carry the tag. An MLX model has safetensors files and no GGUF files
- The license is a tag (`license:apache-2.0`), the original model too (`base_model:...`)

## Files
- `GET /api/models/<repo>/tree/<revision>?recursive=true&limit=1000`: `type`, `path`, `size`, `oid`. Large files have `lfs.oid` = SHA-256. **Small files only have `oid` = SHA-1 of `blob <size>\0` plus content (like git)**. So every file can be checked
- `sha` of the repository pins the version: use it instead of `main` in every address, else the parts of a file can come from two versions
- Repositories differ: `unsloth/Qwen3.6-35B-A3B-GGUF` has 23 versions as single files plus `BF16/` with two parts; `unsloth/Qwen4-35B-A3B-GGUF` has one folder for each version, with two parts each. Helper files are next to them (`mmproj-*`, `MTP/mtp-*`, `MTP/dflash-*`, `imatrix*.gguf_file`)
- Qwen4: in the eight smallest versions, part 2 is the lookup table with exactly 11,520,258,240 bytes. In BF16 (3 parts) and Q8_0 the parts are divided differently, so only the headers say where the table is
- Missing repository: HTTP 401, not 404. Missing file: 404 with `x-error-code: EntryNotFound`. **A gated repository lists its files, only the download fails**: 401 with `x-error-code: GatedRepo`; `gated` is not `false`

## Download
- `GET /<repo>/resolve/<revision>/<path>` answers 302 to `https://us.aws.cdn.hf.co/...` (large) or 307 to a path on the same host (small). `x-linked-size` and `x-linked-etag` (SHA-256 or SHA-1) are in this answer
- **The link is valid for exactly 3600 s** (`Expires` in the address). Afterwards 403 "Auth failed: credentials expired". With the download of Qwen4 on 2026-12-23, this ended aria2 after hours
- Ranges work (206 with `content-range`). Beyond the end: 416. The `etag` of the CDN is not the SHA-256
- Limits without an account: 500 API requests and 3000 links in 300 s, in the header `ratelimit: "api";r=<left>;t=<seconds>`
- Speed: 3.3 MB/s today with 1, 4, 8 and 16 connections, no difference. On 2026-12-23 with weaker Wi-Fi: 0.65 MB/s with two connections, 1.4 MB/s with eight more. So a few connections help sometimes and never hurt; more than 4 are not worth it. A model of 17 GB takes 1.5 to 5 hours, so breaks are normal: sleep, closed lid, change of network

## GGUF header from the network
- Qwen3.6: 10,990,035 bytes, of which 10.9 MB are tokenizer lists. The needed values are in the first 2 KB, but the table of tensors (blocks, lookup table) comes after the lists. So about 11 MB and 3 to 4 s for each header
- All versions of one repository have the same layout. One header plus the file sizes gives a verdict for every version. Later parts have small headers without tokenizer

## Does llama.cpp know the model type?
- The names are in the library as texts: `strings libllama*.dylib` contains `qwen4exp`, `qwen35moe`, `gemma4`, and not an invented name. The library is next to the real path of `llama-server` in `../lib`. This is a hint, not a promise

## LM Studio and new files
- It finds new files in `~/.lmstudio/models/<owner>/<repo>/` by itself and ignores `*.part`. The scanner of the app shows `*.part` as "Downloading"
- GGUF files in a folder below the repository get a wrong name in LM Studio (`mtp`, publisher `Qwen3.8-27B-GGUF`). So put GGUF files directly into the folder of the repository
- `lms ls --json` has `path` and `modelKey` for every model. `/api/v1/models` has no path. Models from the LM Studio hub have the name of the hub as `path`, the others the path of the file
- **An MLX model that the app downloads has no manifest in the hub, so today it gets no `lms_key` and cannot be started.** **Open:** what `path` looks like for an MLX model outside of the hub; there is none on this Mac. Call `lms` only if port 1234 answers, because it can start LM Studio

## Encryption
- `reqwest` is built without TLS so far. `rustls-no-provider` with `rustls` and `ring` needs no C code of AWS and uses the certificates of macOS (`rustls-platform-verifier`). All of them are in the cargo cache

## Decisions for the whole phase
- Only huggingface.co and its download hosts (`*.hf.co`, `*.huggingface.co`), only https. No account, no cookies, a User-Agent that names neither user nor project
- Nothing is sent before the user presses Enter or clicks. No pictures from the network. Texts from Hugging Face are shown as plain text
- Names, sizes and paths from the network are not trusted
- MLX: only files the model needs (safetensors, JSON, tokenizer, chat template, README). Never Python files or pickle weights (`.bin`, `.pt`)
- One download at a time, the others wait. After quitting, a download is paused and continues with a click, so nothing large is loaded unasked, for example through a phone
- A file gets its final name only when all files of the model are complete and checked. Nothing that exists is ever overwritten
- Files for images and drafts (`mmproj`, `mtp`) are not offered in v1
