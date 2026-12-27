//! Stands in for Ollama where a test deletes its models: a web server that works with a folder of the
//! test like the real one, and a script that starts such a server like `ollama serve`.
//!
//! Both crates include this file with `#[path]`, next to `fake_launchd.rs`.

use std::collections::BTreeSet;
use std::fs;
use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};

use serde_json::Value;
use sha2::{Digest, Sha256};

use super::fake_launchd::{Server, listen};

/// What the program does when it is started
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Serve {
    Works,
    /// Writes this and ends.
    Fails(&'static str),
    /// Runs, but never answers.
    Hangs,
}

/// What a server does when a model is to be deleted
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Delete {
    Works,
    Refuses(&'static str),
    /// Says that it is done.
    Lies,
}

pub struct World {
    pub serve: Serve,
    pub delete: Delete,
    /// Names of the models in memory
    pub loaded: Vec<String>,
    /// What each started program was told: its settings, one in each line
    pub starts: Vec<String>,
    /// How many of them have ended after a signal
    pub ends: usize,
    /// Everything that a server was asked, as path and body
    pub requests: Vec<(String, String)>,
    /// Its thread may wait for the world, so it is only dropped while nobody holds that.
    server: Option<Server>,
}

pub struct FakeOllama {
    world: Arc<Mutex<World>>,
    _control: Server,
}

impl FakeOllama {
    /// Writes the program to this path. Nothing runs yet.
    pub fn install(program: &Path) -> Self {
        let world = Arc::new(Mutex::new(World {
            serve: Serve::Works,
            delete: Delete::Works,
            loaded: Vec::new(),
            starts: Vec::new(),
            ends: 0,
            requests: Vec::new(),
            server: None,
        }));
        let for_control = Arc::clone(&world);
        let control = Server::start(listen(0), move |path, body| {
            let answer = match path {
                "/start" => start(&for_control, body),
                _ => {
                    stop(&for_control);
                    lock(&for_control).ends += 1;
                    String::new()
                }
            };
            (200, answer)
        });
        let script = format!(
            r#"#!/bin/sh
ask() {{ /usr/bin/curl -q -s --noproxy '*' --max-time 20 --data-binary "$2" "http://127.0.0.1:{}/$1"; }}
trap 'ask end ""; exit 0' TERM
answer=$(ask start "$*
$OLLAMA_HOST
$OLLAMA_MODELS
$HOME
cloud off: $OLLAMA_NO_CLOUD
prune off: $OLLAMA_NOPRUNE")
if [ -n "$answer" ]; then echo "$answer" >&2; exit 1; fi
while :; do sleep 0.02; done
"#,
            control.port()
        );
        fs::create_dir_all(program.parent().unwrap()).unwrap();
        fs::write(program, script).unwrap();
        fs::set_permissions(program, PermissionsExt::from_mode(0o755)).unwrap();
        Self {
            world,
            _control: control,
        }
    }

    pub fn world(&self) -> MutexGuard<'_, World> {
        lock(&self.world)
    }

    /// Starts Ollama like the user, with this folder.
    pub fn runs(&self, port: u16, models: &Path) {
        listen_on(&self.world, port, models);
    }

    pub fn quits(&self) {
        stop(&self.world);
    }

    /// Whether a server is there, whoever has started it
    pub fn is_running(&self) -> bool {
        self.world().server.is_some()
    }
}

fn lock(world: &Mutex<World>) -> MutexGuard<'_, World> {
    world.lock().unwrap_or_else(PoisonError::into_inner)
}

fn start(world: &Arc<Mutex<World>>, settings: &str) -> String {
    let serve = {
        let mut world = lock(world);
        world.starts.push(settings.to_owned());
        world.serve
    };
    let mut lines = settings.lines().skip(1);
    let port = lines.next().and_then(|host| host.rsplit(':').next());
    let models = lines.next().unwrap_or_default();
    match serve {
        Serve::Fails(text) => return text.to_owned(),
        Serve::Hangs => {}
        Serve::Works => listen_on(world, port.unwrap().parse().unwrap(), Path::new(models)),
    }
    String::new()
}

fn listen_on(world: &Arc<Mutex<World>>, port: u16, models: &Path) {
    let for_server = Arc::downgrade(world);
    let models = models.to_owned();
    let server = Server::start(listen(port), move |path, body| match for_server.upgrade() {
        Some(world) => answer(&mut lock(&world), &models, path, body),
        None => (500, String::new()),
    });
    lock(world).server = Some(server);
}

fn stop(world: &Arc<Mutex<World>>) {
    let server = lock(world).server.take();
    drop(server);
}

/// Like Ollama 0.13 (December 2026), as far as anybody asks
fn answer(world: &mut World, models: &Path, path: &str, body: &str) -> (u16, String) {
    world.requests.push((path.to_owned(), body.to_owned()));
    match path {
        "/api/version" => (200, r#"{"version":"0.13.0"}"#.to_owned()),
        "/api/ps" => {
            let loaded = world.loaded.iter();
            let loaded: Vec<String> = loaded
                .map(|name| format!(r#"{{"name":"{name}","size":9000000000,"details":{{}}}}"#))
                .collect();
            (200, format!(r#"{{"models":[{}]}}"#, loaded.join(",")))
        }
        "/api/tags" => {
            let listed = manifests(models).into_iter().map(|(name, manifest)| {
                let digest = Sha256::digest(fs::read(manifest).unwrap());
                let digest: String = digest.iter().map(|byte| format!("{byte:02x}")).collect();
                format!(r#"{{"name":"{name}","digest":"{digest}"}}"#)
            });
            let listed: Vec<String> = listed.collect();
            (200, format!(r#"{{"models":[{}]}}"#, listed.join(",")))
        }
        "/api/delete" => {
            let question: Value = serde_json::from_str(body).unwrap();
            let name = question["model"].as_str().unwrap();
            match world.delete {
                Delete::Refuses(text) => (500, format!(r#"{{"error":"{text}"}}"#)),
                Delete::Lies => (200, String::new()),
                Delete::Works => delete(models, name),
            }
        }
        // Any other request could load a model in the real one.
        _ => panic!("unknown request: {path}"),
    }
}

fn delete(models: &Path, name: &str) -> (u16, String) {
    let all = manifests(models);
    let Some((_, manifest)) = all.iter().find(|(other, _)| other == name) else {
        return (404, format!(r#"{{"error":"model '{name}' not found"}}"#));
    };
    let of_others: BTreeSet<String> = (all.iter())
        .filter(|(other, _)| other != name)
        .flat_map(|(_, manifest)| blobs(manifest))
        .collect();
    for blob in blobs(manifest).difference(&of_others) {
        let _ = fs::remove_file(models.join("blobs").join(blob));
    }
    fs::remove_file(manifest).unwrap();
    (200, String::new())
}

/// Names and files of all models
fn manifests(models: &Path) -> Vec<(String, PathBuf)> {
    let list = |folder: &Path| {
        let entries = fs::read_dir(folder).into_iter().flatten();
        entries.map(|entry| entry.unwrap().path())
    };
    let root = models.join("manifests/registry.ollama.ai/library");
    let mut found = Vec::new();
    for model in list(&root) {
        for tag in list(&model) {
            let part = |path: &Path| path.file_name().unwrap().to_str().unwrap().to_owned();
            found.push((format!("{}:{}", part(&model), part(&tag)), tag));
        }
    }
    found.sort();
    found
}

/// Names of the files that a manifest needs
fn blobs(manifest: &Path) -> BTreeSet<String> {
    let text = fs::read_to_string(manifest).unwrap_or_default();
    let digests = text.split("sha256:").skip(1);
    digests
        .map(|digest| format!("sha256-{}", &digest[..64]))
        .collect()
}
