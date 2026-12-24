//! The form for the settings of a model, and the two lists that a change has to reach.

use std::fs;
use std::os::unix::fs::PermissionsExt;
use std::path::PathBuf;

use dioxus::prelude::Key;
use llm_core::draft::{Draft, Input};
use llm_core::registry::EditError;
use llm_core::zsh_sync::{self, SyncError, Terminal};

use super::lm_studio::Both;
use super::*;
use crate::models::{ModelsState, Step, error_text};

const HELP: &str = include_str!("../../../../core/tests/fixtures/llama-server-help.txt");

/// The part of the window with the form
fn form(html: &str) -> Option<&str> {
    let (_, form) = html.split_once(r#"<form class="edit""#)?;
    Some(form.split_once("</form>")?.0)
}

/// What stands below a field: errors, warnings and hints
fn below(html: &str, field: &str) -> String {
    let start = format!(r#"<div id="edit-{field}-problems""#);
    let (_, rest) = html.split_once(&start).unwrap_or_default();
    let next = [
        r#"<div class="field""#,
        r#"<div class="answer""#,
        r#"<label class="check""#,
    ];
    let end = next.iter().filter_map(|next| rest.find(next)).min();
    let end = end.unwrap_or(rest.len());
    text_of(&format!("<div{}", &rest[..end]))
}

fn list(home: &TestHome) -> Registry {
    Registry::load(&home.paths).unwrap().unwrap()
}

fn keys(home: &TestHome) -> Vec<String> {
    let entries = list(home).entries.into_iter();
    entries.map(|entry| entry.key).collect()
}

fn zsh(home: &TestHome) -> String {
    fs::read_to_string(home.paths.zsh_list()).unwrap()
}

/// A list as somebody would write it by hand, with the same values
fn written_by_hand(home: &TestHome) -> String {
    let list = format!("# My own list\n{}", zsh(home));
    fs::write(home.paths.zsh_list(), &list).unwrap();
    // The app has never written it.
    fs::remove_file(home.paths.zsh_checksum()).unwrap();
    list
}

fn backups(home: &TestHome) -> Vec<PathBuf> {
    let files = fs::read_dir(&home.paths.scripts).unwrap();
    let files = files.map(|file| file.unwrap().path());
    files
        .filter(|path| path.to_str().unwrap().contains(".bak."))
        .collect()
}

fn is_same(home: &TestHome) -> bool {
    zsh_sync::look(&home.paths).unwrap().state == zsh_sync::State::Same
}

fn open(app: &mut TestApp, model: &str, key: &str) -> String {
    app.change_models(|models| models.edit(model, Some(key), Input::Key))
}

#[test]
fn the_form_in_both_languages() {
    let home = home_with_entries();
    for (language, texts) in LANGUAGES {
        let other = if language == Language::German {
            &EN
        } else {
            &DE
        };
        let mut app = start(&home, language);
        app.change_models(|models| models.select(TIGHT));
        let html = app.click(&(texts.edit_key)("qwen3.8"));
        let form = form(&html).expect("no form");
        let text = text_of(form);
        assert!(text.contains(texts.editing) && !text.contains(other.editing));
        for (name, label, hint) in [
            ("key", texts.key, texts.key_hint),
            ("alias", texts.alias, texts.alias_hint),
            (
                "context",
                texts.context,
                &(texts.context_hint_max)(&language.number(262_144)),
            ),
            ("flags", texts.extra_flags, texts.flags_hint),
            ("description", texts.description, texts.description_hint),
            ("notes", texts.notes, texts.notes_hint),
        ] {
            assert!(form.contains(&format!(r#"<label for="edit-{name}">{label}</label>"#)));
            let ids = format!(r#"aria-describedby="edit-{name}-problems edit-{name}-hints""#);
            assert!(form.contains(&ids), "{name}");
            assert!(form.contains(&format!(r#"id="edit-{name}-hints""#)));
            assert_eq!(below(&html, name), hint);
        }
        for value in ["qwen3.8", "qwen3.8-27b", "65536", "--temp 1.0"] {
            assert!(
                form.contains(&format!(r#"initial_value="{value}""#)),
                "{value}"
            );
        }
        assert!(text.contains(texts.use_as_default) && !text.contains(texts.is_default_hint));
        assert!(text.ends_with(&format!("{} {}", texts.cancel, texts.save)));
        // The form has the place for itself.
        assert!(!html.contains(r#"class="control""#) && !shows(&html, texts.files));
        // Nobody sees an error before typing something.
        assert!(!form.contains(r#"class="wrong""#) && !form.contains(r#"aria-invalid="true""#));

        // The form of another entry never has the fields of the one before.
        let html = open(&mut app, TIGHT, "qwen3.8-mtp");
        assert!(html.contains(r#"initial_value="--top-k 20""#));
        assert!(!html.contains(r#"initial_value="--temp 1.0""#));

        // The default model cannot become a usual one in here.
        let html = open(&mut app, SMALL, "qwen3.5");
        let text = text_of(&html);
        assert!(text.contains(texts.is_default_hint) && !text.contains(texts.use_as_default));
    }
}

#[test]
fn wrong_values_are_explained_and_never_saved() {
    let home = home_with_entries();
    let models_file = || fs::read(home.paths.models_file()).unwrap();
    let before = (models_file(), zsh(&home));
    let home_path = home.path("x").display().to_string();
    for (language, texts) in LANGUAGES {
        let mut app = start(&home, language);
        open(&mut app, TIGHT, "qwen3.8");
        for (field, value, expected) in [
            ("key", "", texts.key_missing.to_owned()),
            ("key", "Qwen 3", texts.key_invalid.to_owned()),
            ("key", "qwen4", (texts.key_taken)("qwen4")),
            ("alias", "a,b", texts.alias_invalid.to_owned()),
            ("context", "many", texts.context_invalid.to_owned()),
            ("context", "3000000000", texts.context_too_large.to_owned()),
            (
                "flags",
                "--host 0.0.0.0",
                (texts.flag_opens_network)("--host"),
            ),
            ("flags", "--port=1", (texts.flag_is_address)("--port")),
            ("flags", "-c 5", (texts.flag_is_context)("-c")),
            ("flags", "-m x", (texts.flag_is_file)("-m")),
            ("flags", "-a x", (texts.flag_is_alias)("-a")),
            ("flags", "--tools all", (texts.flag_runs_tools)("--tools")),
            ("flags", "--lora ~/x", (texts.flag_has_home)(&home_path)),
        ] {
            let html = app.type_into(&format!("edit-{field}"), value);
            let shown = below(&html, field);
            assert!(shown.starts_with(&expected), "{field} {value}: {shown}");
            let id = format!(r#"id="edit-{field}""#);
            let (_, tag) = html.split_once(&id).unwrap();
            let (tag, _) = tag.split_once('>').unwrap();
            assert!(tag.contains(r#"aria-invalid="true""#), "{tag}");
            // Neither the button nor the return key saves it.
            let html = app.click(texts.save);
            assert!(form(&html).is_some());
            let html = app.change_models(|models| {
                let form = models.editing.form.peek();
                assert_eq!(form.as_ref().unwrap().step, Step::Editing);
            });
            assert!(!shows(&html, texts.saving));
            let good = match field {
                "key" => "qwen3.8",
                "alias" => "qwen3.8-27b",
                "context" => "65536",
                _ => "--temp 1.0",
            };
            let html = app.type_into(&format!("edit-{field}"), good);
            assert!(!form(&html).unwrap().contains(r#"class="wrong""#));
        }
    }
    assert_eq!((models_file(), zsh(&home)), before);
}

#[test]
fn the_estimate_follows_what_is_typed() {
    let home = home_with_entries();
    let mut app = start(&home, Language::German);
    open(&mut app, TIGHT, "qwen3.8");
    // The files of the flags are read somewhere else.
    app.wait_for(|html| text_of(html).contains("Knapp etwa 19,2 GB von 21,5 GB"));
    let html = app.type_into("edit-context", "256K");
    assert!(text_of(&html).contains("Zu groß etwa 23,2 GB von 21,5 GB"));
    assert!(!below(&html, "context").contains(DE.hermes_hint));
    let html = app.type_into("edit-context", "512K");
    assert!(below(&html, "context").starts_with(&(DE.context_above_max)("262.144")));
    let html = app.type_into("edit-context", "32.768");
    assert!(html.contains(&format!(r#"class="warning">{}"#, DE.hermes_hint)));
    // Nothing is claimed about a number that is none.
    let html = app.type_into("edit-context", "x");
    assert!(!text_of(form(&html).unwrap()).contains("GB"));

    app.type_into("edit-context", "64K");
    app.type_into("edit-flags", "--cache-type-k q8_0 --cache-type-v q8_0");
    app.wait_for(|html| text_of(html).contains("Knapp etwa 18,6 GB von 21,5 GB"));
}

#[test]
fn flags_that_the_installed_version_does_not_know_can_be_saved() {
    let home = home_with_entries();
    home.write("help.txt", HELP, 0);
    let program = home.paths.llama_server.clone();
    let help = home.path("help.txt");
    fs::create_dir_all(program.parent().unwrap()).unwrap();
    let script = format!(
        "#!/bin/sh\n[ \"$*\" = --help ] && cat '{}'\n",
        help.display()
    );
    fs::write(&program, script).unwrap();
    fs::set_permissions(&program, PermissionsExt::from_mode(0o755)).unwrap();

    let mut app = start(&home, Language::English);
    open(&mut app, TIGHT, "qwen3.8");
    app.type_into("edit-flags", "--temp 1 --brand-new 5 --api-key x");
    let unknown = (EN.flag_unknown)("--brand-new");
    let html = app.wait_for(|html| below(html, "flags").contains(&unknown));
    assert!(below(&html, "flags").contains(&(EN.flag_is_secret)("--api-key")));
    app.click(EN.save);
    app.wait_for(|html| shows(html, EN.saved));
    let flags = list(&home).get("qwen3.8").unwrap().extra_flags.join(" ");
    assert_eq!(flags, "--temp 1 --brand-new 5 --api-key x");
}

#[test]
fn a_saved_change_is_in_both_files() {
    let home = home_with_entries();
    for (language, texts) in LANGUAGES {
        let mut app = start(&home, language);
        open(&mut app, TIGHT, "qwen3.8-mtp");
        let description = format!("Fast $(touch x) `y` ~ \"{}\" 'z'", language.code());
        app.type_into("edit-description", &description);
        app.type_into("edit-notes", "Line 1\n# Line 2");
        app.type_into("edit-flags", "--top-k 20\n--temp 0.7");
        app.type_into("edit-context", "128K");
        app.click(texts.save);
        let html = app.wait_for(|html| shows(html, texts.saved));
        assert!(form(&html).is_none());
        let entry = list(&home).get("qwen3.8-mtp").unwrap().clone();
        assert_eq!(entry.description, description);
        assert_eq!(entry.notes, "Line 1\n# Line 2");
        assert_eq!(entry.extra_flags, ["--top-k", "20", "--temp", "0.7"]);
        assert_eq!(entry.context, 131_072);
        // Compared by their values, read by zsh
        assert!(is_same(&home));
        assert!(zsh(&home).contains("131072"));
        assert!(text_of(&html).contains("--top-k 20 --temp 0.7"));
        assert!(backups(&home).is_empty());

        // Opening and saving without a change does nothing.
        let before = fs::metadata(home.paths.models_file())
            .unwrap()
            .modified()
            .unwrap();
        open(&mut app, TIGHT, "qwen3.8-mtp");
        let html = app.click(texts.save);
        assert!(form(&html).is_none());
        let after = fs::metadata(home.paths.models_file())
            .unwrap()
            .modified()
            .unwrap();
        assert_eq!(before, after);
    }
}

#[test]
fn a_new_entry_starts_with_useful_values() {
    let home = home_with_entries();
    let mut app = start(&home, Language::German);
    app.change_models(|models| models.select(NO_ENTRY));
    let html = app.click(DE.add_entry);
    let html_form = form(&html).unwrap();
    assert!(text_of(html_form).contains(DE.adding));
    for value in ["mistral-7b", "65536", "--cache-ram 1024"] {
        assert!(
            html_form.contains(&format!(r#"initial_value="{value}""#)),
            "{value}"
        );
    }
    app.type_into("edit-description", "Klein");
    app.tick(true);
    app.click(DE.save);
    app.wait_for(|html| shows(html, DE.saved));
    let list = list(&home);
    assert_eq!(list.default_key.as_deref(), Some("mistral-7b"));
    let entry = list.entries.last().unwrap();
    assert_eq!((&*entry.key, &*entry.alias), ("mistral-7b", "mistral-7b"));
    assert_eq!(entry.context, 65_536);
    assert_eq!(entry.extra_flags, ["--cache-ram", "1024"]);
    assert_eq!(entry.description, "Klein");
    assert!(is_same(&home));
    // It can be started at once.
    app.change_server(|mut server| server.seen.set(seen(State::Stopped, "")));
    assert_eq!(parts(&app.html()).controls, "Starten");

    // Without a key in LM Studio, nothing could start this one.
    let html = app.change_models(|models| models.select(MLX));
    assert!(!shows(&html, DE.add_entry) && text_of(&html).contains(DE.no_list_entry));
}

#[test]
fn order_default_and_removing_with_clicks() {
    let home = home_with_entries();
    let mut app = start(&home, Language::English);
    let html = app.change_models(|models| models.select(HUGE));
    assert!(text_of(&html).contains("Place 4 of 4"));
    // At the end already
    app.click(EN.move_down);
    app.click(EN.move_up);
    app.wait_for(|html| text_of(html).contains("Place 3 of 4"));
    assert_eq!(keys(&home), ["qwen3.5", "qwen3.8", "qwen4", "qwen3.8-mtp"]);
    assert!(is_same(&home));

    app.click(EN.make_default);
    app.wait_for(|html| text_of(html).contains(EN.why_default_stays));
    assert_eq!(list(&home).default_key.as_deref(), Some("qwen4"));
    assert!(is_same(&home));
    // The default model stays until another one has taken its place.
    let remove = |key: &str| (EN.remove_key)(key);
    let html = app.click(&remove("qwen4"));
    assert!(!shows(&html, EN.remove_yes));

    app.change_models(|models| models.select(SMALL));
    let question = (EN.remove_question)("qwen3.5");
    let html = app.click(&remove("qwen3.5"));
    assert!(shows(&html, &question));
    let html = app.click(EN.cancel);
    assert!(!shows(&html, &question));
    app.click(&remove("qwen3.5"));
    app.click(EN.remove_yes);
    let html = app.wait_for(|html| shows(html, EN.saved));
    assert_eq!(keys(&home), ["qwen3.8", "qwen4", "qwen3.8-mtp"]);
    assert!(is_same(&home));
    // The model is still there, and can be added again.
    assert!(shows(&html, "Qwen3.5-9B") && shows(&html, EN.add_entry));
    assert!(
        home.path(".lmstudio/models/unsloth/Qwen3.5-9B-GGUF/Qwen3.5-9B-Q4_K_M.gguf")
            .exists()
    );
}

#[test]
fn changes_are_never_lost_without_a_question() {
    let home = home_with_entries();
    for (language, texts) in LANGUAGES {
        let mut app = start(&home, language);
        // Without a change, there is nothing to ask.
        open(&mut app, TIGHT, "qwen3.8");
        let html = app.press("edit-key", Key::Escape);
        assert!(form(&html).is_none() && html.contains(r#"class="details""#));
        // Only then does the button for this entry get the keyboard focus.
        let focus =
            |app: &TestApp| app.in_server(|server| server.models.editing.focus.peek().clone());
        assert_eq!(focus(&app).as_deref(), Some("qwen3.8"));
        open(&mut app, TIGHT, "qwen3.8");
        app.click(texts.close_details);
        assert_eq!(focus(&app), None);

        open(&mut app, TIGHT, "qwen3.8");
        app.type_into("edit-notes", "typed");
        let typed = |app: &mut TestApp| {
            let mut notes = None;
            app.change_models(|models| {
                let form = models.editing.form.peek();
                notes = form.as_ref().map(|form| form.draft.notes.clone());
            });
            notes
        };
        let html = app.press("edit-notes", Key::Escape);
        assert!(shows(&html, texts.unsaved_question));
        let html = app.click(texts.keep_editing);
        assert!(!shows(&html, texts.unsaved_question));
        assert_eq!(typed(&mut app).as_deref(), Some("typed"));

        // Every other way out asks too, and Escape is no yes.
        let html = app.click(texts.close_details);
        assert!(shows(&html, texts.unsaved_question));
        let html = app.press("edit-notes", Key::Escape);
        assert!(!shows(&html, texts.unsaved_question) && form(&html).is_some());
        let html = app.click(texts.cancel);
        assert!(shows(&html, texts.unsaved_question));
        // Another screen and a new scan lose nothing.
        let html = app.change(|mut state| state.screen.set(Screen::Tests));
        assert!(form(&html).is_none());
        app.change(|mut state| state.screen.set(Screen::Models));
        app.change_models(ModelsState::refresh);
        app.settle();
        assert_eq!(typed(&mut app).as_deref(), Some("typed"));
        assert!(app.html().contains(r#"initial_value="typed""#));

        let html = app.change_models(|models| models.select(SMALL));
        assert!(shows(&html, texts.unsaved_question));
        assert!(html.contains(r#"<h2 id="details-title">Qwen3.8-27B</h2>"#));
        let html = app.click(texts.discard);
        assert!(form(&html).is_none());
        assert!(html.contains(r#"<h2 id="details-title">Qwen3.5-9B</h2>"#));
        assert_eq!(list(&home).get("qwen3.8").unwrap().notes, "");

        open(&mut app, SMALL, "qwen3.5");
        app.type_into("edit-notes", "typed");
        app.click(texts.close_details);
        let html = app.click(texts.discard);
        assert!(!html.contains(r#"class="details""#));
        assert_eq!(focus(&app), None);
    }
}

#[test]
fn a_newer_list_is_not_overwritten() {
    let home = home_with_entries();
    let mut app = start(&home, Language::English);
    open(&mut app, TIGHT, "qwen3.8");
    app.type_into("edit-notes", "mine");
    // A second window, or an editor
    let models_file = home.paths.models_file();
    let newer = fs::read_to_string(&models_file).unwrap();
    let newer = newer.replacen("qwen3.8-27b", "other-name", 1);
    fs::write(&models_file, &newer).unwrap();
    app.click(EN.save);
    let html = app.wait_for(|html| text_of(html).contains(EN.why_entry_changed));
    // What was typed is still there.
    assert!(form(&html).is_some() && !shows(&html, EN.saving));
    assert_eq!(fs::read_to_string(&models_file).unwrap(), newer);

    app.click(EN.cancel);
    app.click(EN.discard);
    app.change_models(ModelsState::refresh);
    app.settle();
    // Another entry was changed there: no reason to refuse this one.
    open(&mut app, TIGHT, "qwen3.8");
    app.type_into("edit-notes", "mine");
    let newer = newer.replacen("qwen4-35b-a3b", "newest", 1);
    fs::write(&models_file, &newer).unwrap();
    app.click(EN.save);
    app.wait_for(|html| form(html).is_none());
    let list = list(&home);
    assert_eq!(list.get("qwen3.8").unwrap().notes, "mine");
    assert_eq!(list.get("qwen4").unwrap().alias, "newest");
}

#[test]
fn nothing_is_written_before_the_user_has_agreed() {
    let home = home_with_entries();
    let by_hand = written_by_hand(&home);
    for (language, texts) in LANGUAGES {
        let mut app = start(&home, language);
        let html = app.html();
        assert!(shows(&html, texts.zsh_not_taken_over_same));
        let html = app.click(texts.take_over);
        assert!(shows(&html, texts.replace_question));
        assert!(shows(&html, &(texts.lost_lines)(1)) && html.contains("# My own list"));
        let html = app.click(texts.cancel);
        assert!(!shows(&html, texts.replace_question));
        let html = app.click(texts.later);
        assert!(!shows(&html, texts.zsh_not_taken_over_same));

        // A change only reaches the list of the app, and the app says so.
        open(&mut app, SMALL, "qwen3.5");
        app.type_into("edit-description", language.code());
        app.click(texts.save);
        let html = app.wait_for(|html| shows(html, texts.saved_in_app_only));
        assert!(shows(&html, texts.zsh_not_taken_over));
        let description = &list(&home).get("qwen3.5").unwrap().description.clone();
        assert_eq!(description, language.code());
        let (name, empty) = (texts.description, texts.empty);
        let expected = (texts.value_differs)("qwen3.5", name, language.code(), empty);
        assert!(text_of(&html).contains(&expected), "{}", text_of(&html));
        assert_eq!(zsh(&home), by_hand);

        // The change is taken back for the next language.
        open(&mut app, SMALL, "qwen3.5");
        app.type_into("edit-description", "");
        app.click(texts.save);
        app.wait_for(|html| form(html).is_none());
        // Both are the same again, and about that state the user has said "Later".
        app.wait_for(|html| !shows(html, texts.zsh_not_taken_over));
        assert!(!shows(&app.html(), texts.zsh_not_taken_over_same));
    }
    assert_eq!(zsh(&home), by_hand);
    assert!(backups(&home).is_empty() && !home.paths.zsh_checksum().exists());

    let mut app = start(&home, Language::German);
    app.click(DE.take_over);
    app.click(DE.replace);
    let html = app.wait_for(|html| shows(html, DE.zsh_written));
    let [backup] = &backups(&home)[..] else {
        panic!("not one backup");
    };
    assert_eq!(fs::read_to_string(backup).unwrap(), by_hand);
    assert!(text_of(&html).contains(&(DE.backup_is_at)(&home.paths.short(backup))));
    assert!(is_same(&home) && !zsh(&home).contains("My own list"));
    let html = app.click(DE.close);
    assert!(!shows(&html, DE.zsh_written));
    // From now on, both files change together.
    app.change_models(|models| models.select(HUGE));
    app.click(DE.make_default);
    app.wait_for(|html| shows(html, DE.saved));
    assert!(is_same(&home));
}

#[test]
fn an_edit_outside_is_noticed_and_the_user_decides() {
    let mut mac = Mac::new(Language::English);
    // The file belongs to the app.
    mac.app.change_models(|models| models.select(HUGE));
    mac.app.click(EN.make_default);
    mac.app.wait_for(|html| shows(html, EN.saved));
    let edited = format!("{}LLM_CTX[qwen3.5]=8192\n", zsh(&mac.home));
    fs::write(mac.home.paths.zsh_list(), &edited).unwrap();
    let html = mac.app.wait_for(|html| shows(html, EN.zsh_changed_outside));
    let difference = (EN.value_differs)("qwen3.5", EN.context, "65536", "8192");
    assert!(shows(&html, &difference));
    assert_eq!(zsh(&mac.home), edited);

    // A change of the app in the meantime does not overwrite it either.
    mac.app.change_models(|models| models.select(SMALL));
    mac.app.click(EN.make_default);
    mac.app.wait_for(|html| shows(html, EN.saved_in_app_only));
    assert_eq!(zsh(&mac.home), edited);

    mac.app.click(EN.use_zsh_list);
    let html = mac.app.click(EN.adopt);
    assert!(!shows(&html, EN.adopt_question) || html.contains("disabled"));
    mac.app.wait_for(|html| shows(html, EN.zsh_written));
    let registry = list(&mac.home);
    assert_eq!(registry.get("qwen3.5").unwrap().context, 8192);
    // The file has the older default.
    assert_eq!(registry.default_key.as_deref(), Some("qwen4"));
    assert!(is_same(&mac.home));

    // The other choice
    let edited = format!("{}LLM_CTX[qwen3.5]=4096\n", zsh(&mac.home));
    fs::write(mac.home.paths.zsh_list(), &edited).unwrap();
    mac.app.wait_for(|html| shows(html, EN.zsh_changed_outside));
    mac.app.click(EN.use_app_list);
    mac.app.click(EN.replace);
    mac.app.wait_for(|html| shows(html, EN.zsh_written));
    assert_eq!(list(&mac.home).get("qwen3.5").unwrap().context, 8192);
    assert!(is_same(&mac.home));
    assert_eq!(backups(&mac.home).len(), 2);

    // An edit of the other file appears by itself too.
    let models_file = mac.home.paths.models_file();
    let edited = fs::read_to_string(&models_file).unwrap();
    fs::write(
        &models_file,
        edited.replacen("context = 8192", "context = 16384", 1),
    )
    .unwrap();
    let html = mac.app.wait_for(|html| shows(html, EN.zsh_behind));
    assert!(shows(&html, "16,384"));
    // It was true a moment ago.
    assert!(!shows(&html, EN.zsh_written));
    // Nobody else has written the zsh file, so this needs no question.
    mac.app.click(EN.try_again);
    mac.app.wait_for(|html| shows(html, EN.zsh_written));
    assert!(is_same(&mac.home) && zsh(&mac.home).contains("16384"));
    fs::remove_file(mac.home.paths.zsh_list()).unwrap();
    mac.app.wait_for(|html| shows(html, EN.zsh_missing));
    assert!(mac.fake.world().calls.is_empty());
}

#[test]
fn a_failed_second_step_can_be_tried_again() {
    let home = home_with_entries();
    let mut app = start(&home, Language::English);
    let former = zsh(&home);
    let permissions = |mode| {
        fs::set_permissions(&home.paths.scripts, PermissionsExt::from_mode(mode)).unwrap();
    };
    permissions(0o555);
    open(&mut app, SMALL, "qwen3.5");
    app.type_into("edit-context", "128K");
    app.click(EN.save);
    let html = app.wait_for(|html| text_of(html).contains(EN.saved_not_written));
    permissions(0o755);
    let reason = (EN.why_not_writable)(&home.paths.short(&home.paths.zsh_list()));
    assert!(text_of(&html).contains(&reason), "{}", text_of(&html));
    assert!(form(&html).is_none() && shows(&html, EN.zsh_behind));
    assert_eq!(list(&home).get("qwen3.5").unwrap().context, 131_072);
    assert_eq!(zsh(&home), former);

    app.click(EN.try_again);
    app.wait_for(|html| shows(html, EN.zsh_written));
    assert!(is_same(&home));
}

#[test]
fn a_running_model_can_get_another_name() {
    let mut mac = Mac::new(Language::German);
    mac.start("qwen3.8");
    mac.wait_for_sidebar("Läuft qwen3.8 Stoppen");
    let html = open(&mut mac.app, TIGHT, "qwen3.8");
    assert!(text_of(form(&html).unwrap()).contains(DE.changes_after_restart));
    mac.app.type_into("edit-key", "neu");
    mac.app.type_into("edit-alias", "neu-27b");
    mac.app.type_into("edit-context", "32K");
    mac.app.click(DE.save);
    mac.app.wait_for(|html| shows(html, DE.saved));
    // The server still runs, and the app still knows which model it is.
    let html = mac.wait_for_sidebar("Läuft neu Stoppen");
    assert_eq!(mac.fake.world().starts, 1);
    let controls = parts(&html).controls;
    let expected = format!(
        "Läuft neu Stoppen {} Neu starten Zu qwen3.8-mtp wechseln",
        DE.changes_after_restart
    );
    assert!(controls.starts_with(&expected), "{controls}");
    let selected = fs::read_to_string(mac.home.paths.selected_file()).unwrap();
    assert_eq!(selected, "neu\n");
    // It cannot be removed as long as it runs.
    let html = mac.app.click(&(DE.remove_key)("neu"));
    assert!(!shows(&html, DE.remove_yes) && text_of(&html).contains(DE.why_running_stays));

    let alias = ("neu".to_owned(), "neu-27b".to_owned());
    {
        let mut world = mac.fake.world();
        world.aliases.extend([alias]);
        let file = world.files["qwen3.8"].clone();
        world.files.insert("neu".to_owned(), file);
    }
    mac.app.click(DE.restart);
    let html = mac.app.wait_for(|html| {
        let parts = parts(html);
        parts.sidebar.contains("Läuft neu") && !parts.controls.contains(DE.restart)
    });
    assert!(!parts(&html).controls.contains(DE.changes_after_restart));
    assert_eq!(mac.fake.world().starts, 2);
    assert_eq!(
        mac.fake.world().calls,
        ["kickstart", "kill SIGTERM", "kickstart"]
    );

    // Only the context: the server could not tell, but the app remembers.
    open(&mut mac.app, TIGHT, "neu");
    mac.app.type_into("edit-context", "64K");
    mac.app.click(DE.save);
    mac.app
        .wait_for(|html| parts(html).controls.contains(DE.restart));
    mac.app.click(DE.restart);
    mac.app.wait_for(|html| {
        let parts = parts(html);
        parts.sidebar.contains("Läuft neu") && !parts.controls.contains(DE.restart)
    });
    assert_eq!(mac.fake.world().starts, 3);
    // A new description needs no restart.
    open(&mut mac.app, TIGHT, "neu");
    mac.app.type_into("edit-description", "x");
    mac.app.click(DE.save);
    let html = mac.app.wait_for(|html| shows(html, DE.saved));
    assert!(!parts(&html).controls.contains(DE.restart));
}

#[test]
fn a_restart_is_only_offered_if_it_would_work() {
    let mut mac = Mac::new(Language::English);
    written_by_hand(&mac.home);
    mac.app
        .wait_for(|html| shows(html, EN.zsh_not_taken_over_same));
    mac.start("qwen3.5");
    mac.wait_for_sidebar("Running qwen3.5");
    open(&mut mac.app, SMALL, "qwen3.5");
    mac.app.type_into("edit-key", "other");
    mac.app.type_into("edit-context", "32K");
    mac.app.click(EN.save);
    mac.app.wait_for(|html| shows(html, EN.saved_in_app_only));
    // The terminal commands still use the former key.
    let selected = fs::read_to_string(mac.home.paths.selected_file()).unwrap();
    assert_eq!(selected, "qwen3.5\n");
    let html = mac.app.html();
    let controls = parts(&html).controls;
    assert!(controls.contains(EN.changes_after_restart), "{controls}");
    assert!(!controls.contains(EN.restart), "{controls}");

    mac.app.click(EN.use_app_list);
    mac.app.click(EN.replace);
    mac.app.wait_for(|html| shows(html, EN.zsh_written));
    let html = mac
        .app
        .wait_for(|html| parts(html).controls.contains(EN.restart));
    assert!(parts(&html).sidebar.contains("Running other"));
    let selected = fs::read_to_string(mac.home.paths.selected_file()).unwrap();
    assert_eq!(selected, "other\n");
}

#[test]
fn settings_of_an_mlx_model() {
    let mut both = Both::new(Language::English);
    both.wait_for_sidebar("Stopped");
    let zsh_before = zsh(&both.home);
    both.app.change_models(|models| models.select(MLX));
    let html = both.app.click(EN.add_entry);
    let fields = form(&html).unwrap();
    assert!(!fields.contains("edit-flags") && fields.contains("edit-alias"));
    assert!(!text_of(fields).contains(EN.hermes_hint));
    let html = both.app.type_into("edit-alias", "gemma");
    let hint = (EN.alias_in_lm_studio)("llm-manager/gemma");
    assert!(below(&html, "alias").contains(&hint));
    // Not one of the usual sizes
    both.app.type_into("edit-context", "40000");
    both.app.click(EN.save);
    let html = both.app.wait_for(|html| shows(html, EN.saved));
    assert!(html.contains(r#"value="40000" checked=true"#), "{html}");
    // The terminal commands cannot start it, so their list stays as it is.
    assert_eq!(zsh(&both.home), zsh_before);

    // The next start uses the number, and does not replace it by a usual one.
    both.app.change_models(|models| models.select(SMALL));
    both.app.change_models(|models| models.select(MLX));
    both.app.click(EN.start);
    both.wait_for_sidebar("Running gemma-4-26b in LM Studio");
    assert_eq!(list(&both.home).entries.last().unwrap().context, 40_000);
    let html = both.app.click(&(EN.remove_key)("gemma-4-26b"));
    assert!(!shows(&html, EN.remove_yes));

    // With another name, the app still knows what it has loaded.
    open(&mut both.app, MLX, "gemma-4-26b");
    both.app.type_into("edit-key", "g4");
    both.app.type_into("edit-alias", "g4");
    both.app.click(EN.save);
    both.app.wait_for(|html| shows(html, EN.saved));
    let html = both.wait_for_sidebar("Running g4 in LM Studio Stop");
    let restart = (EN.restart_with_context)("40,000");
    assert!(
        parts(&html).controls.contains(&restart),
        "{}",
        parts(&html).controls
    );
}

#[test]
fn every_message_has_a_text_in_both_languages() {
    let home = home_with_entries();
    let path = home.paths.zsh_list();
    let errors = [
        SyncError::List("x".into()),
        SyncError::ChangedMeanwhile,
        SyncError::Busy,
        SyncError::Runs("x".into()),
        SyncError::SymbolicLink(path.clone()),
        SyncError::Write {
            path: path.clone(),
            message: "x".into(),
        },
        SyncError::Check("x".into()),
        SyncError::Unreadable("x".into()),
        SyncError::Selected {
            path,
            message: "x".into(),
        },
        SyncError::OnlyApp(Box::new(SyncError::Busy)),
    ];
    for error in errors {
        let mut app = start(&home, Language::German);
        app.change_models(|models| models.select(SMALL));
        let mut show = |error: SyncError| {
            let html = app.change_models(|mut models| {
                models.editing.report.set(Some(Ok(Terminal::Failed(error))));
            });
            text_of(&html)
        };
        assert!(show(error.clone()).contains(DE.saved_not_written));
        let german = error_text(&error, &DE, &home.paths);
        let english = error_text(&error, &EN, &home.paths);
        assert_ne!(german, english);
        for text in [german, english] {
            assert!(text.ends_with('.') && text.len() > 30, "{text}");
        }
    }
}

/// A home folder whose texts are as long as those of real entries
fn home_with_long_texts() -> TestHome {
    let home = home_with_entries();
    let mut registry = list(&home);
    let entry = registry.entries.iter_mut().find(|e| e.key == "qwen3.8-mtp");
    let entry = entry.unwrap();
    let flags = "--temp 1.0 --top-p 0.95 --top-k 20 --min-p 0.0 --cache-ram 1024 \
                 --spec-type draft-mtp --cache-type-k q8_0 --cache-type-v q8_0";
    entry.extra_flags = flags.split(' ').map(str::to_owned).collect();
    entry.description = "Qwen3.8 27B Q4_K_XL + MTP, 32K ctx, ~19 GB RAM".to_owned();
    entry.notes = "MTP: --spec-type draft-mtp, kein --spec-draft-n-max".to_owned();
    fs::remove_file(home.paths.models_file()).unwrap();
    registry.save(&home.paths).unwrap();
    let look = zsh_sync::look(&home.paths).unwrap();
    zsh_sync::write(&home.paths, &look).unwrap();
    home
}

/// Pages for people to look at, see the function with the same name for llama-server.
pub fn preview(language: Language, write: impl Fn(&str, &str)) {
    let texts = language.texts();
    let opened = |html: &str| html.replace("<details", "<details open");
    let fresh = |home: &TestHome| {
        let mut app = start(home, language);
        show_stopped(&mut app);
        app
    };

    let home = home_with_long_texts();
    let mut app = fresh(&home);
    let html = app.change_models(|models| models.select(TIGHT));
    write("60-entries", &html);
    app.click(&(texts.remove_key)("qwen3.8-mtp"));
    write("61-remove-question", &opened(&app.html()));

    // A field shows the text that it had when it appeared, so the form is opened with it.
    let mut with = |model: &str, key: Option<&str>, change: &dyn Fn(&mut Draft)| {
        app.change_models(|mut models| models.editing.form.set(None));
        app.change_models(|models| {
            models.edit(model, key, Input::Key);
            let mut form = models.editing.form;
            change(&mut form.write().as_mut().unwrap().draft);
        });
        app.wait_for(|html| form(html).is_some_and(|form| text_of(form).contains(" GB ")))
    };
    let mtp = Some("qwen3.8-mtp");
    write("62-form", &with(TIGHT, mtp, &|_| {}));
    write("63-form-new", &with(NO_ENTRY, None, &|_| {}));
    let html = with(TIGHT, mtp, &|draft| {
        draft.context = "128K".into();
        draft.flags = "--temp 1 --brand-new 5 -ngl 50 --log-disable --api-key x stray".into();
    });
    write("64-form-warnings", &html);
    let html = with(TIGHT, mtp, &|draft| {
        draft.key = "Qwen 3.8".into();
        draft.alias = String::new();
        draft.context = "32K".into();
        draft.flags = "--host 0.0.0.0 -c 8192 --tools all --mmproj ~/mmproj.gguf".into();
    });
    write("65-form-errors", &html);
    app.click(texts.cancel);
    write("66-form-unsaved", &app.html());
    let html = app.change_models(|mut models| {
        let mut form = models.editing.form.write();
        let form = form.as_mut().unwrap();
        form.step = Step::Editing;
        form.error = Some(SyncError::Edit(EditError::ChangedMeanwhile));
    });
    write("67-form-not-saved", &html);
    let mlx_home = home_with_long_texts();
    mlx_home.lms_key(
        "google/gemma-4-26b",
        "community/gemma-4-26B-A4B-it-QAT-MLX-4bit",
    );
    let mut app = fresh(&mlx_home);
    app.change_models(|models| models.edit(MLX, None, Input::Key));
    let html = app.wait_for(|html| form(html).is_some_and(|form| text_of(form).contains(" GB ")));
    write("68-form-mlx", &html);

    // Both lists
    let home = home_with_long_texts();
    written_by_hand(&home);
    let mut app = fresh(&home);
    write("70-not-taken-over", &app.html());
    app.click(texts.take_over);
    write("71-take-over-question", &opened(&app.html()));
    app.click(texts.cancel);
    app.change_models(|models| models.edit(TIGHT, mtp, Input::Description));
    app.type_into(
        "edit-description",
        "Qwen3.8 27B Q4_K_XL + MTP, 64K ctx, ~19 GB RAM",
    );
    app.type_into("edit-context", "128K");
    app.type_into("edit-flags", "--temp 0.7 --top-k 20 --cache-ram 1024");
    app.click(texts.save);
    app.wait_for(|html| shows(html, texts.saved_in_app_only));
    write("72-saved-in-app-only", &app.html());
    write("73-differences", &opened(&app.html()));
    app.click(texts.use_app_list);
    app.click(texts.replace);
    app.wait_for(|html| shows(html, texts.zsh_written));
    write("74-taken-over", &app.html());

    app.click(texts.close);
    let list = format!("{}LLM_CTX[qwen3.5]=8192\n", zsh(&home));
    let list = list.replace("qwen4", "qwen4-new");
    fs::write(home.paths.zsh_list(), list).unwrap();
    app.change_models(ModelsState::refresh);
    app.wait_for(|html| shows(html, texts.zsh_changed_outside));
    write("75-changed-outside", &app.html());
    app.click(texts.use_zsh_list);
    write("76-adopt-question", &opened(&app.html()));
    fs::write(home.paths.zsh_list(), "LLM_ORDER=(").unwrap();
    app.change_models(ModelsState::refresh);
    app.wait_for(|html| shows(html, texts.zsh_unreadable));
    write("77-unreadable", &app.html());
    fs::remove_file(home.paths.zsh_list()).unwrap();
    app.change_models(ModelsState::refresh);
    app.wait_for(|html| shows(html, texts.zsh_missing));
    write("78-missing", &app.html());

    // The running model has other settings now.
    let home = home_with_long_texts();
    let mut app = fresh(&home);
    app.change_models(|models| models.select(TIGHT));
    let html = app.change_server(|mut server| {
        server.seen.set(seen(ready("qwen3.8-27b"), "qwen3.8"));
        let changed = "qwen3.8".to_owned();
        server.outdated.set(Some((4_000_001, changed)));
    });
    write("79-restart", &html);
    fs::set_permissions(&home.paths.scripts, PermissionsExt::from_mode(0o555)).unwrap();
    app.click(&(texts.edit_key)("qwen3.8"));
    app.type_into("edit-context", "128K");
    app.click(texts.save);
    app.wait_for(|html| text_of(html).contains(texts.saved_not_written));
    fs::set_permissions(&home.paths.scripts, PermissionsExt::from_mode(0o755)).unwrap();
    write("80-behind", &app.html());
}
