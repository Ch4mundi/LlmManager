//! What a second copy of the app says if the first one does not react. Without it, the app would
//! disappear right after the start as if it had crashed.

use llm_core::i18n::{Language, Texts};
use llm_core::paths::Paths;
use llm_core::settings::Settings;
use objc2::MainThreadMarker;
use objc2_app_kit::{NSAlert, NSApplication, NSApplicationActivationPolicy};
use objc2_foundation::NSString;

/// Waits until the user has read it. Only on the main thread
pub fn say_that_it_hangs(paths: &Paths) {
    let texts = Settings::language(paths, Language::system).texts();
    // For whoever has started it in the terminal
    eprintln!("{}. {}", texts.does_not_react, texts.does_not_react_hint);
    show(texts);
}

fn show(texts: &Texts) {
    let Some(main_thread) = MainThreadMarker::new() else {
        return;
    };
    let app = NSApplication::sharedApplication(main_thread);
    // A program without a bundle has no windows until it says so.
    app.setActivationPolicy(NSApplicationActivationPolicy::Regular);
    let alert = NSAlert::new(main_thread);
    alert.setMessageText(&NSString::from_str(texts.does_not_react));
    alert.setInformativeText(&NSString::from_str(texts.does_not_react_hint));
    alert.addButtonWithTitle(&NSString::from_str("OK"));
    #[allow(deprecated, reason = "the new one needs macOS 14")]
    app.activateIgnoringOtherApps(true);
    alert.runModal();
}
