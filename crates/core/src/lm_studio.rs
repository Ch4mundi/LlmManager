//! Loads and unloads MLX models with LM Studio.
//!
//! The state is asked for at the port of LM Studio, because its command line tool `lms` opens LM
//! Studio if it is not running. `lms` only runs after a click of the user.
//!
//! **What the app has loaded** can be recognized by its name in LM Studio: it starts with
//! [`OWN_PREFIX`]. Nothing is remembered, so this is still true after a restart of the app. LM
//! Studio itself uses the key of the model, such as `qwen/qwen3-vl-8b`.
//!
//! Based on LM Studio's documentation of `/api/v1/models` and on the source of `lms` (December
//! 2026). LM Studio updates itself, so everything unknown in an answer means "unknown".

use std::io;
use std::path::PathBuf;
use std::process::{Command, ExitStatus, Stdio};
use std::thread;
use std::time::{Duration, Instant};

use rustix::process::{Pid, Signal, kill_process};
use serde_json::Value;

use crate::control::{self, Cancel, Failure, Outcome, Phase, Reason};
use crate::http::{self, Answer};
use crate::import_zsh::collect;
use crate::llama_log;
use crate::model::{Format, Model, Source};

/// No publisher on Hugging Face has this name, so no key of LM Studio starts like this.
pub const OWN_PREFIX: &str = "llm-manager/";

/// A model that is loaded in LM Studio. `None` means that LM Studio does not say it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Instance {
    /// Its name for `lms unload` and for programs that use the server
    pub identifier: Option<String>,
    /// With how much context it was really loaded
    pub context: Option<u64>,
    /// Name of the model for `lms load`
    pub key: Option<String>,
    pub display_name: Option<String>,
    pub publisher: Option<String>,
    pub size_bytes: Option<u64>,
    pub format: Option<Format>,
    pub is_embedding: bool,
}

impl Instance {
    /// Loaded by this app, also if it was started again since then.
    pub fn is_own(&self) -> bool {
        let identifier = self.identifier.as_deref();
        identifier.is_some_and(|identifier| identifier.starts_with(OWN_PREFIX))
    }

    /// Fits next to a large model.
    pub fn is_minor(&self) -> bool {
        control::is_minor(self.is_embedding, self.size_bytes)
    }

    /// How people know the model
    pub fn name(&self) -> Option<&str> {
        let names = [&self.display_name, &self.key, &self.identifier];
        names.into_iter().find_map(|name| name.as_deref())
    }

    /// Whether these are the files of `model`. LM Studio does not name the files, so without a
    /// known key only the publisher, the format and the exact size together count.
    pub fn is_of(&self, model: &Model) -> bool {
        if model.source != Source::LmStudio {
            return false;
        }
        if let (Some(key), Some(lms_key)) = (&self.key, &model.lms_key) {
            return key == lms_key;
        }
        let publisher = model.id.strip_prefix("lmstudio:");
        let publisher = publisher.and_then(|path| path.split('/').next());
        let same_publisher = match (publisher, &self.publisher) {
            (Some(one), Some(other)) => one.eq_ignore_ascii_case(other),
            _ => false,
        };
        // LM Studio counts a projector to the model, but not a draft model.
        let own_files: u64 = model.files.iter().map(|file| file.size_bytes).sum();
        same_publisher
            && self.format == Some(model.format)
            && [own_files, model.size_bytes]
                .map(Some)
                .contains(&self.size_bytes)
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum State {
    /// Nothing listens on the port: LM Studio does not run, or only without its server.
    Closed,
    /// Something listens, but it does not answer in time.
    Silent,
    /// The answer does not say what is loaded: another program, an unknown version of LM Studio,
    /// or one that asks for a key.
    Unclear,
    Running {
        loaded: Vec<Instance>,
        /// The names of all models that LM Studio could load
        keys: Vec<String>,
    },
}

impl State {
    fn new(answer: Answer) -> Self {
        match answer {
            Answer::Closed => Self::Closed,
            Answer::Silent => Self::Silent,
            Answer::Status { code: 200, body } => Self::parse(&body).unwrap_or(Self::Unclear),
            Answer::Status { .. } => Self::Unclear,
        }
    }

    /// `None` if a single model does not say whether it is loaded. Leaving it out would be
    /// the same as saying "nothing is loaded".
    fn parse(body: &Value) -> Option<Self> {
        let mut loaded = Vec::new();
        let mut keys = Vec::new();
        for model in body["models"].as_array()? {
            let text = |name: &str| model[name].as_str().map(str::to_owned);
            let key = text("key");
            for instance in model["loaded_instances"].as_array()? {
                let identifier = instance["id"].as_str();
                loaded.push(Instance {
                    // `lms` would take a hyphen at the start for an option.
                    identifier: identifier
                        .filter(|id| !id.is_empty() && !id.starts_with('-'))
                        .map(str::to_owned),
                    context: instance["config"]["context_length"].as_u64(),
                    key: key.clone(),
                    display_name: text("display_name"),
                    publisher: text("publisher"),
                    size_bytes: model["size_bytes"].as_u64(),
                    format: match model["format"].as_str() {
                        Some("gguf") => Some(Format::Gguf),
                        Some("mlx") => Some(Format::Mlx),
                        _ => None,
                    },
                    is_embedding: model["type"] == "embedding",
                });
            }
            keys.extend(key);
        }
        Some(Self::Running { loaded, keys })
    }
}

/// What to load.
#[derive(Debug, Clone, Copy)]
pub(crate) struct Wanted<'a> {
    pub key: &'a str,
    pub identifier: &'a str,
    pub context: u64,
}

impl Wanted<'_> {
    /// Whether nothing has to be done, because it is loaded already.
    pub fn is(&self, instance: &Instance) -> bool {
        self.is_model_of(instance)
            && instance
                .context
                .is_none_or(|context| context == self.context)
    }

    fn is_model_of(&self, instance: &Instance) -> bool {
        instance.identifier.as_deref() == Some(self.identifier)
            && instance.key.as_deref().is_none_or(|key| key == self.key)
    }
}

#[derive(Debug, Clone, Copy)]
pub struct Timing {
    /// Between two looks
    pub poll: Duration,
    /// Until LM Studio lists a change that `lms` has reported as done
    pub appear: Duration,
    pub ready: Duration,
    /// Until LM Studio has opened and its server runs. `lms` itself gives up after a minute.
    pub server: Duration,
    pub unload: Duration,
    /// From the request to end until `lms` is forced to
    pub interrupt: Duration,
    /// How long a cancelled load may still turn up as a loaded model
    pub late: Duration,
    /// The longest wait for free memory after a model was unloaded
    pub memory: Duration,
}

impl Default for Timing {
    fn default() -> Self {
        Self {
            poll: Duration::from_millis(500),
            appear: Duration::from_secs(10),
            ready: Duration::from_secs(300),
            server: Duration::from_secs(90),
            unload: Duration::from_secs(60),
            interrupt: Duration::from_secs(3),
            late: Duration::from_secs(15),
            memory: Duration::from_secs(5),
        }
    }
}

/// How a run of `lms` ended, and what it has written about it.
struct Run {
    ended: Ended,
    log: String,
}

enum Ended {
    Exit(ExitStatus),
    Cancelled,
    TimedOut,
}

/// The result of [`LmStudio::load`].
pub(crate) struct Loading {
    pub result: Result<Outcome, Failure>,
    /// Nobody knows whether LM Studio has really stopped loading.
    pub may_appear: bool,
}

#[derive(Debug, Clone)]
pub struct LmStudio {
    lms: PathBuf,
    port: u16,
    timing: Timing,
}

impl LmStudio {
    /// The program and the port have no default, so a test cannot reach the real LM Studio.
    pub fn new(lms: PathBuf, port: u16, timing: Timing) -> Self {
        #[cfg(test)]
        {
            assert!(
                ![8080, 1234, 11434].contains(&port),
                "tests need a port of their own"
            );
            let real = crate::paths::Paths::real().unwrap().lms();
            assert!(lms != real, "tests need a fake lms");
        }
        Self { lms, port, timing }
    }

    pub fn port(&self) -> u16 {
        self.port
    }

    pub(crate) fn timing(&self) -> Timing {
        self.timing
    }

    /// Changes nothing and never starts LM Studio.
    pub fn status(&self) -> State {
        match http::get(self.port, "/api/v1/models") {
            Ok(answer) => State::new(answer),
            // Only if the app itself has no resources left to ask
            Err(_) => State::Silent,
        }
    }

    /// What `lms ls --json` says about the models that are there. `None` if LM Studio does not run,
    /// because `lms` would open it.
    pub(crate) fn list(&self) -> Option<Vec<u8>> {
        let State::Running { .. } = self.status() else {
            return None;
        };
        let mut child = Command::new(&self.lms)
            .args(["ls", "--json"])
            .env("NO_COLOR", "1")
            .env_remove("LMS_API_SERVER_INFO_PATH")
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .spawn()
            .ok()?;
        let output = collect(child.stdout.take());
        let output = output.recv_timeout(self.timing.appear);
        // It has written everything, or it takes too long.
        let _ = child.kill();
        let _ = child.wait();
        output.ok()
    }

    /// `None` if LM Studio does not say it.
    fn is_loaded(&self, identifier: &str) -> Option<bool> {
        match self.status() {
            State::Closed => Some(false),
            State::Silent | State::Unclear => None,
            State::Running { loaded, .. } => Some(
                loaded
                    .iter()
                    .any(|instance| instance.identifier.as_deref() == Some(identifier)),
            ),
        }
    }

    /// The loaded model with this name
    pub(crate) fn find(&self, identifier: &str) -> Option<Instance> {
        let State::Running { loaded, .. } = self.status() else {
            return None;
        };
        loaded
            .into_iter()
            .find(|instance| instance.identifier.as_deref() == Some(identifier))
    }

    /// What can be checked while another model is still running
    pub(crate) fn check(&self) -> Result<(), Failure> {
        if self.lms.is_file() {
            Ok(())
        } else {
            Err(Reason::LmsMissing(self.lms.clone()).into())
        }
    }

    /// Opens LM Studio in the background if necessary and starts its server, only for programs on
    /// this Mac. Returns `false` if the user has cancelled it.
    pub(crate) fn start_server(&self, cancel: &Cancel) -> Result<bool, Failure> {
        let port = self.port.to_string();
        let arguments = ["server", "start", "--bind", "127.0.0.1", "--port", &port];
        let run = self.run(&arguments, Stdio::null(), self.timing.server, cancel)?;
        if let Ended::Cancelled = run.ended {
            return Ok(false);
        }
        let start = Instant::now();
        loop {
            if cancel.is_cancelled() {
                return Ok(false);
            }
            match self.status() {
                State::Running { .. } => return Ok(true),
                State::Unclear => return Err(Reason::LmStudioUnclear.into()),
                State::Closed | State::Silent => {}
            }
            let succeeded = matches!(run.ended, Ended::Exit(status) if status.success());
            if !succeeded || start.elapsed() >= self.timing.appear {
                return Err(failure(Reason::LmStudioNotStarted, &run.log));
            }
            thread::sleep(self.timing.poll);
        }
    }

    /// Everything that is loaded, if LM Studio knows the model that is wanted. Directly after LM
    /// Studio was opened, its list may not be complete. `None` if the user has cancelled.
    ///
    /// The key must be right: `lms load -y` takes a similar model if it does not know the key.
    pub(crate) fn look_up(
        &self,
        wanted: &Wanted,
        has_just_started: bool,
        cancel: &Cancel,
    ) -> Result<Option<Vec<Instance>>, Failure> {
        let start = Instant::now();
        loop {
            if cancel.is_cancelled() {
                return Ok(None);
            }
            let State::Running { loaded, keys } = self.status() else {
                return Err(Reason::LmStudioUnclear.into());
            };
            // `lms` would take a hyphen at the start for an option.
            if !wanted.key.starts_with('-') && keys.iter().any(|key| key == wanted.key) {
                return Ok(Some(loaded));
            }
            if !has_just_started || start.elapsed() >= self.timing.appear {
                return Err(Reason::UnknownToLmStudio(wanted.key.to_owned()).into());
            }
            thread::sleep(self.timing.poll);
        }
    }

    /// Loads the model and waits until it is there with the wanted context. After an error or a
    /// cancellation it is unloaded again, as far as LM Studio already lists it.
    ///
    /// `stdin` is only held open by `lms`, there is nothing to read.
    pub(crate) fn load(
        &self,
        wanted: &Wanted,
        stdin: Stdio,
        cancel: &Cancel,
        progress: &dyn Fn(Phase),
    ) -> Result<Loading, Failure> {
        progress(Phase::Loading);
        let context = wanted.context.to_string();
        let run = self.run(
            &[
                "load",
                wanted.key,
                // Without it, LM Studio takes its own default of 8192.
                "-c",
                &context,
                "--identifier",
                wanted.identifier,
                // Without questions. There is nobody at this terminal to answer them.
                "-y",
            ],
            stdin,
            self.timing.ready,
            cancel,
        )?;
        let (result, is_settled) = match run.ended {
            Ended::Cancelled => (Ok(Outcome::Cancelled), false),
            Ended::TimedOut => (Err(failure(Reason::TimedOut, &run.log)), false),
            Ended::Exit(status) if !status.success() => match known_reason(&run.log, wanted.key) {
                Some(reason) => (Err(failure(reason, &run.log)), true),
                // Maybe only the connection between `lms` and LM Studio was lost.
                None => (Err(failure(Reason::LmStudioFailed, &run.log)), false),
            },
            Ended::Exit(_) => match self.wait_until_loaded(wanted, cancel) {
                Ok(true) => {
                    return Ok(Loading {
                        result: Ok(Outcome::Ready),
                        may_appear: false,
                    });
                }
                Ok(false) => (Ok(Outcome::Cancelled), false),
                Err(reason) => (Err(failure(reason, &run.log)), false),
            },
        };

        progress(Phase::CleaningUp);
        let found = self.find(wanted.identifier);
        if let Some(instance) = &found {
            self.unload(instance)?;
        }
        Ok(Loading {
            result,
            may_appear: !is_settled && found.is_none(),
        })
    }

    /// `lms` says that the model is loaded. Is it the right one, and with the wanted context?
    /// `false` if the user has cancelled.
    fn wait_until_loaded(&self, wanted: &Wanted, cancel: &Cancel) -> Result<bool, Reason> {
        let start = Instant::now();
        loop {
            if cancel.is_cancelled() {
                return Ok(false);
            }
            if let Some(instance) = self.find(wanted.identifier) {
                if !wanted.is_model_of(&instance) {
                    return Err(Reason::LmStudioFailed);
                }
                return match instance.context {
                    Some(found) if found < wanted.context => Err(Reason::SmallerContext {
                        wanted: wanted.context,
                        found,
                    }),
                    // If LM Studio does not name the context, the window says so.
                    _ => Ok(true),
                };
            }
            if start.elapsed() >= self.timing.appear {
                return Err(Reason::LmStudioFailed);
            }
            thread::sleep(self.timing.poll);
        }
    }

    /// Unloads this one model and waits until it is gone. Does nothing if it is not there any more.
    pub(crate) fn unload(&self, instance: &Instance) -> Result<(), Failure> {
        let Some(identifier) = instance.identifier.as_deref() else {
            return Err(Reason::NotUnloaded.into());
        };
        // `lms` would open LM Studio again if it has quit in the meantime.
        match self.is_loaded(identifier) {
            Some(true) => {}
            Some(false) => return Ok(()),
            None => return Err(Reason::LmStudioUnclear.into()),
        }
        let never = Cancel::default();
        let arguments = ["unload", identifier];
        let run = self.run(&arguments, Stdio::null(), self.timing.unload, &never)?;
        // The exit code says nothing: `lms` also succeeds if it does not find the model.
        let start = Instant::now();
        loop {
            if self.is_loaded(identifier) == Some(false) {
                return Ok(());
            }
            if start.elapsed() >= self.timing.appear {
                return Err(failure(Reason::NotUnloaded, &run.log));
            }
            thread::sleep(self.timing.poll);
        }
    }

    /// Runs `lms` without a shell. A cancellation has the same effect as Control and C in the
    /// terminal, which `lms` passes on to LM Studio.
    fn run(
        &self,
        arguments: &[&str],
        stdin: Stdio,
        timeout: Duration,
        cancel: &Cancel,
    ) -> Result<Run, Failure> {
        let system = |error: io::Error| Reason::System(format!("{}: {error}", self.lms.display()));
        let mut child = Command::new(&self.lms)
            .args(arguments)
            .env("NO_COLOR", "1")
            .env("FORCE_COLOR", "0")
            // Would lead `lms` to another LM Studio than the one that was asked for its state.
            .env_remove("LMS_API_SERVER_INFO_PATH")
            .stdin(stdin)
            // Only a moving progress bar. All messages go to the other stream.
            .stdout(Stdio::null())
            .stderr(Stdio::piped())
            .spawn()
            .map_err(system)?;
        let messages = collect(child.stderr.take());

        let start = Instant::now();
        let mut ended = None;
        let mut interrupted = start;
        let status = loop {
            if let Some(status) = child.try_wait().map_err(system)? {
                break status;
            }
            if ended.is_none() {
                if cancel.is_cancelled() {
                    ended = Some(Ended::Cancelled);
                } else if start.elapsed() >= timeout {
                    ended = Some(Ended::TimedOut);
                }
                if ended.is_some() {
                    interrupted = Instant::now();
                    // Fails only if it has ended in the meantime.
                    let _ = kill_process(Pid::from_child(&child), Signal::INT);
                }
            } else if interrupted.elapsed() >= self.timing.interrupt {
                let _ = child.kill();
            }
            // Shorter than between two looks: this costs LM Studio nothing.
            thread::sleep(self.timing.poll.min(Duration::from_millis(50)));
        };
        // Not for long, because another program could keep the stream open.
        let messages = messages.recv_timeout(Duration::from_millis(500));
        Ok(Run {
            ended: ended.unwrap_or(Ended::Exit(status)),
            log: plain(&String::from_utf8_lossy(&messages.unwrap_or_default())),
        })
    }
}

fn failure(reason: Reason, log: &str) -> Failure {
    Failure {
        reason,
        log: llama_log::last_lines(log),
    }
}

/// Why `lms load` has failed, if its message is known. Then LM Studio itself has given up.
///
/// The texts are from the program files of LM Studio and `lms` (December 2026). None of them was
/// seen in a real run.
fn known_reason(log: &str, key: &str) -> Option<Reason> {
    // The messages are wrapped into lines.
    let words: Vec<&str> = log.split_whitespace().collect();
    let text = words.join(" ").to_lowercase();
    let contains = |texts: &[&str]| texts.iter().any(|part| text.contains(part));
    if contains(&[
        "insufficient system resources",
        "insufficient memory",
        "not enough memory",
        "out of memory",
    ]) {
        Some(Reason::OutOfMemory)
    } else if contains(&["model not found", "no model found that matches"]) {
        Some(Reason::UnknownToLmStudio(key.to_owned()))
    } else {
        None
    }
}

/// Without the codes that move the cursor and change colors in a terminal
fn plain(text: &str) -> String {
    let mut plain = String::with_capacity(text.len());
    let mut characters = text.chars();
    while let Some(character) = characters.next() {
        match character {
            '\u{1b}' => {
                // `ESC [ 32 m`: everything up to the first letter
                characters.find(char::is_ascii_alphabetic);
            }
            '\r' => plain.push('\n'),
            _ => plain.push(character),
        }
    }
    plain
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;
    use crate::model::{ModelFile, Status};

    fn state(body: Value) -> State {
        State::new(Answer::Status { code: 200, body })
    }

    fn loaded(body: Value) -> Vec<Instance> {
        match state(body) {
            State::Running { loaded, .. } => loaded,
            other => panic!("{other:?}"),
        }
    }

    /// From LM Studio's documentation of `/api/v1/models` (December 2026), shortened
    fn documented() -> Value {
        json!({"models": [
            {
                "type": "llm",
                "publisher": "lmstudio-community",
                "key": "gemma-3-270m-it-qat",
                "display_name": "Gemma 3 270m Instruct Qat",
                "size_bytes": 241_410_208,
                "loaded_instances": [{
                    "id": "gemma-3-270m-it-qat",
                    "config": {
                        "context_length": 4096,
                        "eval_batch_size": 512,
                        "flash_attention": false,
                        "offload_kv_cache_to_gpu": true
                    }
                }],
                "max_context_length": 32_768,
                "format": "gguf"
            },
            {
                "type": "embedding",
                "publisher": "gaianet",
                "key": "text-embedding-nomic-embed-text-v1.5-embedding",
                "display_name": "Nomic Embed Text v1.5",
                "size_bytes": 274_290_560,
                "loaded_instances": [],
                "max_context_length": 2048,
                "format": "gguf"
            }
        ]})
    }

    #[test]
    fn the_documented_answer() {
        let expected = Instance {
            identifier: Some("gemma-3-270m-it-qat".to_owned()),
            context: Some(4096),
            key: Some("gemma-3-270m-it-qat".to_owned()),
            display_name: Some("Gemma 3 270m Instruct Qat".to_owned()),
            publisher: Some("lmstudio-community".to_owned()),
            size_bytes: Some(241_410_208),
            format: Some(Format::Gguf),
            is_embedding: false,
        };
        assert!(!expected.is_own() && !expected.is_minor());
        assert_eq!(loaded(documented()), [expected]);
    }

    #[test]
    fn missing_and_unknown_fields_are_unknown() {
        let of = |instance: Value| {
            let mut loaded = loaded(json!({"models": [
                {"format": "new", "type": 7, "loaded_instances": [instance]}
            ]}));
            loaded.remove(0)
        };
        for instance in [
            json!({}),
            json!(5),
            json!({"id": "", "config": 1}),
            json!({"id": 7, "config": {"context_length": "4096"}}),
            json!({"id": "-y", "config": {"context_length": -1}}),
        ] {
            let instance = of(instance);
            assert_eq!(instance.identifier, None);
            assert_eq!(instance.context, None);
            assert_eq!(instance.name(), None);
            assert_eq!(instance.format, None);
            assert!(!instance.is_own() && !instance.is_minor() && !instance.is_embedding);
        }

        // Not one of these may look like "nothing is loaded".
        for body in [
            Value::Null,
            json!([]),
            json!({"data": []}),
            json!({"models": {}}),
            json!({"models": [{"key": "a"}]}),
            json!({"models": [{"key": "a", "loaded_instances": 1}]}),
        ] {
            assert_eq!(state(body), State::Unclear);
        }
        let nothing = State::Running {
            loaded: Vec::new(),
            keys: Vec::new(),
        };
        assert_eq!(state(json!({"models": []})), nothing);
    }

    #[test]
    fn finds_the_files_of_an_instance() {
        let file = |size_bytes| ModelFile {
            path: "/a".into(),
            size_bytes,
            also_used_by: Vec::new(),
        };
        let model = |lms_key: Option<&str>| Model {
            id: "lmstudio:Unsloth/Qwen-GGUF/Qwen-Q4.gguf".to_owned(),
            name: "Qwen".to_owned(),
            source: Source::LmStudio,
            format: Format::Gguf,
            files: vec![file(60), file(40)],
            helpers: Vec::new(),
            shared: Vec::new(),
            size_bytes: 110,
            quantization: None,
            architecture: None,
            max_context: None,
            status: Status::Ready,
            lms_key: lms_key.map(str::to_owned),
            gguf: None,
            mlx: None,
        };
        let instance = |size_bytes| Instance {
            identifier: Some("qwen".to_owned()),
            context: None,
            key: Some("qwen".to_owned()),
            display_name: None,
            publisher: Some("unsloth".to_owned()),
            size_bytes: Some(size_bytes),
            format: Some(Format::Gguf),
            is_embedding: false,
        };
        // With and without the projector
        assert!(instance(100).is_of(&model(None)));
        assert!(instance(110).is_of(&model(None)));
        assert!(!instance(60).is_of(&model(None)));
        // A key says more than the size.
        assert!(instance(1).is_of(&model(Some("qwen"))));
        assert!(!instance(100).is_of(&model(Some("qwen-2"))));

        let other = |change: fn(&mut Instance)| {
            let mut instance = instance(100);
            change(&mut instance);
            instance
        };
        assert!(!other(|i| i.publisher = None).is_of(&model(None)));
        assert!(!other(|i| i.publisher = Some("google".to_owned())).is_of(&model(None)));
        assert!(!other(|i| i.format = Some(Format::Mlx)).is_of(&model(None)));
        assert!(!other(|i| i.size_bytes = None).is_of(&model(None)));
        let ollama = Model {
            source: Source::Ollama,
            ..model(None)
        };
        assert!(!instance(100).is_of(&ollama));
    }

    #[test]
    fn known_messages_of_lms() {
        // Like in the program files, with the line breaks of a terminal
        let guardrail = "Error: Model loading was stopped due to insufficient system\n  resources. \
                         Under the current settings, this model requires ...";
        let reason = |log: &str| known_reason(log, "a/b");
        assert_eq!(reason(guardrail), Some(Reason::OutOfMemory));
        assert_eq!(
            reason("Model not found\n\nNo model found that matches model key \"a/b\"."),
            Some(Reason::UnknownToLmStudio("a/b".to_owned()))
        );
        assert_eq!(reason("Error: connection lost"), None);
        assert_eq!(reason(""), None);
    }

    #[test]
    fn terminal_codes_are_removed() {
        let text = "\u{1b}[31mError\u{1b}[39m: a\r\u{1b}[Kb\u{1b}[?25h\n";
        assert_eq!(plain(text), "Error: a\nb\n");
        assert_eq!(plain("\u{1b}"), "");
    }
}
