# Phase 5 Findings: A Finished Mac App

Checked on 2026-12-27, macOS 27.2.1, with empty sample apps in a temporary folder. Nothing was installed.

## Bundle and signing
- This Mac has only the command line tools, no Xcode (`actool` is missing) and no certificate for signing (0 identities). `iconutil`, `sips`, `codesign`, `plutil` and `swift` are there
- An `.app` is a folder with `Info.plist`, the program and the icon. A script can build it; `dx bundle` is not needed, because the program already contains its style sheet and pictures
- `codesign --sign -` (signed without a certificate) works, and `codesign --verify --strict` accepts the result. `spctl` rejects it. That matters for apps from the internet, not for one that was built on this Mac, because it has no quarantine mark. **So the app is for this Mac only.** Giving it to others would need an Apple certificate
- Without a certificate, every new build is another app for macOS where it keeps permissions for an app (from forum posts, not tried). The app needs none today
- **Icon:** a plain `.icns` is enough. macOS 27 put neither a rounded square with a margin (824 of 1024 pixels) nor a full square on a gray tile. The full square is cut and lit by macOS itself and looks cleaner. Drawn with `NSWorkspace.icon(forFile:)`, not looked at in the Dock

## What is different when the app does not start from the terminal
- No `LANG`, no `PATH` of the shell, the current folder is `/`. The app names all programs with complete paths, and the calls that need a language set one already. Not tried yet in a bundle
- Apps in a bundle can be slowed down by macOS while nobody sees them (App Nap). The menu bar has to go on then. This stood still twice before (ISS-016, ISS-031), so it needs a long run
- The bundle identifier decides about the folders of WebKit: `~/Library/WebKit/<identifier>` and `~/Library/Caches/<identifier>` instead of `llm-manager` (ISS-002)
- `CFBundleLocalizations` tells macOS which languages the app has. Perhaps this also translates its own items in the Edit menu (ISS-018)

## Only one copy
- The Finder, the Dock and `open` bring a running app to the front instead of starting a second one. The app gets `Event::Reopen` then and already opens its window
- This does not help between the installed app and a copy from the terminal. Today both can run at once. The locks protect the files, but each copy only knows its own tests, downloads and "Undo"

## Open at login
- `SMAppService.mainApp` is the way of Apple. According to several reports it fails or asks again and again without a certificate. Not tried
- A LaunchAgent of its own needs no certificate, and this Mac uses several already. macOS shows it in System Settings under the login items, where the user can switch it off, too
- The app can start without a window: Dioxus shows the window after the first drawing only if `with_visible` was not `false`. The page of a hidden window can fall asleep before that first drawing, and then nothing of the app runs. `keep_page_awake` begins only after it

## Documents of the user
- `~/Documents/llm-serving/{README,BETRIEB}.md`, in German, not in git. They describe July and August: one fixed model, hermes on the local model, `ThrottleInterval` 30, "download the file and change the path in `llama-serve`", and at one place still the start at login. Parts about the Schafkopf service, the GPU limit and `llama-update` are not about this app and stay
