//! The versions of a model and their verdicts.

use std::fs;
use std::os::unix::fs::symlink;

use dioxus::prelude::{Key, ReadableExt};
use llm_core::hugging_face::RepoId;
use llm_core::memory::{Estimate, LimitError};
use llm_core::overview::Sort;

use super::hub::file;
use super::*;

/// All versions that are drawn: the name with its tags, the verdict, and the size with the need
fn rows(html: &str) -> Vec<[String; 3]> {
    let rows = html.split("<li class=\"version\"").skip(1);
    rows.map(|row| {
        let (row, _) = row.split_once("</button>").unwrap();
        let (name, rest) = row.split_once("class=\"result\"").unwrap();
        let (result, numbers) = rest.rsplit_once("class=\"numbers\"").unwrap();
        let text = |html: &str| text_of(&format!("<{html}"));
        [
            text(name.split_once("class=\"name\"").unwrap().1),
            text(result),
            text(numbers),
        ]
    })
    .collect()
}

fn labels(html: &str) -> Vec<String> {
    rows(html).into_iter().map(|[name, ..]| name).collect()
}

/// The text of the box above the versions
fn advice(html: &str) -> String {
    let (_, rest) = html.split_once("class=\"advice\"").unwrap();
    text_of(rest.split_once("<section").unwrap().0)
}

/// The text that is only read out
fn spoken(html: &str) -> String {
    let (_, body) = html.split_once("details-body found").unwrap();
    // The first one is about the list of versions.
    let (_, rest) = body.rsplit_once("only-spoken\"").unwrap();
    text_of(rest.split_once("</p>").unwrap().0)
}

impl Find {
    /// Opens a model that only has these files.
    pub fn open_files(&mut self, files: &[(&str, u64)]) -> String {
        self.hub.answer("/tree/", Reply::ok(hub::files(files)));
        let files = hub::files(files);
        for path in files.split("\"path\": \"").skip(1) {
            let path = path.split('"').next().unwrap();
            self.hub
                .answer(&format!("/{path}"), file(path, &files, "qwen35moe"));
        }
        self.search("qwen");
        self.open(2)
    }
}

#[test]
fn the_sizes_come_first_and_the_verdicts_later() {
    for (language, texts) in BOTH {
        let mut find = Find::start(language);
        find.search("qwen");
        find.hub.hold("/tree/");
        let html = find.app.click_on("hit-0");
        assert!(shows(&html, texts.versions_loading));
        find.hub.hold("/resolve/");
        find.hub.release_only("/tree/");
        let html = find.app.wait_for(|html| !rows(html).is_empty());
        assert!(advice(&html).starts_with(texts.checking));
        assert_eq!(spoken(&html), texts.checking);
        let before = rows(&html);
        assert_eq!(before.len(), 24);
        let size = match language {
            Language::German => "10,0 GB",
            Language::English => "10.0 GB",
        };
        assert_eq!(before[0], ["UD-IQ1_M", "…", size]);

        find.hub.release();
        let html = find.wait();
        let after = rows(&html);
        // Those that are too big have disappeared from the end. The others are where they were.
        assert_eq!(after.len(), 11);
        let sizes = |rows: &[[String; 3]]| -> Vec<String> {
            let size = |row: &[String; 3]| row[2].split(" · ").next().unwrap().to_owned();
            rows.iter().map(size).collect()
        };
        assert_eq!(sizes(&after), sizes(&before)[..11]);
        assert!(shows(&html, &(texts.versions_too_big)(13)));
        assert!(
            after
                .iter()
                .all(|[_, verdict, _]| *verdict != texts.too_big)
        );

        let best = format!("UD-IQ4_NL {}", texts.recommended);
        assert_eq!(after[10][0], best);
        assert_eq!(after[10][1], texts.tight);
        let shown = advice(&html);
        assert!(shown.starts_with(texts.recommended_here), "{shown}");
        assert!(shown.contains("UD-IQ4_NL") && shown.contains(texts.recommended_hint));
        assert_eq!(
            spoken(&html),
            format!("{}: UD-IQ4_NL, {}", texts.recommended_here, texts.tight)
        );

        let html = find.app.click_on("too-big");
        let all = rows(&html);
        assert_eq!(all.len(), 24);
        assert_eq!(all[23][1], texts.too_big);
        assert_eq!(rows(&find.app.click_on("too-big")).len(), 11);
    }
}

/// Nothing disappears under the eyes of somebody who reads it.
#[test]
fn an_unfolded_version_stays_when_it_is_too_big() {
    let mut find = Find::start(Language::German);
    find.search("qwen");
    find.hub.hold("/resolve/");
    find.app.click_on("hit-0");
    find.app.wait_for(|html| !rows(html).is_empty());
    let html = find.app.click_on("version-0");
    assert!(shows(&html, "Qwen3.6-35B-A3B-BF16-00001-of-00002.gguf"));
    assert!(shows(&html, &(DE.in_parts)(2)));
    find.hub.release();
    let html = find.wait();
    assert_eq!(rows(&html).len(), 24);
    assert!(shows(&html, DE.too_big_hint));
    let html = find.app.click_on("version-0");
    assert_eq!(rows(&html).len(), 24);
    assert!(!shows(&html, DE.too_big_hint));
}

#[test]
fn details_of_a_version_with_parts_and_a_lookup_table() {
    let mut find = Find::start(Language::German);
    find.hub.answer(
        "Qwen4-35B-A3B-UD-IQ3_XXS-00001",
        file("UD-IQ3_XXS-00001-of-00002.gguf", hub::QWEN4, "qwen4exp"),
    );
    find.search("qwen");
    let html = find.open(1);
    // The smallest one was read, and the table of the recommended one is on the SSD.
    assert!(advice(&html).contains("UD-IQ3_XXS"), "{}", advice(&html));
    let index = find.index("UD-IQ3_XXS");
    let html = find.app.click_on(&format!("version-{index}"));
    for text in [
        "Qwen4-35B-A3B-UD-IQ3_XXS-00001-of-00002.gguf",
        "Qwen4-35B-A3B-UD-IQ3_XXS-00002-of-00002.gguf",
        DE.stays_on_ssd,
        DE.table_on_ssd,
        "11,5 GB",
        DE.from_other_version,
        &(DE.in_parts)(2),
        // From the header
        DE.architecture,
        "262.144",
    ] {
        assert!(shows(&html, text), "{text}: {}", text_of(&html));
    }

    // Now with the headers of exactly this version
    let html = find.app.click(&(DE.check_exactly_version)("UD-IQ3_XXS"));
    assert!(shows(&html, DE.checking_version));
    let html = find.wait();
    assert!(!shows(&html, DE.from_other_version) && shows(&html, DE.not_measured));
    assert!(!shows(&html, DE.check_exactly));
    assert!(shows(&html, "qwen4exp") || shows(&html, "qwen35moe"));
    assert!(find.hub.count("UD-IQ3_XXS-00001-of-00002.gguf") > 0);
}

impl Find {
    /// Position of a version in the answer of Hugging Face, the largest first
    pub fn index(&self, quantization: &str) -> usize {
        self.app.in_find(|find| {
            let opened = find.opened.peek();
            let versions = &opened.as_ref().unwrap().versions;
            let is_it = |candidate: &super::super::state::Candidate| {
                candidate.version.quantization.as_deref() == Some(quantization)
            };
            versions.iter().position(is_it).unwrap()
        })
    }
}

/// Nothing to compare: it is open, and there is no recommendation.
#[test]
fn a_single_version() {
    for (language, texts) in BOTH {
        let mut find = Find::start(language);
        find.search("qwen");
        find.hub.hold("/resolve/");
        find.app.click_on("hit-2");
        let html = find.app.wait_for(|html| !rows(html).is_empty());
        assert!(shows(&html, texts.checking_hint) && shows(&html, "Small-Q8_0.gguf"));
        find.hub.release();
        let html = find.wait();
        assert_eq!(labels(&html), ["Q8_0"]);
        assert!(shows(&html, texts.fits_hint) && shows(&html, texts.not_measured));
        assert!(!html.contains("class=\"advice\"") && !shows(&html, texts.recommended));
        assert_eq!(
            spoken(&html),
            format!("{}: Q8_0, {}", texts.memory, texts.fits)
        );
    }
}

#[test]
fn an_mlx_model() {
    let mut find = Find::start(Language::English);
    let mlx = r#", "tags": ["mlx", "safetensors", "license:apache-2.0"]"#;
    let mlx = hit("lmstudio-community/Qwen3-VL-8B-Instruct-MLX-4bit", mlx);
    find.hub.answer("/api/models?", list(&[mlx]));
    find.app.pick("find-format", 1);
    find.search("vl");
    let html = find.open(0);
    assert!(shows(&html, "MLX runs in LM Studio."));
    assert_eq!(rows(&html).len(), 1);
    assert!(shows(&html, "model-00001-of-00002.safetensors"));
    // Only GGUF files are split into parts of one file.
    assert!(!shows(&html, &(EN.in_parts)(11)));
    assert!(shows(&html, EN.fits_hint), "{}", text_of(&html));
    assert!(!shows(&html, EN.check_exactly));
}

#[test]
fn nothing_fits() {
    for (language, texts, numbers) in [
        (Language::German, &DE, ["etwa 32,8 GB", "21,5 GB"]),
        (Language::English, &EN, ["about 32.8 GB", "21.5 GB"]),
    ] {
        let mut find = Find::start(language);
        let html = find.open_files(&[
            ("M-Q8_0.gguf", 60 * GB),
            ("M-Q4_0.gguf", 30 * GB),
            ("M-Q6_K.gguf", 45 * GB),
        ]);
        let hint = (texts.nothing_fits_hint)("Q4_0", numbers[0], numbers[1]);
        assert_eq!(advice(&html), format!("{} {hint}", texts.nothing_fits));
        assert_eq!(spoken(&html), texts.nothing_fits);
        assert!(rows(&html).is_empty());
        assert!(shows(&html, &(texts.versions_too_big)(3)));
    }
}

#[test]
fn a_larger_version_with_little_room() {
    let mut find = Find::start(Language::German);
    let html = find.open_files(&[
        ("M-Q6_K.gguf", 40 * GB),
        ("M-Q4_1.gguf", 18_500_000_000),
        ("M-Q4_0.gguf", 15 * GB),
    ]);
    assert!(advice(&html).contains("Q4_0"));
    assert!(shows(&html, &(DE.larger_is_possible)(DE.tight)));
    assert!(!shows(&html, DE.table_on_ssd));
    assert_eq!(labels(&html), ["Q4_0 Empfohlen", "Q4_1"]);

    // The same one without a smaller one
    let html = find.open_files(&[("M-Q6_K.gguf", 40 * GB), ("M-Q4_1.gguf", 18_500_000_000)]);
    let hint = (DE.barely_fits_hint)("Q4_1", "etwa 20,8 GB", "21,5 GB");
    assert_eq!(advice(&html), format!("{} {hint}", DE.barely_fits));
    assert!(!shows(&html, &(DE.larger_is_possible)(DE.tight)));
}

#[test]
fn without_a_memory_limit() {
    let mut find = Find::start(Language::German);
    find.app.change_models(|mut models| {
        models.overview.write().as_mut().unwrap().limit = Err(LimitError::NoMemorySize);
    });
    find.search("qwen");
    let html = find.open(0);
    assert_eq!(
        advice(&html),
        format!("{} {}", DE.no_recommendation, DE.why_no_limit)
    );
    let rows = rows(&html);
    assert_eq!(rows.len(), 24);
    assert!(
        rows.iter()
            .all(|[_, verdict, _]| verdict == DE.verdict_unknown)
    );
    assert!(html.contains(DE.limit_unknown));
}

/// The versions are judged as soon as the first scan is done.
#[test]
fn before_the_first_scan() {
    let mut find = Find::start(Language::German);
    let overview = find.app.in_models(|mut models| models.overview.take());
    find.app.change_models(|_| ());
    find.search("qwen");
    let html = find.open(0);
    assert!(advice(&html).starts_with(DE.checking));
    assert_eq!(rows(&html)[0][1], "…");
    let html = find
        .app
        .change_models(|mut models| models.overview.set(overview));
    assert!(advice(&html).starts_with(DE.recommended_here));
}

/// The Homebrew folder of llama.cpp with a library that only knows some models
pub fn install_llama_cpp(home: &TestHome) {
    let names = "\0llama\0qwen35moe\0gemma3\0deepseek2\0";
    home.write("cellar/bin/llama-server", "", 0)
        .write("cellar/lib/libllama.dylib", names, 0);
    let link = &home.paths.llama_server;
    fs::create_dir_all(link.parent().unwrap()).unwrap();
    symlink(home.path("cellar/bin/llama-server"), link).unwrap();
}

#[test]
fn a_type_that_llama_cpp_does_not_know() {
    for (language, texts) in BOTH {
        let home = TestHome::new();
        install_llama_cpp(&home);
        let mut find = Find::with_home(language, home);
        find.search("qwen");
        let warning = |name: &str| (texts.type_unknown_here)(name);
        assert!(!shows(&find.open(2), &warning("qwen35moe")));

        let files = hub::files(&[("Small-Q8_0.gguf", 7 * GB)]);
        find.hub.answer(
            "/Small-Q8_0.gguf",
            file("Small-Q8_0.gguf", &files, "brandnew"),
        );
        find.app.click(texts.close_details);
        let html = find.open(2);
        assert!(shows(&html, &warning("brandnew")), "{}", text_of(&html));
        // It may still fit.
        assert!(shows(&html, texts.fits_hint));
    }
}

/// The question before a download that makes no sense on this Mac
#[test]
fn only_a_reason_asks_before_a_download() {
    for (language, texts) in BOTH {
        let mut find = Find::start(language);
        find.open_files(&[("M-Q8_0.gguf", 60 * GB), ("M-Q4_0.gguf", 10 * GB)]);
        let asks = |html: &str, index: usize| {
            let (_, rest) = html.split_once(&format!("id=\"ask-{index}-box\""))?;
            Some(text_of(rest.split_once("class=\"refused\"").unwrap().0))
        };
        // This list of files has no checksums, so the click leads no further than to the engine.
        let is_refused = |html: &str| html.contains(texts.why_not_downloadable);
        let html = find.app.click_on("too-big");
        assert_eq!(html.matches("class=\"button get\"").count(), 2);
        let html = find.app.click_on("get-0");
        let need = language.estimate(Estimate::about(64_300_000_000));
        let limit = language.size(21_474_836_480);
        let why = (texts.too_big_to_download)("Q8_0", &need, &limit);
        let size = language.size(60 * GB);
        let question = (texts.download_anyway_question)(&size);
        let buttons = [texts.cancel, texts.download_anyway].join(" ");
        assert_eq!(asks(&html, 0), Some(format!("{why} {question} {buttons}")));
        for escape in [true, false] {
            let html = if escape {
                find.app.press("ask-0-box", Key::Escape)
            } else {
                find.app.click(texts.cancel)
            };
            assert_eq!(asks(&html, 0), None);
            // The details stay open.
            assert!(html.contains("class=\"details\""));
            find.app.click_on("get-0");
        }
        assert!(!is_refused(&find.app.html()));
        find.app.click(texts.download_anyway);
        let html = find.app.wait_for(is_refused);
        assert_eq!(asks(&html, 0), None);

        // This one fits.
        let html = find.app.click_on("get-1");
        assert_eq!(asks(&html, 1), None);
        find.app.wait_for(|html| {
            let (_, second) = html.split_once("id=\"version-1\"").unwrap();
            is_refused(second.split_once("id=\"version-0\"").unwrap().0)
        });
    }
}

/// Whoever is faster than the check gets the question too.
#[test]
fn the_size_alone_is_a_reason_to_ask() {
    for (language, texts) in BOTH {
        let mut find = Find::start(language);
        find.search("qwen");
        find.hub.hold("/resolve/");
        find.app.click_on("hit-0");
        let html = find.app.wait_for(|html| !rows(html).is_empty());
        let (large, small) = (find.index("BF16"), find.index("UD-IQ1_M"));
        let row = rows(&html).into_iter().find(|row| row[0] == "BF16");
        let size = &row.unwrap()[2];
        let limit = language.size(21_474_836_480);
        let why = (texts.larger_than_limit)("BF16", size, &limit);
        let html = find.app.click_on(&format!("get-{large}"));
        assert!(shows(&html, &why), "{}", text_of(&html));
        assert!(shows(&html, &(texts.download_anyway_question)(size)));
        find.app.click(texts.cancel);
        let html = find.app.click_on(&format!("get-{small}"));
        assert!(!html.contains(&format!("id=\"ask-{small}\"")));
        find.hub.release();
    }
}

#[test]
fn a_type_that_llama_cpp_does_not_know_asks_too() {
    for (language, texts) in BOTH {
        let home = TestHome::new();
        install_llama_cpp(&home);
        let mut find = Find::with_home(language, home);
        let files = hub::files(&[("Small-Q8_0.gguf", 7 * GB)]);
        let unknown = file("Small-Q8_0.gguf", &files, "brandnew");
        find.hub.answer("/Small-Q8_0.gguf", unknown);
        find.search("qwen");
        find.open(2);
        let html = find.app.click_on("get-0");
        let (_, asked) = html.split_once("id=\"ask-0-box\"").unwrap();
        let warning = (texts.type_unknown_here)("brandnew");
        assert!(text_of(asked).starts_with(&warning), "{}", text_of(asked));
    }
}

#[test]
fn the_recommendation_leads_to_its_row() {
    for (language, texts) in BOTH {
        let mut find = Find::start(language);
        find.search("qwen");
        let html = find.open(0);
        let index = find.index("UD-IQ4_NL");
        let is_open = |html: &str| {
            let (_, row) = html.split_once(&format!("id=\"version-{index}\"")).unwrap();
            row.split_once('>')
                .unwrap()
                .0
                .contains("aria-expanded=\"true\"")
        };
        assert!(!is_open(&html));
        let label = (texts.show_version)("UD-IQ4_NL");
        let html = find.app.click(&label);
        assert!(is_open(&html));
        // Another click does not fold it.
        assert!(is_open(&find.app.click(&label)));
    }
}

#[test]
fn a_model_that_needs_an_account() {
    for (language, texts) in BOTH {
        let mut find = Find::start(language);
        find.search("gemma");
        let html = find.open(3);
        let message = format!(">{}<", texts.hf_gated);
        // For the eyes and for the ears
        assert_eq!(html.matches(&message).count(), 2, "{}", text_of(&html));
        // The size is known, the rest is not even asked for.
        assert_eq!(rows(&html)[0][0], "Q4_0");
        assert_eq!(find.hub.count("/resolve/"), 0);
        assert!(!shows(&html, texts.try_again));
        assert!(!html.contains("id=\"get-0\""));
    }
}

#[test]
fn a_check_that_fails_keeps_the_sizes() {
    for (language, texts) in BOTH {
        let mut find = Find::start(language);
        find.hub.answer("/resolve/", Reply::status(500));
        find.search("qwen");
        let html = find.open(0);
        assert!(advice(&html).starts_with(texts.hf_server));
        assert_eq!(spoken(&html), texts.hf_server);
        let failed = rows(&html);
        assert_eq!(failed.len(), 24);
        assert!(
            failed
                .iter()
                .all(|[_, verdict, _]| verdict == texts.verdict_unknown)
        );
        let html = find.app.click_on("version-3");
        assert_eq!(html.matches(&format!(">{}<", texts.hf_server)).count(), 3);

        find.hub.answer_as_usual();
        find.app.click(texts.try_again);
        let html = find.wait();
        assert!(advice(&html).starts_with(texts.recommended_here));
        // The list was not asked for again.
        assert_eq!(find.hub.count("/tree/"), 1);
    }
}

#[test]
fn a_header_that_says_nothing() {
    let mut find = Find::start(Language::German);
    find.hub.answer("Small-Q8_0.gguf", Reply::ok("no header"));
    find.hub
        .answer("/tree/", Reply::ok(hub::files(&[("Small-Q8_0.gguf", 9)])));
    find.search("qwen");
    let html = find.open(2);
    assert!(
        advice(&html).starts_with(DE.hf_unreadable),
        "{}",
        advice(&html)
    );
    assert!(shows(&html, DE.technical_details));
}

#[test]
fn a_list_of_versions_that_fails_or_is_empty() {
    let mut find = Find::start(Language::German);
    find.hub.answer("/tree/", Reply::status(404));
    find.search("qwen");
    let html = find.open(0);
    assert!(shows(&html, DE.hf_not_found) && rows(&html).is_empty());
    find.hub.answer("/tree/", Reply::ok("[]"));
    find.app.click(DE.try_again);
    let html = find.wait();
    assert!(shows(&html, DE.no_versions));
    assert_eq!(find.hub.count("/resolve/"), 0);
}

/// For a model on this Mac, both screens say the same.
#[test]
fn models_that_are_on_this_mac() {
    let home = TestHome::new();
    let file = "unsloth/Qwen3.6-35B-A3B-GGUF/Qwen3.6-35B-A3B-UD-IQ4_XS.gguf";
    // This one has a cache for each of its layers.
    let numbers = [("test.full_attention_interval", 1)];
    home.gguf(file, 17_730_509_792, &numbers).gguf(
        "unsloth/Qwen3.6-35B-A3B-GGUF/Qwen3.6-35B-A3B-Q8_0.gguf",
        GB,
        &[],
    );
    let mut find = Find::with_home(Language::German, home);
    let shown = find.app.in_models(|models| {
        let overview = models.overview.peek();
        let list = models.list.peek();
        let crate::models::ListState::Open(list) = &*list else {
            panic!("{list:?}");
        };
        let rows = llm_core::overview::rows(
            overview.as_ref().unwrap(),
            list,
            &Default::default(),
            Sort::Name,
        );
        let mut rows = rows.ready.into_iter();
        let row = rows.find(|row| row.model.id == format!("lmstudio:{file}"));
        row.unwrap().judgement
    });
    find.search("qwen");
    find.open(0);
    let html = find.app.click_on("too-big");
    let all = rows(&html);
    let here = all
        .iter()
        .find(|[name, ..]| name.starts_with("UD-IQ4_XS"))
        .unwrap();
    assert_eq!(here[0], format!("UD-IQ4_XS {}", DE.on_this_mac));
    let need = Language::German.estimate(shown.need);
    assert_eq!(here[2], format!("17,7 GB · {}", (DE.need_is)(&need)));
    let verdict = crate::parts::verdict_name(shown.verdict, &DE);
    assert_eq!(here[1], verdict);
    // Without the model on this Mac, it would fit.
    assert_eq!(verdict, DE.too_big);
    // The recommended one is another one.
    assert!(!advice(&html).contains(DE.on_this_mac));

    let index = find.index("Q8_0");
    assert_eq!(
        all.iter()
            .filter(|[name, ..]| name.contains(DE.on_this_mac))
            .count(),
        1
    );
    let html = find.app.click_on(&format!("version-{index}"));
    assert!(shows(&html, DE.other_edition) && shows(&html, DE.why_no_replacement));
    // Neither for this one, nor would the other edition be replaced.
    assert!(!html.contains(&format!("id=\"get-{index}\"")));
}

#[test]
fn versions_with_another_name() {
    for (language, texts) in BOTH {
        let mut find = Find::start(language);
        let html = find.open_files(&[
            ("M-Q8_0.gguf", 60 * GB),
            ("Other-Q8_0.gguf", 9 * GB),
            ("M-Q6_K.gguf", 45 * GB),
        ]);
        // Two have the same quantization, so the name has to say which one it is.
        assert_eq!(labels(&html), ["Other-Q8_0"]);
        assert_eq!(rows(&html)[0][1], texts.not_checked);
        assert!(advice(&html).starts_with(texts.nothing_checked_fits));
        let html = find.app.click_on("version-2");
        assert!(shows(&html, texts.why_not_checked));
        find.app.click(&(texts.check_version)("Other-Q8_0"));
        let html = find.wait();
        assert_eq!(rows(&html)[0][1], texts.fits);
        assert!(advice(&html).starts_with(texts.recommended_here));
    }
}

#[test]
fn a_single_check_that_fails() {
    let mut find = Find::start(Language::German);
    find.open_files(&[("M-Q8_0.gguf", 8 * GB), ("M-Q6_K.gguf", 6 * GB)]);
    find.app.click_on("version-0");
    find.hub.answer("M-Q8_0.gguf", Reply::status(503));
    find.app.click(&(DE.check_exactly_version)("Q8_0"));
    let html = find.wait();
    assert!(shows(&html, DE.hf_server) && shows(&html, DE.check_exactly));
    // The estimate is still there.
    assert!(shows(&html, DE.from_other_version) && shows(&html, DE.fits_hint));
}

/// Neither the versions nor the verdicts of a model appear under the name of another one.
#[test]
fn a_late_answer_belongs_to_its_model() {
    let mut find = Find::start(Language::German);
    find.search("qwen");
    find.hub.hold("Qwen4-35B-A3B");
    find.app.click_on("hit-1");
    find.open(0);
    let before = text_of(&find.app.html());
    find.hub.release();
    find.app
        .wait_until(|_| find.hub.count("Qwen4-35B-A3B-GGUF/tree/") == 1);
    for _ in 0..5 {
        find.app.pause(Duration::from_millis(30));
        assert_eq!(text_of(&find.app.html()), before);
    }
    // Nobody wants to know the rest any more.
    assert_eq!(find.hub.count("Qwen4-35B-A3B-GGUF/resolve/"), 0);
}

/// Another model, another search or closing the details ends a check, which would load many MB.
#[test]
fn a_check_that_nobody_waits_for_ends() {
    let next: [fn(&mut Find); 3] = [
        |find| drop(find.open(0)),
        |find| drop(find.search("something else")),
        |find| drop(find.app.click(DE.close_details)),
    ];
    for next in next {
        let mut find = Find::start(Language::German);
        find.search("qwen");
        find.hub.hold("Qwen4-35B-A3B-GGUF/resolve/");
        find.app.click_on("hit-1");
        // The check has begun. Else there may be nothing yet that could end.
        find.app
            .wait_until(|_| find.hub.has_held("Qwen4-35B-A3B-GGUF/resolve/"));
        next(&mut find);
        find.hub.release();
        find.app
            .wait_until(|_| find.hub.count("Qwen4-35B-A3B-GGUF/resolve/") == 1);
        // A complete check reads the tables of the other versions too.
        find.app.pause(Duration::from_millis(200));
        assert_eq!(find.hub.count("Qwen4-35B-A3B-GGUF/resolve/"), 1);
    }
}

/// The only way out leads to the page of the model, in the browser.
#[test]
fn links() {
    let mut find = Find::start(Language::German);
    find.search("qwen");
    let html = find.open(0);
    let links: Vec<&str> = html.split("href=\"").skip(1).collect();
    let page = RepoId::parse(QWEN36).unwrap().page();
    assert_eq!(page, format!("https://huggingface.co/{QWEN36}"));
    assert_eq!(links.len(), 1);
    assert!(links[0].starts_with(&format!("{page}\"")), "{}", links[0]);
    assert!(shows(&html, DE.view_on_hugging_face));
    for tag in ["<img", "<iframe", "<script", "src="] {
        assert!(!html.contains(tag), "{tag}");
    }
}
