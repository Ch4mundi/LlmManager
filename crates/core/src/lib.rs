//! Logic of LlmManager without any user interface, so everything here can be tested without a window.

mod atomic_file;
pub mod gguf;
pub mod i18n;
pub mod mlx;
pub mod model;
mod ollama;
pub mod paths;
pub mod scan;
pub mod settings;
