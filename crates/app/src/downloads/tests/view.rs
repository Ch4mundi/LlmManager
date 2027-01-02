//! What the window shows.

use llm_core::zsh_sync::SyncError;

use super::*;
use crate::downloads::entry::NotAdded;
use crate::downloads::view::problem_text;

fn phases() -> Vec<Phase> {
    let full = Problem::DiskFull {
        needed: 30 * GB,
        free: 12 * GB,
    };
    let checked_bytes = 13 * GB;
    vec![
        Phase::Waiting,
        Phase::Loading,
        Phase::NoConnection(HuggingFaceError::Offline),
        Phase::NoConnection(HuggingFaceError::Server(503)),
        Phase::NoConnection(HuggingFaceError::TooManyRequests { wait: None }),
        Phase::Checking { checked_bytes },
        Phase::Paused(None),
        Phase::Paused(Some(full)),
        Phase::Failed(Problem::WrongChecksum("Model.gguf".to_owned())),
        Phase::Done,
    ]
}

#[test]
fn every_phase_in_both_languages() {
    let home = TestHome::new();
    for (language, texts) in BOTH {
        let mut desk = Desk::with_access(language, home_with_entries(), at_once());
        let mut previous = Vec::new();
        for phase in phases() {
            let own = download(1, "Model", phase.clone());
            let kind = Kind::of(&own);
            let html = show(&mut desk.app, vec![own]);
            let (card, side) = (cards(&html).remove(0), sidebar(&html));
            let line = menu_line(&desk.app).unwrap();
            let word = kind.word(texts);
            assert!(card.starts_with(&format!("Model {word}")), "{card}");
            let title = texts.downloads_title;
            assert!(side.starts_with(&format!("{title} {word} Model")), "{side}");
            assert!(line.starts_with(&format!("{word}: Model")), "{line}");
            // Every phase says something else, not only with a color.
            assert!(!previous.contains(&card), "{card}");
            previous.push(card.clone());
            assert!(!card.contains(&*home.paths.home.to_string_lossy()));

            let size = language.size(20 * GB);
            assert!(card.contains(&size), "{card}");
            let bar = html.matches("role=\"progressbar\"").count();
            assert_eq!(bar, if kind == Kind::Done { 0 } else { 2 });
            let (percent, shown) = match kind {
                Kind::Waiting => (0, false),
                Kind::Checking => (65, true),
                _ => (45, kind != Kind::Done),
            };
            if bar > 0 {
                let value = format!("aria-valuenow=\"{percent}\"");
                assert_eq!(html.matches(&value).count(), 2, "{html}");
                assert!(html.contains(&format!("aria-valuetext=\"{percent} %\"")));
                assert!(html.contains(&format!("aria-label=\"{word}: Model\"")));
            }
            let percent = format!("{percent} %");
            assert_eq!(card.contains(&percent) && side.contains(&percent), shown);
            let in_menu = shown && kind != Kind::Checking;
            assert_eq!(line.ends_with(&format!(" ({percent})")), in_menu, "{line}");

            let speed = format!("{}/s", language.size(48_200_000));
            assert_eq!(card.contains(&speed), phase == Phase::Loading);
            assert_eq!(side.contains(&speed), phase == Phase::Loading);
            let (pause, go_on) = (texts.pause, texts.go_on);
            assert_eq!(card.contains(pause), kind.is_active(), "{card}");
            assert_eq!(
                card.contains(go_on),
                !kind.is_active() && kind != Kind::Done
            );
            // Only the phase is read out by itself.
            let spoken = format!("role=\"status\">{word}: Model</p>");
            assert!(html.contains(&spoken), "{html}");
        }
        let german = language == Language::German;
        let loading = previous[1].as_str();
        let expected = if german {
            "Model Lädt herunter 45 % · 9,0 GB von 20,0 GB · 48,2 MB/s · noch 7 Min. Pausieren Abbrechen"
        } else {
            "Model Downloading 45 % · 9.0 GB of 20.0 GB · 48.2 MB/s · 7 min left Pause Cancel"
        };
        assert_eq!(loading, expected);
        assert!(
            previous[4].contains(texts.waits_busy) && previous[4].contains(texts.goes_on_itself)
        );
        // How much is missing also stands where only the sidebar is visible.
        let missing = (texts.disk_short)(&language.size(18 * GB));
        let html = show(
            &mut desk.app,
            vec![download(1, "Model", phases().remove(7))],
        );
        assert!(sidebar(&html).contains(&missing), "{}", sidebar(&html));
    }
}

#[test]
fn every_problem_says_what_helps() {
    let home = TestHome::new();
    for problem in problems(&home) {
        let [german, english] = [Language::German, Language::English]
            .map(|language| problem_text(&problem, language, &home.paths));
        assert_ne!(german, english);
        for text in [german, english] {
            assert!(text.ends_with('.') || text.ends_with('?'), "{text}");
            assert!(text.len() > 30, "{text}");
            // The names of the user are nobody's business.
            assert!(
                !text.contains(&*home.paths.home.to_string_lossy()),
                "{text}"
            );
        }
    }
}

#[test]
fn the_most_important_one_is_in_the_sidebar() {
    let mut desk = Desk::with_access(Language::English, home_with_entries(), at_once());
    let failed = || Phase::Failed(Problem::OtherSize("x".to_owned()));
    let mut first = |phases: Vec<Phase>| {
        let names = ["A", "B", "C"];
        let numbered = (1..).zip(names).zip(phases);
        let list = numbered.map(|((id, name), phase)| download(id, name, phase));
        let html = show(&mut desk.app, list.collect());
        let line = menu_line(&desk.app).unwrap_or_default();
        let shown = names
            .iter()
            .find(|name| line.contains(&format!(": {name}")));
        let side = sidebar(&html);
        assert!(shown.is_none_or(|name| side.contains(&format!(" {name} "))));
        shown.copied()
    };
    use Phase::{Loading, Paused, Waiting};
    assert_eq!(first(vec![Paused(None), Loading, Waiting]), Some("B"));
    assert_eq!(first(vec![Paused(None), failed(), Waiting]), Some("B"));
    assert_eq!(first(vec![Paused(None), Paused(None), Waiting]), Some("C"));
    // Finished since the start of the app
    assert_eq!(first(vec![Phase::Done, Paused(None)]), Some("A"));
}

/// One that was finished before is only in the list.
#[test]
fn old_downloads_are_not_everywhere() {
    let mut desk = Desk::new(Language::English);
    let html = show(&mut desk.app, vec![download(1, "Model", Phase::Done)]);
    assert_eq!(cards(&html).len(), 1);
    assert_eq!(
        (sidebar(&html), menu_line(&desk.app)),
        (String::new(), None)
    );
}

/// The first click already starts it, so the second one must do nothing.
#[test]
fn a_double_click_downloads_once() {
    let mut desk = Desk::new(Language::English);
    desk.hub.world().pace = SLOW;
    let html = desk.open("Tiny");
    let label = (EN.download_version)("Q8_0", &Language::English.size(60_000));
    assert!(html.contains(&format!("aria-label=\"{label}\"")), "{html}");
    let order = desk.hub.order(TINY, Q8);
    let again = order.clone();
    desk.app.change_downloads(|state| {
        state.start(order);
        state.start(again.clone());
    });
    let html = desk.wait_for(&[Kind::Loading]);
    // In place of the button, the row says how far it is.
    assert!(!html.contains("id=\"get-0\""));
    assert!(html.contains("class=\"get hint\""));
    // The engine itself takes the same version only once too.
    desk.app.change_downloads(|state| state.start(again));
    desk.app.pause(Duration::from_millis(200));
    assert_eq!(desk.kinds().len(), 1);

    desk.app.click(&(EN.pause_download)(Q8));
    let html = desk.wait_for(&[Kind::Paused]);
    assert!(html.contains("class=\"get hint\"") && !html.contains("id=\"get-0\""));
    // Also after a scan, which finds the unfinished files.
    desk.app.change_models(|models| models.refresh());
    let html = desk.app.settle();
    assert!(html.contains("class=\"get hint\"") && !html.contains("id=\"get-0\""));
    assert!(!shows(&html, EN.other_edition));
}

#[test]
fn from_the_click_to_the_model_list() {
    for (language, texts) in BOTH {
        let mut desk = Desk::new(language);
        desk.open("Tiny");
        desk.app.click_on("get-1");
        let html = desk.wait_for(&[Kind::Done]);
        assert!(sidebar(&html).contains(texts.download_done));
        let html = desk.wait_for_end();
        let card = &cards(&html)[0];
        assert!(
            card.starts_with(&format!("{Q4} {}", texts.download_done)),
            "{card}"
        );
        assert!(card.contains(&(texts.is_in_list)("tiny")), "{card}");
        // The row knows that it is here now.
        assert!(!html.contains("id=\"get-1\"") && html.contains("id=\"get-0\""));
        assert!(html.contains(texts.on_this_mac));

        let html = desk.app.click(&(texts.show_version_in_models)(Q4));
        assert!(html.contains("class=\"details\""));
        let id = desk.app.in_models(|models| models.selected_id());
        assert_eq!(id.unwrap(), format!("lmstudio:{TINY}/{Q4}.gguf"));
        desk.app.change(|mut state| state.screen.set(Screen::Find));
        desk.app.click(&(texts.clear_download)(Q4));
        let html = desk.wait_for(&[]);
        assert_eq!(
            (sidebar(&html), menu_line(&desk.app)),
            (String::new(), None)
        );
        // Only the line is gone.
        let file = format!(".lmstudio/models/{TINY}/{Q4}.gguf");
        assert!(desk.home.path(&file).exists());
        assert_eq!(desk.app.entry("tiny").context, 65_536);
    }
}

#[test]
fn a_full_disk_is_said_at_once() {
    for (language, texts) in BOTH {
        let mut desk = Desk::with_access(language, home_with_entries(), full_disk(u64::MAX / 4));
        desk.open("Tiny");
        desk.app.click_on("get-0");
        let html = desk.app.wait_for(|html| html.contains(texts.not_started));
        let start = (texts.disk_full)("", "", "");
        let start = start.split_whitespace().next().unwrap();
        let (_, refused) = html.split_once("class=\"refused\"").unwrap();
        assert!(text_of(refused).contains(start));
        assert_eq!(desk.kinds(), []);
        assert!(!desk.home.path(".lmstudio/models/maker").exists());
        // The button is still there.
        assert!(html.contains("id=\"get-0\""));
    }
}

/// It continues where it was, and only the damaged file is loaded again.
#[test]
fn a_damaged_file_never_gets_its_name() {
    let mut desk = Desk::new(Language::English);
    desk.hub.world().is_damaged = true;
    desk.load(TINY, Q8);
    let html = desk.wait_for(&[Kind::Failed]);
    assert!(cards(&html)[0].contains(EN.why_wrong_checksum));
    let file = format!(".lmstudio/models/{TINY}/{Q8}.gguf");
    assert!(!desk.home.path(&file).exists());
    assert!(sidebar(&html).contains(EN.download_failed));
    desk.hub.world().is_damaged = false;
    desk.app.click(&(EN.continue_download)(Q8));
    desk.wait_for(&[Kind::Done]);
    assert!(desk.home.path(&file).exists());
}

/// Hugging Face is not there for a while.
#[test]
fn a_broken_connection_goes_on_by_itself() {
    let mut desk = Desk::new(Language::English);
    desk.hub.world().status = Some(503);
    desk.load(TINY, Q8);
    let html = desk.wait_for(&[Kind::Offline]);
    assert!(cards(&html)[0].contains(EN.waits_server));
    desk.hub.world().status = None;
    desk.wait_for(&[Kind::Done]);
}

/// Nothing offers to start half a model.
#[test]
fn the_models_screen_knows_unfinished_downloads() {
    for (language, texts) in BOTH {
        let mut desk = Desk::new(language);
        desk.hub.world().pace = SLOW;
        desk.load(TINY, Q8);
        let id = format!("lmstudio:{TINY}/{Q8}.gguf");
        // The scan comes by itself as soon as there is something to see.
        desk.app.wait_until(|app| {
            app.in_models(|models| {
                let overview = models.overview.peek();
                overview.as_ref().is_some_and(|o| o.model(&id).is_some())
            })
        });
        desk.app.change_models(|models| models.select(&id));
        let html = desk
            .app
            .change(|mut state| state.screen.set(Screen::Models));
        // Nothing in the list says that the files are damaged.
        let (rows, details) = html.split_once("class=\"details\"").unwrap();
        assert!(rows.contains("class=\"reason own\"") && shows(rows, texts.download_loading));
        assert!(!text_of(rows).contains(texts.download_unfinished));
        let text = text_of(details);
        assert!(text.contains(texts.own_download), "{text}");
        assert!(text.contains(texts.download_loading), "{text}");
        assert!(details.contains("role=\"progressbar\""));
        assert!(!details.contains("button primary") && !text.contains(texts.download_unfinished));
        let html = desk.app.click_on("own-download");
        assert_eq!(cards(&html).len(), 1);
        // As soon as it is complete, it is a model like any other.
        if language == Language::German {
            desk.hub.world().pace = None;
            desk.app
                .change(|mut state| state.screen.set(Screen::Models));
            desk.wait_for(&[Kind::Done]);
            let html = desk.wait_for_end();
            let (_, details) = html.split_once("class=\"details\"").unwrap();
            assert!(details.contains("button primary") && !shows(details, texts.own_download));
            continue;
        }
        // The list on the Models screen forgets a cancelled one.
        desk.app.in_downloads(|state| state.cancel(Id(1)));
        desk.app.wait_until(|app| {
            app.in_models(|models| {
                let overview = models.overview.peek();
                overview.as_ref().is_some_and(|o| o.model(&id).is_none())
            })
        });
    }
}

impl Desk {
    /// Searches, and opens the first result.
    pub fn open(&mut self, text: &str) -> String {
        self.app.type_into("find-field", text);
        self.app.submit();
        self.app.wait_for(|html| html.contains("id=\"hit-0\""));
        self.app.click_on("hit-0");
        // Until all versions are checked. A button in the sidebar has the three dots too.
        self.app.wait_for(|html| {
            let (_, main) = html.split_once("<main").unwrap();
            main.contains("id=\"get-0\"") && !text_of(main).contains(" … ")
        })
    }
}

/// Writes the pages for the preview in `models::tests`.
pub fn preview(language: Language, write: impl Fn(&str, &str)) {
    let texts = language.texts();
    let prepared = |end: &str| {
        let home = home_with_entries();
        let folder = "maker/Qwen4-35B-A3B-GGUF/Qwen4-35B-A3B";
        // The file grows while it loads.
        let size = if end.is_empty() { 20 * GB } else { 9 * GB };
        home.gguf(&format!("{folder}-UD-Q4_K_XL.gguf{end}"), size, &[]);
        let mut desk = Desk::with_access(language, home, at_once());
        crate::server::tests::show_stopped(&mut desk.app);
        desk
    };
    let model = |id: u64, version: &str, phase: Phase| {
        let name = format!("Qwen4-35B-A3B-{version}");
        Download {
            repo: RepoId::parse("maker/Qwen4-35B-A3B-GGUF").unwrap(),
            model_id: format!("lmstudio:maker/Qwen4-35B-A3B-GGUF/{name}.gguf"),
            ..download(id, &name, phase)
        }
    };
    let mut desk = prepared(".part");
    write(
        "80-downloads-loading",
        &show(
            &mut desk.app,
            vec![
                model(1, "UD-Q4_K_XL", Phase::Loading),
                model(2, "Q8_0", Phase::Waiting),
            ],
        ),
    );
    let name = "Qwen4-35B-A3B-UD-Q4_K_XL";
    let html = desk.app.click(&(texts.cancel_download)(name));
    write("81-downloads-cancel", &html);
    desk.app.click(texts.keep_download);
    desk.app.settle();
    let own = "lmstudio:maker/Qwen4-35B-A3B-GGUF/Qwen4-35B-A3B-UD-Q4_K_XL.gguf";
    desk.app.change_models(|models| models.select(own));
    let html = desk
        .app
        .change(|mut state| state.screen.set(Screen::Models));
    write("82-downloads-models-screen", &html);
    desk.app.choose(Action::Quit);
    // Quitting looks at the servers again, and this home folder has none.
    crate::server::tests::show_stopped(&mut desk.app);
    write("83-downloads-quit", &desk.app.html());
    desk.app.click(texts.dont_quit);
    desk.app.change(|mut state| state.screen.set(Screen::Find));
    crate::server::tests::show_stopped(&mut desk.app);

    let full = Problem::DiskFull {
        needed: 30 * GB,
        free: 12 * GB,
    };
    write(
        "84-downloads-stopped",
        &show(
            &mut desk.app,
            vec![
                model(1, "UD-Q4_K_XL", Phase::Paused(Some(full))),
                model(2, "Q8_0", Phase::Paused(None)),
                model(3, "Q6_K", Phase::Failed(problems(&desk.home).remove(2))),
            ],
        ),
    );
    write(
        "85-downloads-no-connection",
        &show(
            &mut desk.app,
            vec![
                model(
                    1,
                    "UD-Q4_K_XL",
                    Phase::NoConnection(HuggingFaceError::Offline),
                ),
                model(
                    2,
                    "Q8_0",
                    Phase::Checking {
                        checked_bytes: 13 * GB,
                    },
                ),
            ],
        ),
    );

    let mut desk = prepared("");
    let mut phases = |phase: Phase| show(&mut desk.app, vec![model(1, "UD-Q4_K_XL", phase)]);
    phases(Phase::Loading);
    phases(Phase::Done);
    let html = desk.wait_for_end();
    write("86-downloads-finished", &html);
    let mut other = model(5, "Q8_0", Phase::Done);
    other.is_settled = false;
    desk.app.in_downloads(|mut state| {
        let error = NotAdded::List(SyncError::ChangedMeanwhile);
        state.not_added.write().insert(Id(5), error);
    });
    write("87-downloads-not-added", &show(&mut desk.app, vec![other]));

    let mut desk = Desk::with_access(language, home_with_entries(), at_once());
    crate::server::tests::show_stopped(&mut desk.app);
    write("88-downloads-version", &desk.open("Tiny"));
    let mut desk = Desk::with_access(language, home_with_entries(), full_disk(1000 * GB));
    crate::server::tests::show_stopped(&mut desk.app);
    desk.open("Tiny");
    desk.app.click_on("get-0");
    let html = desk.app.wait_for(|html| html.contains(texts.not_started));
    write("89-downloads-disk-full", &html);
    let mut second = start(&desk.home, language, &desk.hub, at_once());
    crate::server::tests::show_stopped(&mut second);
    write("90-downloads-second-app", &second.html());
}
