//! Hugging Face for the tests of this screen, on this Mac and with answers that can be held back.

use std::sync::{Arc, Condvar, Mutex, MutexGuard, PoisonError};

use super::fake_hugging_face::{FakeHuggingFace, Reply};
use crate::testing::gguf_header;

pub const SHA: &str = "a483e9e6cbd595906af30beda3187c2663a1118c";
/// The recorded lists of files, with the real sizes
pub const QWEN36: &str =
    include_str!("../../../../core/tests/fixtures/hugging_face/qwen3.6-files.json");
pub const QWEN4: &str =
    include_str!("../../../../core/tests/fixtures/hugging_face/qwen4-files.json");
const VL_FILES: &str =
    include_str!("../../../../core/tests/fixtures/hugging_face/qwen3-vl-files.json");
const VL_CONFIG: &str =
    include_str!("../../../../core/tests/fixtures/hugging_face/qwen3-vl-config.json");

/// One entry of a search
pub fn hit(repo: &str, more: &str) -> String {
    format!(r#"{{"id": "{repo}", "sha": "{SHA}"{more}}}"#)
}

/// Everything that Hugging Face says about a usual model
pub fn full_hit(repo: &str, parameters: u64, downloads: u64) -> String {
    let more = format!(
        r#", "tags": ["gguf", "license:apache-2.0"], "downloads": {downloads}, "likes": 7,
        "gated": false, "lastModified": "2026-04-20T12:42:25.000Z", "gguf": {{"total": {parameters}}}"#
    );
    hit(repo, &more)
}

pub fn list(hits: &[String]) -> Reply {
    Reply::ok(format!("[{}]", hits.join(",")))
}

/// A list of files with these paths and sizes
pub fn files(files: &[(&str, u64)]) -> String {
    let files = files
        .iter()
        .map(|(path, size)| format!(r#"{{"type": "file", "path": "{path}", "size": {size}}}"#));
    format!("[{}]", files.collect::<Vec<_>>().join(","))
}

#[derive(Default)]
struct Script {
    /// Answers to paths that contain a text. The last one counts.
    answers: Vec<(String, Reply)>,
    /// Requests with one of these texts in their path wait.
    held: Vec<String>,
    /// Paths of requests that have waited or still do
    waited: Vec<String>,
}

#[derive(Default)]
struct Shared {
    script: Mutex<Script>,
    changed: Condvar,
}

impl Shared {
    fn script(&self) -> MutexGuard<'_, Script> {
        self.script.lock().unwrap_or_else(PoisonError::into_inner)
    }

    fn answer(&self, path: &str) -> Reply {
        let is_in_path = |text: &String| path.contains(text.as_str());
        let mut script = self.script();
        if script.held.iter().any(is_in_path) {
            script.waited.push(path.to_owned());
        }
        while script.held.iter().any(is_in_path) {
            let woken = self.changed.wait(script);
            script = woken.unwrap_or_else(PoisonError::into_inner);
        }
        let mut answers = script.answers.iter().rev();
        let own = answers.find(|(text, _)| is_in_path(text));
        own.map_or_else(|| usual_answer(path), |(_, reply)| reply.clone())
    }
}

/// Two models with many versions, one with a single version, and one for LM Studio
fn usual_answer(path: &str) -> Reply {
    let path = path.split('?').next().unwrap();
    if path == "/api/models" {
        return list(&[
            full_hit("unsloth/Qwen3.6-35B-A3B-GGUF", 34_660_610_688, 2_253_750),
            full_hit("unsloth/Qwen4-35B-A3B-GGUF", 77_123_456_789, 1),
            hit("a/Small-GGUF", r#", "tags": ["gguf"]"#),
            hit(
                "google/gemma-3-4b-it-qat-q4_0-gguf",
                r#", "tags": ["gguf", "license:gemma"], "gated": "manual", "downloads": 1473"#,
            ),
        ]);
    }
    let files = match path {
        _ if path.contains("Qwen3.6-") => QWEN36.to_owned(),
        _ if path.contains("Qwen4-") => QWEN4.to_owned(),
        _ if path.contains("VL-8B") => VL_FILES.to_owned(),
        _ if path.contains("gemma-3-4b") => files(&[("gemma-3-4b-it-q4_0.gguf", 3_155_051_328)]),
        _ => files(&[("Small-Q8_0.gguf", 7_000_000_000)]),
    };
    if path.contains("/tree/") {
        return Reply::ok(files);
    }
    if path.ends_with("/config.json") {
        return Reply::ok(VL_CONFIG);
    }
    file(path, &files, "qwen35moe")
}

/// The start of a file from the list. After that nothing more comes, as if the rest took hours.
pub fn file(path: &str, files: &str, architecture: &str) -> Reply {
    let name = path.rsplit('/').next().unwrap();
    let entry = files
        .split('}')
        .find(|entry| entry.contains(&format!("{name}\"")));
    let (_, size) = entry.unwrap().split_once("\"size\":").unwrap();
    let digits = size.trim().chars().take_while(char::is_ascii_digit);
    let size: u64 = digits.collect::<String>().parse().unwrap();

    let part = |number: u32| {
        [
            ("split.no", number),
            ("split.count", 2),
            ("split.tensors.count", 42),
        ]
    };
    let header = if name.contains("-00001-of-") {
        gguf_header(architecture, &part(0), None)
    } else if name.contains("-of-") {
        // The table is all there is in the later part.
        gguf_header(architecture, &part(1), Some(size - 1024))
    } else {
        gguf_header(architecture, &[], None)
    };
    Reply {
        length: Some(size),
        hangs: true,
        ..Reply::ok(header)
    }
}

pub struct Hub {
    server: FakeHuggingFace,
    shared: Arc<Shared>,
}

impl Hub {
    pub fn start() -> Self {
        let shared = Arc::<Shared>::default();
        let server = {
            let shared = Arc::clone(&shared);
            FakeHuggingFace::start(move |path| shared.answer(path))
        };
        Self { server, shared }
    }

    pub fn address(&self) -> &str {
        self.server.address()
    }

    /// The paths of all requests that were answered
    pub fn paths(&self) -> Vec<String> {
        self.server.paths()
    }

    /// How many of them contain this text
    pub fn count(&self, text: &str) -> usize {
        let paths = self.paths();
        paths.iter().filter(|path| path.contains(text)).count()
    }

    /// From now on, requests with this text in their path get this answer.
    pub fn answer(&self, text: &str, reply: Reply) {
        self.shared.script().answers.push((text.to_owned(), reply));
    }

    /// Back to the usual answers
    pub fn answer_as_usual(&self) {
        self.shared.script().answers.clear();
    }

    /// Requests with this text in their path wait until [`Self::release`].
    pub fn hold(&self, text: &str) {
        self.shared.script().held.push(text.to_owned());
    }

    /// Whether a request with this text has come and was held
    pub fn has_held(&self, text: &str) -> bool {
        let script = self.shared.script();
        script.waited.iter().any(|path| path.contains(text))
    }

    /// Lets only the requests with this text go on.
    pub fn release_only(&self, text: &str) {
        self.shared.script().held.retain(|held| held != text);
        self.shared.changed.notify_all();
    }

    pub fn release(&self) {
        self.shared.script().held.clear();
        self.shared.changed.notify_all();
    }
}

/// Else the app would wait for an answer when it ends.
impl Drop for Hub {
    fn drop(&mut self) {
        self.release();
    }
}
