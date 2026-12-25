//! Renders the screen without a window. Every folder is temporary, except in the preview.

use std::fs;
use std::os::unix::fs::PermissionsExt;
use std::path::PathBuf;

use dioxus::html::{SerializedFormData, SerializedKeyboardData};
use dioxus::prelude::{Code, Key, Location, Modifiers, ReadableExt, WritableExt};
use llm_core::i18n::{DE, EN, Language};
use llm_core::memory::{MemoryLimit, Verdict};
use llm_core::model::Source;
use llm_core::overview::{Filter, Overview, Sort};
use llm_core::paths::Paths;
use llm_core::scan::scan;

use super::ModelsState;
use crate::testing::{TestApp, TestHome, read, shows, text_of, with_values};

const GB: u64 = 1_000_000_000;
const QWEN: &str = "lmstudio:unsloth/Qwen-GGUF/Qwen-Q4_K_M.gguf";
const GEMMA: &str = "lmstudio:community/gemma-4-26B-A4B-it-QAT-MLX-4bit";

/// Independent of the Mac that runs the test.
fn overview(paths: &Paths) -> Overview {
    Overview {
        scan: scan(paths),
        limit: Ok(MemoryLimit::new(20_480, 24 << 30)),
        free_bytes: Ok(312 * GB),
    }
}

/// Starts the app, waits for the scan and replaces limit and free space with fixed values.
fn start(home: &TestHome, language: Language) -> TestApp {
    let mut app = TestApp::start(&home.paths, language);
    app.settle();
    let overview = overview(&home.paths);
    app.change_models(|mut models| models.overview.set(Some(overview)));
    app
}

fn two_models() -> TestHome {
    let home = TestHome::new();
    home.gguf("unsloth/Qwen-GGUF/Qwen-Q4_K_M.gguf", 17 * GB, &[])
        .mlx("community/gemma-4-26B-A4B-it-QAT-MLX-4bit", 6 * GB);
    home
}

/// Every kind of model that cannot be used.
fn broken_models() -> TestHome {
    let home = two_models();
    home.gguf("a/Split-GGUF/Split-Q4_0-00002-of-00003.gguf", 5 * GB, &[])
        .gguf(
            "a/Loading-GGUF/downloading_Loading-Q8_0.gguf.part",
            3 * GB,
            &[],
        )
        .write(".lmstudio/models/a/Bad-GGUF/Bad-Q8_0.gguf", "no header", 0)
        .write(
            ".lmstudio/models/a/Qwen-27B-MLX-4bit/model.safetensors",
            "",
            16 * GB,
        );
    home
}

fn entry(home: &TestHome, key: &str, flags: &str) -> String {
    let file = home.path(".lmstudio/models/unsloth/Qwen-GGUF/Qwen-Q4_K_M.gguf");
    format!(
        "[[models]]\nkey = \"{key}\"\nrunner = \"llama_cpp\"\nfile = \"{}\"\nalias = \"qwen\"\n\
         context = 65536\nextra_flags = [{flags}]\nnotes = \"Note of {key}\"\n",
        file.display()
    )
}

#[test]
fn all_models_with_totals_and_verdicts() {
    let home = two_models();
    let html = start(&home, Language::German).html();
    let text = text_of(&html);
    // 6 GB and the bytes of the two small files round to 6.0 GB.
    assert!(
        text.contains("2 Modelle · 23,0 GB belegt · 312,0 GB frei"),
        "{text}"
    );
    assert!(text.contains("Einschätzung für 64K Kontext und 21,5 GB Speicherlimit"));
    assert!(
        text.contains("Qwen LM Studio · GGUF Q4_K_M Knapp 17,0 GB"),
        "{text}"
    );
    assert!(text.contains("gemma-4-26B-A4B-it-QAT-MLX-4bit LM Studio · MLX 4bit Passt 6,0 GB"));
    assert!(!text.contains(DE.unusable));
    // What VoiceOver reads for a row
    assert!(html.contains(r#"aria-label="Qwen, LM Studio, GGUF, Q4_K_M, Knapp, 17,0 GB""#));
}

#[test]
fn searching_empty_and_unreadable() {
    let home = TestHome::new();
    let mut app = TestApp::start(&home.paths, Language::English);
    assert!(shows(&app.html(), EN.searching));
    let html = app.settle();
    assert!(shows(&html, EN.no_models) && !shows(&html, EN.searching));
    assert!(shows(&html, "~/.lmstudio/models") && shows(&html, "~/.ollama/models"));
    assert!(!html.contains("<select"));

    fs::create_dir_all(&home.paths.lmstudio_models).unwrap();
    let permissions = |mode| {
        fs::set_permissions(&home.paths.lmstudio_models, PermissionsExt::from_mode(mode)).unwrap();
    };
    permissions(0o000);
    app.change_models(ModelsState::refresh);
    let html = app.settle();
    permissions(0o755);
    assert!(shows(&html, EN.scan_failed) && !shows(&html, EN.no_models));
    assert!(text_of(&html).contains("~/.lmstudio/models: Permission denied"));
}

#[test]
fn broken_models_have_their_own_section_and_details() {
    let home = broken_models();
    let expected = [
        (
            "lmstudio:a/Split-GGUF/Split-Q4_0-00001-of-00003.gguf",
            "Teile 1, 3 von 3 fehlen",
            "Parts 1, 3 of 3 are missing",
        ),
        (
            "lmstudio:a/Loading-GGUF/Loading-Q8_0.gguf",
            DE.download_unfinished,
            EN.download_unfinished,
        ),
        (
            "lmstudio:a/Bad-GGUF/Bad-Q8_0.gguf",
            DE.unreadable,
            EN.unreadable,
        ),
        (
            "lmstudio:a/Qwen-27B-MLX-4bit",
            "config.json fehlt",
            "config.json is missing",
        ),
    ];
    for (language, texts) in [(Language::German, &DE), (Language::English, &EN)] {
        let mut app = start(&home, language);
        let text = text_of(&app.html());
        let (ready, unusable) = text.split_once(texts.unusable).unwrap();
        assert!(ready.contains("Qwen LM Studio"));
        // The space they use together
        assert!(unusable.trim_start().starts_with(&language.size(24 * GB)));

        for (id, german, english) in expected {
            let reason = match language {
                Language::German => german,
                Language::English => english,
            };
            assert!(unusable.contains(reason), "{reason:?} is not in {unusable}");
            let html = app.change_models(|models| models.select(id));
            assert!(html.contains(r#"class="details""#), "no details for {id}");
            let (_, details) = html.split_once(r#"class="details""#).unwrap();
            assert!(text_of(details).contains(reason));
            assert!(shows(details, texts.why_not_ready) && shows(details, texts.files));
            // Nothing that looks like a verdict or a calculation
            assert!(!details.contains(r#"class="verdict"#) && !shows(details, texts.weights));
        }
    }
    let mut app = start(&home, Language::English);
    let html = app.change_models(|models| models.select("lmstudio:a/Bad-GGUF/Bad-Q8_0.gguf"));
    assert!(shows(&html, "Bad-Q8_0.gguf"));
    assert!(
        text_of(&html).contains("Bad-Q8_0.gguf: not a GGUF file"),
        "{html}"
    );
}

#[test]
fn a_new_context_changes_the_calculation_at_once() {
    let home = two_models();
    let mut app = start(&home, Language::German);
    // 10 layers with 2 * 2 * 256 numbers of 2 bytes: 20,480 bytes for each token
    let mut calculate = |context| {
        let html = app.change_models(|models| {
            models.select(QWEN);
            models.change_selection(|selection| selection.context = context);
        });
        let (_, details) = html.split_once(r#"class="details""#).unwrap();
        text_of(details)
    };

    let usual = calculate(65_536);
    assert!(usual.contains("Knapp etwa 19,2 GB von 21,5 GB"), "{usual}");
    assert!(usual.contains("Gewichte etwa 17,0 GB Kontext-Cache etwa 1,3 GB"));
    assert!(usual.contains("Arbeitsbereich etwa 0,9 GB Bedarf etwa 19,2 GB"));
    assert!(usual.contains("Limit der GPU 21,5 GB"));
    assert!(usual.contains(DE.hermes_hint));

    let small = calculate(32_768);
    assert!(small.contains("Kontext-Cache etwa 0,7 GB"), "{small}");
    assert!(small.contains("Bedarf etwa 18,5 GB"));
    assert!(small.contains(DE.too_small_for_hermes) && !small.contains(DE.hermes_hint));

    let large = calculate(131_072);
    assert!(large.contains("Kontext-Cache etwa 2,7 GB"), "{large}");
    assert!(large.contains("Bedarf etwa 20,5 GB"));

    let largest = calculate(262_144);
    assert!(
        largest.contains("Zu groß etwa 23,2 GB von 21,5 GB"),
        "{largest}"
    );
    // Choosing the same model again is no reason to start over.
    let html = app.change_models(|models| models.select(QWEN));
    assert!(text_of(&html).contains("Zu groß etwa 23,2 GB"));
}

#[test]
fn several_entries_for_one_model() {
    let home = two_models();
    let list = [
        "version = 1\ndefault = \"plain\"\n",
        &entry(
            &home,
            "small",
            r#""--cache-type-k", "q8_0", "--cache-type-v", "q8_0""#,
        ),
        &entry(&home, "plain", ""),
        &entry(&home, "draft", r#""-md", "/no/such/draft.gguf""#),
    ];
    home.model_list(&list.concat());
    let mut app = start(&home, Language::English);
    let html = app.change_models(|models| models.select(QWEN));
    let text = text_of(&html);
    // The default model counts, not the first entry.
    assert!(text.contains("Tight about 19.2 GB of 21.5 GB"), "{text}");
    for (key, verdict) in [
        ("small", "Tight about 18.6 GB"),
        ("plain Default", "Tight about 19.2 GB"),
        ("draft", "Unknown at least"),
    ] {
        assert!(text.contains(&format!("{key} {verdict}")), "{key}: {text}");
    }
    assert!(shows(&html, "Note of small") && shows(&html, "Note of draft"));
    let flags = "--cache-type-k q8_0 --cache-type-v q8_0";
    assert!(text.contains(flags), "{text}");
    // Each flag stays on one line.
    assert!(html.contains(r#"<span class="flag">--cache-type-k</span>"#));

    let mut choose = |key: &str| {
        let key = Some(key.to_owned());
        let html = app.change_models(|models| {
            models.change_selection(|selection| selection.key = key);
        });
        text_of(&html)
    };
    assert!(choose("small").contains("Tight about 18.6 GB of 21.5 GB"));
    let draft = choose("draft");
    let reason = "The extra flags name a file that does not exist: /no/such/draft.gguf";
    assert!(draft.contains(reason), "{draft}");
}

#[test]
fn a_damaged_model_list_does_not_hide_the_models() {
    for (content, german, english) in [
        (
            "version = 1\nmodels = 5\n",
            DE.list_damaged,
            EN.list_damaged,
        ),
        ("version = 99\n", DE.list_newer, EN.list_newer),
    ] {
        let home = two_models();
        home.model_list(content);
        for (language, reason) in [(Language::German, german), (Language::English, english)] {
            let html = start(&home, language).html();
            let text = text_of(&html);
            assert!(text.contains(reason), "{text}");
            assert!(text.contains(language.texts().list_problem_effect));
            let (_, technical) = html.split_once(r#"class="technical""#).unwrap();
            assert!(text_of(technical).contains("/models.toml "));
            assert!(shows(&html, "Qwen"));
        }
        assert_eq!(read(&home.paths.models_file()), content.as_bytes());
    }
}

#[test]
fn the_first_start_imports_the_list_and_the_second_leaves_it_alone() {
    let home = two_models();
    let list = include_str!("../../../core/tests/fixtures/llm-models.zsh");
    home.write(".local/bin/llm-models.zsh", list, 0);
    let mut app = TestApp::start(&home.paths, Language::German);
    let html = app.settle();
    let text = text_of(&html);
    assert!(
        text.contains("Die Modellliste ist angelegt: 5 Einträge"),
        "{text}"
    );
    // None of the files is in this home folder.
    assert!(text.contains("Einträge in der Modellliste ohne Datei: qwen3.5, qwen3.6, qwen4"));
    let created = read(&home.paths.models_file());

    // The message stays until it is closed, also after a refresh.
    app.change_models(ModelsState::refresh);
    let html = app.settle();
    assert!(text_of(&html).contains("Die Modellliste ist angelegt"));
    let mut second = TestApp::start(&home.paths, Language::German);
    let html = second.settle();
    assert!(!text_of(&html).contains("Die Modellliste ist angelegt"));
    assert_eq!(read(&home.paths.models_file()), created);
}

#[test]
fn a_refresh_keeps_the_list_and_the_selection() {
    let home = two_models();
    let mut app = start(&home, Language::German);
    app.change_models(|models| {
        models.select(QWEN);
        models.change_selection(|selection| selection.context = 32_768);
    });
    let html = app.change_models(ModelsState::refresh);
    assert!(shows(&html, DE.refreshing) && shows(&html, "Qwen"));
    let html = app.settle();
    assert!(shows(&html, DE.refresh) && !shows(&html, DE.refreshing));
    assert!(
        shows(&html, DE.too_small_for_hermes),
        "context or selection lost"
    );

    // An older scan that ends late must not bring back old results.
    let old = overview(&TestHome::new().paths);
    let html = app.change_models(|models| {
        let newest = *models.newest.peek();
        models.show_overview(newest - 1, Ok(old));
    });
    assert!(shows(&html, "Qwen"));

    fs::remove_dir_all(home.path(".lmstudio/models/unsloth")).unwrap();
    app.change_models(ModelsState::refresh);
    let html = app.settle();
    assert!(!shows(&html, "Qwen") && !html.contains(r#"class="details""#));
}

#[test]
fn filters_and_the_way_back() {
    let home = broken_models();
    let mut app = start(&home, Language::German);
    let mut filter = |filter: Filter| {
        let html = app.change_models(|mut models| models.filter.set(filter));
        text_of(&html)
    };
    let text = filter(Filter {
        search: "qwen gguf".to_owned(),
        ..Filter::default()
    });
    assert!(text.contains("1 von 6 Modellen"), "{text}");
    assert!(!text.contains(DE.unusable) && !text.contains("gemma"));
    let text = filter(Filter {
        verdict: Some(Verdict::Unknown),
        ..Filter::default()
    });
    assert!(text.contains("4 von 6 Modellen") && text.contains(DE.unusable));
    let text = filter(Filter {
        source: Some(Source::Ollama),
        ..Filter::default()
    });
    assert!(text.contains(DE.no_match) && text.contains(DE.reset_filters));
    let text = filter(Filter::default());
    assert!(text.contains("gemma") && !text.contains(" von 6 "));

    let html = app.change_models(|mut models| models.sort.set(Sort::Size));
    let position = |name: &str| html.find(&format!(">{name}<")).unwrap();
    assert!(position("Qwen") < position("gemma-4-26B-A4B-it-QAT-MLX-4bit"));
}

#[test]
fn details_of_an_mlx_model() {
    let home = two_models();
    let mut app = start(&home, Language::English);
    let html = app.change_models(|models| models.select(GEMMA));
    let text = text_of(&html);
    // 10 layers with 2 * 4 * 256 numbers of 2 bytes, 65,536 times
    assert!(text.contains("Context cache at most 2.7 GB"), "{text}");
    assert!(text.contains("Fits at most 9.2 GB of 21.5 GB"));
    assert!(text.contains(EN.no_list_entry));
    assert!(text.contains("Maximum context 262,144"));
    assert!(text.contains("model.safetensors 6.0 GB"));
    assert!(text.contains("2 small files"));
    assert!(shows(
        &html,
        "~/.lmstudio/models/community/gemma-4-26B-A4B-it-QAT-MLX-4bit"
    ));
}

#[test]
fn arrow_keys_select_and_escape_closes() {
    let home = two_models();
    let mut app = start(&home, Language::English);
    let press = |app: &mut TestApp, key: Key, modifiers| {
        let key = SerializedKeyboardData::new(
            key,
            Code::Unidentified,
            Location::Standard,
            false,
            modifiers,
            false,
        );
        // The first element that listens to keys is the list.
        app.send("keydown", 0, key)
    };
    let selected = |html: &str| -> Option<String> {
        let (_, row) = html.split_once(r#"aria-selected="true" aria-label=""#)?;
        Some(row.split_once(',')?.0.to_owned())
    };
    let none = Modifiers::empty();

    assert_eq!(selected(&app.html()), None);
    let html = press(&mut app, Key::ArrowDown, none);
    assert_eq!(selected(&html).unwrap(), "gemma-4-26B-A4B-it-QAT-MLX-4bit");
    assert!(html.contains(r#"aria-activedescendant="model-0""#));
    let html = press(&mut app, Key::ArrowDown, none);
    assert_eq!(selected(&html).unwrap(), "Qwen");
    assert!(html.contains(r#"class="details""#));
    // Shortcuts such as Command and an arrow key do not belong to the list.
    let html = press(&mut app, Key::ArrowUp, Modifiers::META);
    assert_eq!(selected(&html).unwrap(), "Qwen");

    let html = press(&mut app, Key::Escape, none);
    assert!(selected(&html).is_none() && !html.contains(r#"class="details""#));
    let html = press(&mut app, Key::ArrowDown, none);
    assert_eq!(selected(&html).unwrap(), "Qwen");
}

#[test]
fn menus_and_the_search_field_change_the_list() {
    let home = broken_models();
    let mut app = start(&home, Language::English);
    let value = |value: &str| SerializedFormData::new(value.to_owned(), Vec::new());

    let html = app.send("input", 0, value("gemma"));
    assert!(text_of(&html).contains("1 of 6 models"));
    app.send("input", 0, value(""));
    // The menus in their order: source, verdict, sort order
    let html = app.send("change", 0, value("1"));
    assert!(shows(&html, EN.no_match));
    app.send("change", 0, value(""));
    let html = app.send("change", 1, value("0"));
    assert!(text_of(&html).contains("1 of 6 models"));
    app.send("change", 1, value(""));
    let html = app.send("change", 2, value("1"));
    let position = |name: &str| html.find(&format!(">{name}<")).unwrap();
    assert!(position("Qwen") < position("gemma-4-26B-A4B-it-QAT-MLX-4bit"));
}

/// Writes the screen as HTML files to look at in a browser, with the real models of this Mac:
/// `LLM_MANAGER_PREVIEW=<folder> cargo test -p llm-manager preview -- --ignored`
///
/// Only reads the model folders and copies the zsh list. Everything else goes to a temporary
/// folder.
#[test]
#[ignore = "writes files for people to look at"]
fn preview() {
    let folder = PathBuf::from(std::env::var_os("LLM_MANAGER_PREVIEW").unwrap());
    fs::create_dir_all(&folder).unwrap();
    let own_files = tempfile::tempdir().unwrap();
    let real = Paths::real().unwrap();
    let list = real.zsh_list();
    let real = Paths {
        app_support: own_files.path().join("app"),
        llm_serve: own_files.path().join("llm-serve"),
        launch_agents: own_files.path().join("LaunchAgents"),
        scripts: own_files.path().join("bin"),
        ..real
    };
    fs::create_dir_all(&real.scripts).unwrap();
    fs::copy(list, real.zsh_list()).unwrap();

    for language in Language::ALL {
        let write = |name: &str, html: &str| {
            let html = with_values(html);
            for (mode, media) in [("light", "not all"), ("dark", "all")] {
                let css = crate::CSS
                    .replace("(prefers-color-scheme: dark)", media)
                    .replace("color-scheme: light dark", &format!("color-scheme: {mode}"));
                let code = language.code();
                let page = format!(
                    "<!DOCTYPE html>\n<html><head><meta charset=\"utf-8\"><title>{name}</title>\
                     <style>{css}</style></head><body><div id=\"main\">{html}</div></body></html>"
                );
                fs::write(folder.join(format!("{name}-{code}-{mode}.html")), page).unwrap();
            }
        };

        let mut app = TestApp::start(&real, language);
        write("01-searching", &app.html());
        app.settle();
        crate::server::tests::show_stopped(&mut app);
        let html = app.change_models(|mut models| models.import_report.set(None));
        write("02-list", &html);
        let ids: Vec<(String, String)> = scan(&real)
            .models
            .into_iter()
            .map(|model| (model.name, model.id))
            .collect();
        for (page, name) in [
            ("03-details-gguf", "Qwen4-35B-A3B"),
            ("04-details-two-entries", "Qwen3.8-27B"),
            ("05-details-mlx", "gemma-4-26B-A4B-it-QAT-MLX-4bit"),
            ("06-details-ollama", "gemma4:12b"),
        ] {
            if let Some((_, id)) = ids.iter().find(|(other, _)| other == name) {
                write(page, &app.change_models(|models| models.select(id)));
            }
        }
        let html = app.change_models(|mut models| {
            models.selection.set(None);
            models.filter.write().search = "nothing like this".to_owned();
        });
        write("07-no-match", &html);

        let home = broken_models();
        home.write(".lmstudio/models/a/Bad-GGUF/pytorch_model.bin", "", 2 * GB)
            .gguf(
                "a/Long-GGUF/A-very-long-model-name-with-many-words-Instruct-Thinking-2026-35B-A3B-Q4_K_M.gguf",
                30 * GB,
                &[],
            );
        let mut app = start(&home, language);
        crate::server::tests::show_stopped(&mut app);
        write("08-incomplete", &app.html());
        let html = app.change_models(|models| models.select("lmstudio:a/Qwen-27B-MLX-4bit"));
        write("09-incomplete-details", &html);

        home.model_list("version = 1\nmodels = 5\n");
        write("10-damaged-model-list", &start(&home, language).html());
        write("11-no-models", &start(&TestHome::new(), language).html());

        crate::server::tests::preview(language, write);
        crate::find::tests::preview(language, write);
        crate::downloads::tests::preview(language, write);
    }
}
