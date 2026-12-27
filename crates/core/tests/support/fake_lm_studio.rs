//! Stands in for LM Studio and Ollama, so no test can reach the real ones: a script that takes the
//! same arguments as `lms`, and web servers on free ports that say what is loaded. They only pass
//! questions on to a [`World`] inside the test.
//!
//! Both crates include this file with `#[path]`, next to `fake_launchd.rs`.

use std::fs;
use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};

use super::fake_launchd::{Journal, Server, Talk, close, free_port, listen, write};

/// What `lms load` does.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Load {
    /// Is done after `lms` has asked this many times.
    Works(usize),
    /// Also done, but LM Studio has chosen another context, or it does not name it.
    WithContext(Option<u64>),
    /// Says that it is done, but nothing is loaded.
    Lies,
    Never,
    /// Ends with this text.
    Fails(&'static str),
}

/// What LM Studio does with a load that is still running when `lms` ends.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Cancelled {
    Stops,
    /// Finishes it after its list was asked for this many times.
    GoesOn(usize),
}

#[derive(Debug, Clone)]
pub struct FakeModel {
    pub key: String,
    pub publisher: String,
    pub name: String,
    pub format: &'static str,
    pub size_bytes: u64,
    pub is_embedding: bool,
    /// What `lms ls` says about its place
    pub path: String,
    /// Name and context
    pub instances: Vec<(String, Option<u64>)>,
}

impl FakeModel {
    /// A model for text that is not loaded
    pub fn new(key: &str, format: &'static str, path: &str) -> Self {
        Self {
            key: key.to_owned(),
            publisher: "community".to_owned(),
            name: key.to_owned(),
            format,
            size_bytes: 5_000_000_000,
            is_embedding: false,
            path: path.to_owned(),
            instances: Vec::new(),
        }
    }
}

pub struct World {
    /// Whether the server of LM Studio listens
    pub runs: bool,
    pub models: Vec<FakeModel>,
    pub load: Load,
    pub cancelled: Cancelled,
    /// `lms unload` says that it is done, but the model stays.
    pub ignores_unload: bool,
    /// Without it, `lms server start` fails.
    pub can_start: bool,
    /// The model itself. Without it, no question to a model is expected.
    pub talk: Option<Talk>,
    /// How much every model can think, as `allowed_options` in JSON. `None`: not at all
    pub thinking: Option<&'static str>,
    /// Answer to the question for the models, in place of the right one
    pub answer: Option<(u16, String)>,
    /// Answer of Ollama. `None`: it does not run.
    pub ollama: Option<String>,
    /// Every call of `lms`, without repetitions while it waits
    pub calls: Vec<String>,
    /// Paths of all web requests
    pub requests: Vec<String>,
    /// What was loaded and unloaded, in the right order. Can be shared with other programs.
    pub journal: Journal,
    waits: usize,
    /// A load that goes on without `lms`: how many questions are left, key, name, context
    late: Option<(usize, String, String, u64)>,
    port: u16,
    ollama_port: u16,
    servers: [Option<Server>; 2],
    /// Their threads may wait for the world, so they are only dropped while nobody holds it.
    ended: Vec<Server>,
}

impl World {
    /// Loads a model like a click in LM Studio, or like a request to its server.
    pub fn load(&mut self, key: &str, name: &str, context: Option<u64>) {
        let model = self.models.iter_mut().find(|model| model.key == key);
        let instances = &mut model.unwrap().instances;
        instances.push((name.to_owned(), context));
        write(&self.journal, format!("+ {name}"));
    }

    pub fn loaded(&self) -> Vec<&str> {
        let instances = self.models.iter().flat_map(|model| &model.instances);
        instances.map(|(name, _)| name.as_str()).collect()
    }

    /// The exit code and the messages of `lms`, or `None` while it has to wait
    fn lms(&mut self, arguments: &[&str]) -> Option<(i32, String)> {
        let call = arguments.join(" ");
        if self.calls.last() != Some(&call) || self.waits == 0 {
            self.calls.push(call);
        }
        // The real one opens LM Studio for all of these.
        if arguments[0] != "server" {
            assert!(self.runs, "lms was used while LM Studio was not running");
        }
        match arguments {
            ["server", "start", "--bind", "127.0.0.1", "--port", port] => {
                assert_eq!(*port, self.port.to_string());
                if !self.can_start {
                    return Some((1, "Error: Failed to start the server\n".to_owned()));
                }
                self.runs = true;
                Some((0, "Success! Server is now running\n".to_owned()))
            }
            ["load", key, "-c", context, "--identifier", name, "-y"] => {
                let context = context.parse().unwrap();
                self.lms_load(key, name, context)
            }
            ["ls", "--json"] => {
                let models: Vec<String> = self.models.iter().map(listed).collect();
                Some((0, format!("[{}]", models.join(","))))
            }
            ["unload", name] => {
                assert!(!name.is_empty() && !name.starts_with('-'));
                let text = if self.unload(name) {
                    format!("Model \"{name}\" unloaded.\n")
                } else {
                    "Model Not Found\n".to_owned()
                };
                Some((0, text))
            }
            _ => panic!("unknown call of lms: {arguments:?}"),
        }
    }

    fn lms_load(&mut self, key: &str, name: &str, context: u64) -> Option<(i32, String)> {
        let is_known = self.models.iter().any(|model| model.key == key);
        assert!(is_known, "the real lms would load a similar model");
        self.waits += 1;
        let done = (0, "Model loaded successfully in 1.00s.\n".to_owned());
        let result = match self.load {
            Load::Works(waits) if self.waits > waits => {
                self.load(key, name, Some(context));
                done
            }
            Load::WithContext(context) => {
                self.load(key, name, context);
                done
            }
            Load::Lies => done,
            Load::Fails(text) => (1, text.to_owned()),
            Load::Works(_) | Load::Never => return None,
        };
        self.waits = 0;
        Some(result)
    }

    /// `lms` got the signal of Control and C.
    fn interrupted(&mut self, arguments: &[&str]) {
        self.waits = 0;
        self.calls.push("interrupted".to_owned());
        if let ["load", key, "-c", context, "--identifier", name, "-y"] = arguments
            && let Cancelled::GoesOn(questions) = self.cancelled
        {
            let context = context.parse().unwrap();
            self.late = Some((questions, (*key).to_owned(), (*name).to_owned(), context));
        }
    }

    fn unload(&mut self, name: &str) -> bool {
        if self.ignores_unload {
            return true;
        }
        let mut is_known = false;
        for model in &mut self.models {
            let before = model.instances.len();
            model.instances.retain(|(other, _)| other != name);
            is_known |= model.instances.len() < before;
        }
        if is_known {
            write(&self.journal, format!("- {name}"));
        }
        is_known
    }

    fn answer(&mut self, path: &str) -> (u16, String) {
        self.requests.push(path.to_owned());
        // Any other request could load a model in the real LM Studio.
        assert_eq!(path, "/api/v1/models");
        match self.late.take() {
            Some((0, key, name, context)) => self.load(&key, &name, Some(context)),
            Some((left, key, name, context)) => self.late = Some((left - 1, key, name, context)),
            None => {}
        }
        if let Some(answer) = &self.answer {
            return answer.clone();
        }
        let models = self.models.iter().map(|model| json(model, self.thinking));
        let models: Vec<String> = models.collect();
        (200, format!(r#"{{"models":[{}]}}"#, models.join(",")))
    }
}

/// Like `lms ls --json` (December 2026), as far as anybody reads it
fn listed(model: &FakeModel) -> String {
    let kind = if model.is_embedding {
        "embedding"
    } else {
        "llm"
    };
    // LM Studio has two words for the same.
    let format = match model.format {
        "mlx" => "safetensors",
        other => other,
    };
    format!(
        r#"{{"type":"{kind}","modelKey":"{}","format":"{format}","path":"{}","sizeBytes":{}}}"#,
        model.key, model.path, model.size_bytes
    )
}

/// Like LM Studio's documentation of `/api/v1/models`
fn json(model: &FakeModel, thinking: Option<&str>) -> String {
    let instances: Vec<String> = model
        .instances
        .iter()
        .map(|(name, context)| {
            let context = context.map(|context| format!(r#""context_length":{context}"#));
            let config = context.unwrap_or_default();
            format!(r#"{{"id":"{name}","engine":"mlx-llm","config":{{{config}}}}}"#)
        })
        .collect();
    let thinking = thinking
        .map(|options| format!(r#","reasoning":{{"allowed_options":{options},"default":"on"}}"#));
    let thinking = thinking.unwrap_or_default();
    format!(
        r#"{{"type":"{}","publisher":"{}","key":"{}","display_name":"{}","size_bytes":{},"format":"{}","max_context_length":262144,"loaded_instances":[{}],"capabilities":{{"trained_for_tool_use":true{thinking}}}}}"#,
        if model.is_embedding {
            "embedding"
        } else {
            "llm"
        },
        model.publisher,
        model.key,
        model.name,
        model.size_bytes,
        model.format,
        instances.join(",")
    )
}

pub struct FakeLmStudio {
    pub lms: PathBuf,
    pub port: u16,
    pub ollama_port: u16,
    world: Arc<Mutex<World>>,
    _control: Server,
}

impl FakeLmStudio {
    /// Writes the script below `home`. LM Studio runs, but Ollama does not.
    pub fn install(home: &Path, models: Vec<FakeModel>) -> Self {
        let (port, ollama_port) = (free_port(), free_port());
        let world = Arc::new(Mutex::new(World {
            runs: true,
            models,
            load: Load::Works(2),
            cancelled: Cancelled::Stops,
            ignores_unload: false,
            can_start: true,
            talk: None,
            thinking: None,
            answer: None,
            ollama: None,
            calls: Vec::new(),
            requests: Vec::new(),
            journal: Journal::default(),
            waits: 0,
            late: None,
            port,
            ollama_port,
            servers: [None, None],
            ended: Vec::new(),
        }));
        sync_ports(&world);

        let for_control = Arc::clone(&world);
        let control = Server::start(listen(0), move |path, body| {
            let arguments: Vec<&str> = body.split(' ').collect();
            let answer = if path == "/interrupted" {
                lock(&for_control).interrupted(&arguments);
                None
            } else {
                lock(&for_control).lms(&arguments)
            };
            sync_ports(&for_control);
            let answer = answer.map(|(code, text)| format!("{code}\n{text}"));
            (200, answer.unwrap_or_else(|| "wait\n".to_owned()))
        });
        // Asks again and again. If the test is gone, there is no answer, and the script ends too.
        //
        // Not a shell script: `/bin/sh` loses the signal of Control and C about once in 2000 times,
        // and it cannot react to it at all if the tests were started with `&` in a script. The real
        // `lms` is no shell script either.
        let lms = home.join("fake-lms");
        let script = r#"#!/usr/bin/perl
use strict;
use IO::Socket::INET;
use POSIX ':signal_h';

# The signal has to wait until a question is answered.
my $control_c = POSIX::SigSet->new(SIGINT);
sigprocmask(SIG_BLOCK, $control_c);
my $is_interrupted = 0;
$SIG{INT} = sub { $is_interrupted = 1 };

sub ask {
    my $server = IO::Socket::INET->new(PeerAddr => '127.0.0.1', PeerPort => PORT) or exit 99;
    my ($call, $end) = ("@ARGV", "\r\n");
    my $length = length $call;
    print $server "POST /$_[0] HTTP/1.1${end}Content-Length: $length$end$end$call";
    local $/;
    my ($head, $answer) = split /$end$end/, <$server> // '', 2;
    return $answer // exit 99;
}

while (1) {
    my ($code, $text) = split /\n/, ask(''), 2;
    if ($code ne 'wait') {
        print { $ARGV[0] eq 'ls' ? *STDOUT : *STDERR } $text;
        exit $code;
    }
    sigprocmask(SIG_UNBLOCK, $control_c);
    select undef, undef, undef, 0.01;
    sigprocmask(SIG_BLOCK, $control_c);
    if ($is_interrupted) {
        ask('interrupted');
        print STDERR "Load cancelled.\n";
        exit 1;
    }
}
"#;
        fs::write(&lms, script.replace("PORT", &control.port().to_string())).unwrap();
        fs::set_permissions(&lms, PermissionsExt::from_mode(0o755)).unwrap();
        Self {
            lms,
            port,
            ollama_port,
            world,
            _control: control,
        }
    }

    pub fn world(&self) -> MutexGuard<'_, World> {
        lock(&self.world)
    }

    /// Changes the world like a program outside the app.
    pub fn outside(&self, change: impl FnOnce(&mut World)) {
        change(&mut self.world());
        sync_ports(&self.world);
    }
}

fn lock(world: &Mutex<World>) -> MutexGuard<'_, World> {
    world.lock().unwrap_or_else(PoisonError::into_inner)
}

/// A program that runs listens on its port, a closed one does not.
fn sync_ports(world: &Arc<Mutex<World>>) {
    let is_back = |port| {
        let guard = lock(world);
        let mut servers = guard.servers.iter().flatten();
        servers.any(|server| server.port() == port)
    };
    let ended = std::mem::take(&mut lock(world).ended);
    close(ended, is_back);
    let mut guard = lock(world);
    let wanted = [
        (guard.runs, guard.port),
        (guard.ollama.is_some(), guard.ollama_port),
    ];
    for (index, (runs, port)) in wanted.into_iter().enumerate() {
        if !runs {
            let server = guard.servers[index].take();
            guard.ended.extend(server);
        } else if guard.servers[index].is_none() {
            let listener = listen(port);
            let world = Arc::downgrade(world);
            let for_talk = world.clone();
            let talk = move || match index {
                0 => lock(&*for_talk.upgrade()?).talk.clone(),
                _ => None,
            };
            let answer = move |path: &str, _: &str| match world.upgrade() {
                Some(world) if index == 0 => lock(&world).answer(path),
                Some(world) if path == "/api/ps" => {
                    (200, lock(&world).ollama.clone().unwrap_or_default())
                }
                _ => (500, String::new()),
            };
            guard.servers[index] = Some(Server::with_talk(listener, answer, talk));
        }
    }
    drop(guard);
    let ended = std::mem::take(&mut lock(world).ended);
    close(ended, is_back);
}
