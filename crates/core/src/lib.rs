//! Logic of LlmManager without any user interface, so everything here can be tested without a window.

mod atomic_file;
pub mod compare;
pub mod control;
pub mod disk;
pub mod download;
pub mod draft;
pub mod export_zsh;
pub mod flags;
pub mod gguf;
mod http;
pub mod hugging_face;
pub mod i18n;
pub mod import_zsh;
pub mod instance;
pub mod launchd;
pub mod llama_library;
mod llama_log;
pub mod llama_server;
pub mod lm_studio;
mod lm_studio_names;
pub mod login;
mod mac;
pub mod measure;
pub mod memory;
pub mod mlx;
pub mod model;
pub mod offers;
mod ollama;
pub mod open_programs;
pub mod overview;
pub mod paths;
pub mod registry;
pub mod removal;
pub mod results;
pub mod scan;
pub mod settings;
pub mod splash;
pub mod system;
pub mod trial;
pub mod zsh_sync;

#[cfg(test)]
#[path = "../tests/support/fake_chat.rs"]
mod fake_chat;
#[cfg(test)]
#[path = "../tests/support/fake_hugging_face.rs"]
mod fake_hugging_face;
#[cfg(test)]
#[path = "../tests/support/fake_launchd.rs"]
mod fake_launchd;
#[cfg(test)]
#[path = "../tests/support/fake_lm_studio.rs"]
mod fake_lm_studio;
#[cfg(test)]
#[path = "../tests/support/fake_ollama.rs"]
mod fake_ollama;
#[cfg(test)]
#[path = "../tests/support/fake_splash.rs"]
mod fake_splash;
