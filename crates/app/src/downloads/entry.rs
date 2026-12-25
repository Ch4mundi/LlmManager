//! What follows a finished download: a GGUF model gets its entry in the model list. An MLX model
//! gets one with its first start, like every other MLX model.

use llm_core::download::Download;
use llm_core::i18n::Language;
use llm_core::memory::default_context;
use llm_core::model::{Format, Model, Status};
use llm_core::overview::judge;
use llm_core::paths::Paths;
use llm_core::registry::{Edit, Entry};
use llm_core::scan::scan;
use llm_core::zsh_sync::SyncError;
use tokio::task::spawn_blocking;

use crate::models::carry_out;
use crate::server::ServerState;

/// Why there is no entry. The model itself is fine.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum NotAdded {
    /// The user can have moved or deleted them by now.
    FilesGone,
    /// The model list was not changed.
    List(SyncError),
}

impl NotAdded {
    /// Waiting helps.
    pub fn is_busy(&self) -> bool {
        matches!(self, Self::List(SyncError::Busy))
    }
}

/// Does nothing if the model has an entry already.
pub async fn add(
    server: ServerState,
    download: &Download,
    language: Language,
) -> Result<(), NotAdded> {
    let (paths, id) = (server.paths(), download.model_id.clone());
    // Not the last scan of the Models screen, which can be older than the files.
    let edit = spawn_blocking(move || edit(&paths, &id, language)).await;
    let edit = edit.map_err(|error| NotAdded::List(SyncError::List(error.to_string())))??;
    match edit {
        Some(edit) => carry_out(server, edit)
            .await
            .map(drop)
            .map_err(NotAdded::List),
        None => Ok(()),
    }
}

fn edit(paths: &Paths, id: &str, language: Language) -> Result<Option<Edit>, NotAdded> {
    let models = scan(paths).models;
    let is_it = |model: &&Model| model.id.eq_ignore_ascii_case(id) && model.status == Status::Ready;
    let model = models.iter().find(is_it).ok_or(NotAdded::FilesGone)?;
    if model.format == Format::Mlx {
        return Ok(None);
    }
    // llama.cpp finds the other parts itself.
    let first = model.files.first().ok_or(NotAdded::FilesGone)?;
    let context = default_context(model);
    let entry = Entry::for_llama_cpp(&first.path, &model.name, context, &[]);
    Ok(Some(Edit::AddDownloaded(Entry {
        description: description(model, context, language),
        ..entry
    })))
}

/// `UD-Q4_K_XL, 64K Kontext, etwa 19,4 GB`, also for `llm-start -l`
fn description(model: &Model, context: u64, language: Language) -> String {
    let need = judge(model, None, context, None).need;
    (language.texts().entry_description)(
        model.quantization.as_deref(),
        &language.context(context),
        &language.estimate(need),
    )
}
