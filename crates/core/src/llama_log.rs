//! The log of llama-server: what one run has written, and why it failed.
//!
//! The texts are those of llama-server 1.2.0. Another version may use others; then the reason is
//! unknown, but the lines are still there to read.

use std::fs::File;
use std::io::{self, Read, Seek, SeekFrom};
use std::path::{Path, PathBuf};

/// A start writes about 5 KB, a crash 10 KB more. One run can write several MB in a day.
const MAX_BYTES: u64 = 256 * 1024;
const SHOWN_LINES: usize = 30;
const SHOWN_CHARACTERS: usize = 400;

/// What `llama-serve` prints when it starts llama-server: the program, then the model as
/// `Modell: <key> (<alias>), ctx=<n>`
const RUN_START: &str = "Binary: ";
const RUN_MODEL: &str = "Modell: ";
const CLEAN_END: &str = ": cleaning up before exit...";
/// Follows after [`CLEAN_END`] if the end was not wanted
const ERROR_END: &str = ": exiting due to ";

/// Why llama-server did not start, as far as its log tells.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum LogReason {
    FileMissing(PathBuf),
    FileDamaged,
    UnknownFlag(String),
    /// A flag that exists, but with a value that is not allowed
    BadFlag {
        flag: String,
        message: String,
    },
    PortInUse,
    OutOfMemory,
    /// This version of llama.cpp does not know the architecture.
    UnknownArchitecture(String),
    /// The model could not be loaded, and the log does not say why in a known way.
    NotLoaded,
}

/// Size of the log now. What comes later belongs to the next run.
pub fn end(log: &Path) -> u64 {
    std::fs::metadata(log).map_or(0, |metadata| metadata.len())
}

/// Everything after `start`, but at most the last [`MAX_BYTES`]. Reads from the beginning if the
/// log is shorter than before, because then somebody has emptied it.
pub fn since(log: &Path, start: u64) -> io::Result<String> {
    let mut file = File::open(log)?;
    let end = file.metadata()?.len();
    let start = if start > end { 0 } else { start };
    file.seek(SeekFrom::Start(start.max(end.saturating_sub(MAX_BYTES))))?;
    let mut bytes = Vec::new();
    file.take(MAX_BYTES).read_to_end(&mut bytes)?;
    Ok(String::from_utf8_lossy(&bytes).into_owned())
}

/// What the newest run has written, if its beginning is not known.
pub fn last_run(log: &Path) -> io::Result<String> {
    let text = since(log, 0)?;
    let newest = |mark: &str| {
        let start = text.rfind(&format!("\n{mark}")).map(|index| index + 1);
        start.or(text.starts_with(mark).then_some(0))
    };
    // The script writes `✗` instead if it does not even start llama-server.
    let start = newest(RUN_START).max(newest("✗ ")).unwrap_or(0);
    Ok(text[start..].to_owned())
}

/// Whether the server ended because it was asked to. A second signal makes it end with an error
/// code nevertheless.
pub fn was_stopped(run: &str) -> bool {
    run.contains(CLEAN_END) && !run.contains(ERROR_END)
}

/// The key of the model list that `llama-serve` has started
pub fn started_key(run: &str) -> Option<&str> {
    let model = run.lines().find_map(|line| line.strip_prefix(RUN_MODEL))?;
    Some(model.split_once(" (")?.0)
}

/// The last lines, to show them to the user
pub fn last_lines(run: &str) -> Vec<String> {
    let lines: Vec<&str> = run.lines().filter(|line| !line.trim().is_empty()).collect();
    lines[lines.len().saturating_sub(SHOWN_LINES)..]
        .iter()
        .map(|line| line.chars().take(SHOWN_CHARACTERS).collect())
        .collect()
}

pub fn reason(run: &str) -> Option<LogReason> {
    let find = |text: &str| run.lines().find(|line| line.contains(text));
    let after = |text: &str| Some(find(text)?.split_once(text)?.1);
    // Seen in a real run
    if find("couldn't bind HTTP server socket").is_some() {
        return Some(LogReason::PortInUse);
    }
    if let Some(flag) = after("error: invalid argument: ") {
        return Some(LogReason::UnknownFlag(flag.trim().to_owned()));
    }
    if let Some(rest) = after("error while handling argument \"") {
        let (flag, message) = rest.split_once("\": ").unwrap_or((rest, ""));
        return Some(LogReason::BadFlag {
            flag: flag.to_owned(),
            message: message.to_owned(),
        });
    }
    // From the script, not from llama-server
    if let Some(path) = after("✗ GGUF nicht gefunden: ") {
        return Some(LogReason::FileMissing(path.into()));
    }
    // Seen in a real run
    if let Some(path) = find("(No such file or directory)").and_then(missing_file) {
        return Some(LogReason::FileMissing(path));
    }
    if find("gguf_init_from_reader: failed to read header").is_some()
        || find("gguf_init_from_reader: invalid magic characters").is_some()
    {
        return Some(LogReason::FileDamaged);
    }
    // NOT seen in a real run: these texts are from the program files of llama.cpp 1.2.0 and ggml
    // 1.3.0. Too little memory cannot be tried out without loading a big model.
    let lower = run.to_lowercase();
    if [
        "failed to allocate",
        "unable to allocate",
        "insufficient memory",
        "out of memory",
    ]
    .iter()
    .any(|text| lower.contains(text))
    {
        return Some(LogReason::OutOfMemory);
    }
    if let Some(rest) = after("unknown model architecture: '") {
        let name = rest.split('\'').next().unwrap_or(rest);
        return Some(LogReason::UnknownArchitecture(name.to_owned()));
    }
    if find("is not within the file bounds").is_some() || find("corrupted model: ").is_some() {
        return Some(LogReason::FileDamaged);
    }
    // Seen in a real run, but always together with a better reason
    find("exiting due to model loading error").map(|_| LogReason::NotLoaded)
}

/// The path in `failed to open GGUF file '<path>' (No such file or directory)`
fn missing_file(line: &str) -> Option<PathBuf> {
    let (_, rest) = line.split_once("failed to open GGUF file '")?;
    let (path, _) = rest.rsplit_once("' (")?;
    Some(path.into())
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Output of llama-server 1.2.0 in real runs, with other paths and without repeated lines
    const START: &str = "\
0.00.066.336 I srv  llama_server: initializing ...
0.00.066.342 I cmn  common_param: common_params_print_info: verbosity = 3 (adjust with the `-lv N` CLI arg)
0.00.066.755 W srv  server_setup: security: no API key is set and CORS allows all origins (see https://github.com/ggml-org/llama.cpp/pull/25655)
";
    const MISSING: &str = "\
0.00.160.761 I srv    load_model: loading model '/models/it's (new).gguf'
0.00.161.833 E gguf_init_from_file: failed to open GGUF file '/models/it's (new).gguf' (No such file or directory)
0.00.162.313 E llama_model_load: error loading model: llama_model_loader: failed to load model from /models/it's (new).gguf
0.00.162.464 E common_fit_params: encountered an error while trying to fit params to free device memory: failed to load model
0.00.162.492 E srv    load_model: failed to load model, '/models/it's (new).gguf'
0.00.162.494 I srv    operator(): operator(): cleaning up before exit...
0.00.162.918 E srv  server_run_i: exiting due to model loading error
";
    const CUT_OFF: &str = "\
0.00.057.578 E gguf_init_from_reader: failed to read header
0.00.057.659 E llama_model_load: error loading model: llama_model_loader: failed to load model from /models/a.gguf
0.00.057.770 I srv    operator(): operator(): cleaning up before exit...
0.00.057.901 E srv  server_run_i: exiting due to model loading error
";
    const NO_GGUF: &str = "\
0.00.065.627 E gguf_init_from_reader: invalid magic characters: '????', expected 'GGUF'
0.00.065.919 E srv  server_run_i: exiting due to model loading error
";
    const PORT: &str = "\
0.00.066.803 E srv         start: couldn't bind HTTP server socket, hostname: 127.0.0.1, port: 56983
0.00.066.804 I srv    operator(): operator(): cleaning up before exit...
0.00.066.831 E srv  server_run_i: exiting due to HTTP server error
";
    const FLAG: &str = "error: invalid argument: --no-such-flag\n";
    const VALUE: &str = "\
error while handling argument \"--cache-type-k\": Unsupported cache type: q9

usage:
-ctk,  --cache-type-k TYPE              KV cache data type for K


to show complete usage, run with -h
";

    #[test]
    fn reasons_of_real_runs() {
        let reason = |text: &str| reason(&format!("{START}{text}"));
        assert_eq!(
            reason(MISSING),
            Some(LogReason::FileMissing("/models/it's (new).gguf".into()))
        );
        assert_eq!(reason(CUT_OFF), Some(LogReason::FileDamaged));
        assert_eq!(reason(NO_GGUF), Some(LogReason::FileDamaged));
        assert_eq!(reason(PORT), Some(LogReason::PortInUse));
        assert_eq!(
            reason(FLAG),
            Some(LogReason::UnknownFlag("--no-such-flag".to_owned()))
        );
        assert_eq!(
            reason(VALUE),
            Some(LogReason::BadFlag {
                flag: "--cache-type-k".to_owned(),
                message: "Unsupported cache type: q9".to_owned()
            })
        );
        assert_eq!(reason(""), None);
        assert_eq!(
            reason("x E srv  server_run_i: exiting due to model loading error"),
            Some(LogReason::NotLoaded)
        );
    }

    #[test]
    fn reason_of_the_script() {
        let text = "✗ GGUF nicht gefunden: /models/a b.gguf\n  Modell 'a' ist evtl. noch nicht heruntergeladen.\n";
        let expected = LogReason::FileMissing("/models/a b.gguf".into());
        assert_eq!(reason(text), Some(expected));
    }

    /// Built from the texts in the program files, never seen in a real run
    #[test]
    fn reasons_that_were_never_seen() {
        for text in [
            "ggml_metal_buffer_type_alloc_buffer: error: failed to allocate buffer, size = 17000.00 MiB",
            "ggml_metal_log_allocated_size: failed to allocate Metal buffer of 5 bytes (out of memory)",
            "llama_model_load: error loading model: unable to allocate MTL0 buffer",
            "ggml_metal_synchronize: error: Insufficient Memory",
        ] {
            assert_eq!(reason(text), Some(LogReason::OutOfMemory), "{text}");
        }
        let text = "llama_model_load: error loading model: error loading model architecture: \
                    unknown model architecture: 'qwen9'";
        let expected = LogReason::UnknownArchitecture("qwen9".to_owned());
        assert_eq!(reason(text), Some(expected));
        let text =
            "tensor 'blk.1' data is not within the file bounds, model is corrupted or incomplete";
        assert_eq!(reason(text), Some(LogReason::FileDamaged));
    }

    #[test]
    fn only_what_was_added_counts() {
        let folder = tempfile::tempdir().unwrap();
        let log = folder.path().join("log");
        assert_eq!(end(&log), 0);
        assert!(since(&log, 0).is_err());

        std::fs::write(&log, PORT).unwrap();
        let start = end(&log);
        assert_eq!(since(&log, start).unwrap(), "");
        std::fs::write(&log, format!("{PORT}{FLAG}")).unwrap();
        assert_eq!(since(&log, start).unwrap(), FLAG);
        // Emptied in the meantime
        std::fs::write(&log, FLAG).unwrap();
        assert_eq!(since(&log, start).unwrap(), FLAG);

        let long = "ä".repeat(MAX_BYTES as usize);
        std::fs::write(&log, format!("{long}{FLAG}")).unwrap();
        let text = since(&log, 0).unwrap();
        assert!(text.len() <= MAX_BYTES as usize + 3 && text.ends_with(FLAG));
    }

    #[test]
    fn the_newest_run() {
        let folder = tempfile::tempdir().unwrap();
        let log = folder.path().join("log");
        let run = |text: &str| {
            std::fs::write(&log, text).unwrap();
            last_run(&log).unwrap()
        };
        let old = format!("Binary: /old\nModell: a (a), ctx=1\n{PORT}");
        let new = format!("Binary: /new\nModell: b (b), ctx=1\n{FLAG}");
        assert_eq!(run(&format!("{old}{new}")), new);
        assert_eq!(run(&new), new);
        assert_eq!(run(FLAG), FLAG);
        // Without a line that starts with "Binary:"
        let missing = "✗ GGUF nicht gefunden: /a.gguf\n  Modell 'a' ist evtl. noch …\n";
        assert_eq!(run(&format!("{old}{missing}")), missing);
    }

    #[test]
    fn stopping_is_not_failing() {
        let ready = "0.09.751.247 I srv  server_run_i: model loaded\n";
        let end = "1.29.040.866 I srv    operator(): operator(): cleaning up before exit...\n";
        assert!(was_stopped(&format!("{ready}{end}")));
        assert!(!was_stopped(ready));
        // The same line is also written after an error.
        for text in [CUT_OFF, PORT, MISSING] {
            assert!(!was_stopped(text));
        }
    }

    #[test]
    fn the_started_model() {
        let run = format!("Binary: /x\nModell: qwen3.8-mtp (qwen3.8-27b), ctx=65536\n{PORT}");
        assert_eq!(started_key(&run), Some("qwen3.8-mtp"));
        assert_eq!(started_key(PORT), None);
    }

    #[test]
    fn few_and_short_lines_are_shown() {
        let text: String = (0..100)
            .map(|number| format!("line {number}\n\n"))
            .collect();
        let lines = last_lines(&text);
        assert_eq!(lines.len(), SHOWN_LINES);
        assert_eq!(lines.last().unwrap(), "line 99");
        assert_eq!(
            last_lines(&"ü".repeat(1000))[0].chars().count(),
            SHOWN_CHARACTERS
        );
        assert!(last_lines("").is_empty());
    }
}
