# PROGRESS.md — Project History & Current State

> **AGENT INSTRUCTION**: The initial 8 build phases are **COMPLETE**. Future work comes from standalone user requests (features, fixes, refactors). After completing a request and passing the verification gate (`cargo fmt --check`, `cargo clippy --workspace --all-targets`, `cargo test --workspace`), append a brief entry under **Post-Launch Updates** below. Detailed notes from Phases 01–08 are archived in [docs/HISTORY.md](file:///d:/projects/rustman/docs/HISTORY.md).

## Current Status
- **Baseline Release**: `v0.1.0` (all 8 initial build phases completed).
- **Future Work Mode**: Ad-hoc feature requests, bug fixes, and enhancements guided by `AGENTS.md` and `DESIGN_SYSTEM.md`.

## Post-Launch Updates
- **2026-12-23 — Direct cURL Paste & Per-Request Proxy Support**:
  - `core-model`: Added `#[serde(default)] pub proxy: Option<String>` to `RequestSpec` (defaults to `None`).
  - `core-http`: Added `HttpError::InvalidProxy(String)` and per-request `reqwest::Proxy::all(...)` support in `HttpEngine::execute` (requests without a proxy continue reusing the pooled clients).
  - `core-codegen`: Added `serde_json` dependency, new [curl_parser.rs](file:///d:/projects/rustman/crates/core-codegen/src/curl_parser.rs) exporting `looks_like_curl`, `parse_curl`, `ParsedCurl`, and `CurlParseError` (POSIX `\`, CMD `^`, PowerShell `` ` `` continuations; `-X`, `-H`, `-A`, `-e`, `-b`, `-u`, `-d`/`--data*`/`--json`, `-F`, `-G`, `-I`, `-L`, `--max-redirs`, `-m`, `-x`/`--proxy`; extracts `Authorization: Bearer` into `AuthConfig::Bearer`). Also updated `generate_curl` to emit `--proxy` when configured.
  - `app-ui`: Wired `Input::on_paste` on the URL bar in [shell.rs](file:///d:/projects/rustman/crates/app-ui/src/shell.rs) to intercept and import cURL commands directly into the active tab with a status summary, and added a **Proxy URL** input field to the **Settings** tab in [editor_panel.rs](file:///d:/projects/rustman/crates/app-ui/src/editor_panel.rs).
  - Verification: `cargo fmt --check`, `cargo clippy --workspace --all-targets`, and `cargo test --workspace` (52 passed, 0 failed) all pass.

---

## Completed Build Phases (Archived Reference)

- [x] **Phase 01**: Workspace Bootstrap & GPUI Obsidian Glass Window
- [x] **Phase 02**: Core Data Models & Async HTTP Engine (`core-model`, `core-http`)
- [x] **Phase 03**: Local-first Storage, Environments & Postman Importer (`core-storage`)
- [x] **Phase 04**: Obsidian Glass UI Shell, Sidebar, Tabs & Command URL Bar (`app-ui`)
- [x] **Phase 05**: Request Editor Panels (Params, Headers, Auth, Body, Settings)
- [x] **Phase 06**: Virtualized Response Viewer, Timing & Code Snippet Drawer (`core-codegen`, `app-ui`)
- [x] **Phase 07**: QuickJS Scripting, Test Results, Command Palette & Env Manager (`core-script`, `app-ui`)
- [x] **Phase 08**: Memory Optimization, Windows IME QA & Release Packaging
