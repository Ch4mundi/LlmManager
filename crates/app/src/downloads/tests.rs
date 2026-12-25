//! Downloads in the window and in the menu bar. A server on this Mac stands in for Hugging Face.

mod entry;
pub mod hub;
mod view;

use std::time::{Duration, Instant};

use dioxus::prelude::{ReadableExt, WritableExt};
use llm_core::download::{Download, Id, Options, Phase, Problem, State};
use llm_core::hugging_face::{HuggingFaceError, RepoId};
use llm_core::i18n::{DE, EN, Language, Texts};
use llm_core::model::Format;

use self::hub::{Hub, TINY};
use super::{DownloadAccess, Kind};
use crate::menu::{Action, Row};
use crate::state::Screen;
use crate::testing::{GB, Programs, TestApp, TestHome, home_with_entries, shows, text_of};
use crate::window::Order;

const BOTH: [(Language, &Texts); 2] = [(Language::German, &DE), (Language::English, &EN)];
const Q8: &str = "Tiny-Q8_0";
const Q4: &str = "Tiny-Q4_K_M";

/// A download that only exists on the screen: 9 of 20 GB
pub fn download(id: u64, name: &str, phase: Phase) -> Download {
    let is_loading = phase == Phase::Loading;
    let size_bytes = 20 * GB;
    Download {
        id: Id(id),
        repo: RepoId::parse("maker/Model-GGUF").unwrap(),
        format: Format::Gguf,
        name: name.to_owned(),
        quantization: None,
        model_id: format!("lmstudio:maker/Model-GGUF/{name}.gguf"),
        size_bytes,
        loaded_bytes: match phase {
            Phase::Done | Phase::Checking { .. } => size_bytes,
            Phase::Waiting => 0,
            _ => 9 * GB,
        },
        phase,
        bytes_per_second: is_loading.then_some(48_200_000),
        time_left: is_loading.then_some(Duration::from_secs(7 * 60)),
        is_settled: false,
    }
}

pub fn show(app: &mut TestApp, downloads: Vec<Download>) -> String {
    app.change_downloads(|state| state.show(State { downloads }))
}

/// Whether the model list is being changed right now
pub fn write(app: &mut TestApp, is_writing: bool) -> String {
    app.change_downloads(|mut state| state.is_writing.set(is_writing))
}

/// The text of each card on the Find screen
fn cards(html: &str) -> Vec<String> {
    let Some((_, list)) = html.split_once("<section class=\"download-list\"") else {
        return Vec::new();
    };
    let (list, _) = list.split_once("</section>").unwrap();
    let cards = list.split("<li>").skip(1);
    cards.map(text_of).collect()
}

/// The text in the sidebar, which every screen has
fn sidebar(html: &str) -> String {
    let Some((_, rest)) = html.split_once("<section class=\"server download\"") else {
        return String::new();
    };
    text_of(rest.split_once("</section>").unwrap().0)
}

fn menu_line(app: &TestApp) -> Option<String> {
    app.menu_bar().rows.into_iter().find_map(|row| match row {
        Row::Item(item) if item.action == Action::Downloads => Some(item.label),
        _ => None,
    })
}

/// How often this may change does not matter for these tests.
fn at_once() -> DownloadAccess {
    DownloadAccess {
        calm: Duration::ZERO,
        ..Programs::default().downloads
    }
}

/// The app with files that it can really download
struct Desk {
    app: TestApp,
    hub: Hub,
    home: TestHome,
}

impl Desk {
    fn new(language: Language) -> Self {
        Self::with_home(language, home_with_entries())
    }

    fn with_home(language: Language, home: TestHome) -> Self {
        Self::with_access(language, home, Programs::default().downloads)
    }

    fn with_access(language: Language, home: TestHome, downloads: DownloadAccess) -> Self {
        let hub = Hub::start();
        let app = start(&home, language, &hub, downloads);
        Self { app, hub, home }
    }

    /// Ends the app and starts it again.
    fn restart(self) -> Self {
        let language = self.app.saved_language();
        let Self { app, hub, home } = self;
        app.in_downloads(super::DownloadsState::end);
        drop(app);
        let app = start(&home, language, &hub, Programs::default().downloads);
        Self { app, hub, home }
    }

    fn load(&mut self, repo: &str, name: &str) -> String {
        let order = self.hub.order(repo, name);
        self.app.change_downloads(|state| state.start(order));
        // Until the engine has answered
        self.app
            .wait_until(|app| app.in_downloads(|state| state.asking.peek().is_none()))
    }

    fn kinds(&self) -> Vec<Kind> {
        kinds(&self.app)
    }

    /// Until something is loaded. Not a certain percentage, which could be over too quickly.
    fn wait_for_content(&mut self) -> String {
        let has_content = |state: super::DownloadsState| {
            let list = state.list.peek();
            let is_it =
                |download: &Download| download.phase == Phase::Loading && download.loaded_bytes > 0;
            list.iter().any(is_it)
        };
        self.app.wait_until(|app| app.in_downloads(has_content))
    }

    fn wait_for(&mut self, expected: &[Kind]) -> String {
        self.app.wait_until(|app| kinds(app) == expected)
    }

    /// Until the model has its entry, or it is known why not
    fn wait_for_end(&mut self) -> String {
        self.app.wait_until(|app| {
            let is_over = app.in_downloads(|state| {
                let list = state.list.peek();
                let not_added = state.not_added.peek();
                let mut list = list.iter();
                list.all(|own| state.is_over(own) || not_added.contains_key(&own.id))
            });
            is_over && !app.in_models(|models| *models.refreshing.peek())
        })
    }
}

fn start(home: &TestHome, language: Language, hub: &Hub, downloads: DownloadAccess) -> TestApp {
    let programs = Programs {
        hugging_face: hub.address(),
        downloads,
        ..Programs::default()
    };
    let hour = Duration::from_secs(3600);
    let mut app = TestApp::with_programs(&home.paths, language, programs, hour);
    app.settle();
    app.change(|mut state| state.screen.set(Screen::Find));
    app
}

fn kinds(app: &TestApp) -> Vec<Kind> {
    app.in_downloads(|state| state.list.peek().iter().map(Kind::of).collect())
}

/// Slow enough to do something in the meantime
const SLOW: Option<(usize, Duration)> = Some((500, Duration::from_millis(20)));

#[test]
fn pause_continue_and_cancel() {
    let mut desk = Desk::new(Language::German);
    desk.hub.world().pace = SLOW;
    desk.load(TINY, Q8);
    desk.wait_for_content();
    desk.app.click(&(DE.pause_download)(Q8));
    let html = desk.wait_for(&[Kind::Paused]);
    let card = &cards(&html)[0];
    assert!(card.contains(DE.download_paused) && card.contains(DE.paused_hint));
    let loaded = desk
        .app
        .in_downloads(|state| state.list.peek()[0].loaded_bytes);
    assert!(loaded > 0);

    // The keyboard focus stays on the same button.
    desk.app.click(&(DE.continue_download)(Q8));
    desk.wait_for(&[Kind::Loading]);
    let now = desk
        .app
        .in_downloads(|state| state.list.peek()[0].loaded_bytes);
    assert!(now >= loaded, "{now} < {loaded}");

    // The loaded part would be gone, so there is a question.
    let html = desk.app.click(&(DE.cancel_download)(Q8));
    let question = (DE.cancel_download_question)(Q8, "");
    let question = question.split('?').next().unwrap();
    assert!(cards(&html)[0].contains(question));
    let html = desk.app.click(DE.keep_download);
    assert!(!cards(&html)[0].contains(question));
    assert_eq!(desk.kinds(), [Kind::Loading]);
    desk.app.click(&(DE.cancel_download)(Q8));
    desk.app.click(DE.cancel_and_delete);
    let html = desk.wait_for(&[]);
    assert_eq!((cards(&html).len(), sidebar(&html)), (0, String::new()));
    assert_eq!(menu_line(&desk.app), None);
    let folder = desk.home.path(".lmstudio/models/maker");
    assert!(!folder.exists());
}

#[test]
fn a_download_that_has_loaded_nothing_is_cancelled_without_a_question() {
    let mut desk = Desk::new(Language::English);
    desk.hub.world().pace = SLOW;
    desk.load(TINY, Q8);
    desk.load(TINY, Q4);
    let html = desk.wait_for(&[Kind::Loading, Kind::Waiting]);
    assert!(cards(&html)[1].contains(EN.waits_for_turn));
    assert!(sidebar(&html).contains(&(EN.more_downloads)(1)));
    desk.app.click(&(EN.cancel_download)(Q4));
    desk.wait_for(&[Kind::Loading]);
}

/// The numbers are the same everywhere, and they stand still while the window shows them.
#[test]
fn window_sidebar_and_menu_say_the_same() {
    let home = home_with_entries();
    let mut desk = Desk::with_access(Language::English, home, at_once());
    desk.hub.world().pace = Some((500, Duration::from_millis(5)));
    desk.load(TINY, Q8);
    let mut seen = 0;
    let deadline = Instant::now() + Duration::from_secs(20);
    while desk.kinds() != [Kind::Done] {
        assert!(Instant::now() < deadline);
        let html = desk.app.pause(Duration::from_millis(20));
        let percent = desk.app.in_downloads(|state| {
            let list = state.list.peek();
            let loads = list[0].phase == Phase::Loading && list[0].loaded_bytes > 0;
            loads.then(|| super::percent(&list[0]))
        });
        let Some(percent) = percent else { continue };
        seen += 1;
        let percent = format!("{percent} %");
        assert!(cards(&html)[0].contains(&percent), "{percent}");
        assert!(sidebar(&html).contains(&percent), "{percent}");
        assert!(menu_line(&desk.app).unwrap().contains(&percent));
    }
    assert!(seen > 5, "{seen}");
}

/// Nobody can read a menu whose lines change all the time.
#[test]
fn the_line_in_the_menu_is_calm() {
    let home = home_with_entries();
    let hour = Duration::from_secs(3600);
    let calm = |calm| DownloadAccess { calm, ..at_once() };
    let mut desk = Desk::with_access(Language::English, home, calm(hour));
    let loading = |gigabytes: u64| Download {
        loaded_bytes: gigabytes * GB,
        ..download(1, "Model", Phase::Loading)
    };
    let mut line = |downloads: Vec<Download>| {
        show(&mut desk.app, downloads);
        menu_line(&desk.app)
    };
    let text = |text: &str| Some(text.to_owned());
    assert_eq!(line(vec![loading(2)]), text("Downloading: Model (10 %)"));
    assert_eq!(line(vec![loading(9)]), text("Downloading: Model (10 %)"));
    // Another phase does not wait.
    let paused = download(1, "Model", Phase::Paused(None));
    assert_eq!(line(vec![paused]), text("Download paused: Model (45 %)"));
    assert_eq!(line(vec![loading(10)]), text("Downloading: Model (50 %)"));
    let other = download(2, "Other", Phase::Loading);
    assert_eq!(line(vec![other]), text("Downloading: Other (45 %)"));
    assert_eq!(line(Vec::new()), None);

    let home = home_with_entries();
    let mut desk = Desk::with_access(Language::English, home, calm(Duration::from_millis(50)));
    show(&mut desk.app, vec![loading(2)]);
    std::thread::sleep(Duration::from_millis(60));
    show(&mut desk.app, vec![loading(9)]);
    let expected = text("Downloading: Model (45 %)");
    assert_eq!(menu_line(&desk.app), expected);
    // The language does not wait either.
    desk.app
        .change(|state| state.set_language(Language::German));
    assert_eq!(menu_line(&desk.app), text("Lädt herunter: Model (45 %)"));
}

#[test]
fn the_line_in_the_menu_leads_to_the_list() {
    let home = home_with_entries();
    let mut app = TestApp::start(&home.paths, Language::English);
    app.settle();
    show(&mut app, vec![download(1, "Model", Phase::Loading)]);
    let html = app.choose(Action::Downloads);
    assert_eq!(cards(&html).len(), 1);
    assert!(app.in_window(|window| *window.is_open.peek()));
}

/// The page of a closed window sleeps, so nothing may depend on it.
#[test]
fn everything_goes_on_behind_a_closed_window() {
    let mut desk = Desk::new(Language::English);
    desk.hub.world().pace = Some((1000, Duration::from_millis(10)));
    desk.app.change(|state| state.learn_menu_bar());
    desk.app.choose(Action::Close);
    assert!(!desk.app.in_window(|window| *window.is_open.peek()));
    desk.load(TINY, Q8);
    desk.app
        .wait_until(|app| menu_line(app).is_some_and(|line| line.contains(EN.download_done)));
    desk.wait_for_end();
    assert_eq!(desk.app.entry("tiny").context, 65_536);
}

/// Another copy of the app
#[test]
fn only_one_app_downloads() {
    for (language, texts) in BOTH {
        let mut desk = Desk::new(language);
        let mut second = start(&desk.home, language, &desk.hub, at_once());
        assert!(shows(&second.html(), texts.downloads_busy));
        let order = desk.hub.order(TINY, Q8);
        second.change_downloads(|state| state.start(order));
        let html = second.click(texts.try_again);
        assert!(shows(&html, texts.downloads_busy));

        desk.app.in_downloads(super::DownloadsState::end);
        drop(desk.app);
        let html = second.click(texts.try_again);
        assert!(!shows(&html, texts.downloads_busy));
        desk.app = second;
        desk.load(TINY, Q8);
        desk.wait_for(&[Kind::Done]);
    }
}

#[test]
fn a_damaged_list_of_downloads_stays_as_it_is() {
    for (language, texts) in BOTH {
        let home = home_with_entries();
        std::fs::write(home.paths.downloads_file(), "version = 99\n").unwrap();
        let mut desk = Desk::with_home(language, home);
        let html = desk.app.html();
        assert!(shows(&html, texts.downloads_damaged));
        // The rest of the app works.
        desk.app
            .change(|mut state| state.screen.set(Screen::Models));
        assert!(desk.app.html().contains("Qwen3.5-9B"));
        let file = std::fs::read_to_string(desk.home.paths.downloads_file());
        assert_eq!(file.unwrap(), "version = 99\n");
    }
}

/// After a start, nothing is loaded by itself.
#[test]
fn a_new_start_waits_for_a_click() {
    let mut desk = Desk::new(Language::English);
    desk.hub.world().pace = SLOW;
    desk.load(TINY, Q8);
    desk.load(TINY, Q4);
    desk.wait_for_content();
    let mut desk = desk.restart();
    let asked = desk.hub.paths().len();
    let html = desk.wait_for(&[Kind::Paused, Kind::Paused]);
    desk.app.pause(Duration::from_millis(100));
    assert_eq!(desk.hub.paths().len(), asked);
    assert!(sidebar(&html).contains(EN.download_paused));
    desk.hub.world().pace = None;
    desk.app.click(&(EN.continue_download)(Q8));
    desk.wait_for(&[Kind::Done, Kind::Paused]);
}

/// What the question before the end of the app promises
#[test]
fn quitting_pauses_and_loses_nothing() {
    let mut desk = Desk::new(Language::English);
    desk.hub.world().pace = SLOW;
    desk.load(TINY, Q8);
    desk.wait_for_content();
    desk.app.choose(Action::Quit);
    let loaded = |desk: &Desk| {
        let list = |state: super::DownloadsState| state.list.peek()[0].loaded_bytes;
        desk.app.in_downloads(list)
    };
    let before = loaded(&desk);
    assert!(before > 0);
    desk.app.click(EN.pause_and_quit);
    assert_eq!(desk.app.orders(), [Order::Show, Order::Quit]);
    let mut desk = desk.restart();
    desk.wait_for(&[Kind::Paused]);
    assert!(loaded(&desk) >= before, "{} < {before}", loaded(&desk));
}

/// Pages for people to look at, written by the preview test of the models
pub fn preview(language: Language, write: impl Fn(&str, &str)) {
    view::preview(language, write);
}

fn full_disk(reserve_bytes: u64) -> DownloadAccess {
    let options = Options {
        reserve_bytes,
        ..at_once().options
    };
    DownloadAccess {
        options,
        ..at_once()
    }
}

/// Everything that can stop a download
fn problems(home: &TestHome) -> Vec<Problem> {
    let path = home.path(".lmstudio/models/maker/Model-GGUF/Model.gguf");
    vec![
        Problem::HuggingFace(HuggingFaceError::Offline),
        Problem::OtherSize("Model.gguf".to_owned()),
        Problem::WrongChecksum("Model.gguf".to_owned()),
        Problem::OtherContent(path.clone()),
        Problem::ForeignPart(path.clone()),
        Problem::SymbolicLink(path.clone()),
        Problem::NoFolder(path),
        Problem::UnsuitableDisk,
        Problem::DiskFull {
            needed: 30 * GB,
            free: 12 * GB,
        },
        Problem::AlreadyListed(Id(7)),
        Problem::NotPossible("no checksum".to_owned()),
        Problem::System("Input/output error".to_owned()),
    ]
}
