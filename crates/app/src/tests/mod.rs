//! The Tests screen: the results of all models in a table, the models without one, and the buttons that
//! test several of them in one go. What the numbers say about each other is decided in the core.

#[cfg(test)]
pub mod app_tests;
mod compare;
mod queue;
mod table;

use dioxus::prelude::*;
use llm_core::compare::{AT_MOST, Column, Order, is_setting_of, rows};
use llm_core::i18n::{Language, Texts};
use llm_core::memory::Estimate;
use llm_core::model::Model;
use llm_core::registry::Entry;
use llm_core::results::Results;
use llm_core::trial::{Program, Report, Subject};

use self::compare::ComparisonView;
use self::queue::{QueueQuestion, QueueRunning, QueueSummary};
use self::table::{ResultTable, Untested};
use crate::models::{ListState, ModelsState, Testable};
use crate::parts::chosen;
use crate::server::{Place, ServerState, focus};
use crate::state::{AppState, Screen};
use crate::tests_state::{NotRead, TestsState};

/// What the app knows about a model with a result, apart from the result
#[derive(Debug, Clone, PartialEq)]
struct Setting {
    id: String,
    subject: Subject,
    need: Estimate,
    /// `None` as long as nobody has looked
    is_here: Option<bool>,
    model_id: Option<String>,
    /// How it is tested once more with the same settings
    again: Option<Testable>,
}

/// A model with settings that nobody has tested yet
#[derive(Debug, Clone, PartialEq)]
struct New {
    id: String,
    testable: Testable,
    /// There are results of the same model in the same program.
    is_known: bool,
}

/// Everything on the screen, apart from the results
#[derive(Debug, Clone, PartialEq, Default)]
struct Known {
    settings: Vec<Setting>,
    new: Vec<New>,
    /// The list of models is not there yet.
    is_reading: bool,
}

impl Known {
    fn read(tests: TestsState, models: ModelsState) -> Self {
        let results = tests.results.read();
        let testable = models.testable();
        let overview = models.overview.read();
        let settings: Vec<Setting> = rows(results.reports.iter(), |_| Estimate::UNKNOWN)
            .iter()
            .map(|row| {
                let subject = &row.newest().subject;
                let mut all = overview.iter().flat_map(|o| &o.scan.models);
                let model = all.find(|model| subject.is(model));
                let again = again(subject, &testable, models);
                let need = match (&again, model) {
                    (Some(again), _) => again.wish.need,
                    (None, Some(model)) => models.need(model, subject),
                    (None, None) => Estimate::UNKNOWN,
                };
                Setting {
                    id: id_of(subject),
                    subject: subject.clone(),
                    need,
                    is_here: overview.as_ref().map(|_| model.is_some()),
                    model_id: model.map(|model| model.id.clone()),
                    again,
                }
            })
            .collect();
        let has_result = |testable: &Testable| {
            let mut all = settings.iter().filter_map(|setting| setting.again.as_ref());
            all.any(|again| again.wish.entry == testable.wish.entry)
        };
        let new = testable.iter().filter(|testable| !has_result(testable));
        let new = new.map(|testable| New {
            id: new_id(&testable.wish.entry.key),
            is_known: results
                .of(&testable.model)
                .any(|report| report.subject.program == Program::of(&testable.wish.entry.runner)),
            testable: testable.clone(),
        });
        Self {
            new: new.collect(),
            is_reading: overview.is_none() && !(models.scan_failed)()
                || matches!(&*models.list.read(), ListState::Reading),
            settings,
        }
    }

    fn setting(&self, subject: &Subject) -> Option<&Setting> {
        let id = id_of(subject);
        self.settings.iter().find(|setting| setting.id == id)
    }

    /// Everything that can be tested, in the order of the screen
    fn testable(&self) -> impl Iterator<Item = (&str, &Testable)> {
        let again = self.settings.iter();
        let again =
            again.filter_map(|setting| Some((setting.id.as_str(), setting.again.as_ref()?)));
        let new = self.new.iter();
        again.chain(new.map(|new| (new.id.as_str(), &new.testable)))
    }
}

fn again(subject: &Subject, testable: &[Testable], models: ModelsState) -> Option<Testable> {
    let mut same_model = testable.iter().filter(|other| subject.is(&other.model));
    if subject.program == Program::LmStudio {
        // Takes any context, also one that is not in the list.
        let context = subject.asked_context.unwrap_or(subject.context);
        let with_context = |testable| models.testable_with(testable, context);
        let mut same_model = same_model.map(with_context);
        return same_model.find(|testable| is_setting_of(subject, &testable.wish.entry));
    }
    same_model
        .find(|testable| is_setting_of(subject, &testable.wish.entry))
        .cloned()
}

/// For an entry of the list without a result
pub fn new_id(key: &str) -> String {
    format!("new {key}")
}

/// Which rows disappear from the choice when this model is deleted
pub fn rows_of(model: &Model, entries: &[Entry], results: &Results) -> Vec<String> {
    let reports = results.reports.iter();
    let reports = reports.filter(|report| report.subject.is(model));
    let tested = reports.map(|report| id_of(&report.subject));
    // An MLX model can be tested without an entry of its own.
    let keys = entries.iter().map(|entry| &entry.key);
    let new = keys.chain(&model.lms_key).map(|key| new_id(key));
    tested.chain(new).collect()
}

/// Stays the same as long as the model and its settings do.
pub fn id_of(subject: &Subject) -> String {
    format!(
        "{:?} {} {:?} {:?} {} {:?}",
        subject.file,
        subject.size_bytes,
        subject.quantization,
        subject.program,
        subject.context,
        subject.flags,
    )
}

#[component]
pub fn TestsScreen() -> Element {
    let state = use_context::<AppState>();
    let texts = state.texts();
    let tests = use_context::<TestsState>();
    let models = use_context::<ModelsState>();
    let known = use_memo(move || Known::read(tests, models));
    // Gets the keyboard focus when a button or a question disappears.
    let mut place: Place = use_signal(|| None);
    let mut is_comparing = tests.is_comparing;
    let mut screen = state.screen;

    let number = tests.results.read().reports.len();
    let known = known.read();
    let is_empty = number == 0 && known.new.is_empty();
    // The panel of several tests says it better.
    let is_queue = tests
        .queue
        .read()
        .as_ref()
        .is_some_and(|queue| !queue.is_over());
    let blocked = blocked(texts).filter(|_| !is_queue && !(tests.is_preparing)());

    rsx! {
        header { class: "head",
            div { tabindex: "-1", onmounted: move |event| place.set(Some(event.data())),
                h1 { {texts.nav_tests} }
                p { class: "summary",
                    if number > 0 {
                        {(texts.number_of_results)(number)}
                    } else {
                        {texts.tests_about}
                    }
                }
            }
            if is_comparing() {
                button {
                    r#type: "button",
                    class: "button refresh",
                    tabindex: "0",
                    onclick: move |_| {
                        focus(place);
                        is_comparing.set(false);
                    },
                    {texts.back}
                }
            }
        }
        if is_comparing() {
            ComparisonView { known: known.clone() }
        } else {
            if !is_empty {
                Toolbar { known: known.clone(), has_results: number > 0 }
            }
            div { class: "scroll tests",
                if let Some(blocked) = blocked {
                    p { class: "tests-more hint", {blocked} }
                }
                QueueQuestion { near: place }
                QueueRunning { near: place }
                QueueSummary { near: place }
                RemovalNote { near: place }
                if number > 0 {
                    ResultTable { known: known.clone(), near: place }
                }
                div { class: "tests-more", NotRead {} }
                if is_empty {
                    div { class: "state",
                        if known.is_reading {
                            p { {texts.searching} }
                        } else {
                            p { {texts.nothing_to_test} }
                            button {
                                r#type: "button",
                                class: "button",
                                tabindex: "0",
                                onclick: move |_| screen.set(Screen::Models),
                                {texts.open_models}
                            }
                        }
                    }
                }
                if !known.new.is_empty() {
                    Untested { known: known.clone(), is_first: number == 0, near: place }
                }
            }
            Foot { known: known.clone(), near: place }
        }
    }
}

fn column_name(column: Column, texts: &Texts) -> &'static str {
    match column {
        Column::Name => texts.model,
        Column::AnswerSpeed => texts.answer_speed,
        Column::LongWait => texts.long_wait,
        Column::NextWait => texts.next_wait,
        Column::ToolCalls => texts.tool_calls,
        Column::Found => texts.found_line,
        Column::Jobs => texts.small_jobs,
        Column::Need => texts.memory,
        Column::Size => texts.size_on_disk,
        Column::Date => texts.test_date,
    }
}

#[component]
fn Toolbar(known: Known, has_results: bool) -> Element {
    let texts = use_context::<AppState>().texts();
    let tests = use_context::<TestsState>();
    let (mut order, mut selection) = (tests.order, tests.chosen);
    let all: Vec<String> = known.testable().map(|(id, _)| id.to_owned()).collect();
    let has_all = {
        let selection = selection.read();
        all.iter().all(|id| selection.contains(id))
    };

    rsx! {
        div { class: "toolbar",
            if has_results {
                label {
                    {texts.sort_by}
                    select {
                        id: "sort-tests",
                        tabindex: "0",
                        onchange: move |event| {
                            if let Some(by) = chosen(&Column::ALL, &event) {
                                order.set(Order { by, is_reversed: false });
                            }
                        },
                        for (index, option) in Column::ALL.into_iter().enumerate() {
                            option { value: "{index}", selected: order().by == option,
                                {column_name(option, texts)}
                            }
                        }
                    }
                }
                button {
                    r#type: "button",
                    class: "button",
                    tabindex: "0",
                    aria_pressed: if order().is_reversed { "true" } else { "false" },
                    onclick: move |_| order.write().is_reversed ^= true,
                    {texts.reverse_order}
                }
            }
            if !all.is_empty() {
                button {
                    r#type: "button",
                    class: "button choose-all",
                    tabindex: "0",
                    // The buttons for the choice below undo it.
                    disabled: has_all,
                    onclick: move |_| selection.set(all.clone()),
                    {texts.choose_all}
                }
            }
        }
    }
}

/// After a result was removed, or could not be
#[component]
fn RemovalNote(near: Place) -> Element {
    let texts = use_context::<AppState>().texts();
    let mut removed = use_context::<TestsState>().removed;
    let shown = removed.read();

    rsx! {
        // Always present, so screen readers announce a message that appears later.
        div { role: "status",
            match shown.as_ref() {
                None => rsx! {},
                Some(Ok(())) => rsx! {
                    span { class: "only-spoken", {texts.result_removed} }
                },
                Some(Err(detail)) => rsx! {
                    div { class: "notice",
                        div {
                            p { {texts.result_not_removed} }
                            details {
                                summary { tabindex: "0", {texts.technical_details} }
                                p { class: "technical", lang: "en", {detail.clone()} }
                            }
                        }
                        button {
                            r#type: "button",
                            class: "button",
                            tabindex: "0",
                            onclick: move |_| {
                                focus(near);
                                removed.set(None);
                            },
                            {texts.close}
                        }
                    }
                },
            }
        }
    }
}

/// What can be done with the chosen models
#[component]
fn Foot(known: Known, near: Place) -> Element {
    let state = use_context::<AppState>();
    let (language, texts) = (state.language(), state.texts());
    let tests = use_context::<TestsState>();
    let (mut selection, mut is_comparing) = (tests.chosen, tests.is_comparing);

    // A chosen model can disappear.
    let ids: Vec<String> = {
        let new = known.new.iter().map(|new| &new.id);
        let all = known.settings.iter().map(|setting| &setting.id).chain(new);
        let selection = selection.read();
        all.filter(|id| selection.contains(id)).cloned().collect()
    };
    if ids.is_empty() {
        return rsx! {};
    }
    let is_chosen = |id: &str| ids.iter().any(|other| other == id);
    let with_result = known
        .settings
        .iter()
        .filter(|setting| is_chosen(&setting.id));
    let with_result = with_result.count();
    let can_compare = with_result == ids.len() && (2..=AT_MOST).contains(&with_result);
    let testable: Vec<Testable> = known
        .testable()
        .filter(|(id, _)| is_chosen(id))
        .map(|(_, testable)| testable.clone())
        .collect();
    let left_out = ids.len() - testable.len();
    let blocked = blocked(texts);
    let minutes = {
        let results = tests.results.read();
        results.usual_minutes(testable.iter().map(|testable| {
            let program = Program::of(&testable.wish.entry.runner);
            (&testable.model, program)
        }))
    };
    // The question has a button of its own.
    let is_asked = tests.before.read().is_some();
    let can_test = blocked.is_none() && !is_asked && !testable.is_empty();

    rsx! {
        div { class: "tests-foot",
            div { class: "tests-foot-row",
                span { class: "number-chosen", role: "status", {(texts.number_chosen)(ids.len())} }
                button {
                    r#type: "button",
                    class: "button",
                    tabindex: "0",
                    onclick: move |_| {
                        focus(near);
                        selection.set(Vec::new());
                    },
                    {texts.choose_none}
                }
                div { class: "buttons",
                    button {
                        r#type: "button",
                        class: "button",
                        tabindex: "0",
                        disabled: !can_compare,
                        onclick: move |_| is_comparing.set(true),
                        {texts.compare}
                    }
                    button {
                        r#type: "button",
                        class: "button primary",
                        tabindex: "0",
                        disabled: !can_test,
                        onclick: move |_| {
                            focus(near);
                            tests.prepare(wishes(&testable));
                        },
                        {texts.test}
                    }
                }
            }
            p { class: "hint",
                if let Some(blocked) = blocked {
                    {blocked}
                } else if can_test {
                    {(texts.takes_about)(&language.minutes(minutes))}
                }
                if left_out > 0 {
                    " "
                    {(texts.cannot_be_tested)(left_out)}
                }
                if !can_compare {
                    " "
                    {texts.compare_hint}
                }
            }
        }
    }
}

fn wishes(testable: &[Testable]) -> Vec<(crate::server::Wish, llm_core::model::Model)> {
    let testable = testable.iter();
    testable
        .map(|testable| (testable.wish.clone(), testable.model.clone()))
        .collect()
}

/// Why no test can begin now
fn blocked(texts: &Texts) -> Option<String> {
    let server = use_context::<ServerState>();
    let tests = use_context::<TestsState>();
    if let Some(testing) = server.test.read().as_ref() {
        return Some((texts.test_is_first)(&testing.key));
    }
    if (tests.is_preparing)() {
        return Some(texts.preparing_tests.to_owned());
    }
    server.action.read().as_ref()?;
    let views = server.views(&use_context::<ModelsState>().list.read().entries());
    let name = views.main.name.as_deref().unwrap_or(texts.the_model);
    Some((texts.other_is_busy)(name))
}

/// `24.12.2026, 14:05`, because there can be several results of one day
fn date_and_time(report: &Report, language: Language) -> String {
    let texts = language.texts();
    let date = report.date();
    let date = date.map_or_else(|| texts.unknown.to_owned(), |date| language.date(date));
    match report.time_of_day() {
        Some((hour, minute)) => format!("{date}, {hour:02}:{minute:02}"),
        None => date,
    }
}
