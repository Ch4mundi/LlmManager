# Project Issues Log

Enhancements discovered during execution. Not critical - address in future phases.

## Open Enhancements

### ISS-001: Menu bar stays English
- **Discovered:** Phase 1 Plan 1 Task 3 (2026-12-23)
- **Type:** UX
- **Description:** The default Dioxus menu ("Window", "Edit" and their entries) is English in both languages and does not follow the usual macOS order. A custom menu with the same `PredefinedMenuItem`s and texts from `Texts` would fix both; copy and paste must keep working
- **Impact:** Low (works correctly, this would enhance)
- **Effort:** Medium
- **Suggested phase:** 2 (02-05, together with the menu bar icon)

### ISS-002: WebKit keeps its own folders outside the app support folder
- **Discovered:** Phase 1 Plan 1 Task 3 (2026-12-23)
- **Type:** Documentation
- **Description:** WebKit creates `~/Library/WebKit/llm-manager` and `~/Library/Caches/llm-manager` (under 1 MB). Dioxus 0.7.10 does not expose wry's incognito mode, which would avoid it. The names change once the app has a bundle identifier. Mention the folders in the docs under uninstalling
- **Impact:** Low (works correctly, this would enhance)
- **Effort:** Quick
- **Suggested phase:** 5 (05-02)

## Closed Enhancements

None yet.
