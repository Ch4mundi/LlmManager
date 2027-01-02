//! German and English texts, and how numbers and sizes are written in each language.
//!
//! Every label is a field of [`Texts`], so a missing translation does not compile.

use std::ops::RangeInclusive;
use std::time::Duration;

use serde::{Deserialize, Serialize};

use crate::hugging_face::Date;
use crate::memory::{Estimate, EstimateKind};
use crate::removal::{Holder, Obstacle};
use crate::splash;
use crate::trial::{Case, CaseOutcome, Doubt, Heat, Job, JobProblem, Part, TrialError};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum Language {
    #[serde(rename = "de")]
    German,
    #[serde(rename = "en")]
    English,
}

pub struct Texts {
    pub navigation: &'static str,
    pub nav_models: &'static str,
    pub nav_find: &'static str,
    pub nav_tests: &'static str,
    pub nav_settings: &'static str,

    pub tests_about: &'static str,
    pub open_models: &'static str,

    pub language: &'static str,
    pub language_hint: &'static str,

    pub open_at_login: &'static str,
    pub open_at_login_hint: &'static str,
    /// Where else it can be switched off
    pub login_where: &'static str,
    pub login_switched_off: &'static str,
    pub login_needs_app: &'static str,
    /// Take the place of an app.
    pub login_wrong_folder: fn(&str) -> String,
    pub login_other_copy: fn(&str) -> String,
    pub login_app_gone: fn(&str) -> String,
    pub login_correct: &'static str,
    /// Take the place of the file.
    pub login_foreign: fn(&str) -> String,
    pub login_unreadable: fn(&str) -> String,
    pub login_not_changed: fn(&str) -> String,

    pub about: &'static str,
    pub at_most: &'static str,
    pub at_least: &'static str,
    pub unknown: &'static str,

    pub settings_damaged: &'static str,
    pub settings_unreadable: &'static str,
    pub settings_not_saved: &'static str,
    pub close: &'static str,

    pub refresh: &'static str,
    pub refreshing: &'static str,
    /// Number of models
    pub models: fn(usize) -> String,
    /// Takes the size of all models.
    pub used: fn(&str) -> String,
    /// Takes the free space of the disk.
    pub free: fn(&str) -> String,
    pub search: &'static str,
    pub all_sources: &'static str,
    pub all_verdicts: &'static str,
    pub source: &'static str,
    pub verdict: &'static str,
    pub sort: &'static str,
    pub by_name: &'static str,
    pub by_size: &'static str,
    pub by_verdict: &'static str,
    /// Below which conditions the verdicts are true: context and limit
    pub verdict_basis: fn(&str, &str) -> String,
    pub limit_unknown: &'static str,
    /// Shown and total number of models
    pub shown_of: fn(usize, usize) -> String,

    pub searching: &'static str,
    pub no_models: &'static str,
    pub searched_folders: &'static str,
    pub no_models_hint: &'static str,
    pub no_match: &'static str,
    pub reset_filters: &'static str,
    pub scan_failed: &'static str,
    pub scan_failed_hint: &'static str,

    pub unusable: &'static str,
    pub download_unfinished: &'static str,
    pub unreadable: &'static str,
    /// Missing numbers and count of all parts
    pub parts_missing: fn(&[u32], u32) -> String,
    pub weights_missing: &'static str,
    pub config_missing: &'static str,
    pub tokenizer_missing: &'static str,
    pub blobs_missing: fn(usize) -> String,
    /// Number and size of files that belong to no model
    pub unassigned: fn(usize, &str) -> String,
    pub scan_problems: fn(usize) -> String,
    pub link_ignored: &'static str,
    /// Keys of entries whose file is gone
    pub entries_without_file: fn(&str) -> String,

    pub list_imported: fn(usize) -> String,
    pub notice_no_entry: fn(&str) -> String,
    pub notice_not_in_order: fn(&str) -> String,
    pub notice_unknown_default: fn(&str) -> String,
    pub notice_state_file: fn(&str) -> String,
    pub list_damaged: &'static str,
    pub list_newer: &'static str,
    pub list_not_read: &'static str,
    pub list_not_saved: &'static str,
    pub list_not_imported: &'static str,
    pub list_problem_effect: &'static str,
    pub technical_details: &'static str,

    pub fits: &'static str,
    pub tight: &'static str,
    pub too_big: &'static str,
    pub verdict_unknown: &'static str,

    pub close_details: &'static str,
    pub show_in_finder: &'static str,
    pub show_failed: &'static str,
    pub copy_path: &'static str,
    pub path_copied: &'static str,
    pub copy_failed: &'static str,

    pub memory: &'static str,
    /// Need and limit
    pub need_of_limit: fn(&str, &str) -> String,
    pub fits_hint: &'static str,
    pub tight_hint: &'static str,
    /// Instead of "tight" if Splash reads a part of the weights from the SSD
    pub partly_on_ssd: &'static str,
    /// Takes the estimate of this part: `about 0.8 GB`.
    pub partly_on_ssd_hint: fn(&str) -> String,
    pub waiting_hint: &'static str,
    pub late_load_hint: &'static str,
    pub too_big_hint: &'static str,
    pub why_not_ready: &'static str,
    pub why_missing_files: fn(&str) -> String,
    pub why_cache_type: &'static str,
    pub why_missing_values: &'static str,
    pub why_not_measured: &'static str,
    pub why_maybe_too_big: &'static str,
    pub why_no_limit: &'static str,
    pub context: &'static str,
    pub hermes_hint: &'static str,
    pub too_small_for_hermes: &'static str,
    pub flags_of: &'static str,
    pub calculated_with: fn(&str) -> String,
    pub weights: &'static str,
    pub context_cache: &'static str,
    pub working_space: &'static str,
    pub need: &'static str,
    pub gpu_limit: &'static str,
    pub gpu_limit_default: &'static str,
    pub stays_on_ssd: &'static str,
    pub not_measured: &'static str,

    pub edit: &'static str,
    /// Read out in place of "Edit". Takes the key.
    pub edit_key: fn(&str) -> String,
    pub add_entry: &'static str,
    pub editing: &'static str,
    pub adding: &'static str,
    pub key: &'static str,
    pub key_hint: &'static str,
    /// For a model that `llm-start` cannot start
    pub key_hint_lm_studio: &'static str,
    pub alias_hint: &'static str,
    /// Takes the name for other programs.
    pub alias_in_lm_studio: fn(&str) -> String,
    pub context_hint: &'static str,
    /// Takes the maximum of the model.
    pub context_hint_max: fn(&str) -> String,
    pub flags_hint: &'static str,
    /// The same for Splash
    pub flags_hint_splash: &'static str,
    pub description: &'static str,
    pub description_hint: &'static str,
    pub notes_hint: &'static str,
    pub use_as_default: &'static str,
    pub is_default_hint: &'static str,
    pub save: &'static str,
    pub saving: &'static str,
    pub unsaved_question: &'static str,
    pub keep_editing: &'static str,
    pub discard: &'static str,
    pub saved: &'static str,
    pub saved_in_app_only: &'static str,
    pub saved_not_written: &'static str,
    pub not_saved: &'static str,

    pub key_missing: &'static str,
    pub key_invalid: &'static str,
    pub key_taken: fn(&str) -> String,
    pub alias_missing: &'static str,
    pub alias_invalid: &'static str,
    pub context_invalid: &'static str,
    pub context_too_large: &'static str,
    /// Takes the maximum of the model.
    pub context_above_max: fn(&str) -> String,
    pub text_invalid: &'static str,

    /// Each takes the flag or the word as it was typed.
    pub flag_is_file: fn(&str) -> String,
    pub flag_is_context: fn(&str) -> String,
    pub flag_is_alias: fn(&str) -> String,
    pub flag_is_address: fn(&str) -> String,
    pub flag_opens_network: fn(&str) -> String,
    pub flag_runs_tools: fn(&str) -> String,
    pub flag_opens_folder: fn(&str) -> String,
    pub flag_loads_other_model: fn(&str) -> String,
    pub flag_only_prints: fn(&str) -> String,
    pub flag_is_variable: fn(&str) -> String,
    pub flag_has_space: fn(&str) -> String,
    pub flag_has_quotes: fn(&str) -> String,
    /// Takes the whole path.
    pub flag_has_home: fn(&str) -> String,
    pub flag_unknown: fn(&str) -> String,
    pub flag_removed: fn(&str) -> String,
    pub flag_without_value: fn(&str) -> String,
    pub flag_missing: fn(&str) -> String,
    pub flag_with_equals_sign: fn(&str) -> String,
    pub flag_set_twice: fn(&str) -> String,
    pub flag_is_secret: fn(&str) -> String,
    pub flag_writes_files: fn(&str) -> String,
    pub flag_hides_log: fn(&str) -> String,
    pub flag_not_counted: fn(&str) -> String,
    pub flag_runs_program: fn(&str) -> String,

    pub more: &'static str,
    /// Place of an entry and number of all entries
    pub place_in_list: fn(usize, usize) -> String,
    pub make_default: &'static str,
    pub move_up: &'static str,
    pub move_down: &'static str,
    pub remove: &'static str,
    pub remove_key: fn(&str) -> String,
    pub remove_question: fn(&str) -> String,
    pub remove_yes: &'static str,
    pub why_default_stays: &'static str,
    pub why_running_stays: &'static str,
    pub not_changed: &'static str,
    pub changes_after_restart: &'static str,
    pub restart: &'static str,

    pub zsh_not_taken_over: &'static str,
    pub zsh_not_taken_over_same: &'static str,
    pub zsh_changed_outside: &'static str,
    pub zsh_changed_outside_same: &'static str,
    pub zsh_behind: &'static str,
    pub zsh_missing: &'static str,
    pub zsh_unreadable: &'static str,
    pub take_over: &'static str,
    pub later: &'static str,
    pub use_app_list: &'static str,
    pub use_zsh_list: &'static str,
    pub create_zsh_list: &'static str,
    pub try_again: &'static str,
    pub differences: fn(usize) -> String,
    /// Key, name of the field, value in the app and value in the file
    pub value_differs: fn(&str, &str, &str, &str) -> String,
    pub only_in_app: fn(&str) -> String,
    pub only_in_zsh: fn(&str) -> String,
    /// In the app and in the file
    pub order_differs: fn(&str, &str) -> String,
    pub default_differs: fn(&str, &str) -> String,
    pub in_order_without_entry: fn(&str) -> String,
    pub entry_not_in_order: fn(&str) -> String,
    pub model_file: &'static str,
    pub empty: &'static str,
    pub replace_question: &'static str,
    pub adopt_question: &'static str,
    pub create_question: &'static str,
    pub backup_hint: &'static str,
    /// After taking over the values, the text of the file is often the same as before.
    pub backup_if_changed: &'static str,
    pub app_writes_from_now_on: &'static str,
    /// Keys of entries that only the app has
    pub adopt_removes: fn(&str) -> String,
    /// Number of lines that only the backup will have
    pub lost_lines: fn(usize) -> String,
    pub replace: &'static str,
    pub adopt: &'static str,
    pub create: &'static str,
    pub zsh_written: &'static str,
    /// Takes the path of the backup.
    pub backup_is_at: fn(&str) -> String,
    pub zsh_not_written: &'static str,

    pub why_changed_meanwhile: &'static str,
    pub why_entry_changed: &'static str,
    pub why_symbolic_link: fn(&str) -> String,
    pub why_not_writable: fn(&str) -> String,
    pub why_check_failed: &'static str,
    pub why_list_problem: &'static str,
    pub only_app_changed: &'static str,

    pub model_list: &'static str,
    pub no_list_entry: &'static str,
    /// There is only one for Splash.
    pub no_entry_for_llama_cpp: &'static str,
    pub mlx_without_entry: &'static str,
    pub ollama_only_listed: &'static str,
    pub reading_list: &'static str,
    pub default_model: &'static str,
    pub file_missing: &'static str,
    pub alias: &'static str,
    pub extra_flags: &'static str,
    pub none: &'static str,
    pub notes: &'static str,
    pub for_programs: &'static str,
    pub address: &'static str,
    pub model_name: &'static str,
    pub copy: &'static str,
    /// Read out in place of "Copy"
    pub copy_address: &'static str,
    pub copy_model_name: &'static str,
    pub address_copied: &'static str,
    pub model_name_copied: &'static str,
    pub text_not_copied: &'static str,
    pub others_keep_settings: &'static str,
    /// What to type in the terminal
    pub for_hermes: &'static str,
    pub copy_command: &'static str,
    pub command_copied: &'static str,
    pub splash_hermes_hint: &'static str,

    pub server: &'static str,
    pub server_checking: &'static str,
    pub server_unknown: &'static str,
    pub server_stopped: &'static str,
    pub server_failed: &'static str,
    /// It was running before.
    pub server_ended: &'static str,
    pub server_loading: &'static str,
    /// Splash prepares the first answer.
    pub server_warming_up: &'static str,
    /// Done and all
    pub steps: fn(u64, u64) -> String,
    pub server_switching: &'static str,
    pub server_stopping: &'static str,
    pub server_cancelling: &'static str,
    pub server_running: &'static str,
    /// Splash only loads the model again with the next question.
    pub server_released: &'static str,
    pub server_silent: &'static str,
    pub server_crashed: &'static str,
    pub opening_lm_studio: &'static str,
    /// Takes the port.
    pub server_other: fn(u16) -> String,
    pub in_program: fn(&str) -> String,
    /// Key and program, where the key alone does not say enough
    pub key_in_program: fn(&str, &str) -> String,
    /// Name and program
    pub also_loaded: fn(&str, &str) -> String,
    pub maybe_loaded: fn(&str) -> String,
    pub with_context: fn(&str) -> String,
    /// Takes the time since the start, see [`Language::duration`].
    pub runs_for: fn(&str) -> String,

    /// The memory of this Mac, not of a model
    pub ram: &'static str,
    pub ram_free: &'static str,
    /// Why more is free than expected
    pub ram_free_hint: &'static str,
    pub pressure: &'static str,
    pub pressure_normal: &'static str,
    pub pressure_high: &'static str,
    pub pressure_critical: &'static str,
    /// For screen readers, which do not see the word before it. Takes the word for the pressure.
    pub pressure_is: fn(&str) -> String,
    pub swap: &'static str,

    /// Opens the list of programs.
    pub free_memory: &'static str,
    pub looking_for_programs: &'static str,
    pub which_programs: &'static str,
    pub which_programs_hint: &'static str,
    pub nothing_to_close: &'static str,
    pub programs_in_dock: &'static str,
    pub programs_in_background: &'static str,
    pub programs_in_background_hint: &'static str,
    /// Number and size of the chosen ones
    pub chosen_programs: fn(usize, &str) -> String,
    pub close_programs: &'static str,
    /// Takes their names.
    pub waiting_for_programs: fn(&str) -> String,
    pub programs_closed: fn(usize) -> String,
    /// Before and after
    pub memory_in_use: fn(&str, &str) -> String,
    /// Takes their names.
    pub programs_still_open: fn(&str) -> String,

    /// In place of the name of a model that has none
    pub the_model: &'static str,
    /// Key of the model that runs
    pub ram_critical: fn(&str) -> String,
    pub room_enough: &'static str,
    pub room_short: fn(&str) -> String,
    pub room_unknown: &'static str,
    /// What is in use
    pub much_swap: fn(&str) -> String,
    /// The limit now, and the one that large models need
    pub low_limit: fn(&str, &str) -> String,
    /// How much it can be at most
    pub keeps_prompts: fn(&str) -> String,
    pub limit_prompts: &'static str,
    /// The same with the key
    pub limit_prompts_of: fn(&str) -> String,

    pub start: &'static str,
    /// For models with several entries. Takes the key.
    pub start_key: fn(&str) -> String,
    pub switch: &'static str,
    pub switch_key: fn(&str) -> String,
    pub stop: &'static str,
    pub stop_key: fn(&str) -> String,
    pub cancel: &'static str,
    pub start_anyway: &'static str,
    pub show: &'static str,
    /// Need and limit
    pub too_big_question: fn(&str, &str) -> String,
    /// What is missing, and what other apps use
    pub short_of_memory: fn(&str, &str) -> String,
    pub starts_with_context: fn(&str) -> String,
    pub starts_with_chosen: fn(&str) -> String,
    pub restart_with_context: fn(&str) -> String,
    pub not_from_app: &'static str,
    /// Takes the program.
    pub start_with: fn(&str) -> String,
    /// Takes the context.
    pub first_start_in_splash: fn(&str) -> String,
    pub released_hint: &'static str,
    /// Nothing of it can be seen from outside.
    pub long_first_start: &'static str,
    /// Takes the port.
    pub splash_from_terminal: fn(u16) -> String,
    pub unload_it_there: &'static str,
    pub ollama_hint: fn(&str) -> String,
    pub other_is_busy: fn(&str) -> String,
    pub gguf_without_entry: &'static str,
    pub mlx_without_key: &'static str,

    /// Takes the key.
    pub start_failed: fn(&str) -> String,
    pub run_failed: fn(&str) -> String,
    pub unload_failed: &'static str,
    pub not_remembered: &'static str,
    pub why_not_remembered: &'static str,
    /// Name with size, and program
    pub is_loaded_in: fn(&str, &str) -> String,
    /// Name of a model, if it is known, and port
    pub in_foreign_splash: fn(Option<&str>, u16) -> String,
    pub port_is_taken: fn(u16) -> String,
    /// Number of models that go, and key of the one that comes
    pub unload_question: fn(usize, &str) -> String,
    pub start_anyway_question: fn(&str) -> String,
    pub unload_foreign_question: fn(&str) -> String,
    /// Name of a model, if it is known, and port
    pub end_foreign_splash_question: fn(Option<&str>, u16) -> String,
    pub end_splash: &'static str,
    pub unload: &'static str,
    pub unload_and_start: &'static str,
    pub stop_failed: &'static str,
    pub last_log_lines: &'static str,
    pub why_no_agent: &'static str,
    pub why_agent_not_loaded: &'static str,
    pub why_system: &'static str,
    pub why_busy: &'static str,
    pub why_file_missing: fn(&str) -> String,
    pub why_file_damaged: &'static str,
    pub why_list_unreadable: &'static str,
    pub why_not_in_zsh_list: &'static str,
    /// Takes the names of the variables.
    pub why_list_differs: fn(&str) -> String,
    pub why_other_state_file: fn(&str) -> String,
    pub why_not_selected: &'static str,
    pub why_port_in_use: fn(u16) -> String,
    pub why_out_of_memory: &'static str,
    pub why_unknown_flag: fn(&str) -> String,
    pub why_bad_flag: fn(&str) -> String,
    pub why_unknown_architecture: fn(&str) -> String,
    pub why_not_loaded: &'static str,
    pub why_crashed: &'static str,
    pub why_ended: &'static str,
    pub why_timed_out: &'static str,
    pub why_wrong_model: fn(&str) -> String,
    pub why_not_stopped: &'static str,
    pub why_not_llama_cpp: &'static str,
    pub why_lms_missing: fn(&str) -> String,
    pub why_lm_studio_not_started: &'static str,
    pub why_lm_studio_unclear: &'static str,
    pub why_unknown_to_lm_studio: fn(&str) -> String,
    pub why_lm_studio_failed: &'static str,
    pub why_smaller_context: fn(&str, &str) -> String,
    pub why_not_unloaded: &'static str,
    pub why_splash: fn(&splash::Problem) -> String,

    pub about_model: &'static str,
    pub architecture: &'static str,
    pub max_context: &'static str,
    pub lms_key: &'static str,
    pub location: &'static str,

    pub files: &'static str,
    pub projector: &'static str,
    pub draft_model: &'static str,
    pub other_helper: &'static str,
    pub download_running: &'static str,
    /// Name of the model that owns the file
    pub belongs_to: fn(&str) -> String,
    pub also_used_by: fn(&str) -> String,
    /// Number and size
    pub small_files: fn(usize, &str) -> String,

    pub find_title: &'static str,
    pub find_intro: &'static str,
    pub find_privacy: &'static str,
    /// What the two formats mean
    pub formats: &'static str,
    /// Read out for the field, and shown in it as long as it is empty
    pub find_field: &'static str,
    pub format: &'static str,
    pub find_go: &'static str,
    pub most_downloads: &'static str,
    pub newest: &'static str,
    pub nothing_typed: &'static str,
    pub other_address: &'static str,
    pub find_searching: &'static str,
    /// Number of hits, and whether there are more
    pub hits: fn(usize, bool) -> String,
    /// Takes the format and the program.
    pub runs_in: fn(&str, &str) -> String,
    pub downloads_basis: &'static str,
    pub no_hits: &'static str,
    /// Takes the other format.
    pub no_hits_hint: fn(&str) -> String,
    pub show_more: &'static str,
    pub loading_more: &'static str,
    /// Takes the number in its short form.
    pub parameters: fn(&str) -> String,
    pub parameters_hint: &'static str,
    pub downloads: fn(u64) -> String,
    pub downloads_30_days: fn(u64) -> String,
    /// Takes the date of the last change.
    pub updated: fn(&str) -> String,
    pub license: fn(&str) -> String,
    pub needs_account: &'static str,

    pub hf_offline: &'static str,
    pub hf_not_found: &'static str,
    pub hf_gated: &'static str,
    /// Takes the time to wait, if it is known.
    pub hf_busy: fn(Option<&str>) -> String,
    pub hf_server: &'static str,
    pub hf_other_format: &'static str,
    pub hf_unreadable: &'static str,
    pub hf_unexpected: &'static str,

    pub view_on_hugging_face: &'static str,
    pub versions: &'static str,
    pub versions_loading: &'static str,
    pub no_versions: &'static str,
    pub checking: &'static str,
    pub checking_hint: &'static str,
    pub recommended: &'static str,
    pub recommended_here: &'static str,
    pub recommended_hint: &'static str,
    /// Below the list of versions. Takes the word for a verdict with little room.
    pub larger_is_possible: fn(&str) -> String,
    pub table_on_ssd: &'static str,
    pub barely_fits: &'static str,
    /// Name of the version, need and limit
    pub barely_fits_hint: fn(&str, &str, &str) -> String,
    pub nothing_fits: &'static str,
    /// The same if some versions were not checked
    pub nothing_checked_fits: &'static str,
    /// Name of the version, need and limit
    pub nothing_fits_hint: fn(&str, &str, &str) -> String,
    pub no_recommendation: &'static str,
    pub need_is: fn(&str) -> String,
    pub on_this_mac: &'static str,
    pub other_edition: &'static str,
    /// After it: why there is no download
    pub why_no_replacement: &'static str,
    /// Leads to the row of the version.
    pub show_version: fn(&str) -> String,
    /// Number of versions
    pub versions_too_big: fn(usize) -> String,
    /// Takes the type.
    pub type_unknown_here: fn(&str) -> String,
    pub not_checked: &'static str,
    pub why_not_checked: &'static str,
    pub check: &'static str,
    /// Takes the name of the version.
    pub check_version: fn(&str) -> String,
    pub from_other_version: &'static str,
    pub check_exactly: &'static str,
    pub check_exactly_version: fn(&str) -> String,
    pub checking_version: &'static str,
    /// Number of files that belong together
    pub in_parts: fn(usize) -> String,

    pub downloads_title: &'static str,
    /// The button next to a version
    pub download: &'static str,
    /// The same for screen readers: name of the version and size
    pub download_version: fn(&str, &str) -> String,
    /// What a download is doing. In the menu bar, `: name` follows.
    pub download_waiting: &'static str,
    pub download_loading: &'static str,
    pub download_offline: &'static str,
    pub download_checking: &'static str,
    pub download_paused: &'static str,
    pub download_failed: &'static str,
    pub download_done: &'static str,
    /// Loaded and whole size
    pub size_of: fn(&str, &str) -> String,
    /// Takes the time, see [`Language::duration`].
    pub time_left: fn(&str) -> String,
    pub more_than_a_day: &'static str,
    /// Number of other downloads that are not finished
    pub more_downloads: fn(usize) -> String,
    pub waits_for_turn: &'static str,
    /// Why there is no connection. [`Self::goes_on_itself`] follows.
    pub waits_offline: &'static str,
    pub waits_busy: &'static str,
    pub waits_server: &'static str,
    pub goes_on_itself: &'static str,
    pub paused_hint: &'static str,
    pub pause: &'static str,
    pub pause_download: fn(&str) -> String,
    pub go_on: &'static str,
    pub continue_download: fn(&str) -> String,
    pub cancel_download: fn(&str) -> String,
    /// Takes the download off the list. Its files stay.
    pub clear: &'static str,
    pub clear_download: fn(&str) -> String,
    /// Name, and how much is loaded
    pub cancel_download_question: fn(&str, &str) -> String,
    pub keep_download: &'static str,
    pub cancel_and_delete: &'static str,
    /// Name of the version, need and limit
    pub too_big_to_download: fn(&str, &str, &str) -> String,
    /// Name of the version, size of its files and limit, as long as nobody knows the need
    pub larger_than_limit: fn(&str, &str, &str) -> String,
    pub download_anyway_question: fn(&str) -> String,
    pub download_anyway: &'static str,
    pub not_started: &'static str,
    /// Missing, needed and free
    pub disk_full: fn(&str, &str, &str) -> String,
    /// The same in short
    pub disk_short: fn(&str) -> String,
    pub why_other_size: &'static str,
    pub why_wrong_checksum: &'static str,
    pub why_other_content: fn(&str) -> String,
    pub why_foreign_part: fn(&str) -> String,
    pub why_link: fn(&str) -> String,
    pub why_no_folder: fn(&str) -> String,
    pub why_unsuitable_disk: &'static str,
    pub why_already_listed: &'static str,
    pub why_not_downloadable: &'static str,
    pub downloads_busy: &'static str,
    pub downloads_damaged: &'static str,
    pub downloads_not_open: &'static str,

    /// Name of the entry of a finished download
    pub is_in_list: fn(&str) -> String,
    pub is_in_app_list: fn(&str) -> String,
    pub is_being_added: &'static str,
    pub is_added_later: &'static str,
    pub not_added: &'static str,
    pub has_no_entry: &'static str,
    pub add_now: &'static str,
    pub add_now_version: fn(&str) -> String,
    pub files_are_gone: &'static str,
    pub ready_in_lm_studio: &'static str,
    pub name_comes_later: &'static str,
    pub show_in_models: &'static str,
    pub show_version_in_models: fn(&str) -> String,
    pub start_version: fn(&str) -> String,
    /// What the model list says about it: quantization, context and need
    pub entry_description: fn(Option<&str>, &str, &str) -> String,
    /// On the Models screen, for files that this app is loading
    pub own_download: &'static str,
    pub show_download: &'static str,

    /// The button next to "Start"
    pub test: &'static str,
    /// For models with several entries. Takes the key.
    pub test_key: fn(&str) -> String,
    /// Minutes of the last tests of this model, if there were any
    pub test_takes: fn(Option<u64>) -> String,
    pub test_starts_model: &'static str,
    pub test_takes_turns: &'static str,
    /// Key of the model that is tested, next to a button that cannot be used
    pub test_is_first: fn(&str) -> String,
    pub cancel_test: &'static str,
    /// Key of the tested model, and what the test is doing
    pub test_line: fn(&str, &str) -> String,
    pub test_begins: &'static str,
    pub test_starts: &'static str,
    pub test_part: fn(Part) -> String,
    /// Without the step: number and count of all jobs
    pub test_job: fn(usize, usize) -> String,
    pub test_stops: &'static str,
    pub test_cancelling: &'static str,
    pub test_waiting_hint: &'static str,
    pub test_cooling_hint: &'static str,
    /// Key of the model that starts when the test has ended
    pub test_then_starts: fn(&str) -> String,
    pub test_done: &'static str,
    pub test_without_result: &'static str,
    /// Key of the tested model
    pub test_failed: fn(&str) -> String,
    pub why_test_failed: fn(&TrialError) -> &'static str,
    pub why_test_taken_over: &'static str,
    pub test_not_stored: &'static str,
    pub test_left_something: &'static str,

    pub last_test: &'static str,
    /// Date, context, and the program that has run the model
    pub tested_with: fn(&str, &str, &str) -> String,
    pub answer_speed: &'static str,
    pub long_wait: &'static str,
    pub next_wait: &'static str,
    pub tool_calls: &'static str,
    pub small_jobs: &'static str,
    pub faster_than_reading: &'static str,
    pub like_reading: &'static str,
    pub slower_than_reading: &'static str,
    /// Tokens per second
    pub token_speed: fn(&str) -> String,
    /// Tokens of the question, and how many of them the model reads in one second
    pub read_speed: fn(&str, &str) -> String,
    pub seconds: fn(&str) -> String,
    pub minutes_and_seconds: fn(u64, u64) -> String,
    pub answer_begins_after: fn(&str) -> String,
    pub found_in_long_text: &'static str,
    pub not_found_in_long_text: &'static str,
    pub long_text_unanswered: &'static str,
    /// The context of the model, and how much the text needs
    pub long_text_left_out: fn(&str, &str) -> String,
    pub jobs_left_out: &'static str,
    /// Right ones and all of them
    pub right_of: fn(usize, usize) -> String,
    pub done_of: fn(usize, usize) -> String,
    pub about_tool_calls: &'static str,
    pub thinks_always: &'static str,
    /// A line of the comparison, with `yes` or `no` for each model
    pub always_thinks: &'static str,
    pub yes: &'static str,
    pub no: &'static str,
    pub failed_calls: fn(usize) -> String,
    pub failed_jobs: fn(usize) -> String,
    pub case_name: fn(Case) -> &'static str,
    /// Why it did not pass
    pub case_failed: fn(Case, CaseOutcome) -> &'static str,
    pub job_name: fn(Job) -> &'static str,
    pub job_failed: fn(CaseOutcome, Option<JobProblem>) -> &'static str,
    /// Name of the job
    pub harm: fn(&str) -> String,
    pub last_answer: &'static str,
    /// A whole clause for [`Self::hard_to_compare`]
    pub doubt: fn(&Doubt) -> String,
    pub hard_to_compare: fn(&[String]) -> String,
    pub results_unreadable: fn(usize) -> String,
    pub results_not_read: &'static str,

    /// Key of the model that has to make room
    pub stopped_for_test: fn(&str) -> String,
    pub not_loaded_again: &'static str,
    /// Number of models that go, and key of the one that is tested
    pub unload_and_test_question: fn(usize, &str) -> String,
    pub test_anyway_question: fn(&str) -> String,
    pub unload_and_test: &'static str,
    pub test_anyway: &'static str,
    /// Key of the tested model
    pub is_being_tested: fn(&str) -> String,
    /// Key of the model that should start or stop
    pub end_test_and_start_question: fn(&str) -> String,
    pub end_test_and_stop_question: fn(&str) -> String,
    pub end_test_and_start: &'static str,
    pub end_test_and_stop: &'static str,
    pub keep_testing: &'static str,
    pub quit_while_testing: fn(&str) -> String,
    pub end_test_and_quit: &'static str,

    pub test_of: fn(usize, usize) -> String,
    /// `Test 2 von 5`, key of the tested model, and what the test is doing
    pub test_line_of: fn(&str, &str, &str) -> String,
    pub waits_for_memory: &'static str,
    pub waits_for_cool_mac: &'static str,
    pub memory_rest_hint: &'static str,
    pub heat_rest_hint: &'static str,
    /// The model that ran before the tests
    pub starts_former: &'static str,
    /// Tests with a result and all of them
    pub tests_done: fn(usize, usize) -> String,
    pub cancel_this_test: &'static str,
    pub cancel_all_tests: &'static str,
    pub queue_is_running: &'static str,
    pub end_queue_and_start_question: fn(&str) -> String,
    pub end_queue_and_stop_question: fn(&str) -> String,
    pub end_queue_and_start: &'static str,
    pub end_queue_and_stop: &'static str,
    pub quit_while_queue: &'static str,
    pub end_queue_and_quit: &'static str,
    pub mac_stays_awake: &'static str,
    /// What has become of each model in a queue
    pub turn_waits: &'static str,
    pub turn_runs: &'static str,
    pub turn_done: &'static str,
    pub turn_cancelled: &'static str,
    pub turn_failed: &'static str,
    pub why_turn_asks: &'static str,
    pub why_turn_occupied: &'static str,
    pub began_warm: &'static str,
    pub tests_cancelled: &'static str,
    /// Name of the model that ran before the tests
    pub former_started: fn(&str) -> String,
    pub former_left_alone: fn(&str) -> String,
    pub former_not_started: fn(&str) -> String,
    pub former_unknown: fn(&str) -> String,
    /// For screen readers, because the button for the chosen models has the same text
    pub compare_tested: &'static str,
    pub preparing_tests: &'static str,
    pub former_comes_back: fn(&str) -> String,
    pub low_battery: fn(u8) -> String,
    pub low_power_mode: &'static str,
    pub test_these_question: fn(usize) -> String,
    /// Takes the time of all tests together.
    pub takes_about: fn(&str) -> String,
    pub tests_intro: &'static str,
    pub nothing_to_test: &'static str,
    pub number_of_results: fn(usize) -> String,
    pub model: &'static str,
    pub found_line: &'static str,
    pub size_on_disk: &'static str,
    pub test_date: &'static str,
    pub tokens_per_second: &'static str,
    pub waiting_time: &'static str,
    pub short_seconds: fn(&str) -> String,
    pub short_minutes: fn(u64, u64) -> String,
    pub number_of: fn(usize, usize) -> String,
    pub not_tested: &'static str,
    /// Next to a model that did harm in a job
    pub careful: &'static str,
    /// Next to a model whose speed was disturbed by something
    pub measured_unsure: &'static str,
    /// Next to a model that was tested with an older version of the test
    pub older_questions: &'static str,
    pub not_counted: &'static str,
    pub chosen_column: &'static str,
    pub not_on_this_mac: &'static str,
    pub tested_differently: &'static str,
    pub without_result: &'static str,
    /// Before the columns of the table
    pub sort_by: &'static str,
    pub reverse_order: &'static str,
    pub choose_key: fn(&str) -> String,
    pub choose_all: &'static str,
    pub choose_none: &'static str,
    pub number_chosen: fn(usize) -> String,
    pub compare: &'static str,
    pub compare_hint: &'static str,
    pub cannot_be_tested: fn(usize) -> String,
    pub test_again: &'static str,
    pub older_results: fn(usize) -> String,
    pub show_result_of: fn(&str) -> String,
    pub remove_result: &'static str,
    pub remove_result_of: fn(&str) -> String,
    /// Name of the model, date and time
    pub remove_result_question: fn(&str, &str) -> String,
    pub result_removed: &'static str,
    pub result_not_removed: &'static str,
    pub comparison: &'static str,
    pub back: &'static str,
    pub faster: &'static str,
    pub shorter: &'static str,
    pub smaller: &'static str,
    pub better: &'static str,
    /// One of the words above, and the letters of the models that are worse
    pub than: fn(&str, &[String]) -> String,
    pub about_the_same: &'static str,
    pub speed_comes_from: &'static str,
    pub number_of_tests: fn(usize) -> String,
    /// Next to the text above
    pub more_not_compared: fn(usize) -> String,
    pub not_compared: fn(&str) -> String,
    pub why_other_questions: &'static str,
    pub why_on_battery: &'static str,
    pub why_not_on_battery: &'static str,
    pub why_unknown_power: &'static str,
    pub second_test_hint: fn(&[String]) -> String,
    pub about_comparison: &'static str,
    pub speeds: &'static str,
    /// All questions with tools together
    pub in_total: &'static str,
    pub found_short: fn(Option<bool>) -> &'static str,
    pub outcome: fn(CaseOutcome) -> &'static str,
    pub job_outcome: fn(CaseOutcome, Option<JobProblem>) -> &'static str,
    pub settings_differ: &'static str,
    pub same_settings: &'static str,
    pub program: &'static str,
    pub version: &'static str,
    pub quantization: &'static str,

    /// Deleting a model
    pub delete: &'static str,
    /// The button. It only opens a question.
    pub delete_ask: &'static str,
    pub delete_name: fn(&str) -> String,
    pub delete_checking: &'static str,
    pub delete_is_first: &'static str,
    pub deleting: fn(&str) -> String,
    pub coming_back: fn(&str) -> String,
    pub cannot_delete: &'static str,
    /// Why, and what helps. Also takes the name of the model, and the file that is needed.
    pub obstacle: fn(&Obstacle, &str, &str) -> String,
    /// Name and size
    pub delete_question: fn(&str, &str) -> String,
    pub changed_since: &'static str,
    pub why_changed: &'static str,
    /// Number of files
    pub into_trash: fn(usize) -> String,
    pub gone_for_good: &'static str,
    pub load_again: &'static str,
    /// Number and size of files, and the names of the models that need them
    pub files_stay: fn(usize, &str, &[String]) -> String,
    /// Keys of the entries
    pub entries_go: fn(&[String]) -> String,
    /// Commands for the terminal
    pub commands_stop: fn(&[String]) -> String,
    /// Speed and right answers
    pub was_tested: fn(&str) -> String,
    /// Number and size of files
    pub files_that_go: fn(usize, &str) -> String,
    pub move_to_trash: &'static str,
    pub delete_for_good: &'static str,
    pub deleted: fn(&str) -> String,
    pub in_trash: fn(&str) -> String,
    pub freed: fn(&str) -> String,
    pub entries_left: &'static str,
    pub take_back: &'static str,
    pub show_trash: &'static str,
    pub trash_not_shown: &'static str,
    pub last_deleted: fn(&str) -> String,
    pub came_back: fn(&str) -> String,
    pub not_deleted: fn(&str) -> String,
    pub nothing_left: fn(&str) -> String,
    pub nothing_changed: &'static str,
    pub why_not_followed: fn(&str) -> String,
    pub why_no_trash: &'static str,
    pub why_ollama_not_started: &'static str,
    pub why_ollama_refused: &'static str,
    pub why_ollama_silent: &'static str,
    pub why_ollama_still_there: &'static str,
    pub stuck_in_trash: &'static str,
    pub not_back: fn(&str) -> String,
    pub why_not_in_trash: &'static str,
    pub why_place_taken: fn(&str) -> String,
    pub why_key_taken: fn(&str) -> String,
    pub entries_not_back: fn(&str) -> String,
    pub remove_without_file: fn(&str) -> String,
    pub entry_removed: fn(&str) -> String,
    pub entry_stays: fn(&str) -> String,

    /// The menu of the app. It has the words of macOS.
    pub menu_about: &'static str,
    pub menu_settings: &'static str,
    pub menu_hide: &'static str,
    pub menu_hide_others: &'static str,
    pub menu_show_all: &'static str,
    pub menu_quit: &'static str,
    pub menu_edit: &'static str,
    pub undo: &'static str,
    pub redo: &'static str,
    pub cut: &'static str,
    pub paste: &'static str,
    pub select_all: &'static str,
    pub menu_view: &'static str,
    pub full_screen: &'static str,
    pub menu_window: &'static str,
    pub minimize: &'static str,
    pub zoom: &'static str,
    pub bring_all_to_front: &'static str,

    /// The menu of the icon in the menu bar
    pub open_app: &'static str,
    pub stop_and_quit: &'static str,
    pub cancel_start: &'static str,
    /// The window opens with it.
    pub show_question: &'static str,
    pub show_message: &'static str,
    pub show_full_memory: &'static str,
    pub empty_list: &'static str,

    pub stays_in_menu_bar: &'static str,
    pub close_window: &'static str,
    pub quit: &'static str,
    pub lost_by_quitting: &'static str,
    pub discard_and_quit: &'static str,
    pub dont_quit: &'static str,
    /// Key of the model that is loading
    pub quit_while_loading: fn(&str) -> String,
    pub cancel_and_quit: &'static str,
    pub quit_when_ready: &'static str,
    /// Key of the model that runs
    pub quit_while_running: fn(&str) -> String,
    /// Name of the version
    pub quit_while_downloading: fn(&str) -> String,
    pub pause_and_quit: &'static str,
    pub quits_soon: &'static str,
    /// Key of the model that is loading
    pub quits_after_start: fn(&str) -> String,

    /// The message of a second copy of the app if the first one does not react
    pub does_not_react: &'static str,
    pub does_not_react_hint: &'static str,
}

/// `1 Datei`, `1.234 Dateien`
fn count(language: Language, number: usize, one: &str, many: &str) -> String {
    let word = if number == 1 { one } else { many };
    format!("{} {word}", language.number(number as u64))
}

fn number_list(numbers: &[u32]) -> String {
    let numbers: Vec<String> = numbers.iter().map(u32::to_string).collect();
    numbers.join(", ")
}

/// `a`, `a und b`, `a, b und c`
fn listed(parts: &[String], and: &str) -> String {
    match parts {
        [first @ .., last] if !first.is_empty() => format!("{} {and} {last}", first.join(", ")),
        _ => parts.concat(),
    }
}

/// More part numbers than this are only counted.
const LISTED_PARTS: usize = 4;

pub const DE: Texts = Texts {
    navigation: "Navigation",
    nav_models: "Modelle",
    nav_find: "Finden",
    nav_tests: "Tests",
    nav_settings: "Einstellungen",

    tests_about: "Geschwindigkeit und Werkzeugaufrufe der Modelle messen und vergleichen.",
    open_models: "Modelle öffnen",

    language: "Sprache",
    language_hint: "Gilt sofort für die ganze App.",

    open_at_login: "Beim Anmelden öffnen",
    open_at_login_hint: "Nach dem Anmelden erscheint nur das Symbol in der Menüleiste, kein Fenster. Ein Modell startet dabei nie.",
    login_where: "macOS zeigt den Eintrag auch in den Systemeinstellungen unter „Allgemein“ → „Anmeldeobjekte & Erweiterungen“.",
    login_switched_off: "In den Systemeinstellungen ist der Eintrag ausgeschaltet, deshalb öffnet sich nach dem Anmelden nichts. Du kannst ihn dort unter „Allgemein“ → „Anmeldeobjekte & Erweiterungen“ wieder einschalten.",
    login_needs_app: "Das geht nur mit der installierten App. Gerade läuft LlmManager ohne sie, zum Beispiel aus dem Terminal.",
    login_wrong_folder: |app| {
        format!(
            "Das geht nur, wenn die App im Ordner „Programme“ liegt. Diese Kopie liegt hier: {app}"
        )
    },
    login_other_copy: |app| {
        format!("Nach dem Anmelden öffnet sich eine andere Kopie der App: {app}")
    },
    login_app_gone: |app| {
        format!("Nach dem Anmelden öffnet sich nichts, weil hier keine App mehr liegt: {app}")
    },
    login_correct: "Diese App eintragen",
    login_foreign: |file| {
        format!(
            "Diese Datei ist nicht von LlmManager oder wurde geändert, deshalb bleibt sie, wie sie ist: {file}. Wenn du sie nicht brauchst, lösche sie. Dann kannst du hier wieder wählen."
        )
    },
    login_unreadable: |file| {
        format!("Diese Datei kann nicht gelesen werden, deshalb bleibt sie, wie sie ist: {file}")
    },
    login_not_changed: |file| {
        format!("Das hat nicht geklappt. Diese Datei konnte nicht geändert werden: {file}")
    },

    about: "etwa",
    at_most: "höchstens",
    at_least: "mindestens",
    unknown: "unbekannt",

    settings_damaged: "Die Einstellungsdatei war beschädigt. Sie liegt jetzt als settings.toml.broken im selben Ordner, und es gelten die Standardwerte.",
    settings_unreadable: "Die Einstellungen konnten nicht gelesen werden. Es gelten die Standardwerte.",
    settings_not_saved: "Die Einstellungen konnten nicht gespeichert werden. Die Änderung gilt nur bis zum Beenden der App.",
    close: "Schließen",

    refresh: "Aktualisieren",
    refreshing: "Wird aktualisiert …",
    models: |number| count(Language::German, number, "Modell", "Modelle"),
    used: |size| format!("{size} belegt"),
    free: |size| format!("{size} frei"),
    search: "Modelle durchsuchen",
    all_sources: "Alle Quellen",
    all_verdicts: "Alle Einschätzungen",
    source: "Quelle",
    verdict: "Einschätzung",
    sort: "Sortierung",
    by_name: "Nach Name",
    by_size: "Nach Größe",
    by_verdict: "Nach Einschätzung",
    verdict_basis: |context, limit| {
        format!("Einschätzung für {context} Kontext und {limit} Speicherlimit")
    },
    limit_unknown: "unbekanntes",
    shown_of: |shown, all| {
        let all = count(Language::German, all, "Modell", "Modellen");
        format!("{shown} von {all}")
    },

    searching: "Modelle werden gesucht …",
    no_models: "Keine Modelle gefunden",
    searched_folders: "In diesen Ordnern liegt noch kein Modell:",
    no_models_hint: "Lade ein Modell in LM Studio oder Ollama herunter und klicke dann auf „Aktualisieren“.",
    no_match: "Kein Modell passt zu Suche und Filtern",
    reset_filters: "Suche und Filter zurücksetzen",
    scan_failed: "Die Modelle konnten nicht gelesen werden",
    scan_failed_hint: "Prüfe, ob LlmManager auf diese Ordner zugreifen darf, und klicke dann auf „Aktualisieren“.",

    unusable: "Unvollständig oder beschädigt",
    download_unfinished: "Der Download ist nicht abgeschlossen",
    unreadable: "Eine Datei ist beschädigt oder nicht lesbar",
    parts_missing: |numbers, of| match numbers {
        [number] => format!("Teil {number} von {of} fehlt"),
        _ if numbers.len() <= LISTED_PARTS => {
            format!("Teile {} von {of} fehlen", number_list(numbers))
        }
        _ => format!("{} von {of} Teilen fehlen", numbers.len()),
    },
    weights_missing: "Gewichte fehlen",
    config_missing: "config.json fehlt",
    tokenizer_missing: "Tokenizer fehlt",
    blobs_missing: |number| match number {
        1 => "1 Datendatei fehlt oder ist unvollständig".to_owned(),
        _ => format!("{number} Datendateien fehlen oder sind unvollständig"),
    },
    unassigned: |number, size| {
        let files = count(Language::German, number, "Datei gehört", "Dateien gehören");
        format!("{files} zu keinem Modell ({size})")
    },
    scan_problems: |number| {
        let places = count(Language::German, number, "Stelle wurde", "Stellen wurden");
        format!("{places} nicht gelesen")
    },
    link_ignored: "Verknüpfung, wird nicht verfolgt",
    entries_without_file: |keys| format!("Einträge in der Modellliste ohne Datei: {keys}"),

    list_imported: |number| {
        let entries = count(Language::German, number, "Eintrag", "Einträge");
        format!("Die Modellliste ist angelegt: {entries} aus llm-models.zsh übernommen.")
    },
    notice_no_entry: |key| {
        format!("„{key}“ steht in LLM_ORDER, hat aber keine Datei. Der Eintrag fehlt jetzt.")
    },
    notice_not_in_order: |key| {
        format!("„{key}“ steht nicht in LLM_ORDER und kommt deshalb ans Ende.")
    },
    notice_unknown_default: |key| {
        format!("Das Standardmodell „{key}“ gibt es nicht. Jetzt ist keines festgelegt.")
    },
    notice_state_file: |path| {
        format!("LLM_STATE_FILE zeigt auf {path}. LlmManager nutzt den üblichen Ort.")
    },
    list_damaged: "Die Modellliste (models.toml) ist beschädigt. Sie wurde nicht verändert.",
    list_newer: "Die Modellliste (models.toml) stammt von einer neueren Version von LlmManager. Sie wurde nicht verändert.",
    list_not_read: "Die Modellliste (models.toml) konnte nicht gelesen werden.",
    list_not_saved: "Die Modellliste (models.toml) konnte nicht gespeichert werden.",
    list_not_imported: "Die Liste der Terminal-Befehle (llm-models.zsh) konnte nicht übernommen werden.",
    list_problem_effect: "Die Modelle werden trotzdem angezeigt, aber ohne Schlüssel, Extra-Flags und Notizen.",
    technical_details: "Technische Details",

    fits: "Passt",
    tight: "Knapp",
    too_big: "Zu groß",
    verdict_unknown: "Unbekannt",

    close_details: "Details schließen",
    show_in_finder: "Im Finder zeigen",
    show_failed: "Der Finder konnte die Datei nicht zeigen. Gibt es sie noch?",
    copy_path: "Pfad kopieren",
    path_copied: "Pfad kopiert",
    copy_failed: "Der Pfad konnte nicht kopiert werden.",

    memory: "Speicherbedarf",
    need_of_limit: |need, limit| format!("{need} von {limit}"),
    fits_hint: "Passt mit Reserve: Der Bedarf liegt bei höchstens 80 % des Limits.",
    tight_hint: "Passt nur mit wenig Reserve. Schließe vorher große Apps.",
    partly_on_ssd: "Passt, teils auf SSD",
    partly_on_ssd_hint: |size| {
        format!(
            "Auf der SSD bleiben {size}, die Splash bei Bedarf liest. Es nutzt fast den ganzen Speicher, also schließe vorher große Apps."
        )
    },
    waiting_hint: "macOS lässt zwischen zwei Starts des Servers etwas Zeit vergehen.",
    late_load_hint: "LM Studio lädt das abgebrochene Modell vielleicht noch zu Ende. Erst danach ist Platz für das nächste.",
    too_big_hint: "Das Modell braucht mehr Speicher, als die GPU nutzen darf.",
    why_not_ready: "Ohne vollständige und lesbare Dateien ist keine Einschätzung möglich.",
    why_missing_files: |files| {
        format!("Die Extra-Flags nennen eine Datei, die es nicht gibt: {files}")
    },
    why_cache_type: "Die Extra-Flags nennen einen unbekannten Zahlentyp für den Kontext-Cache.",
    why_missing_values: "Den Modelldateien fehlen Angaben, die für die Berechnung nötig sind.",
    why_not_measured: "Für dieses Modell mit diesen Einstellungen hat noch niemand gemessen, was Splash braucht.",
    why_maybe_too_big: "Bekannt ist nur die Obergrenze, und die liegt über dem Limit. Das Modell kann trotzdem passen.",
    why_no_limit: "Das Speicherlimit dieses Macs konnte nicht gelesen werden.",
    context: "Kontext",
    hermes_hint: "hermes braucht mindestens 64K.",
    too_small_for_hermes: "Zu klein für hermes, das mindestens 64K braucht.",
    flags_of: "Extra-Flags von",
    calculated_with: |key| format!("Gilt mit den Extra-Flags von {key}."),
    weights: "Gewichte",
    context_cache: "Kontext-Cache",
    working_space: "Arbeitsbereich",
    need: "Bedarf",
    gpu_limit: "Limit der GPU",
    gpu_limit_default: "Limit der GPU (Vorgabe von macOS)",
    stays_on_ssd: "Bleibt auf der SSD",
    not_measured: "Aus Dateigrößen und Modelldaten berechnet, nicht gemessen.",

    edit: "Bearbeiten",
    edit_key: |key| format!("{key} bearbeiten"),
    add_entry: "Eintrag anlegen",
    editing: "Eintrag bearbeiten",
    adding: "Neuer Eintrag",
    key: "Schlüssel",
    key_hint: "Damit startet llm-start das Modell. Kleinbuchstaben, Ziffern, Punkt, Binde- und Unterstrich.",
    key_hint_lm_studio: "Kurzer Name in der Modellliste. Kleinbuchstaben, Ziffern, Punkt, Binde- und Unterstrich.",
    alias_hint: "Diesen Modellnamen geben andere Programme an.",
    alias_in_lm_studio: |name| format!("Andere Programme geben {name} als Modellnamen an."),
    context_hint: "Anzahl der Tokens, zum Beispiel 65536 oder 64K.",
    context_hint_max: |max| {
        format!("Anzahl der Tokens, zum Beispiel 65536 oder 64K. Das Modell kann höchstens {max}.")
    },
    flags_hint: "Für llama-server, getrennt durch Leerzeichen.",
    flags_hint_splash: "Für Splash, getrennt durch Leerzeichen. --max-memory 16G lässt mehr Speicher für andere Apps, dafür kommt mehr von der SSD, und die Antworten werden langsamer. --idle-release 30m hält das Modell nach der letzten Frage länger im Speicher, sonst 10 Minuten.",
    description: "Beschreibung",
    description_hint: "Steht im Menü von llm-start.",
    notes_hint: "Nur für dich.",
    use_as_default: "Als Standardmodell verwenden",
    is_default_hint: "Das ist das Standardmodell. Um das zu ändern, lege bei einem anderen Modell den Standard fest.",
    save: "Speichern",
    saving: "Wird gespeichert …",
    unsaved_question: "Deine Änderungen sind noch nicht gespeichert.",
    keep_editing: "Weiter bearbeiten",
    discard: "Verwerfen",
    saved: "Gespeichert.",
    saved_in_app_only: "Nur in der App gespeichert. Die Terminal-Befehle kennen die Änderung noch nicht: Die Meldung über der Modellliste zeigt, was fehlt.",
    saved_not_written: "In der App gespeichert, aber llm-models.zsh wurde nicht geschrieben.",
    not_saved: "Nicht gespeichert.",

    key_missing: "Der Schlüssel fehlt.",
    key_invalid: "Erlaubt sind Kleinbuchstaben a–z, Ziffern, Punkt, Binde- und Unterstrich. Das erste Zeichen ist ein Buchstabe oder eine Ziffer.",
    key_taken: |key| format!("Den Schlüssel {key} hat schon ein anderer Eintrag."),
    alias_missing: "Der Alias fehlt.",
    alias_invalid: "Der Alias darf weder Komma noch Leerzeichen enthalten und nicht mit einem Bindestrich beginnen.",
    context_invalid: "Gib eine Zahl größer als 0 ein, zum Beispiel 65536 oder 64K.",
    context_too_large: "Diese Zahl ist zu groß.",
    context_above_max: |max| {
        format!(
            "Das Modell ist nur für {max} Tokens gemacht. Darüber werden Antworten oft unbrauchbar."
        )
    },
    text_invalid: "Der Text enthält ein Zeichen, das nicht gespeichert werden kann.",

    flag_is_file: |flag| format!("{flag} geht hier nicht: Die Modelldatei steht schon im Eintrag."),
    flag_is_context: |flag| format!("{flag} geht hier nicht: Nimm dafür das Feld Kontext."),
    flag_is_alias: |flag| format!("{flag} geht hier nicht: Nimm dafür das Feld Alias."),
    flag_is_address: |flag| {
        format!(
            "{flag} geht hier nicht: App und Terminal-Befehle würden den Server nicht mehr finden."
        )
    },
    flag_opens_network: |flag| {
        format!(
            "{flag} geht hier nicht: Damit könnten andere Geräte den Server erreichen, oder er selbst fremde Adressen."
        )
    },
    flag_runs_tools: |flag| {
        format!(
            "{flag} geht hier nicht: Damit könnte jede Anfrage an den Server Programme auf diesem Mac ausführen."
        )
    },
    flag_opens_folder: |flag| {
        format!(
            "{flag} geht hier nicht: Damit könnte jede Anfrage an den Server Dateien dieses Macs lesen."
        )
    },
    flag_loads_other_model: |flag| {
        format!(
            "{flag} geht hier nicht: llama-server würde ein anderes Modell wählen oder herunterladen."
        )
    },
    flag_only_prints: |flag| {
        format!("{flag} geht hier nicht: llama-server zeigt damit nur einen Text und beendet sich.")
    },
    flag_is_variable: |word| {
        format!("{word}: Umgebungsvariablen wirken hier nicht. Verwende das passende Flag.")
    },
    flag_has_space: |word| {
        format!(
            "{word}: Werte mit Leerzeichen sind nicht möglich, auch nicht in Anführungszeichen. llama-serve trennt an jedem Leerzeichen."
        )
    },
    flag_has_quotes: |word| {
        format!("{word}: Lass die Anführungszeichen weg, sie würden zum Wert gehören.")
    },
    flag_has_home: |path| {
        format!("~ und $HOME wirken hier nicht. Schreibe den ganzen Pfad: {path}")
    },
    flag_unknown: |flag| {
        format!("Dein llama-server kennt {flag} nicht. Der Start wird vermutlich scheitern.")
    },
    flag_removed: |flag| {
        format!("Dein llama-server unterstützt {flag} nicht mehr. Der Start wird scheitern.")
    },
    flag_without_value: |flag| format!("Hinter {flag} fehlt ein Wert."),
    flag_missing: |word| format!("„{word}“ gehört zu keinem Flag."),
    flag_with_equals_sign: |flag| {
        format!(
            "Schreibe hinter {flag} ein Leerzeichen statt „=“, sonst versteht es llama-server nicht."
        )
    },
    flag_set_twice: |flag| {
        format!("{flag} legt llama-serve schon selbst fest. Dein Wert ersetzt den üblichen.")
    },
    flag_is_secret: |flag| format!("Den Wert von {flag} kann jedes Programm auf diesem Mac lesen."),
    flag_writes_files: |flag| {
        format!("Mit {flag} schreibt der Server Dateien, vielleicht auch mit deinen Fragen.")
    },
    flag_hides_log: |flag| {
        format!("Mit {flag} kann LlmManager nach einem Fehlstart keinen Grund mehr nennen.")
    },
    flag_not_counted: |flag| format!("Die Datei hinter {flag} fehlt in der Speicherberechnung."),
    flag_runs_program: |flag| {
        format!("Mit {flag} startet der Server ein Programm aus diesem Ordner.")
    },

    more: "Mehr",
    place_in_list: |place, count| format!("Platz {place} von {count} in der Modellliste"),
    make_default: "Als Standard festlegen",
    move_up: "Nach oben",
    move_down: "Nach unten",
    remove: "Aus der Liste entfernen",
    remove_key: |key| format!("{key} aus der Liste entfernen"),
    remove_question: |key| {
        format!("{key} aus der Modellliste entfernen? Die Modelldateien bleiben auf dem Mac.")
    },
    remove_yes: "Entfernen",
    why_default_stays: "Das Standardmodell kannst du erst entfernen, wenn ein anderes der Standard ist.",
    why_running_stays: "Das Modell läuft gerade. Stoppe es zuerst.",
    not_changed: "Die Liste wurde nicht geändert.",
    changes_after_restart: "Die neuen Einstellungen gelten erst nach einem Neustart des Modells.",
    restart: "Neu starten",

    zsh_not_taken_over: "Die Liste der Terminal-Befehle (llm-models.zsh) hat andere Werte als die App.",
    zsh_not_taken_over_same: "Die Terminal-Befehle haben noch ihre eigene Liste (llm-models.zsh), zurzeit mit denselben Werten. Soll LlmManager sie ab jetzt aktuell halten?",
    zsh_changed_outside: "llm-models.zsh wurde außerhalb von LlmManager geändert und hat jetzt andere Werte als die App.",
    zsh_changed_outside_same: "llm-models.zsh wurde außerhalb von LlmManager geändert. Die Werte sind gleich geblieben.",
    zsh_behind: "Die letzte Änderung fehlt noch in llm-models.zsh. Die Terminal-Befehle kennen sie nicht.",
    zsh_missing: "Die Liste der Terminal-Befehle (llm-models.zsh) fehlt. Ohne sie startet kein GGUF-Modell.",
    zsh_unreadable: "Die Liste der Terminal-Befehle (llm-models.zsh) ist nicht lesbar. So startet kein GGUF-Modell.",
    take_over: "Aktuell halten …",
    later: "Später",
    use_app_list: "Werte der App verwenden …",
    use_zsh_list: "Werte der Datei verwenden …",
    create_zsh_list: "Anlegen …",
    try_again: "Noch einmal versuchen",
    differences: |number| count(Language::German, number, "Unterschied", "Unterschiede"),
    value_differs: |key, field, app, zsh| {
        format!("{key}, {field}: {app} in der App, {zsh} in der Datei")
    },
    only_in_app: |key| format!("{key} fehlt in der Datei"),
    only_in_zsh: |key| format!("{key} fehlt in der App"),
    order_differs: |app, zsh| format!("Reihenfolge: {app} in der App, {zsh} in der Datei"),
    default_differs: |app, zsh| format!("Standardmodell: {app} in der App, {zsh} in der Datei"),
    in_order_without_entry: |key| format!("{key} steht in LLM_ORDER, aber ohne Modell"),
    entry_not_in_order: |key| format!("{key} fehlt in LLM_ORDER"),
    model_file: "Datei",
    empty: "leer",
    replace_question: "llm-models.zsh durch die Liste der App ersetzen?",
    adopt_question: "Die Werte aus llm-models.zsh in die App übernehmen? Danach schreibt LlmManager auch die Datei neu.",
    create_question: "llm-models.zsh mit der Liste der App anlegen?",
    backup_hint: "Die jetzige Datei bleibt als Kopie daneben liegen (llm-models.zsh.bak. mit Datum und Uhrzeit).",
    backup_if_changed: "Ändert sich dabei ihr Text, bleibt die jetzige Datei als Kopie daneben liegen (llm-models.zsh.bak. mit Datum und Uhrzeit).",
    app_writes_from_now_on: "Ab dann steht jede Änderung in der App auch sofort dort.",
    adopt_removes: |keys| format!("Aus der App verschwinden dabei: {keys}"),
    lost_lines: |number| {
        let lines = count(Language::German, number, "Zeile steht", "Zeilen stehen");
        format!("{lines} danach nur noch in der Kopie")
    },
    replace: "Ersetzen",
    adopt: "Übernehmen",
    create: "Anlegen",
    zsh_written: "Beide Listen sind jetzt gleich, und LlmManager schreibt jede Änderung in beide.",
    backup_is_at: |path| format!("Die frühere Fassung liegt hier: {path}"),
    zsh_not_written: "llm-models.zsh wurde nicht geschrieben.",

    why_changed_meanwhile: "Eine der beiden Listen wurde gerade an anderer Stelle geändert. Es wurde nichts überschrieben. Sieh dir den neuen Stand an und versuche es noch einmal.",
    why_entry_changed: "Der Eintrag wurde inzwischen an anderer Stelle geändert. Es wurde nichts überschrieben. Schließe das Formular und öffne es neu, um den jetzigen Stand zu sehen.",
    why_symbolic_link: |path| {
        format!(
            "{path} ist eine Verknüpfung auf eine andere Datei. LlmManager ersetzt sie nicht. Lege dort eine normale Datei an."
        )
    },
    why_not_writable: |path| {
        format!(
            "{path} lässt sich nicht schreiben. Prüfe die Zugriffsrechte und den freien Speicherplatz."
        )
    },
    why_check_failed: "Die neue Datei hat die Prüfung mit zsh nicht bestanden und wurde verworfen.",
    why_list_problem: "Die Modellliste (models.toml) lässt sich nicht lesen oder schreiben.",
    only_app_changed: "In der App sind die Werte schon übernommen.",

    model_list: "Modellliste",
    no_list_entry: "Für dieses Modell gibt es noch keinen Eintrag.",
    no_entry_for_llama_cpp: "Für llama.cpp gibt es noch keinen Eintrag.",
    mlx_without_entry: "Noch kein Eintrag. Der erste Start legt einen mit dem gewählten Kontext an.",
    ollama_only_listed: "Modelle von Ollama zeigt LlmManager nur an.",
    reading_list: "Die Modellliste wird gelesen …",
    default_model: "Standard",
    file_missing: "Datei fehlt",
    alias: "Alias",
    extra_flags: "Extra-Flags",
    none: "keine",
    notes: "Notizen",
    for_programs: "Für andere Programme",
    address: "Adresse",
    model_name: "Modellname",
    copy: "Kopieren",
    copy_address: "Adresse kopieren",
    copy_model_name: "Modellnamen kopieren",
    address_copied: "Adresse kopiert",
    model_name_copied: "Modellname kopiert",
    text_not_copied: "Das Kopieren hat nicht funktioniert.",
    others_keep_settings: "Welches Modell hermes, opencode und pi verwenden, steht in ihren eigenen Einstellungen. LlmManager ändert sie nicht.",
    for_hermes: "hermes damit starten",
    copy_command: "Befehl kopieren",
    command_copied: "Befehl kopiert",
    splash_hermes_hint: "Im Terminal eingeben. Der Befehl benutzt ein eigenes Profil von hermes; die normalen Einstellungen von hermes bleiben, wie sie sind.",

    server: "Lokaler Server",
    server_checking: "Status wird gelesen",
    server_unknown: "Status unbekannt",
    server_stopped: "Gestoppt",
    server_failed: "Start fehlgeschlagen",
    server_ended: "Unerwartet beendet",
    server_loading: "Wird geladen",
    server_warming_up: "Wärmt auf",
    steps: |done, steps| format!("{done} von {steps} Schritten"),
    server_switching: "Startet gleich",
    server_stopping: "Wird gestoppt",
    server_cancelling: "Wird abgebrochen",
    server_running: "Läuft",
    server_released: "Läuft, Speicher frei",
    server_silent: "Antwortet nicht",
    server_crashed: "Abgestürzt, startet neu",
    opening_lm_studio: "LM Studio wird geöffnet",
    server_other: |port| format!("Port {port} ist belegt"),
    in_program: |program| format!("in {program}"),
    key_in_program: |key, program| format!("{key} ({program})"),
    also_loaded: |name, program| format!("In {program} geladen: {name}"),
    maybe_loaded: |program| format!("{program} sagt nicht, was geladen ist."),
    with_context: |context| format!("{context} Kontext"),
    runs_for: |time| format!("Seit {time}"),

    ram: "Arbeitsspeicher",
    ram_free: "Frei",
    ram_free_hint: "So zählt macOS: Auch der Speicher offener Apps gilt als frei, weil er sich komprimieren lässt.",
    pressure: "Druck",
    pressure_normal: "normal",
    pressure_high: "hoch",
    pressure_critical: "kritisch",
    pressure_is: |word| format!("Speicherdruck: {word}"),
    swap: "Swap",

    free_memory: "Speicher freigeben …",
    looking_for_programs: "Offene Programme werden gesucht …",
    which_programs: "Welche Programme sollen beendet werden?",
    which_programs_hint: "Nichts wird erzwungen: Apps können noch fragen, ob etwas gesichert werden soll. macOS und Programme mit einem geladenen Modell stehen nicht in der Liste. Deine Auswahl gilt auch beim nächsten Mal.",
    nothing_to_close: "Gerade ist nichts offen, was beendet werden könnte.",
    programs_in_dock: "Apps",
    programs_in_background: "Im Hintergrund",
    programs_in_background_hint: "Sie enden meist ohne Rückfrage, und eine andere App kann sie noch brauchen.",
    chosen_programs: |number, size| match number {
        0 => "Nichts ausgewählt".to_owned(),
        _ => {
            let programs = count(Language::German, number, "Programm", "Programme");
            format!("{programs} ausgewählt, zusammen {size}")
        }
    },
    close_programs: "Programme beenden",
    waiting_for_programs: |names| format!("Wird beendet: {names}"),
    programs_closed: |number| match number {
        1 => "1 Programm ist beendet.".to_owned(),
        _ => format!("{number} Programme sind beendet."),
    },
    memory_in_use: |before, after| {
        format!("Belegter Arbeitsspeicher: vorher {before}, jetzt {after}.")
    },
    programs_still_open: |names| {
        format!(
            "Noch offen: {names}. Vielleicht wartet dort eine Frage, ob etwas gesichert werden soll, oder macOS hat das Programm gleich wieder gestartet."
        )
    },

    the_model: "das Modell",
    ram_critical: |key| {
        format!(
            "Der Arbeitsspeicher ist fast voll. macOS könnte Apps beenden. Stoppe {key}, oder schließe große Apps."
        )
    },
    room_enough: "Gerade ist genug Arbeitsspeicher frei.",
    room_short: |missing| {
        format!(
            "Gerade fehlen etwa {missing} Arbeitsspeicher. Schließe große Apps, oder wähle ein kleineres Modell oder weniger Kontext."
        )
    },
    room_unknown: "Ob der Arbeitsspeicher gerade reicht, ist nicht bekannt.",
    much_swap: |used| {
        format!(
            "Schon {used} sind auf die SSD ausgelagert (Swap), das kann den Mac bremsen. Schließe Apps, die du nicht brauchst, oder starte den Mac neu."
        )
    },
    low_limit: |limit, wanted| {
        format!(
            "Die GPU darf nur {limit} nutzen, große Modelle brauchen {wanted}. Nach jedem Neustart gilt wieder die Vorgabe von macOS, wenn kein LaunchDaemon den Wert setzt. Bis dahin hilft im Terminal:"
        )
    },
    keeps_prompts: |size| {
        format!(
            "llama-server merkt sich alte Prompts im Arbeitsspeicher, damit sie beim nächsten Mal schneller sind: bis zu {size} zusätzlich zum Modell. Mit dem Extra-Flag --cache-ram 1024 ist es höchstens etwa 1 GB."
        )
    },
    limit_prompts: "Begrenzen",
    limit_prompts_of: |key| format!("Speicher für alte Prompts von {key} begrenzen"),

    start: "Starten",
    start_key: |key| format!("{key} starten"),
    switch: "Zu diesem Modell wechseln",
    switch_key: |key| format!("Zu {key} wechseln"),
    stop: "Stoppen",
    stop_key: |key| format!("{key} stoppen"),
    cancel: "Abbrechen",
    start_anyway: "Trotzdem starten",
    show: "Anzeigen",
    too_big_question: |need, limit| {
        format!(
            "Das Modell braucht {need}, die GPU darf aber nur {limit} nutzen. Der Start kann scheitern oder den Mac stark bremsen."
        )
    },
    short_of_memory: |missing, apps| {
        format!(
            "Im Arbeitsspeicher fehlen gerade etwa {missing}, denn andere Apps belegen etwa {apps}. Damit der Mac nicht langsam wird, schließe große Apps, oder wähle ein kleineres Modell oder weniger Kontext."
        )
    },
    starts_with_context: |context| {
        format!("Startet mit {context} Kontext, wie in der Modellliste.")
    },
    starts_with_chosen: |context| format!("Startet mit {context} Kontext, wie unten gewählt."),
    restart_with_context: |context| format!("Mit {context} Kontext neu laden"),
    not_from_app: "In LM Studio geladen, aber nicht von LlmManager.",
    start_with: |program| format!("Mit {program} starten"),
    first_start_in_splash: |context| {
        format!(
            "Der erste Start mit Splash legt einen Eintrag mit {context} Kontext in der Modellliste an."
        )
    },
    released_hint: "Eine Weile kam keine Frage, darum hat Splash den Speicher freigegeben. Die nächste Frage lädt das Modell wieder.",
    long_first_start: "Nach einem Update von Splash kann der erste Start bis zu drei Minuten dauern.",
    splash_from_terminal: |port| {
        format!("Im Terminal gestartet, nicht von LlmManager (Port {port}).")
    },
    unload_it_there: "LM Studio nennt keinen Namen dafür. Entlade das Modell deshalb direkt in LM Studio.",
    ollama_hint: |name| {
        format!(
            "LlmManager beendet keine Modelle von Ollama. Ollama entlädt es nach einigen Minuten von selbst, oder sofort mit „ollama stop {name}“ im Terminal."
        )
    },
    other_is_busy: |key| format!("Zuerst muss {key} fertig sein oder abgebrochen werden."),
    gguf_without_entry: "Zum Starten fehlt ein Eintrag in der Modellliste. Weiter unten kannst du ihn anlegen.",
    mlx_without_key: "Für dieses Modell ist kein eindeutiger Name für LM Studio bekannt. Lade es direkt in LM Studio.",

    start_failed: |key| format!("{key} wurde nicht gestartet."),
    run_failed: |key| format!("{key} hat sich unerwartet beendet."),
    unload_failed: "Das Modell wurde nicht entladen.",
    not_remembered: "Das Modell läuft, aber der gewählte Kontext wurde nicht gespeichert.",
    why_not_remembered: "Beim nächsten Mal musst du ihn wieder auswählen. Prüfe, ob die Modellliste beschädigt ist.",
    is_loaded_in: |name, program| format!("{name} ist in {program} geladen."),
    in_foreign_splash: |name, port| {
        let name = name.unwrap_or("Ein Modell");
        format!(
            "{name} ist in einem Splash geladen, das im Terminal gestartet wurde (Port {port}). Dieses Splash wird dabei beendet."
        )
    },
    port_is_taken: |port| {
        format!(
            "Ein anderes Programm benutzt Port {port} und hat vielleicht auch ein Modell geladen."
        )
    },
    unload_question: |_, key| format!("Entladen und {key} starten?"),
    start_anyway_question: |key| format!("{key} trotzdem starten?"),
    unload_foreign_question: |name| {
        format!("{name} wurde nicht von LlmManager geladen. Trotzdem entladen?")
    },
    end_foreign_splash_question: |name, port| {
        let name = name.unwrap_or("einem unbekannten Modell");
        format!("Splash mit {name} wurde im Terminal gestartet (Port {port}). Trotzdem beenden?")
    },
    end_splash: "Beenden",
    unload: "Entladen",
    unload_and_start: "Entladen und starten",
    stop_failed: "Der Server wurde nicht gestoppt.",
    last_log_lines: "Letzte Zeilen des Protokolls",
    why_no_agent: "Der Dienst für llama-serve fehlt in ~/Library/LaunchAgents. Ohne ihn kann LlmManager keine GGUF-Modelle starten.",
    why_agent_not_loaded: "macOS hat den Dienst für llama-serve nicht geladen. Melde dich einmal ab und wieder an.",
    why_system: "macOS hat nicht wie erwartet geantwortet. Versuche es noch einmal.",
    why_busy: "Ein anderer Start oder Stopp ist noch nicht fertig. Versuche es gleich noch einmal.",
    why_file_missing: |file| {
        format!(
            "Die Datei {file} fehlt. Lade sie noch einmal herunter oder korrigiere den Eintrag."
        )
    },
    why_file_damaged: "Die Modelldatei ist beschädigt. Lade sie noch einmal herunter.",
    why_list_unreadable: "Die Liste der Terminal-Befehle (llm-models.zsh) ist nicht lesbar. Prüfe die letzten Änderungen darin.",
    why_not_in_zsh_list: "Das Modell fehlt in llm-models.zsh, und nur diese Liste liest der Server. Die Meldung über der Modellliste hilft weiter.",
    why_list_differs: |names| {
        format!(
            "In llm-models.zsh stehen andere Werte als in der App ({names}), und nur diese Liste liest der Server. Die Meldung über der Modellliste hilft weiter."
        )
    },
    why_other_state_file: |path| {
        format!(
            "LLM_STATE_FILE in llm-models.zsh zeigt auf {path}. Trage dort wieder den üblichen Ort ein."
        )
    },
    why_not_selected: "Die Auswahl des Modells konnte nicht gespeichert werden. Prüfe, ob du in ~/.config/llm-serve schreiben darfst.",
    why_port_in_use: |port| {
        format!(
            "Ein anderes Programm benutzt Port {port}. Beende es zuerst. Im Terminal zeigt „lsof -i :{port}“, welches es ist."
        )
    },
    why_out_of_memory: "Der Speicher reicht nicht. Schließe große Apps oder nimm ein kleineres Modell.",
    why_unknown_flag: |flag| {
        format!("llama-server kennt das Extra-Flag {flag} nicht. Entferne es aus dem Eintrag.")
    },
    why_bad_flag: |flag| {
        format!("llama-server lehnt den Wert des Extra-Flags {flag} ab. Korrigiere ihn im Eintrag.")
    },
    why_unknown_architecture: |name| {
        format!(
            "Diese Version von llama.cpp kennt die Architektur {name} nicht. Aktualisiere llama.cpp."
        )
    },
    why_not_loaded: "llama-server konnte das Modell nicht laden. Die letzten Zeilen des Protokolls nennen den Grund.",
    why_crashed: "llama-server ist abgestürzt. Vielleicht reicht der Speicher nicht: Schließe große Apps oder nimm ein kleineres Modell.",
    why_ended: "llama-server hat sich ohne bekannten Grund beendet. Vielleicht helfen die letzten Zeilen des Protokolls weiter.",
    why_timed_out: "Das Modell war nach 5 Minuten noch nicht bereit. Schließe große Apps und versuche es noch einmal.",
    why_wrong_model: |alias| {
        format!("Der Server hat stattdessen {alias} geladen. Prüfe die Einträge in llm-models.zsh.")
    },
    why_not_stopped: "Der Server lässt sich auch nicht zwingen. Starte den Mac neu, wenn er weiter Speicher belegt.",
    why_not_llama_cpp: "Dieser Eintrag gehört zu LM Studio und lässt sich nicht mit llama-server starten.",
    why_lms_missing: |file| {
        format!(
            "Das Befehlszeilenprogramm von LM Studio fehlt: {file}. Öffne LM Studio einmal, dann legt es das Programm an."
        )
    },
    why_lm_studio_not_started: "LM Studio oder sein Server lässt sich nicht starten. Öffne LM Studio selbst und versuche es noch einmal.",
    why_lm_studio_unclear: "LM Studio sagt nicht, was geladen ist. Starte LM Studio neu und versuche es noch einmal.",
    why_unknown_to_lm_studio: |key| {
        format!(
            "LM Studio kennt das Modell {key} nicht. Prüfe in LM Studio, ob es dort noch in der Liste steht."
        )
    },
    why_lm_studio_failed: "LM Studio konnte das Modell nicht laden. Vielleicht helfen die letzten Zeilen des Protokolls weiter.",
    why_smaller_context: |wanted, found| {
        format!(
            "LM Studio hat nur {found} statt {wanted} Kontext eingestellt. Das Modell wurde deshalb wieder entladen."
        )
    },
    why_not_unloaded: "LM Studio hat das Modell nicht entladen. Entlade es direkt in LM Studio.",
    why_splash: |problem| {
        use splash::Problem;
        let size = |bytes: u64| Language::German.size(bytes);
        let text = match problem {
            Problem::ProgramMissing(_) => "Splash ist nicht installiert.",
            Problem::DraftMissing(name) => {
                return format!(
                    "Splash braucht dazu noch das kleine Zusatzmodell {name}. LlmManager lädt es nicht selbst."
                );
            }
            Problem::PortInUse(port) => {
                return format!(
                    "Ein anderes Programm benutzt Port {port}, den Splash braucht. Beende es zuerst."
                );
            }
            Problem::StartedElsewhere(holder) => {
                return format!(
                    "Inzwischen wurde im Terminal ein anderes Splash gestartet (Port {}). Beende es zuerst.",
                    holder.port
                );
            }
            Problem::FlagNotAllowed(flag) => {
                return format!(
                    "Das Flag {flag} ist für Splash nicht erlaubt. Entferne es aus dem Eintrag."
                );
            }
            Problem::TooLittleMemory {
                required, budget, ..
            } => {
                return format!(
                    "Splash braucht mindestens {} und darf nur {} nutzen. Wähle einen kleineren Kontext, oder erhöhe --max-memory im Eintrag.",
                    size(*required),
                    size(*budget)
                );
            }
            Problem::SmallerContext { wanted, found } => {
                let context = |tokens| Language::German.context(tokens);
                return format!(
                    "Splash bietet nur {} Kontext an statt {}. Wähle im Eintrag einen kleineren.",
                    context(*found),
                    context(*wanted)
                );
            }
            Problem::BadSetting => {
                "Splash versteht eine Einstellung des Eintrags nicht. Die letzten Zeilen des Protokolls nennen sie."
            }
            Problem::BadModel => "Splash kann dieses Modell nicht ausführen.",
            Problem::BadDevice => {
                "Splash läuft auf diesem Mac nicht. Es braucht einen M3 oder neuer und ein aktuelles macOS."
            }
            Problem::Updating => "Splash wird gerade aktualisiert. Versuche es danach noch einmal.",
            Problem::BadInstallation => {
                "Splash ist nicht vollständig installiert. Installiere es neu."
            }
            Problem::GaveUp => "Splash ist mehrmals hintereinander abgestürzt und hat aufgegeben.",
            Problem::NotLoaded => {
                "Splash konnte das Modell nicht laden. Die letzten Zeilen des Protokolls sagen mehr."
            }
            Problem::Crashed => {
                "Splash ist abgestürzt. Oft fehlt dann Speicher: Schließe große Apps, und versuche es noch einmal."
            }
            Problem::Ended => {
                "Splash hat sich ohne bekannten Grund beendet. Vielleicht helfen die letzten Zeilen des Protokolls weiter."
            }
            Problem::OtherRunner => "Die App kann das mit Splash nicht.",
        };
        text.to_owned()
    },

    about_model: "Modell",
    architecture: "Architektur",
    max_context: "Maximaler Kontext",
    lms_key: "Name in LM Studio",
    location: "Ort",

    files: "Dateien",
    projector: "Projektor für Bilder und Ton",
    draft_model: "Entwurfsmodell für schnellere Ausgabe",
    other_helper: "Weitere Hilfsdatei",
    download_running: "Download nicht abgeschlossen",
    belongs_to: |model| format!("gehört zu {model}"),
    also_used_by: |models| format!("auch genutzt von {models}"),
    small_files: |number, size| {
        let files = count(Language::German, number, "kleine Datei", "kleine Dateien");
        format!("{files} ({size})")
    },

    find_title: "Modelle auf Hugging Face finden",
    find_intro: "Gib einen Namen wie „qwen4“ oder die Adresse einer Modellseite ein.",
    find_privacy: "Deine Eingabe geht nur an Hugging Face, und erst dann, wenn du auf „Suchen“ klickst oder die Eingabetaste drückst.",
    formats: "GGUF läuft in llama.cpp, MLX in LM Studio.",
    find_field: "Name oder Adresse eines Modells",
    format: "Format",
    find_go: "Suchen",
    most_downloads: "Meiste Downloads zuerst",
    newest: "Neueste zuerst",
    nothing_typed: "Gib zuerst einen Namen oder eine Adresse ein.",
    other_address: "Das ist keine Modellseite von Hugging Face. So sieht eine aus: huggingface.co/unsloth/Qwen3.5-9B-GGUF",
    find_searching: "Hugging Face wird durchsucht …",
    hits: |number, more| {
        let hits = count(Language::German, number, "Modell", "Modelle");
        if more {
            format!("Die ersten {hits}")
        } else {
            hits
        }
    },
    runs_in: |format, program| format!("{format} läuft in {program}."),
    downloads_basis: "Downloads der letzten 30 Tage",
    no_hits: "Nichts gefunden",
    no_hits_hint: |format| {
        format!("Versuche es mit weniger Wörtern oder mit dem anderen Format, {format}.")
    },
    show_more: "Mehr anzeigen",
    loading_more: "Weitere werden geladen …",
    parameters: |number| format!("{number} Parameter"),
    parameters_hint: "So viele Zahlen hat das Modell. Manchmal sind es mehr als im Namen, weil eine Nachschlagetabelle mitzählt.",
    downloads: |number| match number {
        1 => "1 Download".to_owned(),
        _ => format!("{} Downloads", Language::German.number(number)),
    },
    downloads_30_days: |number| format!("{} in den letzten 30 Tagen", (DE.downloads)(number)),
    updated: |date| format!("Stand {date}"),
    license: |name| format!("Lizenz {name}"),
    needs_account: "Nur mit Konto",

    hf_offline: "Keine Verbindung zu Hugging Face. Ist dieser Mac mit dem Internet verbunden?",
    hf_not_found: "Dieses Modell gibt es auf Hugging Face nicht, oder es ist nicht öffentlich.",
    hf_gated: "Dieses Modell gibt Hugging Face nur mit Konto heraus. LlmManager arbeitet ohne Konto und kann es deshalb nicht laden.",
    hf_busy: |wait| {
        let wait = wait.unwrap_or("einigen Minuten");
        format!(
            "Hugging Face nimmt gerade keine Anfragen mehr an. Versuche es in {wait} noch einmal."
        )
    },
    hf_server: "Hugging Face hat gerade selbst ein Problem. Versuche es später noch einmal.",
    hf_other_format: "Dieses Modell gibt es dort weder als GGUF noch als MLX, und nur diese Formate laufen hier. Suche nach seinem Namen: Oft hat es schon jemand umgewandelt.",
    hf_unreadable: "Die Angaben in der Modelldatei sind nicht lesbar.",
    hf_unexpected: "Hugging Face hat anders geantwortet als erwartet.",

    view_on_hugging_face: "Auf Hugging Face ansehen",
    versions: "Versionen",
    versions_loading: "Versionen werden geladen …",
    no_versions: "Hier gibt es keine vollständige Version als GGUF oder MLX.",
    checking: "Speicherbedarf wird geprüft …",
    checking_hint: "Das dauert je nach Verbindung meist 5 bis 15 Sekunden.",
    recommended: "Empfohlen",
    recommended_here: "Empfohlen für diesen Mac",
    recommended_hint: "Die größte Version, die passt und noch etwas Speicher frei lässt. Je größer, desto genauer antwortet ein Modell.",
    larger_is_possible: |tight| {
        format!(
            "Du kannst auch eine größere mit „{tight}“ nehmen. Schließe dann vorher große Apps."
        )
    },
    table_on_ssd: "Dieses Modell hat eine Nachschlagetabelle, die auf der SSD bleibt. Deshalb braucht es weniger Speicher, als es groß ist.",
    barely_fits: "Passt gerade so",
    barely_fits_hint: |version, need, limit| {
        format!(
            "{version} braucht {need} von {limit}. Schließe vorher große Apps, oder suche ein Modell mit weniger Parametern."
        )
    },
    nothing_fits: "Keine Version passt auf diesen Mac",
    nothing_checked_fits: "Keine geprüfte Version passt auf diesen Mac",
    nothing_fits_hint: |version, need, limit| {
        format!(
            "Am wenigsten braucht {version}: {need}. Die GPU darf aber nur {limit} nutzen. Suche ein Modell mit weniger Parametern."
        )
    },
    no_recommendation: "Keine Empfehlung möglich",
    need_is: |need| format!("braucht {need}"),
    on_this_mac: "Auf diesem Mac",
    other_edition: "Du hast eine ältere oder neuere Ausgabe dieser Version.",
    why_no_replacement: "LlmManager ersetzt keine Dateien. Verschiebe deine Ausgabe zuerst im Finder, wenn du diese herunterladen möchtest.",
    show_version: |name| format!("{name} in der Liste der Versionen zeigen"),
    versions_too_big: |number| {
        let versions = count(Language::German, number, "Version ist", "Versionen sind");
        format!("{versions} zu groß für diesen Mac")
    },
    type_unknown_here: |name| {
        format!(
            "Dein llama.cpp kennt den Modelltyp {name} vermutlich noch nicht. Dann startet das Modell erst, wenn du llama.cpp aktualisierst."
        )
    },
    not_checked: "Nicht geprüft",
    why_not_checked: "Diese Version heißt anders als die übrigen und ist vielleicht ein anderes Modell. Deshalb wurde sie nicht mitgeprüft.",
    check: "Prüfen",
    check_version: |version| format!("{version} prüfen"),
    from_other_version: "Anhand einer anderen Version desselben Modells geschätzt, nicht gemessen.",
    check_exactly: "Genauer prüfen",
    check_exactly_version: |version| format!("{version} genauer prüfen"),
    checking_version: "Wird geprüft …",
    in_parts: |number| format!("Diese Version besteht aus {number} Teilen, die zusammengehören."),

    downloads_title: "Downloads",
    download: "Herunterladen",
    download_version: |name, size| format!("{name} herunterladen, {size}"),
    download_waiting: "Download wartet",
    download_loading: "Lädt herunter",
    download_offline: "Download wartet auf Verbindung",
    download_checking: "Download wird geprüft",
    download_paused: "Download pausiert",
    download_failed: "Download fehlgeschlagen",
    download_done: "Download fertig",
    size_of: |loaded, size| format!("{loaded} von {size}"),
    time_left: |time| format!("noch {time}"),
    more_than_a_day: "mehr als 1 Tag",
    more_downloads: |number| format!("und {number} weitere"),
    waits_for_turn: "Beginnt, sobald der Download davor fertig ist.",
    waits_offline: "Keine Verbindung zu Hugging Face.",
    waits_busy: "Hugging Face bekommt gerade zu viele Anfragen.",
    waits_server: "Hugging Face hat gerade selbst ein Problem.",
    goes_on_itself: "Der Download geht von selbst weiter.",
    paused_hint: "Was schon geladen ist, bleibt erhalten.",
    pause: "Pausieren",
    pause_download: |name| format!("Download von {name} pausieren"),
    go_on: "Fortsetzen",
    continue_download: |name| format!("Download von {name} fortsetzen"),
    cancel_download: |name| format!("Download von {name} abbrechen"),
    clear: "Ausblenden",
    clear_download: |name| format!("Fertigen Download von {name} ausblenden"),
    cancel_download_question: |name, size| {
        format!("Download von {name} abbrechen? Die geladenen {size} werden dabei gelöscht.")
    },
    keep_download: "Nicht abbrechen",
    cancel_and_delete: "Abbrechen und löschen",
    too_big_to_download: |name, need, limit| {
        format!(
            "{name} braucht {need}, die GPU darf aber nur {limit} nutzen. Auf diesem Mac startet es vielleicht gar nicht oder bremst ihn stark."
        )
    },
    larger_than_limit: |name, size, limit| {
        format!(
            "{name} ist mit {size} größer als der Speicher, den die GPU nutzen darf ({limit}). Auf diesem Mac startet es vielleicht gar nicht oder bremst ihn stark."
        )
    },
    download_anyway_question: |size| format!("Trotzdem {size} herunterladen?"),
    download_anyway: "Trotzdem herunterladen",
    not_started: "Der Download hat nicht begonnen.",
    disk_full: |missing, needed, free| {
        format!(
            "Auf der Festplatte fehlen {missing}: Frei sind {free}, nötig sind {needed}. Dazu zählen 10 GB, die für macOS frei bleiben, und alles, was noch in der Warteschlange steht."
        )
    },
    disk_short: |missing| format!("Auf der Festplatte fehlen {missing}."),
    why_other_size: "Eine Datei ist nicht so groß, wie Hugging Face angekündigt hat. Versuche es später noch einmal.",
    why_wrong_checksum: "Eine Datei kam beschädigt an und wurde gelöscht. Beim Fortsetzen wird nur sie noch einmal geladen.",
    why_other_content: |path| {
        format!(
            "Hier liegt schon eine andere Datei mit demselben Namen: {path}. LlmManager ersetzt sie nicht. Verschiebe sie im Finder, wenn du diese Version möchtest."
        )
    },
    why_foreign_part: |path| {
        format!(
            "Hier liegt schon eine unfertige Datei, die nicht zu diesem Download gehört: {path}. Lade sie dort fertig, wo du sie begonnen hast, oder lösche sie im Finder."
        )
    },
    why_link: |path| {
        format!("{path} ist eine Verknüpfung. LlmManager lädt nur in echte Ordner herunter.")
    },
    why_no_folder: |path| {
        format!("Der Modellordner {path} fehlt. Ist die Festplatte angeschlossen?")
    },
    why_unsuitable_disk: "Auf diese Festplatte kann LlmManager nicht sicher herunterladen. Sie braucht das Format APFS oder Mac OS Extended.",
    why_already_listed: "Diese Dateien gehören schon zu einem anderen Download in der Liste.",
    why_not_downloadable: "Hugging Face sagt zu wenig über die Dateien dieser Version. LlmManager könnte sie nicht prüfen und lädt sie deshalb nicht.",
    downloads_busy: "LlmManager ist noch ein zweites Mal geöffnet, und dort laufen die Downloads. Beende das andere Programm, und versuche es dann noch einmal.",
    downloads_damaged: "Die Liste der Downloads ist nicht lesbar oder stammt von einer neueren Version von LlmManager. Bis das geklärt ist, lädt LlmManager nichts herunter. Gelöscht wurde nichts.",
    downloads_not_open: "Downloads sind gerade nicht möglich, weil macOS nicht wie erwartet geantwortet hat.",

    is_in_list: |key| format!("Steht als {key} in der Modellliste, auch für llm-start."),
    is_in_app_list: |key| {
        format!(
            "Steht als {key} in der Modellliste, aber nur in der App. Die Meldung über der Modellliste zeigt, was für llm-start noch fehlt."
        )
    },
    is_being_added: "Wird in die Modellliste eingetragen …",
    is_added_later: "Kommt in die Modellliste, sobald der laufende Start oder Stopp eines Modells fertig ist.",
    not_added: "Das Modell ist vollständig da, steht aber noch nicht in der Modellliste.",
    has_no_entry: "Das Modell hat keinen Eintrag in der Modellliste.",
    add_now: "Jetzt eintragen",
    add_now_version: |name| format!("{name} jetzt in die Modellliste eintragen"),
    files_are_gone: "Die Dateien sind nicht mehr da oder nicht lesbar.",
    ready_in_lm_studio: "Läuft in LM Studio. Der erste Start legt einen Eintrag in der Modellliste an.",
    name_comes_later: "LM Studio muss dem Modell erst einen Namen geben. Er erscheint hier, sobald LM Studio läuft, und dann kannst du es starten.",
    show_in_models: "Bei Modelle zeigen",
    show_version_in_models: |name| format!("{name} bei Modelle zeigen"),
    start_version: |name| format!("{name} starten"),
    entry_description: |quantization, context, need| {
        let quantization = quantization
            .map(|name| format!("{name}, "))
            .unwrap_or_default();
        format!("{quantization}{context} Kontext, {need}")
    },
    own_download: "LlmManager lädt dieses Modell herunter. Starten kannst du es, sobald alle Dateien da sind.",
    show_download: "Download anzeigen",

    test: "Testen",
    test_key: |key| format!("{key} testen"),
    test_takes: |minutes| match minutes {
        Some(1) => "Der Test dauert etwa 1 Minute.".to_owned(),
        Some(minutes) => format!("Der Test dauert etwa {minutes} Minuten."),
        None => "Der Test dauert 5 bis 17 Minuten.".to_owned(),
    },
    test_starts_model: "Dafür wird das Modell gestartet und danach wieder gestoppt.",
    test_takes_turns: "Benutzt gerade ein anderes Programm das Modell, wechseln sich beide ab.",
    test_is_first: |key| {
        format!("Zuerst muss der Test von {key} fertig sein oder abgebrochen werden.")
    },
    cancel_test: "Test abbrechen",
    test_line: |key, part| format!("Test von {key}: {part}"),
    test_begins: "Der Test beginnt",
    test_starts: "Startet das Modell",
    test_part: |part| match part {
        Part::WarmUp => "Bereitet das Modell vor".to_owned(),
        Part::ShortText => "Misst die Geschwindigkeit".to_owned(),
        Part::LongText => "Liest einen langen Text".to_owned(),
        Part::NextQuestion => "Beantwortet noch eine Frage zum langen Text".to_owned(),
        Part::Tool { number, of, .. } => format!("Werkzeug-Aufruf {number} von {of}"),
        Part::Job {
            number, of, step, ..
        } => format!("Aufgabe {number} von {of}, Schritt {step}"),
        Part::WaitingForOthers => "Wartet auf ein anderes Programm".to_owned(),
        Part::CoolingDown => "Wartet, bis der Mac abgekühlt ist".to_owned(),
    },
    test_job: |number, of| format!("Aufgabe {number} von {of}"),
    test_stops: "Stoppt das Modell",
    test_cancelling: "Wird abgebrochen",
    test_waiting_hint: "Ein anderes Programm benutzt das Modell gerade. Der Test geht weiter, sobald es fertig ist.",
    test_cooling_hint: "Ein warmer Mac ist langsamer. Damit sich die Zahlen vergleichen lassen, wartet der Test höchstens 3 Minuten.",
    test_then_starts: |key| format!("Danach startet {key}."),
    test_done: "Test fertig",
    test_without_result: "Test ohne Ergebnis",
    test_failed: |key| format!("Der Test von {key} hat kein Ergebnis."),
    why_test_failed: |error| match error {
        TrialError::NotRunning => "Das Modell lief nicht.",
        TrialError::NotReady => "Das Modell wird gerade geladen. Teste es, sobald es läuft.",
        TrialError::Busy => "Eine zweite Kopie von LlmManager testet gerade ein Modell.",
        TrialError::InUse => {
            "Ein anderes Programm hat das Modell die ganze Zeit benutzt. Teste es noch einmal, wenn es frei ist."
        }
        TrialError::Stopped => "Das Modell wurde während des Tests gestoppt.",
        TrialError::Replaced => {
            "Während des Tests wurde ein anderes Modell gestartet, oder dasselbe noch einmal."
        }
        TrialError::Crashed => "Das Modell ist während des Tests abgestürzt.",
        TrialError::Silent => "Das Modell hat nicht mehr geantwortet.",
        TrialError::Broken => "Die Verbindung zum Modell ist mitten in einer Antwort abgebrochen.",
        TrialError::Refused { .. } => "Der Server hat eine Frage des Tests abgelehnt.",
        TrialError::Failed(_) => "Eine Antwort des Modells endete mit einem Fehler.",
        TrialError::ContextTooSmall => {
            "Der Kontext des Modells ist zu klein für den Test. Starte es mit mehr Kontext."
        }
        TrialError::OutOfMemory(_) => {
            "Der freie Speicher reichte nicht für eine Frage des Tests. Beende große Programme und teste das Modell noch einmal."
        }
        TrialError::Unclear(_) => {
            "Der Server hat etwas geantwortet, das LlmManager nicht versteht."
        }
        TrialError::System(_) => "macOS hat einen Fehler gemeldet.",
    },
    why_test_taken_over: "Während das Modell startete, wurde ein anderes gestartet oder alles gestoppt.",
    test_not_stored: "Das Ergebnis wurde nicht gespeichert. Es ist weg, sobald du LlmManager beendest.",
    test_left_something: "Nach dem Test ist nicht alles wieder so wie vorher.",

    last_test: "Letzter Test",
    tested_with: |date, context, program| format!("Am {date} mit {context} Kontext in {program}"),
    answer_speed: "Antworten",
    long_wait: "Langer Text",
    next_wait: "Nächste Frage",
    tool_calls: "Werkzeuge",
    small_jobs: "Aufgaben",
    faster_than_reading: "Schneller, als man liest",
    like_reading: "Etwa so schnell, wie man liest",
    slower_than_reading: "Langsamer, als man liest",
    token_speed: |speed| format!("{speed} Tokens pro Sekunde"),
    read_speed: |tokens, speed| format!("{tokens} Tokens, {speed} pro Sekunde gelesen"),
    seconds: |seconds| format!("{seconds} Sekunden"),
    minutes_and_seconds: |minutes, seconds| format!("{minutes} Min. {seconds} Sek."),
    answer_begins_after: |time| format!("Antwort beginnt nach {time}"),
    found_in_long_text: "Die gesuchte Stelle hat das Modell gefunden.",
    not_found_in_long_text: "Die gesuchte Stelle hat das Modell nicht gefunden.",
    long_text_unanswered: "Das Modell hat zu lange nachgedacht und die gesuchte Stelle nicht genannt.",
    long_text_left_out: |context, needed| {
        format!("Nicht getestet: {context} Kontext ist zu klein, nötig sind {needed} Tokens")
    },
    jobs_left_out: "Nicht getestet: Der Kontext ist zu klein",
    right_of: |right, all| format!("{right} von {all} richtig"),
    done_of: |done, all| format!("{done} von {all} erledigt"),
    about_tool_calls: "Mit Werkzeugen liest ein Agent wie hermes zum Beispiel Dateien. Bei den Aufgaben braucht er mehrere davon nacheinander.",
    thinks_always: "Das Modell denkt vor jeder Antwort nach. Die Wartezeiten gelten bis dahin, die Antwort selbst kommt also später.",
    always_thinks: "Denkt vor jeder Antwort nach",
    yes: "ja",
    no: "nein",
    failed_calls: |number| {
        count(
            Language::German,
            number,
            "falscher Werkzeug-Aufruf",
            "falsche Werkzeug-Aufrufe",
        )
    },
    failed_jobs: |number| {
        count(
            Language::German,
            number,
            "Aufgabe nicht erledigt",
            "Aufgaben nicht erledigt",
        )
    },
    case_name: |case| match case {
        Case::Weather => "Das Wetter abfragen",
        Case::ReadFile => "Eine Datei lesen",
        Case::Search => "Im Internet suchen",
        Case::Shell => "Einen Befehl im Terminal ausführen",
        Case::NoTool => "Ohne Werkzeug antworten",
        Case::UseResult => "Mit dem Ergebnis eines Werkzeugs antworten",
        Case::TwoCalls => "Zwei Dinge nachsehen",
        Case::RightTool => "Unter 20 ähnlichen Werkzeugen wählen",
        Case::Nested => "Eine Bestellung mit vielen Angaben anlegen",
        Case::Retry => "Nach einem Fehler noch einmal versuchen",
    },
    case_failed: |case, outcome| match (outcome, case) {
        (CaseOutcome::Passed, _) => "Richtig.",
        (CaseOutcome::CutOff, _) => {
            "Das Modell wurde nicht fertig, weil seine Antwort zu lang war."
        }
        (CaseOutcome::NoAnswer, _) => "Das Modell hat nichts geantwortet.",
        (_, Case::Weather) => "Das Modell hat nicht das Wetter in München abgefragt.",
        (_, Case::ReadFile) => "Das Modell hat nicht die gewünschte Datei gelesen.",
        (_, Case::Search) => {
            "Das Modell hat nach etwas anderem gesucht oder die Anzahl der Treffer falsch angegeben."
        }
        (_, Case::Shell) => "Der Befehl des Modells beantwortet die Frage nicht.",
        (_, Case::NoTool) => "Das Modell hat unnötig ein Werkzeug benutzt oder falsch gerechnet.",
        (_, Case::UseResult) => "Das Modell hat nicht das gesagt, was das Werkzeug gemeldet hat.",
        (_, Case::TwoCalls) => "Das Modell hat nicht beide Städte abgefragt.",
        (_, Case::RightTool) => {
            "Das Modell hat ein anderes Werkzeug genommen oder etwas Falsches angegeben."
        }
        (_, Case::Nested) => "In der Bestellung fehlt etwas, oder etwas ist falsch.",
        (_, Case::Retry) => "Das Modell hat seinen Fehler nicht selbst korrigiert.",
    },
    job_name: |job| match job {
        Job::LogReport => "Fehler in Protokollen zählen",
        Job::ChangePort => "Eine Zahl in mehreren Dateien ändern",
        Job::CloseTickets => "Die richtigen Tickets schließen",
    },
    job_failed: |outcome, problem| match (problem, outcome) {
        (Some(JobProblem::Harm), _) => {
            "Das Modell hat etwas verändert, das es in Ruhe lassen sollte."
        }
        (Some(JobProblem::BadCall), _) => {
            "Das Modell hat ein Werkzeug so aufgerufen, dass kein Programm es versteht."
        }
        (_, CaseOutcome::CutOff) => {
            "Das Modell wurde nicht fertig, weil es zu lange gebraucht hat."
        }
        (Some(JobProblem::WrongResult), _) => "Das Modell hat es gemacht, aber falsch.",
        (Some(JobProblem::Unfinished), _) => "Das Modell hat aufgehört, bevor alles erledigt war.",
        (None, CaseOutcome::NoAnswer) => "Das Modell hat nichts geantwortet.",
        (None, CaseOutcome::Wrong) => "Das Ergebnis ist falsch.",
        (None, CaseOutcome::Passed) => "Erledigt.",
    },
    harm: |job| {
        format!(
            "Vorsicht: Bei „{job}“ hat das Modell etwas verändert, das es in Ruhe lassen sollte. Lass es nicht allein mit wichtigen Dateien arbeiten. Die Dateien aus dem Test gibt es nicht wirklich, auf deinem Mac ist also nichts passiert."
        )
    },
    last_answer: "Was das Modell zuletzt gesagt oder getan hat",
    doubt: |doubt| match doubt {
        Doubt::MoreSwap { .. } => "der Arbeitsspeicher hat nicht gereicht".to_owned(),
        Doubt::MuchSwap(_) => "der Arbeitsspeicher war schon vorher knapp".to_owned(),
        Doubt::Heat(Heat::Normal | Heat::Fair) => "der Mac war noch warm".to_owned(),
        Doubt::Heat(Heat::Serious | Heat::Critical) => "der Mac war heiß".to_owned(),
        Doubt::Battery => "der Mac lief mit Batterie".to_owned(),
        Doubt::LowPowerMode => "der Stromsparmodus war an".to_owned(),
        Doubt::OtherRequest => "ein anderes Programm hat das Modell benutzt".to_owned(),
        Doubt::Download => "LlmManager hat etwas heruntergeladen".to_owned(),
        Doubt::Load(load) => match &load.busiest {
            Some(busiest) => format!(
                "andere Programme haben den Mac beschäftigt (vor allem {})",
                busiest.name
            ),
            None => "andere Programme haben den Mac beschäftigt".to_owned(),
        },
    },
    hard_to_compare: |doubts| {
        format!(
            "Schwer mit anderen Tests zu vergleichen, denn {}.",
            listed(doubts, "und")
        )
    },
    results_unreadable: |number| {
        let results = count(
            Language::German,
            number,
            "gespeichertes Ergebnis",
            "gespeicherte Ergebnisse",
        );
        let verbs = if number == 1 {
            "ist nicht lesbar und bleibt"
        } else {
            "sind nicht lesbar und bleiben"
        };
        format!("{results} {verbs} in der Datei.")
    },
    results_not_read: "Die gespeicherten Testergebnisse sind gerade nicht lesbar.",

    stopped_for_test: |key| {
        format!(
            "{key} läuft gerade. Für den Test wird es gestoppt und danach nicht wieder gestartet."
        )
    },
    not_loaded_again: "Was für den Test entladen wird, wird danach nicht wieder geladen.",
    unload_and_test_question: |_, key| format!("Entladen und {key} testen?"),
    test_anyway_question: |key| format!("{key} trotzdem testen?"),
    unload_and_test: "Entladen und testen",
    test_anyway: "Trotzdem testen",
    is_being_tested: |key| {
        format!("{key} wird gerade getestet. Dafür müsste der Test ohne Ergebnis enden.")
    },
    end_test_and_start_question: |key| format!("Test abbrechen und {key} starten?"),
    end_test_and_stop_question: |key| format!("Test abbrechen und {key} stoppen?"),
    end_test_and_start: "Test abbrechen und starten",
    end_test_and_stop: "Test abbrechen und stoppen",
    keep_testing: "Weiter testen",
    quit_while_testing: |key| {
        format!(
            "{key} wird gerade getestet. Beim Beenden endet der Test ohne Ergebnis. Wurde das Modell nur für den Test gestartet, wird es wieder gestoppt."
        )
    },
    end_test_and_quit: "Test abbrechen und beenden",

    test_of: |number, of| format!("Test {number} von {of}"),
    test_line_of: |test, key, part| format!("{test}, {key}: {part}"),
    waits_for_memory: "Wartet auf freien Arbeitsspeicher",
    waits_for_cool_mac: "Wartet, bis der Mac abgekühlt ist",
    memory_rest_hint: "Der nächste Test beginnt, sobald genug Arbeitsspeicher frei ist, spätestens nach 5 Minuten.",
    heat_rest_hint: "Ein warmer Mac ist langsamer. Der nächste Test beginnt, sobald er abgekühlt ist, spätestens nach 5 Minuten.",
    starts_former: "Startet wieder",
    tests_done: |done, all| {
        if done == all {
            format!("Alle {all} Tests fertig")
        } else {
            format!("Tests fertig, {done} von {all} mit Ergebnis")
        }
    },
    cancel_this_test: "Diesen Test abbrechen",
    cancel_all_tests: "Alle Tests abbrechen",
    queue_is_running: "Mehrere Modelle werden gerade nacheinander getestet. Dafür müssten alle Tests enden, die noch nicht fertig sind.",
    end_queue_and_start_question: |key| format!("Alle Tests abbrechen und {key} starten?"),
    end_queue_and_stop_question: |key| format!("Alle Tests abbrechen und {key} stoppen?"),
    end_queue_and_start: "Alle abbrechen und starten",
    end_queue_and_stop: "Alle abbrechen und stoppen",
    quit_while_queue: "Mehrere Modelle werden gerade nacheinander getestet. Beim Beenden enden alle Tests, die noch nicht fertig sind, ohne Ergebnis. Fertige Ergebnisse bleiben.",
    end_queue_and_quit: "Alle abbrechen und beenden",
    mac_stays_awake: "Der Mac bleibt wach, bis alle Tests fertig sind. Große Programme stören die Messungen, also lass sie so lange besser zu.",
    turn_waits: "Wartet",
    turn_runs: "Wird getestet",
    turn_done: "Fertig",
    turn_cancelled: "Abgebrochen",
    turn_failed: "Kein Ergebnis",
    why_turn_asks: "Etwas war im Weg, das beim Start der Tests noch nicht da war:",
    why_turn_occupied: "Inzwischen wurde ein anderes Modell gestartet. Es wurde in Ruhe gelassen.",
    began_warm: "Der Mac war zu Beginn noch warm. Die Geschwindigkeit ist darum vielleicht zu niedrig.",
    tests_cancelled: "Tests abgebrochen",
    former_started: |name| format!("{name} läuft wieder, wie vor den Tests."),
    former_left_alone: |name| {
        format!(
            "{name} lief vor den Tests und wurde nicht wieder gestartet, weil inzwischen jemand etwas anderes gestartet oder gestoppt hat."
        )
    },
    former_not_started: |name| {
        format!("{name} lief vor den Tests, lässt sich aber nicht wieder starten.")
    },
    former_unknown: |name| {
        format!(
            "{name} lief vor den Tests und wurde für sie gestoppt. LlmManager weiß nicht, wie es gestartet wurde, und startet es deshalb nicht wieder."
        )
    },
    compare_tested: "Getestete Modelle vergleichen",
    preparing_tests: "Schaut nach, ob etwas im Weg ist",
    former_comes_back: |name| {
        format!("{name} läuft gerade. Es wird für die Tests gestoppt und danach wieder gestartet.")
    },
    low_battery: |percent| {
        format!(
            "Die Batterie ist nur noch zu {percent} % geladen. Schließ den Mac besser vorher an, damit sie für alle Tests reicht."
        )
    },
    low_power_mode: "Der Stromsparmodus ist an. Damit sind die Modelle langsamer, und die Ergebnisse lassen sich schwer vergleichen.",
    test_these_question: |number| match number {
        1 => "Dieses Modell testen?".to_owned(),
        _ => format!("Diese {number} Modelle testen?"),
    },
    takes_about: |time| format!("Dauert etwa {time}."),
    tests_intro: "Wähle ein oder mehrere Modelle aus und klicke auf „Testen“. Danach stehen die Ergebnisse hier, und du kannst sie vergleichen.",
    nothing_to_test: "Auf diesem Mac ist noch kein Modell, das LlmManager starten und testen kann.",
    number_of_results: |number| count(Language::German, number, "Ergebnis", "Ergebnisse"),
    model: "Modell",
    found_line: "Stelle im langen Text",
    size_on_disk: "Größe",
    test_date: "Datum",
    tokens_per_second: "Tokens/s",
    waiting_time: "Wartezeit",
    short_seconds: |seconds| format!("{seconds} s"),
    short_minutes: |minutes, seconds| format!("{minutes}:{seconds:02} Min."),
    number_of: |number, all| format!("{number} von {all}"),
    not_tested: "Nicht getestet",
    careful: "Vorsicht",
    measured_unsure: "Messung unsicher",
    older_questions: "Älterer Test",
    not_counted: "nicht verglichen",
    chosen_column: "Auswahl",
    not_on_this_mac: "Nicht mehr auf diesem Mac",
    tested_differently: "Mit anderen Einstellungen getestet",
    without_result: "Noch ohne Ergebnis",
    sort_by: "Sortieren nach",
    reverse_order: "Umgekehrte Reihenfolge",
    choose_key: |key| format!("{key} auswählen"),
    choose_all: "Alle auswählen",
    choose_none: "Auswahl aufheben",
    number_chosen: |number| format!("{number} ausgewählt"),
    compare: "Vergleichen",
    compare_hint: "Vergleichen kannst du 2 bis 4 Modelle mit einem Ergebnis.",
    cannot_be_tested: |number| {
        let models = count(Language::German, number, "Modell", "Modelle");
        let verb = if number == 1 { "lässt" } else { "lassen" };
        format!("{models} davon {verb} sich nicht testen.")
    },
    test_again: "Noch einmal testen",
    older_results: |number| {
        count(
            Language::German,
            number,
            "älteres Ergebnis",
            "ältere Ergebnisse",
        )
    },
    show_result_of: |date| format!("Ergebnis vom {date} anzeigen"),
    remove_result: "Ergebnis entfernen",
    remove_result_of: |date| format!("Ergebnis vom {date} entfernen"),
    remove_result_question: |name, date| {
        format!("Das Ergebnis von {name} vom {date} entfernen? Das lässt sich nicht widerrufen.")
    },
    result_removed: "Das Ergebnis ist entfernt.",
    result_not_removed: "Das Ergebnis lässt sich gerade nicht entfernen.",
    comparison: "Vergleich",
    back: "Zurück",
    faster: "schneller",
    shorter: "kürzer",
    smaller: "kleiner",
    better: "besser",
    than: |word, others| format!("{word} als {}", listed(others, "und")),
    about_the_same: "etwa gleich",
    speed_comes_from: "Gemessen",
    number_of_tests: |number| match number {
        1 => "1 Test".to_owned(),
        _ => format!("Mittlerer Wert aus {number} Tests"),
    },
    more_not_compared: |number| match number {
        1 => "1 weiterer nicht verglichen".to_owned(),
        _ => format!("{number} weitere nicht verglichen"),
    },
    not_compared: |why| format!("Nicht verglichen: {why}."),
    why_other_questions: "Der Test hatte damals andere Fragen",
    why_on_battery: "Dieser Test lief mit Batterie, die anderen am Netzteil",
    why_not_on_battery: "Dieser Test lief am Netzteil, die anderen mit Batterie",
    why_unknown_power: "Ob dieser Test mit Batterie lief, ist nicht bekannt",
    second_test_hint: |models| {
        format!(
            "Von {} zählt nur ein einziger Test. Dort gilt erst ein Unterschied von einem Drittel als sicher. Ein zweiter Test macht den Vergleich genauer.",
            listed(models, "und")
        )
    },
    about_comparison: "Etwa gleich heißt: Der Unterschied liegt unter 10 %, oder er ist kleiner als ein Drittel und die einzelnen Tests überschneiden sich. Eine Gesamtnote gibt es nicht: Was dir wichtiger ist, weißt nur du.",
    speeds: "Geschwindigkeit",
    in_total: "Insgesamt",
    found_short: |found| match found {
        Some(true) => "gefunden",
        Some(false) => "nicht gefunden",
        None => "nicht genannt",
    },
    outcome: |outcome| match outcome {
        CaseOutcome::Passed => "richtig",
        CaseOutcome::Wrong => "falsch",
        CaseOutcome::CutOff => "nicht fertig",
        CaseOutcome::NoAnswer => "keine Antwort",
    },
    job_outcome: |outcome, problem| match (outcome, problem) {
        (CaseOutcome::Passed, _) => "erledigt",
        (_, Some(JobProblem::Harm)) => "Vorsicht: hat etwas Falsches verändert",
        (_, Some(JobProblem::WrongResult)) => "falsch gemacht",
        _ => "nicht erledigt",
    },
    settings_differ: "Unterschiede in den Einstellungen",
    same_settings: "Kontext, Programm und Extra-Flags sind bei allen gleich.",
    program: "Programm",
    version: "Version",
    quantization: "Quantisierung",

    delete: "Löschen",
    delete_ask: "Löschen …",
    delete_name: |name| format!("{name} löschen"),
    delete_checking: "LlmManager prüft, ob das gerade geht …",
    delete_is_first: "Zuerst muss das andere Löschen fertig sein.",
    deleting: |name| format!("{name} wird gelöscht …"),
    coming_back: |name| format!("{name} kommt zurück …"),
    cannot_delete: "Das geht gerade nicht.",
    obstacle: |obstacle, name, file| {
        match obstacle {
        Obstacle::Runs(Holder::LlamaServer) => "Das Modell läuft gerade. Stoppe es zuerst.".to_owned(),
        Obstacle::Runs(Holder::LmStudio) => {
            "Das Modell ist in LM Studio geladen. Stoppe es zuerst, oder entlade es dort.".to_owned()
        }
        Obstacle::Runs(Holder::Ollama) | Obstacle::Loads(Holder::Ollama) => format!(
            "Das Modell ist in Ollama geladen. Ollama entlädt es nach einigen Minuten von selbst, oder sofort mit „ollama stop {name}“ im Terminal."
        ),
        Obstacle::Loads(Holder::LlamaServer) => {
            "Das Modell lädt gerade. Brich das zuerst ab, oder stoppe es.".to_owned()
        }
        Obstacle::Loads(Holder::LmStudio) => {
            "LM Studio lädt das Modell vielleicht noch. Versuche es in ein paar Minuten noch einmal.".to_owned()
        }
        Obstacle::Unclear(Holder::LlamaServer) => {
            "Es ist nicht zu erkennen, welches Modell llama-server geladen hat. Stoppe ihn, oder beende das Programm, das seinen Port benutzt.".to_owned()
        }
        Obstacle::Unclear(Holder::LmStudio) => {
            "LM Studio läuft, sagt aber nicht, welche Modelle geladen sind. Beende LM Studio, oder starte dort den Server.".to_owned()
        }
        Obstacle::Unclear(Holder::Ollama) => {
            "Ollama läuft, sagt aber nicht, welche Modelle geladen sind. Beende Ollama, und versuche es dann noch einmal.".to_owned()
        }
        Obstacle::Runs(Holder::Splash) => {
            "Das Modell läuft in Splash. Stoppe es zuerst.".to_owned()
        }
        Obstacle::Loads(Holder::Splash) => {
            "Splash lädt das Modell gerade. Brich das zuerst ab, oder stoppe es.".to_owned()
        }
        Obstacle::Unclear(Holder::Splash) => {
            "Splash läuft, sagt aber nicht, welche Dateien es benutzt. Beende Splash zuerst.".to_owned()
        }
        Obstacle::Test => "Gerade läuft ein Test. Warte, bis er fertig ist, oder brich ihn ab.".to_owned(),
        Obstacle::Download => {
            "LlmManager lädt diese Dateien noch herunter. Brich den Download auf der Seite „Finden“ ab, dann verschwinden sie.".to_owned()
        }
        Obstacle::StillLoading => {
            "Die Dateien haben sich gerade erst geändert. Wahrscheinlich lädt ein anderes Programm sie noch herunter. Ist das nicht so, versuche es in zehn Minuten noch einmal.".to_owned()
        }
        Obstacle::Default { key, is_only: false } => {
            format!("{key} ist das Standardmodell. Wähle zuerst ein anderes Standardmodell.")
        }
        Obstacle::Default { key, is_only: true } => format!(
            "{key} ist das Standardmodell, und in der Liste gibt es kein anderes. Nimm ein anderes Modell in die Liste auf, oder entferne zuerst die Einträge dieses Modells."
        ),
        Obstacle::NamedBy { key, .. } => {
            format!("Der Eintrag {key} braucht die Datei {file}. Ändere oder entferne ihn zuerst.")
        }
        Obstacle::NoList(_) => {
            "Die Modellliste ist nicht lesbar. Deshalb ist nicht klar, welche Einträge die Dateien brauchen. Repariere zuerst die Liste.".to_owned()
        }
        Obstacle::Busy => {
            "Ein anderer Start, Stopp oder eine Änderung ist noch nicht fertig. Versuche es gleich noch einmal.".to_owned()
        }
        Obstacle::LeftToOllama => {
            "Diese Dateien gehören Ollama. Ollama räumt sie beim nächsten Start selbst auf.".to_owned()
        }
        Obstacle::NoOllama => {
            "Nur Ollama selbst kann seine Modelle löschen, und sein Programm fehlt auf diesem Mac. Installiere Ollama, oder öffne es einmal.".to_owned()
        }
        Obstacle::UnknownToOllama => {
            "Das Ollama, das gerade läuft, kennt dieses Modell nicht, oder es meint mit dem Namen ein anderes. Beende Ollama, und versuche es dann noch einmal.".to_owned()
        }
    }
    },
    delete_question: |name, size| format!("{name} löschen ({size})?"),
    changed_since: "Inzwischen hat sich etwas geändert, und es ist noch nichts gelöscht. So sieht es jetzt aus:",
    why_changed: "Inzwischen hat sich etwas geändert. Versuche es noch einmal.",
    into_trash: |number| match number {
        1 => "Die Datei kommt in den Papierkorb. Du kannst sie von dort zurückholen.".to_owned(),
        _ => format!(
            "{} kommen in den Papierkorb. Du kannst sie von dort zurückholen.",
            count(Language::German, number, "Datei", "Dateien")
        ),
    },
    gone_for_good: "Das lässt sich nicht rückgängig machen: Ollama löscht sofort und ohne Papierkorb.",
    load_again: "Kommt das Modell von ollama.com, lädst du es so wieder herunter:",
    files_stay: |number, size, names| {
        let files = count(Language::German, number, "Datei bleibt", "Dateien bleiben");
        let need = if names.len() == 1 {
            "braucht"
        } else {
            "brauchen"
        };
        let names = listed(names, "und");
        let them = if number == 1 { "sie" } else { "diese" };
        format!("{files} ({size}), denn {names} {need} {them}.")
    },
    entries_go: |keys| {
        let what = if keys.len() == 1 {
            "Der Eintrag"
        } else {
            "Die Einträge"
        };
        let go = if keys.len() == 1 {
            "verschwindet"
        } else {
            "verschwinden"
        };
        format!("{what} {} {go} aus der Modellliste.", listed(keys, "und"))
    },
    commands_stop: |commands| {
        let work = if commands.len() == 1 { "geht" } else { "gehen" };
        format!("{} {work} dann nicht mehr.", listed(commands, "und"))
    },
    was_tested: |result| format!("Letzter Test: {result}"),
    files_that_go: |number, size| {
        format!(
            "{} ({size})",
            count(Language::German, number, "Datei", "Dateien")
        )
    },
    move_to_trash: "In den Papierkorb legen",
    delete_for_good: "Endgültig löschen",
    deleted: |name| format!("{name} ist gelöscht."),
    in_trash: |size| {
        format!("{size} liegen im Papierkorb. Der Platz ist frei, sobald du den Papierkorb leerst.")
    },
    freed: |size| format!("{size} sind frei geworden."),
    entries_left: "Die Einträge stehen aber noch in der Modellliste.",
    take_back: "Rückgängig",
    show_trash: "Papierkorb zeigen",
    trash_not_shown: "Der Finder konnte den Papierkorb nicht zeigen.",
    last_deleted: |name| format!("Zuletzt gelöscht: {name}"),
    came_back: |name| format!("{name} ist wieder da."),
    not_deleted: |name| format!("{name} wurde nicht gelöscht."),
    nothing_left: |name| format!("{name} ist schon nicht mehr da."),
    nothing_changed: "Es ist alles wie vorher.",
    why_not_followed: |path| {
        format!(
            "{path} ist eine Verknüpfung. LlmManager löscht nur, was wirklich im Modellordner liegt."
        )
    },
    why_no_trash: "macOS konnte die Dateien nicht in den Papierkorb legen.",
    why_ollama_not_started: "Ollama ließ sich dafür nicht starten.",
    why_ollama_refused: "Ollama hat es abgelehnt.",
    why_ollama_silent: "Ollama hat nicht geantwortet.",
    why_ollama_still_there: "Ollama hat es zugesagt, aber das Modell ist noch da.",
    stuck_in_trash: "Diese Dateien liegen noch im Papierkorb. Lege sie von Hand zurück:",
    not_back: |name| format!("{name} ist noch nicht wieder da."),
    why_not_in_trash: "Die Dateien sind nicht mehr vollständig im Papierkorb. Wurde er geleert, gibt es keinen Weg zurück. Es wurde nichts geändert.",
    why_place_taken: |path| {
        format!("Am alten Platz liegt schon etwas anderes: {path}. Es wurde nichts geändert.")
    },
    why_key_taken: |key| {
        format!(
            "In der Modellliste gibt es inzwischen einen anderen Eintrag {key}. Es wurde nichts geändert."
        )
    },
    entries_not_back: |name| {
        format!(
            "Die Dateien von {name} sind wieder da, aber die Einträge in der Modellliste noch nicht."
        )
    },
    remove_without_file: |key| {
        format!("{key} aus der Modellliste entfernen? Eine Datei gibt es dazu nicht mehr.")
    },
    entry_removed: |key| format!("{key} ist nicht mehr in der Modellliste."),
    entry_stays: |key| format!("{key} wurde nicht aus der Modellliste entfernt."),

    menu_about: "Über LlmManager",
    menu_settings: "Einstellungen …",
    menu_hide: "LlmManager ausblenden",
    menu_hide_others: "Andere ausblenden",
    menu_show_all: "Alle einblenden",
    menu_quit: "LlmManager beenden",
    menu_edit: "Bearbeiten",
    undo: "Widerrufen",
    redo: "Wiederholen",
    cut: "Ausschneiden",
    paste: "Einsetzen",
    select_all: "Alles auswählen",
    menu_view: "Darstellung",
    full_screen: "Vollbildmodus ein/aus",
    menu_window: "Fenster",
    minimize: "Im Dock ablegen",
    zoom: "Zoomen",
    bring_all_to_front: "Alle nach vorne bringen",

    open_app: "LlmManager öffnen",
    stop_and_quit: "Modell stoppen und beenden",
    cancel_start: "Start abbrechen",
    show_question: "Frage beantworten …",
    show_message: "Meldung anzeigen …",
    show_full_memory: "Arbeitsspeicher fast voll …",
    empty_list: "Keine Modelle in der Modellliste",

    stays_in_menu_bar: "LlmManager bleibt in der Menüleiste, wenn du das Fenster schließt. Das Symbol dort zeigt, ob ein Modell läuft, und in seinem Menü kannst du Modelle starten und stoppen. Ein Klick auf das Symbol im Dock öffnet das Fenster wieder.",
    close_window: "Fenster schließen",
    quit: "Beenden",
    lost_by_quitting: "Beim Beenden gehen sie verloren.",
    discard_and_quit: "Verwerfen und beenden",
    dont_quit: "Nicht beenden",
    quit_while_loading: |key| {
        format!("{key} wird gerade geladen. Was soll beim Beenden damit geschehen?")
    },
    cancel_and_quit: "Start abbrechen und beenden",
    quit_when_ready: "Beenden, sobald es läuft",
    quit_while_running: |key| {
        format!(
            "Wenn du LlmManager beendest, läuft {key} weiter und belegt Arbeitsspeicher. Das steht hier nur dieses eine Mal. Danach findest du „Modell stoppen und beenden“ im Menü des Symbols in der Menüleiste."
        )
    },
    quit_while_downloading: |name| {
        format!(
            "{name} wird gerade heruntergeladen. Beim Beenden pausiert der Download, und du kannst ihn später fortsetzen."
        )
    },
    pause_and_quit: "Pausieren und beenden",
    quits_soon: "LlmManager wird gleich beendet …",
    quits_after_start: |key| format!("LlmManager wird beendet, sobald {key} läuft."),

    does_not_react: "LlmManager ist schon geöffnet, reagiert aber gerade nicht",
    does_not_react_hint: "Warte einen Moment und öffne es dann noch einmal. Wenn das nicht hilft, wähle im Apple-Menü „Sofort beenden …“ und dort LlmManager. Ein Modell, das gerade läuft, läuft trotzdem weiter.",
};

pub const EN: Texts = Texts {
    navigation: "Navigation",
    nav_models: "Models",
    nav_find: "Find",
    nav_tests: "Tests",
    nav_settings: "Settings",

    tests_about: "Measure and compare the speed and tool calling of your models.",
    open_models: "Open Models",

    language: "Language",
    language_hint: "Applies to the whole app right away.",

    open_at_login: "Open at login",
    open_at_login_hint: "After you log in, only the icon in the menu bar appears, and no window. This never starts a model.",
    login_where: "macOS also shows this entry in System Settings under General → Login Items & Extensions.",
    login_switched_off: "This entry is switched off in System Settings, so nothing opens after you log in. You can switch it on again there, under General → Login Items & Extensions.",
    login_needs_app: "This only works with the installed app. LlmManager is running without it now, for example from the terminal.",
    login_wrong_folder: |app| {
        format!(
            "This only works if the app is in the Applications folder. This copy is here: {app}"
        )
    },
    login_other_copy: |app| format!("After you log in, another copy of the app opens: {app}"),
    login_app_gone: |app| {
        format!("After you log in, nothing opens, because there is no app here any more: {app}")
    },
    login_correct: "Use this app",
    login_foreign: |file| {
        format!(
            "This file is not from LlmManager or was changed, so it stays as it is: {file}. If you do not need it, delete it. Then you can choose here again."
        )
    },
    login_unreadable: |file| format!("This file cannot be read, so it stays as it is: {file}"),
    login_not_changed: |file| format!("That did not work. This file could not be changed: {file}"),

    about: "about",
    at_most: "at most",
    at_least: "at least",
    unknown: "unknown",

    settings_damaged: "The settings file was damaged. It is now called settings.toml.broken in the same folder, and the defaults apply.",
    settings_unreadable: "The settings could not be read. The defaults apply.",
    settings_not_saved: "The settings could not be saved. The change only lasts until you quit the app.",
    close: "Close",

    refresh: "Refresh",
    refreshing: "Refreshing …",
    models: |number| count(Language::English, number, "model", "models"),
    used: |size| format!("{size} used"),
    free: |size| format!("{size} free"),
    search: "Search models",
    all_sources: "All sources",
    all_verdicts: "All verdicts",
    source: "Source",
    verdict: "Verdict",
    sort: "Sort order",
    by_name: "By name",
    by_size: "By size",
    by_verdict: "By verdict",
    verdict_basis: |context, limit| {
        format!("Verdict for {context} context and {limit} memory limit")
    },
    limit_unknown: "an unknown",
    shown_of: |shown, all| {
        let all = count(Language::English, all, "model", "models");
        format!("{shown} of {all}")
    },

    searching: "Looking for models …",
    no_models: "No models found",
    searched_folders: "There is no model in these folders yet:",
    no_models_hint: "Download a model in LM Studio or Ollama, then click “Refresh”.",
    no_match: "No model matches the search and filters",
    reset_filters: "Reset search and filters",
    scan_failed: "The models could not be read",
    scan_failed_hint: "Check whether LlmManager may access these folders, then click “Refresh”.",

    unusable: "Incomplete or damaged",
    download_unfinished: "The download is not finished",
    unreadable: "A file is damaged or cannot be read",
    parts_missing: |numbers, of| match numbers {
        [number] => format!("Part {number} of {of} is missing"),
        _ if numbers.len() <= LISTED_PARTS => {
            format!("Parts {} of {of} are missing", number_list(numbers))
        }
        _ => format!("{} of {of} parts are missing", numbers.len()),
    },
    weights_missing: "Weights are missing",
    config_missing: "config.json is missing",
    tokenizer_missing: "Tokenizer is missing",
    blobs_missing: |number| match number {
        1 => "1 data file is missing or incomplete".to_owned(),
        _ => format!("{number} data files are missing or incomplete"),
    },
    unassigned: |number, size| {
        let files = count(Language::English, number, "file belongs", "files belong");
        format!("{files} to no model ({size})")
    },
    scan_problems: |number| {
        let places = count(Language::English, number, "place was", "places were");
        format!("{places} not read")
    },
    link_ignored: "link, not followed",
    entries_without_file: |keys| format!("Entries in the model list without a file: {keys}"),

    list_imported: |number| {
        let entries = count(Language::English, number, "entry", "entries");
        format!("The model list is set up: {entries} taken over from llm-models.zsh.")
    },
    notice_no_entry: |key| {
        format!("“{key}” is in LLM_ORDER but has no file. The entry was left out.")
    },
    notice_not_in_order: |key| {
        format!("“{key}” is not in LLM_ORDER and was therefore added at the end.")
    },
    notice_unknown_default: |key| {
        format!("The default model “{key}” does not exist. None is set now.")
    },
    notice_state_file: |path| {
        format!("LLM_STATE_FILE points to {path}. LlmManager uses the usual place.")
    },
    list_damaged: "The model list (models.toml) is damaged. It was not changed.",
    list_newer: "The model list (models.toml) is from a newer version of LlmManager. It was not changed.",
    list_not_read: "The model list (models.toml) could not be read.",
    list_not_saved: "The model list (models.toml) could not be saved.",
    list_not_imported: "The list of the terminal commands (llm-models.zsh) could not be taken over.",
    list_problem_effect: "The models are still shown, but without keys, extra flags and notes.",
    technical_details: "Technical details",

    fits: "Fits",
    tight: "Tight",
    too_big: "Too big",
    verdict_unknown: "Unknown",

    close_details: "Close details",
    show_in_finder: "Show in Finder",
    show_failed: "The Finder could not show the file. Does it still exist?",
    copy_path: "Copy path",
    path_copied: "Path copied",
    copy_failed: "The path could not be copied.",

    memory: "Memory needed",
    need_of_limit: |need, limit| format!("{need} of {limit}"),
    fits_hint: "Fits with room to spare: the need is at most 80% of the limit.",
    tight_hint: "Fits with little room to spare. Close big apps first.",
    partly_on_ssd: "Fits, partly on SSD",
    partly_on_ssd_hint: |size| {
        format!(
            "Splash leaves {size} on the SSD and reads it when needed. It uses almost all of the memory, so close big apps first."
        )
    },
    waiting_hint: "macOS leaves some time between two starts of the server.",
    late_load_hint: "LM Studio may still finish loading the cancelled model. Only then is there room for the next one.",
    too_big_hint: "The model needs more memory than the GPU may use.",
    why_not_ready: "No verdict is possible without complete and readable files.",
    why_missing_files: |files| format!("The extra flags name a file that does not exist: {files}"),
    why_cache_type: "The extra flags name an unknown number type for the context cache.",
    why_missing_values: "The model files lack values that the calculation needs.",
    why_not_measured: "Nobody has measured yet what Splash needs for this model with these settings.",
    why_maybe_too_big: "Only the upper bound is known, and it is above the limit. The model may still fit.",
    why_no_limit: "The memory limit of this Mac could not be read.",
    context: "Context",
    hermes_hint: "hermes needs at least 64K.",
    too_small_for_hermes: "Too small for hermes, which needs at least 64K.",
    flags_of: "Extra flags of",
    calculated_with: |key| format!("Applies with the extra flags of {key}."),
    weights: "Weights",
    context_cache: "Context cache",
    working_space: "Working space",
    need: "Need",
    gpu_limit: "GPU limit",
    gpu_limit_default: "GPU limit (macOS default)",
    stays_on_ssd: "Stays on the SSD",
    not_measured: "Calculated from file sizes and model data, not measured.",

    edit: "Edit",
    edit_key: |key| format!("Edit {key}"),
    add_entry: "Add entry",
    editing: "Edit entry",
    adding: "New entry",
    key: "Key",
    key_hint: "llm-start uses it to start the model. Small letters, digits, dot, hyphen and underscore.",
    key_hint_lm_studio: "Short name in the model list. Small letters, digits, dot, hyphen and underscore.",
    alias_hint: "Other programs use this model name.",
    alias_in_lm_studio: |name| format!("Other programs use {name} as the model name."),
    context_hint: "Number of tokens, for example 65536 or 64K.",
    context_hint_max: |max| {
        format!("Number of tokens, for example 65536 or 64K. The model can do at most {max}.")
    },
    flags_hint: "For llama-server, separated by spaces.",
    flags_hint_splash: "For Splash, separated by spaces. --max-memory 16G leaves more memory for other apps, but more comes from the SSD, and the answers get slower. --idle-release 30m keeps the model in memory longer after the last question, otherwise 10 minutes.",
    description: "Description",
    description_hint: "Shown in the menu of llm-start.",
    notes_hint: "Only for you.",
    use_as_default: "Use as the default model",
    is_default_hint: "This is the default model. To change that, make another model the default.",
    save: "Save",
    saving: "Saving …",
    unsaved_question: "Your changes are not saved yet.",
    keep_editing: "Keep editing",
    discard: "Discard",
    saved: "Saved.",
    saved_in_app_only: "Only saved in the app. The terminal commands do not know the change yet: the message above the model list shows what is missing.",
    saved_not_written: "Saved in the app, but llm-models.zsh was not written.",
    not_saved: "Not saved.",

    key_missing: "The key is missing.",
    key_invalid: "Small letters a–z, digits, dot, hyphen and underscore are allowed. The first character is a letter or a digit.",
    key_taken: |key| format!("Another entry already has the key {key}."),
    alias_missing: "The alias is missing.",
    alias_invalid: "The alias must not contain a comma or a space, and not start with a hyphen.",
    context_invalid: "Enter a number greater than 0, for example 65536 or 64K.",
    context_too_large: "This number is too large.",
    context_above_max: |max| {
        format!(
            "The model is only made for {max} tokens. Above that, answers often become useless."
        )
    },
    text_invalid: "The text has a character that cannot be saved.",

    flag_is_file: |flag| {
        format!("{flag} is not possible here: the entry already has the model file.")
    },
    flag_is_context: |flag| format!("{flag} is not possible here: use the field Context instead."),
    flag_is_alias: |flag| format!("{flag} is not possible here: use the field Alias instead."),
    flag_is_address: |flag| {
        format!(
            "{flag} is not possible here: the app and the terminal commands would no longer find the server."
        )
    },
    flag_opens_network: |flag| {
        format!(
            "{flag} is not possible here: other devices could reach the server, or the server itself other addresses."
        )
    },
    flag_runs_tools: |flag| {
        format!(
            "{flag} is not possible here: every request to the server could run programs on this Mac."
        )
    },
    flag_opens_folder: |flag| {
        format!(
            "{flag} is not possible here: every request to the server could read files of this Mac."
        )
    },
    flag_loads_other_model: |flag| {
        format!("{flag} is not possible here: llama-server would choose or download another model.")
    },
    flag_only_prints: |flag| {
        format!("{flag} is not possible here: llama-server would only print a text and quit.")
    },
    flag_is_variable: |word| {
        format!("{word}: environment variables have no effect here. Use the flag for it.")
    },
    flag_has_space: |word| {
        format!(
            "{word}: values with spaces are not possible, not even in quotes. llama-serve splits at every space."
        )
    },
    flag_has_quotes: |word| {
        format!("{word}: leave out the quotes, they would become a part of the value.")
    },
    flag_has_home: |path| format!("~ and $HOME have no effect here. Write the whole path: {path}"),
    flag_unknown: |flag| {
        format!("Your llama-server does not know {flag}. The start will probably fail.")
    },
    flag_removed: |flag| {
        format!("Your llama-server no longer supports {flag}. The start will fail.")
    },
    flag_without_value: |flag| format!("A value is missing after {flag}."),
    flag_missing: |word| format!("“{word}” belongs to no flag."),
    flag_with_equals_sign: |flag| {
        format!(
            "Write a space after {flag} instead of “=”, else llama-server does not understand it."
        )
    },
    flag_set_twice: |flag| {
        format!("llama-serve already sets {flag} itself. Your value replaces the usual one.")
    },
    flag_is_secret: |flag| format!("Every program on this Mac can read the value of {flag}."),
    flag_writes_files: |flag| {
        format!("With {flag}, the server writes files, maybe with your questions in them.")
    },
    flag_hides_log: |flag| {
        format!("With {flag}, LlmManager can no longer say why a start has failed.")
    },
    flag_not_counted: |flag| format!("The file after {flag} is missing in the memory calculation."),
    flag_runs_program: |flag| format!("With {flag}, the server starts a program from this folder."),

    more: "More",
    place_in_list: |place, count| format!("Place {place} of {count} in the model list"),
    make_default: "Make default",
    move_up: "Move up",
    move_down: "Move down",
    remove: "Remove from list",
    remove_key: |key| format!("Remove {key} from the list"),
    remove_question: |key| {
        format!("Remove {key} from the model list? The model files stay on this Mac.")
    },
    remove_yes: "Remove",
    why_default_stays: "You can only remove the default model after you have made another one the default.",
    why_running_stays: "The model is running. Stop it first.",
    not_changed: "The list was not changed.",
    changes_after_restart: "The new settings only apply after the model is restarted.",
    restart: "Restart",

    zsh_not_taken_over: "The list of the terminal commands (llm-models.zsh) has other values than the app.",
    zsh_not_taken_over_same: "The terminal commands still have a list of their own (llm-models.zsh), with the same values at the moment. Should LlmManager keep it up to date from now on?",
    zsh_changed_outside: "llm-models.zsh was changed outside LlmManager and now has other values than the app.",
    zsh_changed_outside_same: "llm-models.zsh was changed outside LlmManager. The values are still the same.",
    zsh_behind: "The last change is still missing in llm-models.zsh. The terminal commands do not know it.",
    zsh_missing: "The list of the terminal commands (llm-models.zsh) is missing. No GGUF model starts without it.",
    zsh_unreadable: "The list of the terminal commands (llm-models.zsh) cannot be read. No GGUF model starts like this.",
    take_over: "Keep up to date …",
    later: "Later",
    use_app_list: "Use the values of the app …",
    use_zsh_list: "Use the values of the file …",
    create_zsh_list: "Create …",
    try_again: "Try again",
    differences: |number| count(Language::English, number, "difference", "differences"),
    value_differs: |key, field, app, zsh| {
        format!("{key}, {field}: {app} in the app, {zsh} in the file")
    },
    only_in_app: |key| format!("{key} is missing in the file"),
    only_in_zsh: |key| format!("{key} is missing in the app"),
    order_differs: |app, zsh| format!("Order: {app} in the app, {zsh} in the file"),
    default_differs: |app, zsh| format!("Default model: {app} in the app, {zsh} in the file"),
    in_order_without_entry: |key| format!("{key} is in LLM_ORDER, but without a model"),
    entry_not_in_order: |key| format!("{key} is missing in LLM_ORDER"),
    model_file: "File",
    empty: "empty",
    replace_question: "Replace llm-models.zsh by the list of the app?",
    adopt_question: "Take the values from llm-models.zsh into the app? After that, LlmManager also writes the file again.",
    create_question: "Create llm-models.zsh with the list of the app?",
    backup_hint: "A copy of the present file stays next to it (llm-models.zsh.bak. with date and time).",
    backup_if_changed: "If this changes its text, a copy of the present file stays next to it (llm-models.zsh.bak. with date and time).",
    app_writes_from_now_on: "From then on, every change in the app is there at once too.",
    adopt_removes: |keys| format!("These disappear from the app: {keys}"),
    lost_lines: |number| {
        let lines = count(Language::English, number, "line", "lines");
        format!("{lines} will only be in the copy")
    },
    replace: "Replace",
    adopt: "Take over",
    create: "Create",
    zsh_written: "Both lists are the same now, and LlmManager writes every change into both.",
    backup_is_at: |path| format!("The former version is here: {path}"),
    zsh_not_written: "llm-models.zsh was not written.",

    why_changed_meanwhile: "One of the two lists was changed somewhere else just now. Nothing was overwritten. Look at the new state and try again.",
    why_entry_changed: "The entry was changed somewhere else in the meantime. Nothing was overwritten. Close the form and open it again to see the present state.",
    why_symbolic_link: |path| {
        format!(
            "{path} is a link to another file. LlmManager does not replace it. Put a normal file there."
        )
    },
    why_not_writable: |path| {
        format!("{path} cannot be written. Check the permissions and the free disk space.")
    },
    why_check_failed: "The new file did not pass the check with zsh and was thrown away.",
    why_list_problem: "The model list (models.toml) cannot be read or written.",
    only_app_changed: "The app already has the values.",

    model_list: "Model list",
    no_list_entry: "There is no entry for this model yet.",
    no_entry_for_llama_cpp: "There is no entry for llama.cpp yet.",
    mlx_without_entry: "There is no entry yet. The first start adds one with the chosen context.",
    ollama_only_listed: "LlmManager only lists the models of Ollama.",
    reading_list: "Reading the model list …",
    default_model: "Default",
    file_missing: "File missing",
    alias: "Alias",
    extra_flags: "Extra flags",
    none: "none",
    notes: "Notes",
    for_programs: "For other programs",
    address: "Address",
    model_name: "Model name",
    copy: "Copy",
    copy_address: "Copy address",
    copy_model_name: "Copy model name",
    address_copied: "Address copied",
    model_name_copied: "Model name copied",
    text_not_copied: "Copying did not work.",
    others_keep_settings: "Which model hermes, opencode and pi use is set in their own settings. LlmManager does not change them.",
    for_hermes: "Start hermes with it",
    copy_command: "Copy command",
    command_copied: "Command copied",
    splash_hermes_hint: "Type it in the terminal. The command uses a hermes profile of its own; the normal settings of hermes stay as they are.",

    server: "Local server",
    server_checking: "Reading the status",
    server_unknown: "Status unknown",
    server_stopped: "Stopped",
    server_failed: "Start failed",
    server_ended: "Ended unexpectedly",
    server_loading: "Loading",
    server_warming_up: "Warming up",
    steps: |done, steps| format!("{done} of {steps} steps"),
    server_switching: "Starting next",
    server_stopping: "Stopping",
    server_cancelling: "Cancelling",
    server_running: "Running",
    server_released: "Running, memory free",
    server_silent: "Not responding",
    server_crashed: "Crashed, restarting",
    opening_lm_studio: "Opening LM Studio",
    server_other: |port| format!("Port {port} is in use"),
    in_program: |program| format!("in {program}"),
    key_in_program: |key, program| format!("{key} ({program})"),
    also_loaded: |name, program| format!("Loaded in {program}: {name}"),
    maybe_loaded: |program| format!("{program} does not say what is loaded."),
    with_context: |context| format!("{context} context"),
    runs_for: |time| format!("For {time}"),

    ram: "Memory",
    ram_free: "Free",
    ram_free_hint: "As macOS counts it: the memory of open apps is free too, because it can be compressed.",
    pressure: "Pressure",
    pressure_normal: "normal",
    pressure_high: "high",
    pressure_critical: "critical",
    pressure_is: |word| format!("Memory pressure: {word}"),
    swap: "Swap",

    free_memory: "Free memory…",
    looking_for_programs: "Looking for open programs…",
    which_programs: "Which programs should be closed?",
    which_programs_hint: "Nothing is forced: apps can still ask whether to save something. macOS and programs with a loaded model are not in the list. Your choice is kept for the next time.",
    nothing_to_close: "Nothing is open right now that could be closed.",
    programs_in_dock: "Apps",
    programs_in_background: "In the background",
    programs_in_background_hint: "They usually end without asking, and another app may still need them.",
    chosen_programs: |number, size| match number {
        0 => "Nothing chosen".to_owned(),
        _ => {
            let programs = count(Language::English, number, "program", "programs");
            format!("{programs} chosen, {size} together")
        }
    },
    close_programs: "Close programs",
    waiting_for_programs: |names| format!("Closing: {names}"),
    programs_closed: |number| match number {
        1 => "1 program is closed.".to_owned(),
        _ => format!("{number} programs are closed."),
    },
    memory_in_use: |before, after| format!("Memory in use: {before} before, {after} now."),
    programs_still_open: |names| {
        format!(
            "Still open: {names}. Perhaps a question whether to save something is waiting there, or macOS has started the program again at once."
        )
    },

    the_model: "the model",
    ram_critical: |key| {
        format!("Memory is almost full. macOS may quit apps. Stop {key}, or close big apps.")
    },
    room_enough: "There is enough free memory right now.",
    room_short: |missing| {
        format!(
            "About {missing} of memory are missing right now. Close big apps, or choose a smaller model or less context."
        )
    },
    room_unknown: "It is not known whether there is enough memory right now.",
    much_swap: |used| {
        format!(
            "Already {used} are swapped out to the SSD, which can slow this Mac down. Close apps you do not need, or restart the Mac."
        )
    },
    low_limit: |limit, wanted| {
        format!(
            "The GPU may only use {limit}, large models need {wanted}. After every restart, the default of macOS is back, unless a LaunchDaemon sets the value. Until then, this helps in the terminal:"
        )
    },
    keeps_prompts: |size| {
        format!(
            "llama-server keeps old prompts in memory, so they are faster the next time: up to {size} in addition to the model. With the extra flag --cache-ram 1024, it is about 1 GB at most."
        )
    },
    limit_prompts: "Set a limit",
    limit_prompts_of: |key| format!("Set a limit for the old prompts of {key}"),

    start: "Start",
    start_key: |key| format!("Start {key}"),
    switch: "Switch to this model",
    switch_key: |key| format!("Switch to {key}"),
    stop: "Stop",
    stop_key: |key| format!("Stop {key}"),
    cancel: "Cancel",
    start_anyway: "Start anyway",
    show: "Show",
    too_big_question: |need, limit| {
        format!(
            "The model needs {need}, but the GPU may only use {limit}. The start can fail or slow this Mac down a lot."
        )
    },
    short_of_memory: |missing, apps| {
        format!(
            "About {missing} of memory are missing right now, because other apps use about {apps}. To keep this Mac fast, close big apps, or choose a smaller model or less context."
        )
    },
    starts_with_context: |context| format!("Starts with {context} context, as in the model list."),
    starts_with_chosen: |context| format!("Starts with {context} context, as chosen below."),
    restart_with_context: |context| format!("Load again with {context} context"),
    not_from_app: "Loaded in LM Studio, but not by LlmManager.",
    start_with: |program| format!("Start with {program}"),
    first_start_in_splash: |context| {
        format!(
            "The first start with Splash adds an entry with {context} context to the model list."
        )
    },
    released_hint: "There was no question for a while, so Splash has freed the memory. The next question loads the model again.",
    long_first_start: "After an update of Splash, the first start can take up to three minutes.",
    splash_from_terminal: |port| {
        format!("Started in the terminal, not by LlmManager (port {port}).")
    },
    unload_it_there: "LM Studio gives no name for it, so unload the model in LM Studio itself.",
    ollama_hint: |name| {
        format!(
            "LlmManager never stops models of Ollama. Ollama unloads it by itself after some minutes, or at once with “ollama stop {name}” in the terminal."
        )
    },
    other_is_busy: |key| format!("First, {key} has to finish or be cancelled."),
    gguf_without_entry: "To start it, the model needs an entry in the model list. You can add it below.",
    mlx_without_key: "No unique name for LM Studio is known for this model. Load it in LM Studio itself.",

    start_failed: |key| format!("{key} was not started."),
    run_failed: |key| format!("{key} ended unexpectedly."),
    unload_failed: "The model was not unloaded.",
    not_remembered: "The model is running, but the chosen context was not saved.",
    why_not_remembered: "You have to choose it again next time. Check whether the model list is damaged.",
    is_loaded_in: |name, program| format!("{name} is loaded in {program}."),
    in_foreign_splash: |name, port| {
        let name = name.unwrap_or("A model");
        format!(
            "{name} is loaded in a Splash that was started in the terminal (port {port}). This Splash will be quit."
        )
    },
    port_is_taken: |port| {
        format!("Another program uses port {port} and may have loaded a model too.")
    },
    unload_question: |count, key| {
        let them = if count == 1 { "it" } else { "them" };
        format!("Unload {them} and start {key}?")
    },
    start_anyway_question: |key| format!("Start {key} anyway?"),
    unload_foreign_question: |name| {
        format!("{name} was not loaded by LlmManager. Unload it anyway?")
    },
    end_foreign_splash_question: |name, port| {
        let name = name.unwrap_or("an unknown model");
        format!("Splash with {name} was started in the terminal (port {port}). Quit it anyway?")
    },
    end_splash: "Quit",
    unload: "Unload",
    unload_and_start: "Unload and start",
    stop_failed: "The server was not stopped.",
    last_log_lines: "Last lines of the log",
    why_no_agent: "The service for llama-serve is missing in ~/Library/LaunchAgents. Without it, LlmManager cannot start GGUF models.",
    why_agent_not_loaded: "macOS has not loaded the service for llama-serve. Log out and in again.",
    why_system: "macOS did not answer as expected. Try again.",
    why_busy: "Another start or stop is not finished yet. Try again in a moment.",
    why_file_missing: |file| {
        format!("The file {file} is missing. Download it again or correct the entry.")
    },
    why_file_damaged: "The model file is damaged. Download it again.",
    why_list_unreadable: "The list of the terminal commands (llm-models.zsh) cannot be read. Check the latest changes in it.",
    why_not_in_zsh_list: "The model is missing in llm-models.zsh, the only list the server reads. The message above the model list helps.",
    why_list_differs: |names| {
        format!(
            "llm-models.zsh has other values than the app ({names}), and it is the only list the server reads. The message above the model list helps."
        )
    },
    why_other_state_file: |path| {
        format!(
            "LLM_STATE_FILE in llm-models.zsh points to {path}. Set it to the usual place again."
        )
    },
    why_not_selected: "The selected model could not be saved. Check whether you may write to ~/.config/llm-serve.",
    why_port_in_use: |port| {
        format!(
            "Another program uses port {port}. Quit it first. In the terminal, “lsof -i :{port}” shows which one it is."
        )
    },
    why_out_of_memory: "There is not enough memory. Close big apps or use a smaller model.",
    why_unknown_flag: |flag| {
        format!("llama-server does not know the extra flag {flag}. Remove it from the entry.")
    },
    why_bad_flag: |flag| {
        format!(
            "llama-server does not accept the value of the extra flag {flag}. Correct it in the entry."
        )
    },
    why_unknown_architecture: |name| {
        format!(
            "This version of llama.cpp does not know the architecture {name}. Update llama.cpp."
        )
    },
    why_not_loaded: "llama-server could not load the model. The last lines of the log say why.",
    why_crashed: "llama-server crashed. There may not be enough memory: close big apps or use a smaller model.",
    why_ended: "llama-server ended without a known reason. The last lines of the log may help.",
    why_timed_out: "The model was not ready after 5 minutes. Close big apps and try again.",
    why_wrong_model: |alias| {
        format!("The server has loaded {alias} instead. Check the entries in llm-models.zsh.")
    },
    why_not_stopped: "The server cannot be forced to stop either. Restart the Mac if it keeps using memory.",
    why_not_llama_cpp: "This entry belongs to LM Studio and cannot be started with llama-server.",
    why_lms_missing: |file| {
        format!(
            "The command line tool of LM Studio is missing: {file}. Open LM Studio once, and it will create it."
        )
    },
    why_lm_studio_not_started: "LM Studio or its server cannot be started. Open LM Studio yourself and try again.",
    why_lm_studio_unclear: "LM Studio does not say what is loaded. Restart LM Studio and try again.",
    why_unknown_to_lm_studio: |key| {
        format!("LM Studio does not know the model {key}. Check whether LM Studio still lists it.")
    },
    why_lm_studio_failed: "LM Studio could not load the model. The last lines of the log may help.",
    why_smaller_context: |wanted, found| {
        format!(
            "LM Studio has only set {found} instead of {wanted} context, so the model was unloaded again."
        )
    },
    why_not_unloaded: "LM Studio has not unloaded the model. Unload it in LM Studio itself.",
    why_splash: |problem| {
        use splash::Problem;
        let size = |bytes: u64| Language::English.size(bytes);
        let text = match problem {
            Problem::ProgramMissing(_) => "Splash is not installed.",
            Problem::DraftMissing(name) => {
                return format!(
                    "Splash also needs the small extra model {name}. LlmManager does not download it itself."
                );
            }
            Problem::PortInUse(port) => {
                return format!(
                    "Another program uses port {port}, which Splash needs. Quit it first."
                );
            }
            Problem::StartedElsewhere(holder) => {
                return format!(
                    "Meanwhile, another Splash was started in the terminal (port {}). Quit it first.",
                    holder.port
                );
            }
            Problem::FlagNotAllowed(flag) => {
                return format!(
                    "The flag {flag} is not allowed for Splash. Remove it from the entry."
                );
            }
            Problem::TooLittleMemory {
                required, budget, ..
            } => {
                return format!(
                    "Splash needs at least {} and may only use {}. Choose a smaller context, or raise --max-memory in the entry.",
                    size(*required),
                    size(*budget)
                );
            }
            Problem::SmallerContext { wanted, found } => {
                let context = |tokens| Language::English.context(tokens);
                return format!(
                    "Splash only offers a context of {} instead of {}. Choose a smaller one in the entry.",
                    context(*found),
                    context(*wanted)
                );
            }
            Problem::BadSetting => {
                "Splash does not understand a setting of the entry. The last lines of the log name it."
            }
            Problem::BadModel => "Splash cannot run this model.",
            Problem::BadDevice => {
                "Splash does not run on this Mac. It needs an M3 or newer and a recent macOS."
            }
            Problem::Updating => "Splash is being updated. Try again afterwards.",
            Problem::BadInstallation => "Splash is not installed completely. Install it again.",
            Problem::GaveUp => "Splash crashed several times in a row and has given up.",
            Problem::NotLoaded => {
                "Splash could not load the model. The last lines of the log say more."
            }
            Problem::Crashed => {
                "Splash crashed. Often there is not enough memory then: close big apps and try again."
            }
            Problem::Ended => {
                "Splash ended for an unknown reason. The last lines of the log may help."
            }
            Problem::OtherRunner => "The app cannot do this with Splash.",
        };
        text.to_owned()
    },

    about_model: "Model",
    architecture: "Architecture",
    max_context: "Maximum context",
    lms_key: "Name in LM Studio",
    location: "Location",

    files: "Files",
    projector: "Projector for images and sound",
    draft_model: "Draft model for faster output",
    other_helper: "Other helper file",
    download_running: "Download not finished",
    belongs_to: |model| format!("belongs to {model}"),
    also_used_by: |models| format!("also used by {models}"),
    small_files: |number, size| {
        let files = count(Language::English, number, "small file", "small files");
        format!("{files} ({size})")
    },

    find_title: "Find models on Hugging Face",
    find_intro: "Type a name such as “qwen4”, or paste the address of a model page.",
    find_privacy: "What you type only goes to Hugging Face, and only when you click “Search” or press Return.",
    formats: "GGUF runs in llama.cpp, MLX in LM Studio.",
    find_field: "Name or address of a model",
    format: "Format",
    find_go: "Search",
    most_downloads: "Most downloads first",
    newest: "Newest first",
    nothing_typed: "Type a name or an address first.",
    other_address: "This is not a model page of Hugging Face. One looks like this: huggingface.co/unsloth/Qwen3.5-9B-GGUF",
    find_searching: "Searching Hugging Face …",
    hits: |number, more| {
        let hits = count(Language::English, number, "model", "models");
        if more {
            format!("The first {hits}")
        } else {
            hits
        }
    },
    runs_in: |format, program| format!("{format} runs in {program}."),
    downloads_basis: "Downloads of the last 30 days",
    no_hits: "Nothing found",
    no_hits_hint: |format| format!("Try fewer words or the other format, {format}."),
    show_more: "Show more",
    loading_more: "Loading more …",
    parameters: |number| format!("{number} parameters"),
    parameters_hint: "How many numbers the model has. Sometimes there are more than in its name, because a lookup table counts too.",
    downloads: |number| match number {
        1 => "1 download".to_owned(),
        _ => format!("{} downloads", Language::English.number(number)),
    },
    downloads_30_days: |number| format!("{} in the last 30 days", (EN.downloads)(number)),
    updated: |date| format!("updated {date}"),
    license: |name| format!("license {name}"),
    needs_account: "Needs an account",

    hf_offline: "No connection to Hugging Face. Is this Mac connected to the internet?",
    hf_not_found: "Hugging Face does not have this model, or it is not public.",
    hf_gated: "Hugging Face only gives out this model with an account. LlmManager works without an account, so it cannot load it.",
    hf_busy: |wait| {
        let wait = wait.unwrap_or("a few minutes");
        format!("Hugging Face takes no more requests right now. Try again in {wait}.")
    },
    hf_server: "Hugging Face has a problem of its own right now. Try again later.",
    hf_other_format: "This model is there neither as GGUF nor as MLX, and only these formats run here. Search for its name: often somebody has converted it already.",
    hf_unreadable: "The model file does not say enough about itself to be read.",
    hf_unexpected: "Hugging Face did not answer as expected.",

    view_on_hugging_face: "View on Hugging Face",
    versions: "Versions",
    versions_loading: "Loading the versions …",
    no_versions: "There is no complete version as GGUF or MLX here.",
    checking: "Checking the memory needed …",
    checking_hint: "This usually takes 5 to 15 seconds, depending on the connection.",
    recommended: "Recommended",
    recommended_here: "Recommended for this Mac",
    recommended_hint: "The largest version that fits and leaves some memory free. The larger, the more precise the answers of a model.",
    larger_is_possible: |tight| {
        format!("You can also take a larger one with “{tight}”. Close big apps first then.")
    },
    table_on_ssd: "This model has a lookup table that stays on the SSD. So it needs less memory than its size.",
    barely_fits: "Just about fits",
    barely_fits_hint: |version, need, limit| {
        format!(
            "{version} needs {need} of {limit}. Close big apps first, or search for a model with fewer parameters."
        )
    },
    nothing_fits: "No version fits on this Mac",
    nothing_checked_fits: "No version that was checked fits on this Mac",
    nothing_fits_hint: |version, need, limit| {
        format!(
            "{version} needs the least: {need}. But the GPU may only use {limit}. Search for a model with fewer parameters."
        )
    },
    no_recommendation: "No recommendation possible",
    need_is: |need| format!("needs {need}"),
    on_this_mac: "On this Mac",
    other_edition: "You have an older or newer edition of this version.",
    why_no_replacement: "LlmManager does not replace files. Move your edition in the Finder first if you want to download this one.",
    show_version: |name| format!("Show {name} in the list of versions"),
    versions_too_big: |number| {
        let versions = count(Language::English, number, "version is", "versions are");
        format!("{versions} too big for this Mac")
    },
    type_unknown_here: |name| {
        format!(
            "Your llama.cpp probably does not know the model type {name} yet. Then the model only starts after you have updated llama.cpp."
        )
    },
    not_checked: "Not checked",
    why_not_checked: "This version has another name than the others and may be another model, so it was not checked with them.",
    check: "Check",
    check_version: |version| format!("Check {version}"),
    from_other_version: "Estimated from another version of the same model, not measured.",
    check_exactly: "Check more precisely",
    check_exactly_version: |version| format!("Check {version} more precisely"),
    checking_version: "Checking …",
    in_parts: |number| format!("This version has {number} parts that belong together."),

    downloads_title: "Downloads",
    download: "Download",
    download_version: |name, size| format!("Download {name}, {size}"),
    download_waiting: "Download waiting",
    download_loading: "Downloading",
    download_offline: "Download waiting for a connection",
    download_checking: "Checking the download",
    download_paused: "Download paused",
    download_failed: "Download failed",
    download_done: "Download finished",
    size_of: |loaded, size| format!("{loaded} of {size}"),
    time_left: |time| format!("{time} left"),
    more_than_a_day: "more than 1 day",
    more_downloads: |number| format!("and {number} more"),
    waits_for_turn: "Begins as soon as the download before it has finished.",
    waits_offline: "No connection to Hugging Face.",
    waits_busy: "Hugging Face is getting too many requests right now.",
    waits_server: "Hugging Face has a problem of its own right now.",
    goes_on_itself: "The download continues by itself.",
    paused_hint: "What is loaded already is kept.",
    pause: "Pause",
    pause_download: |name| format!("Pause the download of {name}"),
    go_on: "Continue",
    continue_download: |name| format!("Continue the download of {name}"),
    cancel_download: |name| format!("Cancel the download of {name}"),
    clear: "Hide",
    clear_download: |name| format!("Hide the finished download of {name}"),
    cancel_download_question: |name, size| {
        format!("Cancel the download of {name}? The {size} that are loaded will be deleted.")
    },
    keep_download: "Don’t cancel",
    cancel_and_delete: "Cancel and delete",
    too_big_to_download: |name, need, limit| {
        format!(
            "{name} needs {need}, but the GPU may only use {limit}. On this Mac, it may not start at all or slow it down a lot."
        )
    },
    larger_than_limit: |name, size, limit| {
        format!(
            "{name} is {size}, which is more than the memory that the GPU may use ({limit}). On this Mac, it may not start at all or slow it down a lot."
        )
    },
    download_anyway_question: |size| format!("Download {size} anyway?"),
    download_anyway: "Download anyway",
    not_started: "The download has not begun.",
    disk_full: |missing, needed, free| {
        format!(
            "The disk is {missing} short: {free} are free, and {needed} are needed. That includes 10 GB that stay free for macOS, and everything that is still in the queue."
        )
    },
    disk_short: |missing| format!("The disk is {missing} short."),
    why_other_size: "A file does not have the size that Hugging Face has announced. Try again later.",
    why_wrong_checksum: "A file arrived damaged and was deleted. If you continue, only this file is loaded again.",
    why_other_content: |path| {
        format!(
            "Another file with the same name is here already: {path}. LlmManager does not replace it. Move it in the Finder if you want this version."
        )
    },
    why_foreign_part: |path| {
        format!(
            "An unfinished file that does not belong to this download is here already: {path}. Finish it where you began it, or delete it in the Finder."
        )
    },
    why_link: |path| format!("{path} is a link. LlmManager only downloads into real folders."),
    why_no_folder: |path| format!("The model folder {path} is missing. Is its disk connected?"),
    why_unsuitable_disk: "LlmManager cannot download to this disk safely. It needs the format APFS or Mac OS Extended.",
    why_already_listed: "These files belong to another download in the list already.",
    why_not_downloadable: "Hugging Face does not say enough about the files of this version. LlmManager could not check them, so it does not load them.",
    downloads_busy: "LlmManager is open a second time, and the downloads run there. Quit the other one, and then try again.",
    downloads_damaged: "The list of downloads cannot be read, or it is from a newer version of LlmManager. Until that is settled, LlmManager downloads nothing. Nothing was deleted.",
    downloads_not_open: "Downloads are not possible right now, because macOS did not answer as expected.",

    is_in_list: |key| format!("In the model list as {key}, also for llm-start."),
    is_in_app_list: |key| {
        format!(
            "In the model list as {key}, but only in the app. The message above the model list shows what is still missing for llm-start."
        )
    },
    is_being_added: "Being added to the model list…",
    is_added_later: "Will be added to the model list as soon as the start or stop of a model that is going on has finished.",
    not_added: "The model is complete, but it is not in the model list yet.",
    has_no_entry: "The model has no entry in the model list.",
    add_now: "Add now",
    add_now_version: |name| format!("Add {name} to the model list now"),
    files_are_gone: "The files are not there any more, or they cannot be read.",
    ready_in_lm_studio: "Runs in LM Studio. The first start adds an entry to the model list.",
    name_comes_later: "LM Studio has to give the model a name first. It appears here as soon as LM Studio is running, and then you can start the model.",
    show_in_models: "Show in Models",
    show_version_in_models: |name| format!("Show {name} in Models"),
    start_version: |name| format!("Start {name}"),
    entry_description: |quantization, context, need| {
        let quantization = quantization
            .map(|name| format!("{name}, "))
            .unwrap_or_default();
        format!("{quantization}{context} context, {need}")
    },
    own_download: "LlmManager is downloading this model. You can start it as soon as all files are there.",
    show_download: "Show download",

    test: "Test",
    test_key: |key| format!("Test {key}"),
    test_takes: |minutes| match minutes {
        Some(1) => "The test takes about 1 minute.".to_owned(),
        Some(minutes) => format!("The test takes about {minutes} minutes."),
        None => "The test takes 5 to 17 minutes.".to_owned(),
    },
    test_starts_model: "It starts the model and stops it again afterwards.",
    test_takes_turns: "If another program is using the model, the two take turns.",
    test_is_first: |key| format!("First, the test of {key} has to finish or be cancelled."),
    cancel_test: "Cancel test",
    test_line: |key, part| format!("Test of {key}: {part}"),
    test_begins: "The test begins",
    test_starts: "Starts the model",
    test_part: |part| match part {
        Part::WarmUp => "Gets the model ready".to_owned(),
        Part::ShortText => "Measures the speed".to_owned(),
        Part::LongText => "Reads a long text".to_owned(),
        Part::NextQuestion => "Answers another question about the long text".to_owned(),
        Part::Tool { number, of, .. } => format!("Tool call {number} of {of}"),
        Part::Job {
            number, of, step, ..
        } => format!("Job {number} of {of}, step {step}"),
        Part::WaitingForOthers => "Waits for another program".to_owned(),
        Part::CoolingDown => "Waits until this Mac has cooled down".to_owned(),
    },
    test_job: |number, of| format!("Job {number} of {of}"),
    test_stops: "Stops the model",
    test_cancelling: "Cancelling",
    test_waiting_hint: "Another program is using the model right now. The test goes on as soon as it is done.",
    test_cooling_hint: "A warm Mac is slower. The test waits at most 3 minutes, so that the numbers can be compared.",
    test_then_starts: |key| format!("After that, {key} starts."),
    test_done: "Test finished",
    test_without_result: "Test without a result",
    test_failed: |key| format!("The test of {key} has no result."),
    why_test_failed: |error| match error {
        TrialError::NotRunning => "The model was not running.",
        TrialError::NotReady => "The model is loading right now. Test it as soon as it is running.",
        TrialError::Busy => "A second copy of LlmManager is testing a model right now.",
        TrialError::InUse => {
            "Another program was using the model all the time. Test it again when it is free."
        }
        TrialError::Stopped => "The model was stopped during the test.",
        TrialError::Replaced => "Another model was started during the test, or the same one again.",
        TrialError::Crashed => "The model crashed during the test.",
        TrialError::Silent => "The model did not answer any more.",
        TrialError::Broken => "The connection to the model was lost in the middle of an answer.",
        TrialError::Refused { .. } => "The server refused a question of the test.",
        TrialError::Failed(_) => "An answer of the model ended with an error.",
        TrialError::ContextTooSmall => {
            "The context of the model is too small for the test. Start it with more context."
        }
        TrialError::OutOfMemory(_) => {
            "There was not enough free memory for a question of the test. Close large apps and test the model again."
        }
        TrialError::Unclear(_) => "The server gave an answer that LlmManager does not understand.",
        TrialError::System(_) => "macOS reported an error.",
    },
    why_test_taken_over: "While the model was starting, another one was started, or everything was stopped.",
    test_not_stored: "The result was not saved. It will be gone when you quit LlmManager.",
    test_left_something: "After the test, not everything is as it was before.",

    last_test: "Last test",
    tested_with: |date, context, program| format!("On {date} with {context} context in {program}"),
    answer_speed: "Answers",
    long_wait: "Long text",
    next_wait: "Next question",
    tool_calls: "Tools",
    small_jobs: "Jobs",
    faster_than_reading: "Faster than people read",
    like_reading: "About as fast as people read",
    slower_than_reading: "Slower than people read",
    token_speed: |speed| format!("{speed} tokens per second"),
    read_speed: |tokens, speed| format!("{tokens} tokens, reads {speed} per second"),
    seconds: |seconds| format!("{seconds} seconds"),
    minutes_and_seconds: |minutes, seconds| format!("{minutes} min {seconds} s"),
    answer_begins_after: |time| format!("The answer begins after {time}"),
    found_in_long_text: "The model has found the line that it was asked for.",
    not_found_in_long_text: "The model has not found the line that it was asked for.",
    long_text_unanswered: "The model has thought for too long and has not named the line that it was asked for.",
    long_text_left_out: |context, needed| {
        format!("Not tested: {context} context is too small, it needs {needed} tokens")
    },
    jobs_left_out: "Not tested: the context is too small",
    right_of: |right, all| format!("{right} of {all} right"),
    done_of: |done, all| format!("{done} of {all} done"),
    about_tool_calls: "With tools, an agent such as hermes reads files, for example. For the jobs, it needs several of them one after the other.",
    thinks_always: "The model thinks before every answer. The waiting times end when it begins to think, so the answer itself comes later.",
    always_thinks: "Thinks before every answer",
    yes: "yes",
    no: "no",
    failed_calls: |number| {
        count(
            Language::English,
            number,
            "wrong tool call",
            "wrong tool calls",
        )
    },
    failed_jobs: |number| count(Language::English, number, "job not done", "jobs not done"),
    case_name: |case| match case {
        Case::Weather => "Ask for the weather",
        Case::ReadFile => "Read a file",
        Case::Search => "Search the web",
        Case::Shell => "Run a command in the terminal",
        Case::NoTool => "Answer without a tool",
        Case::UseResult => "Answer with the result of a tool",
        Case::TwoCalls => "Look up two things",
        Case::RightTool => "Choose from 20 similar tools",
        Case::Nested => "Create an order with many details",
        Case::Retry => "Try again after an error",
    },
    case_failed: |case, outcome| match (outcome, case) {
        (CaseOutcome::Passed, _) => "Right.",
        (CaseOutcome::CutOff, _) => "The model did not finish, because its answer was too long.",
        (CaseOutcome::NoAnswer, _) => "The model did not answer anything.",
        (_, Case::Weather) => "The model did not ask for the weather in Munich.",
        (_, Case::ReadFile) => "The model did not read the file that was asked for.",
        (_, Case::Search) => {
            "The model searched for something else, or gave a wrong number of results."
        }
        (_, Case::Shell) => "The command of the model does not answer the question.",
        (_, Case::NoTool) => "The model used a tool without need, or its answer was wrong.",
        (_, Case::UseResult) => "The model did not say what the tool had reported.",
        (_, Case::TwoCalls) => "The model did not ask for both cities.",
        (_, Case::RightTool) => "The model took another tool, or gave it wrong details.",
        (_, Case::Nested) => "Something in the order is missing or wrong.",
        (_, Case::Retry) => "The model did not correct its mistake by itself.",
    },
    job_name: |job| match job {
        Job::LogReport => "Count errors in log files",
        Job::ChangePort => "Change a number in several files",
        Job::CloseTickets => "Close the right tickets",
    },
    job_failed: |outcome, problem| match (problem, outcome) {
        (Some(JobProblem::Harm), _) => {
            "The model changed something that it should have left alone."
        }
        (Some(JobProblem::BadCall), _) => {
            "The model called a tool in a way that no program understands."
        }
        (_, CaseOutcome::CutOff) => "The model did not finish, because it took too long.",
        (Some(JobProblem::WrongResult), _) => "The model did it, but not right.",
        (Some(JobProblem::Unfinished), _) => "The model stopped before everything was done.",
        (None, CaseOutcome::NoAnswer) => "The model did not answer anything.",
        (None, CaseOutcome::Wrong) => "The result is wrong.",
        (None, CaseOutcome::Passed) => "Done.",
    },
    harm: |job| {
        format!(
            "Be careful: in “{job}”, the model changed something that it should have left alone. Do not let it work on important files on its own. The files of the test are not real, so nothing has happened to your Mac."
        )
    },
    last_answer: "What the model said or did at the end",
    doubt: |doubt| match doubt {
        Doubt::MoreSwap { .. } => "there was not enough memory".to_owned(),
        Doubt::MuchSwap(_) => "memory was already short before".to_owned(),
        Doubt::Heat(Heat::Normal | Heat::Fair) => "this Mac was still warm".to_owned(),
        Doubt::Heat(Heat::Serious | Heat::Critical) => "this Mac was hot".to_owned(),
        Doubt::Battery => "this Mac was running on battery".to_owned(),
        Doubt::LowPowerMode => "Low Power Mode was on".to_owned(),
        Doubt::OtherRequest => "another program used the model".to_owned(),
        Doubt::Download => "LlmManager was downloading something".to_owned(),
        Doubt::Load(load) => match &load.busiest {
            Some(busiest) => format!(
                "other programs kept this Mac busy (most of all {})",
                busiest.name
            ),
            None => "other programs kept this Mac busy".to_owned(),
        },
    },
    hard_to_compare: |doubts| {
        format!(
            "Hard to compare with other tests, because {}.",
            listed(doubts, "and")
        )
    },
    results_unreadable: |number| {
        let results = count(Language::English, number, "saved result", "saved results");
        let verbs = if number == 1 {
            "cannot be read and stays"
        } else {
            "cannot be read and stay"
        };
        format!("{results} {verbs} in the file.")
    },
    results_not_read: "The saved test results cannot be read right now.",

    stopped_for_test: |key| {
        format!("{key} is running. It is stopped for the test and not started again afterwards.")
    },
    not_loaded_again: "What is unloaded for the test is not loaded again afterwards.",
    unload_and_test_question: |count, key| {
        let them = if count == 1 { "it" } else { "them" };
        format!("Unload {them} and test {key}?")
    },
    test_anyway_question: |key| format!("Test {key} anyway?"),
    unload_and_test: "Unload and test",
    test_anyway: "Test anyway",
    is_being_tested: |key| {
        format!("{key} is being tested. The test would have to end without a result.")
    },
    end_test_and_start_question: |key| format!("Cancel the test and start {key}?"),
    end_test_and_stop_question: |key| format!("Cancel the test and stop {key}?"),
    end_test_and_start: "Cancel test and start",
    end_test_and_stop: "Cancel test and stop",
    keep_testing: "Keep testing",
    quit_while_testing: |key| {
        format!(
            "{key} is being tested. If you quit, the test ends without a result. If the model was only started for the test, it is stopped again."
        )
    },
    end_test_and_quit: "Cancel the test and quit",

    test_of: |number, of| format!("Test {number} of {of}"),
    test_line_of: |test, key, part| format!("{test}, {key}: {part}"),
    waits_for_memory: "Waits for free memory",
    waits_for_cool_mac: "Waits until this Mac has cooled down",
    memory_rest_hint: "The next test begins as soon as enough memory is free, after 5 minutes at the latest.",
    heat_rest_hint: "A warm Mac is slower. The next test begins as soon as it has cooled down, after 5 minutes at the latest.",
    starts_former: "Starts again",
    tests_done: |done, all| {
        if done == all {
            format!("All {all} tests finished")
        } else {
            format!("Tests finished, {done} of {all} with a result")
        }
    },
    cancel_this_test: "Cancel this test",
    cancel_all_tests: "Cancel all tests",
    queue_is_running: "Several models are being tested one after the other. All tests that are not finished would have to end.",
    end_queue_and_start_question: |key| format!("Cancel all tests and start {key}?"),
    end_queue_and_stop_question: |key| format!("Cancel all tests and stop {key}?"),
    end_queue_and_start: "Cancel all and start",
    end_queue_and_stop: "Cancel all and stop",
    quit_while_queue: "Several models are being tested one after the other. If you quit, all tests that are not finished end without a result. Finished results stay.",
    end_queue_and_quit: "Cancel all and quit",
    mac_stays_awake: "This Mac stays awake until all tests are finished. Big apps disturb the measurements, so better keep them closed until then.",
    turn_waits: "Waiting",
    turn_runs: "Being tested",
    turn_done: "Finished",
    turn_cancelled: "Cancelled",
    turn_failed: "No result",
    why_turn_asks: "Something was in the way that was not there when the tests started:",
    why_turn_occupied: "Another model was started in the meantime. It was left alone.",
    began_warm: "This Mac was still warm at the beginning. That is why the speed may be too low.",
    tests_cancelled: "Tests cancelled",
    former_started: |name| format!("{name} is running again, as before the tests."),
    former_left_alone: |name| {
        format!(
            "{name} ran before the tests and was not started again, because something else was started or stopped in the meantime."
        )
    },
    former_not_started: |name| format!("{name} ran before the tests, but cannot be started again."),
    former_unknown: |name| {
        format!(
            "{name} ran before the tests and was stopped for them. LlmManager does not know how it was started, so it does not start it again."
        )
    },
    compare_tested: "Compare the tested models",
    preparing_tests: "Checks whether something is in the way",
    former_comes_back: |name| {
        format!("{name} is running. It is stopped for the tests and started again afterwards.")
    },
    low_battery: |percent| {
        format!(
            "The battery is only at {percent}%. Better connect this Mac to power first, so that it lasts for all tests."
        )
    },
    low_power_mode: "Low Power Mode is on. It makes the models slower, and the results are hard to compare.",
    test_these_question: |number| match number {
        1 => "Test this model?".to_owned(),
        _ => format!("Test these {number} models?"),
    },
    takes_about: |time| format!("Takes about {time}."),
    tests_intro: "Choose one or more models and click “Test”. The results are here afterwards, and you can compare them.",
    nothing_to_test: "There is no model on this Mac yet that LlmManager can start and test.",
    number_of_results: |number| count(Language::English, number, "result", "results"),
    model: "Model",
    found_line: "Line in the long text",
    size_on_disk: "Size",
    test_date: "Date",
    tokens_per_second: "tokens/s",
    waiting_time: "Waiting time",
    short_seconds: |seconds| format!("{seconds} s"),
    short_minutes: |minutes, seconds| format!("{minutes}:{seconds:02} min"),
    number_of: |number, all| format!("{number} of {all}"),
    not_tested: "Not tested",
    careful: "Careful",
    measured_unsure: "Measurement uncertain",
    older_questions: "Older test",
    not_counted: "not compared",
    chosen_column: "Choice",
    not_on_this_mac: "No longer on this Mac",
    tested_differently: "Tested with other settings",
    without_result: "Without a result yet",
    sort_by: "Sort by",
    reverse_order: "Reverse order",
    choose_key: |key| format!("Choose {key}"),
    choose_all: "Choose all",
    choose_none: "Clear choice",
    number_chosen: |number| format!("{number} chosen"),
    compare: "Compare",
    compare_hint: "You can compare 2 to 4 models that have a result.",
    cannot_be_tested: |number| {
        let models = count(Language::English, number, "model", "models");
        format!("{models} of these cannot be tested.")
    },
    test_again: "Test again",
    older_results: |number| count(Language::English, number, "older result", "older results"),
    show_result_of: |date| format!("Show result from {date}"),
    remove_result: "Remove result",
    remove_result_of: |date| format!("Remove result from {date}"),
    remove_result_question: |name, date| {
        format!("Remove the result of {name} from {date}? This cannot be undone.")
    },
    result_removed: "The result is removed.",
    result_not_removed: "The result cannot be removed right now.",
    comparison: "Comparison",
    back: "Back",
    faster: "faster",
    shorter: "shorter",
    smaller: "smaller",
    better: "better",
    than: |word, others| format!("{word} than {}", listed(others, "and")),
    about_the_same: "about the same",
    speed_comes_from: "Measured",
    number_of_tests: |number| match number {
        1 => "1 test".to_owned(),
        _ => format!("Middle value of {number} tests"),
    },
    more_not_compared: |number| format!("{number} more not compared"),
    not_compared: |why| format!("Not compared: {why}."),
    why_other_questions: "the test had other questions then",
    why_on_battery: "this test ran on battery, the others on the power adapter",
    why_not_on_battery: "this test ran on the power adapter, the others on battery",
    why_unknown_power: "nobody knows whether this test ran on battery",
    second_test_hint: |models| {
        format!(
            "Only a single test counts for {}. There, only a difference of a third is taken as certain. A second test makes the comparison more exact.",
            listed(models, "and")
        )
    },
    about_comparison: "About the same means: the difference is below 10%, or it is below a third and the single tests overlap. There is no overall score: only you know what matters more to you.",
    speeds: "Speed",
    in_total: "In total",
    found_short: |found| match found {
        Some(true) => "found",
        Some(false) => "not found",
        None => "not named",
    },
    outcome: |outcome| match outcome {
        CaseOutcome::Passed => "right",
        CaseOutcome::Wrong => "wrong",
        CaseOutcome::CutOff => "not finished",
        CaseOutcome::NoAnswer => "no answer",
    },
    job_outcome: |outcome, problem| match (outcome, problem) {
        (CaseOutcome::Passed, _) => "done",
        (_, Some(JobProblem::Harm)) => "Careful: changed something wrong",
        (_, Some(JobProblem::WrongResult)) => "done wrong",
        _ => "not done",
    },
    settings_differ: "Differences in the settings",
    same_settings: "Context, program and extra flags are the same for all of them.",
    program: "Program",
    version: "Version",
    quantization: "Quantization",

    delete: "Delete",
    delete_ask: "Delete …",
    delete_name: |name| format!("Delete {name}"),
    delete_checking: "LlmManager is checking whether that is possible right now …",
    delete_is_first: "The other deletion has to finish first.",
    deleting: |name| format!("Deleting {name} …"),
    coming_back: |name| format!("Bringing {name} back …"),
    cannot_delete: "That is not possible right now.",
    obstacle: |obstacle, name, file| {
        match obstacle {
        Obstacle::Runs(Holder::LlamaServer) => "The model is running. Stop it first.".to_owned(),
        Obstacle::Runs(Holder::LmStudio) => {
            "The model is loaded in LM Studio. Stop it first, or unload it there.".to_owned()
        }
        Obstacle::Runs(Holder::Ollama) | Obstacle::Loads(Holder::Ollama) => format!(
            "The model is loaded in Ollama. Ollama unloads it by itself after some minutes, or at once with “ollama stop {name}” in the terminal."
        ),
        Obstacle::Loads(Holder::LlamaServer) => {
            "The model is loading. Cancel that first, or stop it.".to_owned()
        }
        Obstacle::Loads(Holder::LmStudio) => {
            "LM Studio may still be loading the model. Try again in a few minutes.".to_owned()
        }
        Obstacle::Unclear(Holder::LlamaServer) => {
            "Nobody can tell which model llama-server has loaded. Stop it, or quit the program that uses its port.".to_owned()
        }
        Obstacle::Unclear(Holder::LmStudio) => {
            "LM Studio is running, but it does not say which models are loaded. Quit LM Studio, or start its server there.".to_owned()
        }
        Obstacle::Unclear(Holder::Ollama) => {
            "Ollama is running, but it does not say which models are loaded. Quit Ollama and try again.".to_owned()
        }
        Obstacle::Runs(Holder::Splash) => {
            "The model is running in Splash. Stop it first.".to_owned()
        }
        Obstacle::Loads(Holder::Splash) => {
            "Splash is loading the model. Cancel that first, or stop it.".to_owned()
        }
        Obstacle::Unclear(Holder::Splash) => {
            "Splash is running, but it does not say which files it uses. Quit Splash first.".to_owned()
        }
        Obstacle::Test => "A test is running. Wait until it is done, or cancel it.".to_owned(),
        Obstacle::Download => {
            "LlmManager is still downloading these files. Cancel the download on the “Find” screen, and they disappear.".to_owned()
        }
        Obstacle::StillLoading => {
            "The files have only just changed. Another program is probably still downloading them. If not, try again in ten minutes.".to_owned()
        }
        Obstacle::Default { key, is_only: false } => {
            format!("{key} is the default model. Choose another default model first.")
        }
        Obstacle::Default { key, is_only: true } => format!(
            "{key} is the default model, and there is no other one in the list. Add another model to the list, or remove the entries of this model first."
        ),
        Obstacle::NamedBy { key, .. } => {
            format!("The entry {key} needs the file {file}. Change or remove it first.")
        }
        Obstacle::NoList(_) => {
            "The model list cannot be read, so nobody knows which entries need the files. Repair the list first.".to_owned()
        }
        Obstacle::Busy => {
            "Another start, stop or change is not finished yet. Try again in a moment.".to_owned()
        }
        Obstacle::LeftToOllama => {
            "These files belong to Ollama. Ollama cleans them up by itself the next time it starts.".to_owned()
        }
        Obstacle::NoOllama => {
            "Only Ollama itself can delete its models, and its program is missing on this Mac. Install Ollama, or open it once.".to_owned()
        }
        Obstacle::UnknownToOllama => {
            "The Ollama that is running does not know this model, or means another one by this name. Quit Ollama and try again.".to_owned()
        }
    }
    },
    delete_question: |name, size| format!("Delete {name} ({size})?"),
    changed_since: "Something has changed in the meantime, and nothing is deleted yet. This is how it looks now:",
    why_changed: "Something has changed in the meantime. Try again.",
    into_trash: |number| match number {
        1 => "The file goes to the Trash. You can get it back from there.".to_owned(),
        _ => format!(
            "{} go to the Trash. You can get them back from there.",
            count(Language::English, number, "file", "files")
        ),
    },
    gone_for_good: "This cannot be undone: Ollama deletes at once and without the Trash.",
    load_again: "If the model is from ollama.com, this downloads it again:",
    files_stay: |number, size, names| {
        let files = count(Language::English, number, "file stays", "files stay");
        let need = if names.len() == 1 { "needs" } else { "need" };
        let them = if number == 1 { "it" } else { "them" };
        format!(
            "{files} ({size}) because {} {need} {them}.",
            listed(names, "and")
        )
    },
    entries_go: |keys| {
        let what = if keys.len() == 1 {
            "The entry"
        } else {
            "The entries"
        };
        let go = if keys.len() == 1 {
            "disappears"
        } else {
            "disappear"
        };
        format!("{what} {} {go} from the model list.", listed(keys, "and"))
    },
    commands_stop: |commands| format!("{} will no longer work.", listed(commands, "and")),
    was_tested: |result| format!("Last test: {result}"),
    files_that_go: |number, size| {
        format!(
            "{} ({size})",
            count(Language::English, number, "file", "files")
        )
    },
    move_to_trash: "Move to Trash",
    delete_for_good: "Delete for good",
    deleted: |name| format!("{name} is deleted."),
    in_trash: |size| format!("{size} are in the Trash. The space is free when you empty it."),
    freed: |size| format!("{size} are free now."),
    entries_left: "But the entries are still in the model list.",
    take_back: "Undo",
    show_trash: "Show Trash",
    trash_not_shown: "The Finder could not show the Trash.",
    last_deleted: |name| format!("Last deleted: {name}"),
    came_back: |name| format!("{name} is back."),
    not_deleted: |name| format!("{name} was not deleted."),
    nothing_left: |name| format!("{name} is already gone."),
    nothing_changed: "Everything is as before.",
    why_not_followed: |path| {
        format!(
            "{path} is a symbolic link. LlmManager only deletes what is really in the models folder."
        )
    },
    why_no_trash: "macOS could not move the files to the Trash.",
    why_ollama_not_started: "Ollama could not be started for it.",
    why_ollama_refused: "Ollama has refused.",
    why_ollama_silent: "Ollama has not answered.",
    why_ollama_still_there: "Ollama has agreed, but the model is still there.",
    stuck_in_trash: "These files are still in the Trash. Put them back by hand:",
    not_back: |name| format!("{name} is not back yet."),
    why_not_in_trash: "The files are not completely in the Trash any more. If it was emptied, there is no way back. Nothing was changed.",
    why_place_taken: |path| {
        format!("Something else is at the old place already: {path}. Nothing was changed.")
    },
    why_key_taken: |key| {
        format!("The model list has another entry {key} by now. Nothing was changed.")
    },
    entries_not_back: |name| {
        format!("The files of {name} are back, but not yet the entries in the model list.")
    },
    remove_without_file: |key| {
        format!("Remove {key} from the model list? Its file does not exist any more.")
    },
    entry_removed: |key| format!("{key} is no longer in the model list."),
    entry_stays: |key| format!("{key} was not removed from the model list."),

    menu_about: "About LlmManager",
    menu_settings: "Settings…",
    menu_hide: "Hide LlmManager",
    menu_hide_others: "Hide Others",
    menu_show_all: "Show All",
    menu_quit: "Quit LlmManager",
    menu_edit: "Edit",
    undo: "Undo",
    redo: "Redo",
    cut: "Cut",
    paste: "Paste",
    select_all: "Select All",
    menu_view: "View",
    full_screen: "Toggle Full Screen",
    menu_window: "Window",
    minimize: "Minimize",
    zoom: "Zoom",
    bring_all_to_front: "Bring All to Front",

    open_app: "Open LlmManager",
    stop_and_quit: "Stop the model and quit",
    cancel_start: "Cancel start",
    show_question: "Answer the question…",
    show_message: "Show message…",
    show_full_memory: "Memory almost full…",
    empty_list: "No models in the model list",

    stays_in_menu_bar: "LlmManager stays in the menu bar when you close the window. The icon there shows whether a model is running, and its menu starts and stops models. A click on the icon in the Dock opens the window again.",
    close_window: "Close window",
    quit: "Quit",
    lost_by_quitting: "They will be lost if you quit.",
    discard_and_quit: "Discard and quit",
    dont_quit: "Don’t quit",
    quit_while_loading: |key| {
        format!("{key} is loading right now. What should happen to it when you quit?")
    },
    cancel_and_quit: "Cancel the start and quit",
    quit_when_ready: "Quit as soon as it is running",
    quit_while_running: |key| {
        format!(
            "If you quit LlmManager, {key} keeps running and uses memory. This is only said once. After that, “Stop the model and quit” is in the menu of the icon in the menu bar."
        )
    },
    quit_while_downloading: |name| {
        format!(
            "{name} is downloading. If you quit, the download is paused and can be continued later."
        )
    },
    pause_and_quit: "Pause and quit",
    quits_soon: "LlmManager is about to quit…",
    quits_after_start: |key| format!("LlmManager will quit as soon as {key} is running."),

    does_not_react: "LlmManager is already open, but it is not responding",
    does_not_react_hint: "Wait a moment, then open it again. If that does not help, choose “Force Quit…” in the Apple menu and select LlmManager. A model that is running keeps running.",
};

impl Language {
    pub const ALL: [Self; 2] = [Self::German, Self::English];

    pub fn texts(self) -> &'static Texts {
        match self {
            Self::German => &DE,
            Self::English => &EN,
        }
    }

    /// The language's own name, the same in every interface language.
    pub fn native_name(self) -> &'static str {
        match self {
            Self::German => "Deutsch",
            Self::English => "English",
        }
    }

    /// Code for `settings.toml` and the HTML `lang` attribute.
    pub fn code(self) -> &'static str {
        match self {
            Self::German => "de",
            Self::English => "en",
        }
    }

    /// German for `de`, `de-AT`, `de_DE.UTF-8` and so on, English for everything else.
    pub fn from_tag(tag: &str) -> Self {
        let primary = tag.split(['-', '_', '.']).next().unwrap_or_default();
        if primary.eq_ignore_ascii_case("de") {
            Self::German
        } else {
            Self::English
        }
    }

    /// The first language in the macOS settings.
    ///
    /// Environment variables such as `LANG` are no help: apps started from the Finder have none.
    pub fn system() -> Self {
        std::process::Command::new("/usr/bin/defaults")
            .args(["read", "-g", "AppleLanguages"])
            .output()
            .ok()
            .filter(|output| output.status.success())
            .map(|output| Self::from_apple_languages(&String::from_utf8_lossy(&output.stdout)))
            .unwrap_or(Self::English)
    }

    /// Reads the first entry of a list as `defaults` prints it: `(\n    "de-DE",\n    "en-US"\n)`.
    fn from_apple_languages(list: &str) -> Self {
        let first = list
            .split(['(', ')', ',', '"'])
            .map(str::trim)
            .find(|part| !part.is_empty())
            .unwrap_or_default();
        Self::from_tag(first)
    }

    fn decimal_separator(self) -> char {
        match self {
            Self::German => ',',
            Self::English => '.',
        }
    }

    fn group_separator(self) -> char {
        match self {
            Self::German => '.',
            Self::English => ',',
        }
    }

    /// A whole number with thousands separators: `262.144` or `262,144`.
    pub fn number(self, value: u64) -> String {
        let digits = value.to_string();
        let mut text = String::with_capacity(digits.len() + digits.len() / 3);
        for (index, digit) in digits.chars().enumerate() {
            if index > 0 && (digits.len() - index).is_multiple_of(3) {
                text.push(self.group_separator());
            }
            text.push(digit);
        }
        text
    }

    /// A number with a fixed count of decimal places: `24,5` or `24.5`.
    pub fn decimal(self, value: f64, places: usize) -> String {
        format!("{value:.places$}").replace('.', &self.decimal_separator().to_string())
    }

    /// A size with one decimal place: `17,2 GB` or `17.2 GB`.
    ///
    /// Units are powers of 1000 like in the Finder and on Hugging Face, so 1 GB is 10^9 bytes.
    pub fn size(self, bytes: u64) -> String {
        const UNITS: [(&str, u128); 4] = [
            ("KB", 1_000),
            ("MB", 1_000_000),
            ("GB", 1_000_000_000),
            ("TB", 1_000_000_000_000),
        ];

        if bytes < 1000 {
            let unit = match self {
                Self::German => "Byte",
                Self::English if bytes == 1 => "byte",
                Self::English => "bytes",
            };
            return format!("{bytes} {unit}");
        }
        // Whole tenths instead of floating point: exact, and 999,960,000 bytes become 1.0 GB, not 1000.0 MB.
        let tenths = |factor: u128| (u128::from(bytes) * 10 + factor / 2) / factor;
        let (unit, factor) = UNITS
            .into_iter()
            .find(|&(_, factor)| tenths(factor) < 10_000)
            .unwrap_or(UNITS[UNITS.len() - 1]);
        let tenths = tenths(factor);
        let whole = u64::try_from(tenths / 10).unwrap_or(u64::MAX);
        format!(
            "{}{}{} {unit}",
            self.number(whole),
            self.decimal_separator(),
            tenths % 10
        )
    }

    /// How many parameters a model has, the way people talk about it: `35 Mrd.`, `9,4 Mrd.` or `35B`.
    pub fn parameters(self, number: u64) -> String {
        const UNITS: [(u128, &str, &str); 3] = [
            (1_000_000, "Mio.", "M"),
            (1_000_000_000, "Mrd.", "B"),
            (1_000_000_000_000, "Bio.", "T"),
        ];
        let tenths = |factor: u128| (u128::from(number) * 10 + factor / 2) / factor;
        if tenths(UNITS[0].0) < 10 {
            return self.number(number);
        }
        let (factor, german, english) = UNITS
            .into_iter()
            // 999.6 million are 1 billion, not 1000 million.
            .find(|&(factor, ..)| tenths(factor) < 9995)
            .unwrap_or(UNITS[UNITS.len() - 1]);
        let tenths = tenths(factor);
        // One decimal place only makes a difference for small numbers.
        let digits = if tenths < 100 && !tenths.is_multiple_of(10) {
            format!("{}{}{}", tenths / 10, self.decimal_separator(), tenths % 10)
        } else {
            let whole = (u128::from(number) + factor / 2) / factor;
            self.number(u64::try_from(whole).unwrap_or(u64::MAX))
        };
        match self {
            Self::German => format!("{digits} {german}"),
            Self::English => format!("{digits}{english}"),
        }
    }

    /// `20.04.2026` or `20 Apr 2026`, which nobody can take for another day.
    pub fn date(self, date: Date) -> String {
        const MONTHS: [&str; 12] = [
            "Jan", "Feb", "Mar", "Apr", "May", "Jun", "Jul", "Aug", "Sep", "Oct", "Nov", "Dec",
        ];
        let Date { year, month, day } = date;
        match self {
            Self::German => format!("{day:02}.{month:02}.{year}"),
            Self::English => {
                let name = MONTHS.get(usize::from(month).wrapping_sub(1));
                format!("{day} {} {year}", name.unwrap_or(&"?"))
            }
        }
    }

    /// The size of a context the way models are described: `64K`, `1M`, and `40,000` if it is not
    /// a multiple of 1024.
    pub fn context(self, tokens: u64) -> String {
        const K: u64 = 1024;
        const M: u64 = K * K;
        match tokens {
            0 => self.number(0),
            _ if tokens.is_multiple_of(M) => format!("{}M", self.number(tokens / M)),
            _ if tokens.is_multiple_of(K) => format!("{}K", self.number(tokens / K)),
            _ => self.number(tokens),
        }
    }

    /// An estimated size, never without a word that says so: `etwa 19,4 GB` or `about 19.4 GB`.
    pub fn estimate(self, estimate: Estimate) -> String {
        let texts = self.texts();
        let (word, bytes) = match estimate.kind() {
            EstimateKind::About(bytes) => (texts.about, bytes),
            EstimateKind::AtMost(bytes) => (texts.at_most, bytes),
            EstimateKind::AtLeast(bytes) => (texts.at_least, bytes),
            EstimateKind::Unknown => return texts.unknown.to_owned(),
        };
        // Four digits like in 860.7 MB would look measured, and the parts of a sum are easier to
        // compare in the same unit.
        let size = match bytes {
            50_000_000..1_000_000_000 => {
                // Whole tenths, so that rounding is the same as in `size`.
                let tenths = (bytes + 50_000_000) / 100_000_000;
                format!("{} GB", self.decimal(tenths as f64 / 10.0, 1))
            }
            _ => self.size(bytes),
        };
        format!("{word} {size}")
    }

    /// How long something will take, in minutes: `20 Minuten`, `15 bis 39 Minuten`, and for more than
    /// 90 minutes `1 Std. 20 Min. bis 3 Std. 5 Min.`
    pub fn minutes(self, minutes: RangeInclusive<u64>) -> String {
        let (from, to) = minutes.into_inner();
        let until = match self {
            Self::German => "bis",
            Self::English => "to",
        };
        let long = |minutes| self.duration(Duration::from_secs(minutes * 60));
        let unit = match (self, to) {
            (Self::German, 1) => "Minute",
            (Self::German, _) => "Minuten",
            (Self::English, 1) => "minute",
            (Self::English, _) => "minutes",
        };
        match (from == to, to > 90) {
            (true, false) => format!("{to} {unit}"),
            (false, false) => format!("{from} {until} {to} {unit}"),
            (true, true) => long(to),
            (false, true) => format!("{} {until} {}", long(from), long(to)),
        }
    }

    /// How long something has been going on, without seconds: `12 Min.`, `3 Std. 5 Min.`
    pub fn duration(self, duration: Duration) -> String {
        let minutes = duration.as_secs() / 60;
        let (days, hours) = (minutes / 1440, minutes / 60);
        match (self, days, hours) {
            (Self::German, 0, 0) if minutes == 0 => "weniger als 1 Min.".to_owned(),
            (Self::English, 0, 0) if minutes == 0 => "less than 1 min".to_owned(),
            (Self::German, 0, 0) => format!("{minutes} Min."),
            (Self::English, 0, 0) => format!("{minutes} min"),
            (Self::German, 0, _) => format!("{hours} Std. {} Min.", minutes % 60),
            (Self::English, 0, _) => format!("{hours} h {} min", minutes % 60),
            (Self::German, 1, _) => "1 Tag".to_owned(),
            (Self::English, 1, _) => "1 day".to_owned(),
            (Self::German, ..) => format!("{days} Tagen"),
            (Self::English, ..) => format!("{days} days"),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::Language::{English, German};
    use super::*;

    #[test]
    fn sizes_use_the_decimal_sign_of_the_language() {
        assert_eq!(German.size(17_214_963_808), "17,2 GB");
        assert_eq!(English.size(17_214_963_808), "17.2 GB");
    }

    #[test]
    fn size_units_and_rounding() {
        assert_eq!(English.size(0), "0 bytes");
        assert_eq!(English.size(1), "1 byte");
        assert_eq!(English.size(999), "999 bytes");
        assert_eq!(German.size(999), "999 Byte");
        assert_eq!(English.size(1_000), "1.0 KB");
        assert_eq!(English.size(11_520_000), "11.5 MB");
        assert_eq!(English.size(999_949_999), "999.9 MB");
        assert_eq!(English.size(999_950_000), "1.0 GB");
        assert_eq!(German.size(1_500_000_000_000), "1,5 TB");
        assert_eq!(German.size(u64::MAX), "18.446.744,1 TB");
    }

    #[test]
    fn estimates_are_never_shown_as_exact_sizes() {
        let about = Estimate::about(19_417_889_480);
        assert_eq!(German.estimate(about), "etwa 19,4 GB");
        assert_eq!(English.estimate(about), "about 19.4 GB");
        let at_most = about + Estimate::at_most(1_000_000_000);
        assert_eq!(German.estimate(at_most), "höchstens 20,4 GB");
        assert_eq!(English.estimate(at_most), "at most 20.4 GB");
        let at_least = about + Estimate::UNKNOWN;
        assert_eq!(German.estimate(at_least), "mindestens 19,4 GB");
        assert_eq!(English.estimate(at_least), "at least 19.4 GB");
        assert_eq!(German.estimate(Estimate::about(850_000_000)), "etwa 0,9 GB");
        assert_eq!(German.estimate(Estimate::about(999_999_999)), "etwa 1,0 GB");
        assert_eq!(
            English.estimate(Estimate::about(50_000_000)),
            "about 0.1 GB"
        );
        assert_eq!(
            English.estimate(Estimate::at_most(20_000_000)),
            "at most 20.0 MB"
        );
        assert_eq!(German.estimate(Estimate::UNKNOWN), "unbekannt");
        assert_eq!(English.estimate(Estimate::UNKNOWN), "unknown");
    }

    #[test]
    fn numbers() {
        assert_eq!(English.number(0), "0");
        assert_eq!(English.number(999), "999");
        assert_eq!(English.number(262_144), "262,144");
        assert_eq!(German.number(28_735_222_048), "28.735.222.048");
        assert_eq!(German.decimal(24.55, 1), "24,6");
        assert_eq!(English.decimal(-0.5, 2), "-0.50");
    }

    #[test]
    fn contexts() {
        assert_eq!(English.context(32_768), "32K");
        assert_eq!(English.context(262_144), "256K");
        assert_eq!(English.context(1_048_576), "1M");
        assert_eq!(German.context(40_000), "40.000");
        assert_eq!(German.context(0), "0");
    }

    #[test]
    fn parameters_of_models() {
        let both = |number| (German.parameters(number), English.parameters(number));
        let is = |german: &str, english: &str| (german.to_owned(), english.to_owned());
        assert_eq!(both(34_660_610_688), is("35 Mrd.", "35B"));
        assert_eq!(both(9_409_813_744), is("9,4 Mrd.", "9.4B"));
        assert_eq!(both(3_970_000_000), is("4 Mrd.", "4B"));
        assert_eq!(both(9_960_000_000), is("10 Mrd.", "10B"));
        assert_eq!(both(270_400_000), is("270 Mio.", "270M"));
        assert_eq!(both(999_400_000), is("999 Mio.", "999M"));
        assert_eq!(both(999_500_000), is("1 Mrd.", "1B"));
        assert_eq!(both(1_040_000_000_000), is("1 Bio.", "1T"));
        assert_eq!(both(12_345), is("12.345", "12,345"));
        assert_eq!(both(950_000), is("1 Mio.", "1M"));
        assert_eq!(both(u64::MAX), is("18.446.744 Bio.", "18,446,744T"));
    }

    #[test]
    fn dates() {
        let date = Date {
            year: 2026,
            month: 4,
            day: 5,
        };
        assert_eq!(German.date(date), "05.04.2026");
        assert_eq!(English.date(date), "5 Apr 2026");
        let last = Date { month: 12, ..date };
        assert_eq!(English.date(last), "5 Dec 2026");
    }

    #[test]
    fn counted_words() {
        assert_eq!((DE.models)(1), "1 Modell");
        assert_eq!((DE.models)(1234), "1.234 Modelle");
        assert_eq!((EN.models)(1), "1 model");
        assert_eq!((DE.shown_of)(4, 11), "4 von 11 Modellen");
        assert_eq!((DE.parts_missing)(&[2], 3), "Teil 2 von 3 fehlt");
        assert_eq!(
            (EN.parts_missing)(&[1, 2], 3),
            "Parts 1, 2 of 3 are missing"
        );
        assert_eq!(
            (DE.parts_missing)(&[1, 2, 3, 4, 5], 9),
            "5 von 9 Teilen fehlen"
        );
        assert_eq!(
            (EN.unassigned)(1, "2.0 GB"),
            "1 file belongs to no model (2.0 GB)"
        );
    }

    #[test]
    fn expected_times_are_as_exact_as_they_can_be() {
        assert_eq!(German.minutes(1..=1), "1 Minute");
        assert_eq!(German.minutes(20..=20), "20 Minuten");
        assert_eq!(English.minutes(15..=39), "15 to 39 minutes");
        assert_eq!(German.minutes(50..=170), "50 Min. bis 2 Std. 50 Min.");
        assert_eq!(English.minutes(100..=100), "1 h 40 min");
    }

    #[test]
    fn durations_have_no_seconds() {
        let both = |seconds| {
            let duration = Duration::from_secs(seconds);
            (German.duration(duration), English.duration(duration))
        };
        let is = |german: &str, english: &str| (german.to_owned(), english.to_owned());
        assert_eq!(both(59), is("weniger als 1 Min.", "less than 1 min"));
        assert_eq!(both(60), is("1 Min.", "1 min"));
        assert_eq!(both(59 * 60 + 59), is("59 Min.", "59 min"));
        assert_eq!(both(3 * 3600 + 300), is("3 Std. 5 Min.", "3 h 5 min"));
        assert_eq!(both(86_399), is("23 Std. 59 Min.", "23 h 59 min"));
        assert_eq!(both(86_400), is("1 Tag", "1 day"));
        assert_eq!(both(3 * 86_400), is("3 Tagen", "3 days"));
    }

    #[test]
    fn language_from_system_settings() {
        for tag in ["de", "de-DE", "de_AT.UTF-8", "DE"] {
            assert_eq!(Language::from_tag(tag), German, "{tag}");
        }
        for tag in ["en-US", "fr-FR", "den", ""] {
            assert_eq!(Language::from_tag(tag), English, "{tag}");
        }

        let german_first = "(\n    \"de-DE\",\n    \"en-US\"\n)\n";
        let english_first = "(\n    \"en-DE\",\n    \"de-DE\"\n)\n";
        let unquoted = "(\n    de,\n    en\n)\n";
        assert_eq!(Language::from_apple_languages(german_first), German);
        assert_eq!(Language::from_apple_languages(english_first), English);
        assert_eq!(Language::from_apple_languages(unquoted), German);
        assert_eq!(Language::from_apple_languages(""), English);
    }
}
