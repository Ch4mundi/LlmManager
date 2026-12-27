//! Connects the app with macOS: its window, the icon in the menu bar and the menus. Everything that
//! can be decided without them is in [`crate::window`], [`crate::menu_bar`] and
//! [`crate::app_menu`], which tests can reach.

use std::cell::{Cell, RefCell};
use std::rc::{Rc, Weak};
use std::time::Duration;

use dioxus::core::{Runtime, ScopeId, current_scope_id, spawn_forever, try_consume_context};
use dioxus::desktop::tao::event::{Event, WindowEvent};
use dioxus::desktop::tao::event_loop::EventLoopBuilder;
use dioxus::desktop::tao::platform::macos::EventLoopExtMacOS;
use dioxus::desktop::trayicon::{MouseButtonState, TrayIconEvent};
use dioxus::desktop::{
    Config, DesktopContext, DesktopService, WindowCloseBehaviour, use_muda_event_handler,
    use_tray_icon_event_handler, use_wry_event_handler,
};
use dioxus::prelude::*;
use dispatch2::{DispatchQueue, DispatchTime};
use llm_core::instance::Request;
use objc2::MainThreadMarker;
use objc2_app_kit::NSApplication;
use tokio::time::sleep;

use crate::App;
use crate::app_menu::{self, AppMenu};
use crate::downloads::DownloadsState;
use crate::menu::{Action, use_shown};
use crate::menu_bar::{self, MenuBarIcon};
use crate::models::{ModelsState, RemovalState};
use crate::server::ServerState;
use crate::state::AppState;
use crate::status::MemoryState;
use crate::tests_state::TestsState;
use crate::window::{Opening, Order, Window, WindowState};

/// How long macOS shows a window leaving its full screen
const LEAVING_FULL_SCREEN: Duration = Duration::from_secs(1);

/// How often the page is woken up even if nothing happens
const WAKE_EVERY: Duration = Duration::from_secs(10);

/// The same until the page is there
const WAKE_AT_START: Duration = Duration::from_millis(250);

thread_local! {
    /// Leads to the window as long as the page is not there
    static START: RefCell<Option<Rc<Runtime>>> = const { RefCell::new(None) };
    /// The window for everything that macOS calls without Dioxus
    static WINDOW: RefCell<Weak<DesktopService>> = const { RefCell::new(Weak::new()) };
    /// What opens it, as soon as the page is there
    static OPEN: RefCell<Option<Rc<dyn Fn()>>> = const { RefCell::new(None) };
    /// Second copies of the app that were faster than the page
    static EARLY: RefCell<Vec<Request>> = const { RefCell::new(Vec::new()) };
    /// The same for a click on the icon in the Dock
    static EARLY_CLICK: Cell<bool> = const { Cell::new(false) };
}

/// Everything that cannot wait until the page is there. Without a window, nobody would notice if it
/// never came.
pub fn from_the_first_moment(config: Config, opening: Opening) -> Config {
    let mut event_loop = EventLoopBuilder::with_user_event().build();
    // Whoever types a password after the login goes on typing.
    event_loop.set_activate_ignoring_other_apps(opening == Opening::Window);
    config
        .with_event_loop(event_loop)
        .with_on_window(|_, page| {
            if let Some(main_thread) = MainThreadMarker::new() {
                // After a login, macOS opens the apps that were open before, with their windows.
                // Whether this one is opened is only decided by the switch in the settings.
                NSApplication::sharedApplication(main_thread).disableRelaunchOnLogin();
            }
            START.set(Some(page.runtime()));
            keep_page_awake();
        })
        .with_custom_event_handler(|event, _| {
            if matches!(event, Event::Reopen { .. }) && OPEN.with_borrow(Option::is_none) {
                EARLY_CLICK.set(true);
            }
        })
}

/// The app in its real window
#[component]
pub fn Desktop() -> Element {
    let opening = use_context::<Opening>();
    use_context_provider(|| real_window(opening, dioxus::desktop::window()));
    rsx! {
        App { Menus {} }
    }
}

fn real_window(opening: Opening, desktop: DesktopContext) -> Window {
    let hides_soon = Rc::new(Cell::new(false));
    Window::new(opening, move |order| match order {
        Order::Show => {
            hides_soon.set(false);
            desktop.set_visible(true);
            desktop.set_minimized(false);
            // Does nothing for a window that is hidden or in the Dock, so it comes last.
            desktop.set_focus();
        }
        Order::Hide if desktop.window.fullscreen().is_some() => {
            // Without this, macOS would leave an empty black screen behind.
            desktop.window.set_fullscreen(None);
            hides_soon.set(true);
            let (desktop, hides_soon) = (desktop.clone(), Rc::clone(&hides_soon));
            spawn_forever(async move {
                sleep(LEAVING_FULL_SCREEN).await;
                if hides_soon.take() {
                    desktop.set_visible(false);
                }
            });
        }
        Order::Hide => desktop.set_visible(false),
        Order::Quit => {
            // Dioxus ends the app together with its last window.
            desktop.set_close_behavior(WindowCloseBehaviour::WindowCloses);
            desktop.close();
        }
    })
}

/// macOS puts the page of a window to sleep that nobody can see: closed, minimized, covered, or
/// behind a locked screen. After sending a drawing to the page, Dioxus runs no task of the app
/// before the page has confirmed it. So the first number that changes would make the icon in the
/// menu bar stand still, and a click in its menu would start nothing. A question that waits for its
/// answer wakes the page up, and then it confirms the drawing too.
fn wake_page(desktop: &DesktopContext) {
    if let Err(error) = desktop
        .webview
        .evaluate_script_with_callback("0", |_answer| {})
    {
        debug!("the page was not woken up: {error}");
    }
}

/// Being woken up once is not always enough: on a busy Mac, the page can fall asleep again before it
/// has confirmed the drawing. Then no task of the app runs, so nothing happens any more that would
/// wake it the next time, and the menu would stand still until somebody opens it. So this timer
/// belongs to macOS and not to Dioxus.
///
/// It begins before the page is there, because nothing of the app runs until its first drawing: no
/// window, and after a start without one, no icon in the menu bar either. Once, in one of nine starts,
/// WebKit had the page but did not run it. This is only a precaution: in all starts that were measured
/// since then, WebKit kept the page awake until the first drawing, even if that took a minute.
fn keep_page_awake() {
    let is_starting = START.with_borrow(Option::is_some);
    let pause = if is_starting {
        WAKE_AT_START
    } else {
        WAKE_EVERY
    };
    let Ok(next) = DispatchTime::try_from(pause) else {
        return;
    };
    let timer = DispatchQueue::main().after(next, || {
        if let Some(runtime) = START.with_borrow(Clone::clone) {
            // Not there yet if creating the window takes longer than the pause.
            if let Some(desktop) = runtime.in_scope(ScopeId::ROOT, try_consume_context) {
                wake_page(&desktop);
            }
            return keep_page_awake();
        }
        // Without a window, the app is about to end.
        if let Some(desktop) = WINDOW.with_borrow(Weak::upgrade) {
            wake_page(&desktop);
            keep_page_awake();
        }
    });
    if timer.is_err() {
        error!("no timer, so the menu can stand still while the window is closed");
    }
}

/// Opens the window for a second copy of the app. Can be called on every thread.
///
/// Goes through macOS and not through a task of Dioxus, because none runs while the page of a closed
/// window sleeps.
pub fn open_for(request: Request) {
    DispatchQueue::main().exec_async(move || {
        let Some(open) = OPEN.with_borrow(Clone::clone) else {
            return EARLY.with_borrow_mut(|early| early.push(request));
        };
        // Without a window, the app is about to end, and the other copy takes its place.
        if WINDOW.with_borrow(Weak::upgrade).is_some() && request.accept() {
            info!("opens the window for a second copy of the app");
            open();
        }
    });
}

/// From now on, [`open_for`] can open the window. `is_lost`: it is closed, and there is no icon that
/// would open it.
fn use_second_copies(window: WindowState, is_lost: bool) {
    use_hook(|| {
        let (runtime, scope) = (Runtime::current(), current_scope_id());
        OPEN.set(Some(Rc::new(move || {
            runtime.in_scope(scope, || window.open());
        })));
        // Not at once: Dioxus is still drawing the first page.
        EARLY.take().into_iter().for_each(open_for);
        if EARLY_CLICK.take() || is_lost {
            DispatchQueue::main().exec_async(|| {
                if let Some(open) = OPEN.with_borrow(Clone::clone) {
                    open();
                }
            });
        }
    });
}

/// Draws nothing in the window. Both menus always show what the window shows.
#[component]
fn Menus() -> Element {
    let app = use_context::<AppState>();
    let server = use_context::<ServerState>();
    let models = use_context::<ModelsState>();
    let memory = use_context::<MemoryState>();
    let downloads = use_context::<DownloadsState>();
    let removal = use_context::<RemovalState>();
    let tests = use_context::<TestsState>();
    let mut window = use_context::<WindowState>();
    let desktop = dioxus::desktop::use_window();

    // Only announce a change if there is one, so an open menu is left alone.
    let app_rows = use_memo(move || app_menu::describe(app.texts(), (window.is_open)()));
    let in_bar =
        use_memo(move || menu_bar::describe(app, server, models, memory, downloads, tests));

    let mut app_menu = use_hook(|| {
        // Until now there was the menu of Dioxus. If this one fails, it stays, and its "Quit" works.
        let menu = AppMenu::new(&app_rows.peek());
        let menu = menu.inspect_err(|error| error!("no app menu: {error}"));
        CopyValue::new(menu.ok())
    });
    let mut icon = use_hook(|| {
        let icon = MenuBarIcon::new(in_bar.peek().clone());
        match &icon {
            Ok(_) => info!("icon in the menu bar created"),
            Err(error) => error!("no icon in the menu bar, so closing the window quits: {error}"),
        }
        CopyValue::new(icon.ok())
    });
    use_hook(|| {
        window.has_icon.set(icon.peek().is_some());
        // From now on, the handler below decides. Before, there was no way back to a hidden window.
        desktop.set_close_behavior(WindowCloseBehaviour::WindowHides);
        WINDOW.set(Rc::downgrade(&desktop));
        // The timer goes on, but more slowly.
        START.set(None);
    });

    use_shown(app_rows, move |rows| {
        if let Some(menu) = app_menu.write().as_mut()
            && let Err(error) = menu.show(&rows)
        {
            error!("app menu: {error}");
        }
    });
    let mut show_icon = move |description| {
        if let Some(icon) = icon.write().as_mut()
            && let Err(error) = icon.show(description)
        {
            error!("icon in the menu bar: {error}");
        }
    };
    use_shown(in_bar, show_icon);

    // Both menus: tray-icon and Dioxus share one receiver, so `use_tray_menu_event_handler` would
    // never be called.
    use_muda_event_handler(move |event| {
        if let Some(action) = Action::from_id(event.id().as_ref()) {
            // Tells an old menu from a click on a gray item, if a click does nothing (ISS-016).
            let missing = icon
                .peek()
                .as_ref()
                .map(|icon| icon.missing(&in_bar.peek()));
            for part in missing.unwrap_or_default() {
                warn!("the menu of the icon was not up to date: {part}");
            }
            window.carry_out(action);
        }
        // macOS has changed the check mark of the item.
        show_icon(in_bar.peek().clone());
    });
    use_tray_icon_event_handler(move |event| {
        // The mouse is there before the menu opens, so the menu is up to date in most cases.
        let is_coming = match event {
            TrayIconEvent::Enter { .. } => true,
            TrayIconEvent::Click { button_state, .. } => *button_state == MouseButtonState::Down,
            _ => false,
        };
        if is_coming {
            server.look_now();
            memory.look();
        }
    });

    let mut comes_back = use_hook(|| CopyValue::new(false));
    let mut has_news = use_hook(|| CopyValue::new(false));
    use_wry_event_handler(move |event, _| match event {
        Event::WindowEvent {
            event: WindowEvent::CloseRequested,
            ..
        } => {
            let is_full_screen = desktop.window.fullscreen().is_some();
            let is_closed = window.close();
            // Dioxus hides the window right after this, whatever happens here.
            comes_back.set(!is_closed || is_full_screen);
        }
        // Among others, the app has something to draw.
        Event::UserEvent(_) => has_news.set(true),
        // The end of each round
        Event::MainEventsCleared => {
            // Early enough that nobody sees it disappear
            if comes_back.replace(false) {
                desktop.set_visible(true);
            }
            if has_news.replace(false) {
                wake_page(&desktop);
            }
        }
        // A click on the icon in the Dock
        Event::Reopen { .. } => window.open(),
        // macOS ends the app without asking it: "Quit" in the Dock, or the user logs out. The process
        // is over right after this. If the app has quit by itself, nothing is left to do here.
        Event::LoopDestroyed => {
            downloads.end();
            tests.end();
            removal.end();
        }
        _ => {}
    });
    let is_lost = !*window.has_icon.peek() && !*window.is_open.peek();
    use_second_copies(window, is_lost);
    use_steps(window);

    rsx! {}
}

/// Clicks in the menus at certain times, for a test of the real app without a mouse. For example
/// `5 close, 60 open, 70 quit`: seconds after the start, and the id of the [`Action`] or `minimize`.
#[cfg(debug_assertions)]
fn use_steps(window: WindowState) {
    use_future(move || async move {
        let steps = std::env::var("LLM_MANAGER_STEPS").unwrap_or_default();
        let start = std::time::Instant::now();
        for step in steps
            .split(',')
            .filter_map(|step| step.trim().split_once(' '))
        {
            let Ok(seconds) = step.0.parse() else {
                error!("unknown step {step:?}");
                continue;
            };
            sleep(Duration::from_secs(seconds).saturating_sub(start.elapsed())).await;
            match Action::from_id(step.1) {
                Some(action) => window.carry_out(action),
                // Not an item of the app, but nobody sees the window then either.
                None if step.1 == "minimize" => dioxus::desktop::window().set_minimized(true),
                None => error!("unknown step {step:?}"),
            }
        }
    });
}

#[cfg(not(debug_assertions))]
fn use_steps(_: WindowState) {}
