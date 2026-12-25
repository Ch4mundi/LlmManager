//! Renders the screen without a window. A server on this Mac stands in for Hugging Face.

// `llm-core` needs all of it.
#[allow(dead_code)]
#[path = "../../../core/tests/support/fake_hugging_face.rs"]
pub mod fake_hugging_face;
pub mod hub;
mod versions;

use std::time::Duration;

use dioxus::prelude::{Key, ReadableExt, WritableExt};
use llm_core::i18n::{DE, EN, Language, Texts};
use llm_core::memory::MemoryLimit;
use llm_core::overview::Overview;
use llm_core::scan::scan;

use self::fake_hugging_face::Reply;
use self::hub::{Hub, full_hit, hit, list};
use crate::state::Screen;
use crate::testing::{GB, Programs, TestApp, TestHome, shows, text_of};

const QWEN36: &str = "unsloth/Qwen3.6-35B-A3B-GGUF";
const QWEN4: &str = "unsloth/Qwen4-35B-A3B-GGUF";
const BOTH: [(Language, &Texts); 2] = [(Language::German, &DE), (Language::English, &EN)];

/// The app with this screen open
struct Find {
    /// Must end first: the app waits for its answers.
    hub: Hub,
    app: TestApp,
    /// The folder exists as long as this.
    _home: TestHome,
}

impl Find {
    fn start(language: Language) -> Self {
        Self::with_home(language, TestHome::new())
    }

    fn with_home(language: Language, home: TestHome) -> Self {
        let hub = Hub::start();
        let programs = Programs {
            hugging_face: hub.address().to_owned(),
            ..Programs::default()
        };
        let hour = Duration::from_secs(3600);
        let mut app = TestApp::with_programs(&home.paths, language, programs, hour);
        app.settle();
        // Independent of the Mac that runs the test
        let overview = Overview {
            scan: scan(&home.paths),
            limit: Ok(MemoryLimit::new(20_480, 24 << 30)),
            free_bytes: Ok(312 * GB),
        };
        app.change_models(|mut models| models.overview.set(Some(overview)));
        app.change(|mut state| state.screen.set(Screen::Find));
        Self {
            hub,
            app,
            _home: home,
        }
    }

    fn submit(&mut self, text: &str) -> String {
        self.app.type_into("find-field", text);
        // The button of the form has another name in each language.
        self.app.submit()
    }

    /// Searches and waits for the answer.
    fn search(&mut self, text: &str) -> String {
        self.submit(text);
        self.wait()
    }

    /// Until nothing is asked any more
    fn wait(&mut self) -> String {
        self.app.wait_until(|app| {
            app.in_find(|find| {
                let results = find.results.peek();
                let opened = find.opened.peek();
                let results = results
                    .as_ref()
                    .is_some_and(|results| results.work.is_running());
                let opened = opened.as_ref().is_some_and(|opened| {
                    let versions = &opened.versions;
                    opened.list.is_running()
                        || opened.list == super::state::Work::Done && opened.check.is_running()
                        || versions.iter().any(|candidate| candidate.work.is_running())
                });
                !results && !opened
            })
        })
    }

    /// Opens one of the results as a click on it does.
    fn open(&mut self, index: usize) -> String {
        self.app.click_on(&format!("hit-{index}"));
        self.wait()
    }
}

/// Writes the screens for the preview in `models::tests`.
pub fn preview(language: Language, write: impl Fn(&str, &str)) {
    let texts = language.texts();
    let mut find = Find::start(language);
    let start = |find: &mut Find| crate::server::tests::show_stopped(&mut find.app);
    start(&mut find);
    write("20-find", &find.app.html());
    write(
        "21-find-other-address",
        &find.submit("https://example.org/a/b"),
    );
    find.hub.hold("/api/models");
    write("22-find-searching", &find.submit("qwen"));
    find.hub.release();
    find.wait();

    find.hub.hold("/resolve/");
    find.app.click_on("hit-0");
    let html = find.app.wait_for(|html| html.contains("class=\"version\""));
    write("24-find-checking", &html);
    find.hub.release();
    write("25-find-versions", &find.wait());
    let html = find.app.click_on("too-big");
    write("26-find-too-big", &html);

    write("27-find-table", &find.open(1));
    let index = find.index("UD-IQ3_XXS");
    write(
        "28-find-table-open",
        &find.app.click_on(&format!("version-{index}")),
    );
    write("29-find-single", &find.open(2));
    write("30-find-account", &find.open(3));
    find.app.click(texts.close_details);
    write("23-find-results", &find.app.html());

    find.hub.answer("/resolve/", Reply::status(500));
    write("31-find-check-failed", &find.open(0));
    find.hub.answer("/api/models?", list(&[]));
    write("32-find-no-hits", &find.search("nothing like this"));
    find.hub.answer("/api/models?", Reply::status(429));
    write("33-find-busy", &find.search("qwen"));

    let mut find = Find::start(language);
    start(&mut find);
    let html = find.open_files(&[("M-Q8_0.gguf", 60 * GB), ("M-Q4_0.gguf", 30 * GB)]);
    write("34-find-nothing-fits", &html);
    find.app.click_on("too-big");
    let html = find.app.click_on("get-1");
    write("38-find-too-big-question", &html);

    let home = TestHome::new();
    versions::install_llama_cpp(&home);
    let file = "Qwen3.6-35B-A3B-GGUF/Qwen3.6-35B-A3B-UD-IQ4_NL.gguf";
    home.gguf(&format!("unsloth/{file}"), 18_040_888_288, &[]);
    let mut find = Find::with_home(language, home);
    start(&mut find);
    let long =
        "a-very-long-owner/A-very-long-model-name-with-many-words-Instruct-Thinking-2026-35B-GGUF";
    let gated = r#", "tags": ["gguf", "license:a-license-with-a-long-name"], "gated": "auto",
        "gguf": {"total": 235000000000}, "downloads": 1234567, "lastModified": "2026-12-01T00:00:00Z""#;
    let next = "<https://example.org/?cursor=abc>; rel=\"next\"";
    let hits = [
        full_hit(QWEN36, 34_660_610_688, 2_253_750),
        hit(long, gated),
        full_hit("community/Tiny-GGUF", 270_000_000, 0),
        full_hit("a/Small-GGUF", 8_953_803_264, 456_486),
    ];
    find.hub
        .answer("/api/models?", list(&hits).with("Link", next));
    find.search("qwen");
    write("35-find-on-this-mac", &find.open(0));
    write("36-find-long-names", &find.open(1));
    let files = hub::files(&[("Small-Q8_0.gguf", 7 * GB)]);
    let unknown = hub::file("Small-Q8_0.gguf", &files, "brandnew");
    find.hub.answer("/Small-Q8_0.gguf", unknown);
    write("37-find-unknown-type", &find.open(3));
}

/// Names of the results in the order on the screen
fn names(html: &str) -> Vec<&str> {
    let rows = html.split("class=\"row hit").skip(1);
    rows.map(|row| {
        let (_, rest) = row.split_once("class=\"name\"").unwrap();
        let (_, rest) = rest.split_once("<span>").unwrap();
        rest.split_once('<').unwrap().0
    })
    .collect()
}

#[test]
fn nothing_is_sent_before_the_search() {
    for (language, texts) in BOTH {
        let mut find = Find::start(language);
        let html = find.app.html();
        for text in [
            texts.find_title,
            texts.find_intro,
            texts.find_privacy,
            texts.formats,
        ] {
            assert!(shows(&html, text), "{text}");
        }
        assert!(html.contains(&format!("placeholder=\"{}\"", texts.find_field)));

        find.app.type_into("find-field", "qwen");
        find.app.pick("find-format", 1);
        find.app.pick("find-order", 1);
        let html = find.submit("  ");
        assert!(shows(&html, texts.nothing_typed));
        let html = find.submit("https://example.org/a/b");
        assert!(shows(&html, texts.other_address) && !shows(&html, texts.nothing_typed));
        let html = find.app.type_into("find-field", "q");
        assert!(!shows(&html, texts.other_address));
        assert!(shows(&html, texts.find_intro));
        assert_eq!(find.hub.paths(), [""; 0]);
    }
}

#[test]
fn a_search_shows_what_is_known_about_each_model() {
    for (language, texts, parts) in [
        (
            Language::German,
            &DE,
            [
                "35 Mrd. Parameter",
                "2.253.750 Downloads",
                "1 Download",
                "Stand 20.04.2026",
                "Lizenz apache-2.0",
                "4 Modelle",
            ],
        ),
        (
            Language::English,
            &EN,
            [
                "35B parameters",
                "2,253,750 downloads",
                "1 download",
                "updated 20 Apr 2026",
                "license apache-2.0",
                "4 models",
            ],
        ),
    ] {
        let mut find = Find::start(language);
        find.hub.hold("/api/models");
        let html = find.submit("qwen 35b");
        assert!(shows(&html, texts.find_searching));
        assert!(!shows(&html, texts.find_intro));
        assert_eq!(names(&html), [""; 0]);

        find.hub.release();
        let html = find.wait();
        assert!(!shows(&html, texts.find_searching));
        for part in parts {
            assert!(shows(&html, part), "{part}: {}", text_of(&html));
        }
        assert_eq!(
            names(&html),
            [
                "Qwen3.6-35B-A3B-GGUF",
                "Qwen4-35B-A3B-GGUF",
                "Small-GGUF",
                "gemma-3-4b-it-qat-q4_0-gguf"
            ]
        );
        assert_eq!(
            html.matches(&format!(">{}<", texts.needs_account)).count(),
            1
        );
        assert!(!shows(&html, texts.show_more));
        let [path] = &find.hub.paths()[..] else {
            panic!("{:?}", find.hub.paths());
        };
        assert!(path.starts_with("/api/models?search=qwen+35b&filter=gguf&sort=downloads&"));
    }
}

/// Everything from the network is only text.
#[test]
fn no_code_from_the_network() {
    let mut find = Find::start(Language::English);
    let license = r#", "tags": ["gguf", "license:<img src=x onerror=alert(1)>"]"#;
    find.hub
        .answer("/api/models?", list(&[hit("a/b", license)]));
    let html = find.search("qwen");
    assert_eq!(names(&html), ["b"]);
    assert!(!html.contains("<img"), "{html}");
}

#[test]
fn more_results() {
    for (language, texts) in BOTH {
        let mut find = Find::start(language);
        let first = [full_hit("a/One", 1, 1), full_hit("a/Two", 1, 1)];
        let next = "<https://example.org/?cursor=abc>; rel=\"next\"";
        find.hub
            .answer("/api/models?", list(&first).with("Link", next));
        // `Two` has moved to the next page in the meantime.
        let second = [full_hit("a/Two", 1, 1), full_hit("a/Three", 1, 1)];
        find.hub.answer("cursor=abc", list(&second));

        let html = find.search("qwen");
        assert_eq!(names(&html), ["One", "Two"]);
        assert!(shows(&html, &(texts.hits)(2, true)));
        find.hub.hold("cursor=abc");
        let html = find.app.click(texts.show_more);
        assert!(shows(&html, texts.loading_more) && !shows(&html, texts.show_more));
        assert_eq!(names(&html), ["One", "Two"]);
        find.hub.release();
        let html = find.wait();
        assert_eq!(names(&html), ["One", "Two", "Three"]);
        assert!(shows(&html, &(texts.hits)(3, false)));
        assert!(!shows(&html, texts.show_more) && !shows(&html, texts.loading_more));
    }
}

/// An error on a later page keeps what is already there.
#[test]
fn an_error_while_loading_more() {
    let mut find = Find::start(Language::German);
    let next = "<https://example.org/?cursor=abc>; rel=\"next\"";
    let first = list(&[full_hit("a/One", 1, 1)]).with("Link", next);
    find.hub.answer("/api/models?", first);
    find.hub.answer("cursor=abc", Reply::status(503));
    find.search("qwen");
    find.app.click(DE.show_more);
    let html = find.wait();
    assert_eq!(names(&html), ["One"]);
    assert!(shows(&html, DE.hf_server));
    find.hub
        .answer("cursor=abc", list(&[full_hit("a/Two", 1, 1)]));
    find.app.click(DE.try_again);
    let html = find.wait();
    assert_eq!(names(&html), ["One", "Two"]);
    assert!(!shows(&html, DE.hf_server));
}

/// Pages that only have models in other formats are skipped, but not without an end.
#[test]
fn pages_without_a_usable_model() {
    let mut find = Find::start(Language::German);
    let useless = [hit("a/Useless", r#", "tags": ["safetensors"]"#)];
    let next = "<https://example.org/?cursor=abc>; rel=\"next\"";
    find.hub
        .answer("/api/models?", list(&useless).with("Link", next));
    find.hub
        .answer("cursor=abc", list(&[full_hit("a/Good", 1, 1)]));
    assert_eq!(names(&find.search("qwen")), ["Good"]);

    find.hub
        .answer("cursor=abc", list(&useless).with("Link", next));
    let before = find.hub.paths().len();
    let html = find.search("qwen");
    assert_eq!(find.hub.paths().len() - before, 4);
    assert!(shows(&html, DE.no_hits) && shows(&html, DE.show_more));
}

#[test]
fn no_hits() {
    for (language, texts) in BOTH {
        let mut find = Find::start(language);
        find.hub.answer("/api/models?", list(&[]));
        let html = find.search("nothing like this");
        assert!(shows(&html, texts.no_hits));
        assert!(shows(&html, &(texts.no_hits_hint)("MLX")));
        find.app.pick("find-format", 1);
        assert!(shows(&find.wait(), &(texts.no_hits_hint)("GGUF")));
    }
}

#[test]
fn errors_of_a_search_can_be_tried_again() {
    let busy = Reply::status(429).with("RateLimit", "\"api\";r=0;t=246");
    for (language, texts) in BOTH {
        let mut find = Find::start(language);
        let original = hit("a/b", r#", "tags": ["safetensors"]"#);
        let five_minutes = language.duration(Duration::from_secs(300));
        for (text, reply, expected) in [
            ("qwen", Reply::status(500), texts.hf_server.to_owned()),
            ("qwen", Reply::status(418), texts.hf_unexpected.to_owned()),
            ("qwen", Reply::ok("<html>"), texts.hf_unexpected.to_owned()),
            ("qwen", busy.clone(), (texts.hf_busy)(Some(&five_minutes))),
            ("qwen", Reply::status(429), (texts.hf_busy)(None)),
            (
                "hf.co/a/b",
                Reply::status(401),
                texts.hf_not_found.to_owned(),
            ),
            (
                "hf.co/a/b",
                Reply::ok(original.as_str()),
                texts.hf_other_format.to_owned(),
            ),
        ] {
            find.hub.answer("/api/models", reply);
            let html = find.search(text);
            assert!(shows(&html, &expected), "{expected}: {}", text_of(&html));
            find.hub.answer_as_usual();
            find.hub
                .answer("/api/models/a/b?", Reply::ok(full_hit("a/b", 1, 1)));
            find.app.click(texts.try_again);
            let html = find.wait();
            assert!(!shows(&html, &expected));
            assert!(!names(&html).is_empty());
            find.hub.answer_as_usual();
        }
    }
}

#[test]
fn without_a_connection() {
    let home = TestHome::new();
    // Nothing listens on port 1.
    let mut app = TestApp::start(&home.paths, Language::German);
    app.settle();
    app.change(|mut state| state.screen.set(Screen::Find));
    app.type_into("find-field", "qwen");
    app.submit();
    let html = app.wait_for(|html| shows(html, DE.hf_offline));
    assert!(shows(&html, DE.try_again));
}

#[test]
fn a_late_answer_does_not_replace_a_newer_one() {
    let mut find = Find::start(Language::German);
    find.hub
        .answer("search=old", list(&[full_hit("a/Old", 1, 1)]));
    find.hub
        .answer("search=new", list(&[full_hit("a/New", 1, 1)]));
    find.hub.hold("search=old");
    find.submit("old");
    let html = find.search("new");
    assert_eq!(names(&html), ["New"]);
    find.hub.release();
    // The answer to the first search is on its way now.
    find.app.wait_until(|_| find.hub.count("search=old") == 1);
    for _ in 0..5 {
        find.app.pause(Duration::from_millis(30));
        // Not even an error of the first search is shown.
        assert_eq!(find.app.html(), html);
    }
}

#[test]
fn another_choice_repeats_the_search() {
    let mut find = Find::start(Language::German);
    find.search("qwen");
    find.app.pick("find-format", 1);
    find.wait();
    find.app.pick("find-order", 1);
    find.wait();
    let paths = find.hub.paths();
    assert_eq!(paths.len(), 3);
    assert!(paths[1].contains("search=qwen&filter=mlx&sort=downloads&"));
    assert!(paths[2].contains("search=qwen&filter=mlx&sort=lastModified&"));

    // There is something new in the field, so the user is not done yet.
    find.app.type_into("find-field", "gemma");
    find.app.pick("find-order", 0);
    // The address of a model is the same for both formats.
    find.hub
        .answer("/api/models/a/b?", Reply::ok(full_hit("a/b", 1, 1)));
    find.search("huggingface.co/a/b");
    find.app.pick("find-format", 0);
    assert_eq!(find.hub.paths().len(), 4);
}

#[test]
fn everything_is_still_there_after_a_visit_to_another_screen() {
    let mut find = Find::start(Language::German);
    find.search("qwen");
    let before = find.open(1);
    let count = find.hub.paths().len();
    let html = find
        .app
        .change(|mut state| state.screen.set(Screen::Models));
    assert!(names(&html).is_empty() && !html.contains("find-field"));
    let html = find.app.change(|mut state| state.screen.set(Screen::Find));
    assert_eq!(text_of(&html), text_of(&before));
    assert!(html.contains("value=\"qwen\""));
    assert_eq!(find.hub.paths().len(), count);
}

/// A search and a check go on while another screen is shown.
#[test]
fn work_does_not_belong_to_the_screen() {
    let mut find = Find::start(Language::German);
    find.hub.hold("/api/models");
    find.submit("qwen");
    find.app
        .change(|mut state| state.screen.set(Screen::Models));
    find.hub.release();
    find.wait();
    find.hub.hold("/resolve/");
    find.app.change(|mut state| state.screen.set(Screen::Find));
    find.app.click_on("hit-0");
    find.app
        .change(|mut state| state.screen.set(Screen::Settings));
    find.hub.release();
    find.wait();
    let html = find.app.change(|mut state| state.screen.set(Screen::Find));
    assert!(shows(&html, DE.recommended_here), "{}", text_of(&html));
}

/// The arrow keys send nothing. Return opens, Escape closes.
#[test]
fn the_keyboard() {
    let mut find = Find::start(Language::German);
    find.search("qwen");
    let active = |html: &str| {
        let (_, rest) = html.split_once("aria-activedescendant=\"")?;
        Some(rest.split_once('"')?.0.to_owned())
    };
    let is_open =
        |app: &TestApp| app.in_find(|find| Some(find.opened.peek().as_ref()?.hit.repo.to_string()));
    assert_eq!(active(&find.app.html()), None);
    find.app.press("hits", Key::Enter);
    find.app.press("hits", Key::ArrowDown);
    let html = find.app.press("hits", Key::ArrowDown);
    assert_eq!(active(&html).as_deref(), Some("hit-1"));
    assert_eq!(is_open(&find.app), None);
    assert_eq!(find.hub.paths().len(), 1);

    find.app.press("hits", Key::Enter);
    find.wait();
    assert_eq!(is_open(&find.app).as_deref(), Some(QWEN4));
    let html = find.app.press("hits", Key::ArrowUp);
    assert_eq!(active(&html).as_deref(), Some("hit-0"));
    assert_eq!(is_open(&find.app).as_deref(), Some(QWEN4));
    find.app.press("hits", Key::Escape);
    assert_eq!(is_open(&find.app), None);
    find.app.press("hits", Key::Character(" ".to_owned()));
    assert_eq!(is_open(&find.app).as_deref(), Some(QWEN36));
}

#[test]
#[should_panic(expected = "starts_with(\"http://127.0.0.1:\")")]
fn no_test_can_use_the_real_address() {
    let programs = Programs {
        hugging_face: llm_core::hugging_face::ADDRESS.to_owned(),
        ..Programs::default()
    };
    let hour = Duration::from_secs(3600);
    TestApp::with_programs(&TestHome::new().paths, Language::German, programs, hour);
}
