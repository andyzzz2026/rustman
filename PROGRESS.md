# PROGRESS.md — Project History & Current State

> **AGENT INSTRUCTION**: The initial 8 build phases are **COMPLETE**. Future work comes from standalone user requests (features, fixes, refactors). After completing a request and passing the verification gate (`cargo fmt --check`, `cargo clippy --workspace --all-targets`, `cargo test --workspace`), append a brief entry under **Post-Launch Updates** below. Detailed notes from Phases 01–08 are archived in [docs/HISTORY.md](file:///d:/projects/rustman/docs/HISTORY.md).

## Current Status
- **Baseline Release**: `v0.1.0` (all 8 initial build phases completed).
- **Future Work Mode**: Ad-hoc feature requests, bug fixes, and enhancements guided by `AGENTS.md` and `DESIGN_SYSTEM.md`.

## Post-Launch Updates
- **2026-12-23 — Shared Resizable `DataTable` Component Across All Tables**:
  - `app-ui`:
    - [data_table.rs](file:///d:/projects/rustman/crates/app-ui/src/data_table.rs): Added reusable `DataTable` component (`TableId`, `TableColumn`, `TableState`, `TableLayouts`, `TableRow`, `DataTableConfig`, `RustmanShell::render_data_table`) supporting smooth mouse-drag column width resizing (`on_mouse_down` + `on_drag` + `on_drag_move` with `cursor_col_resize()` handles and `accent_cyan` hover highlight), double-click column width reset, sticky headers, optional empty states/footers, and 3 unit tests covering bounds clamping, isolated per-table drag state, and default layouts.
    - [main.rs](file:///d:/projects/rustman/crates/app-ui/src/main.rs) & [shell.rs](file:///d:/projects/rustman/crates/app-ui/src/shell.rs): Registered `data_table` module and added `table_layouts: TableLayouts` to `RustmanShell` (session-scoped in-memory column widths, independent per table).
    - [editor_panel.rs](file:///d:/projects/rustman/crates/app-ui/src/editor_panel.rs), [env_manager.rs](file:///d:/projects/rustman/crates/app-ui/src/env_manager.rs), [response_panel.rs](file:///d:/projects/rustman/crates/app-ui/src/response_panel.rs): Migrated all 7 tables in the app to `render_data_table` — Request **Params**, **Headers**, **Body (`x-www-form-urlencoded`)**, **Body (`multipart/form-data`, now with a consistent header row)**, **Environments**, **Response Headers**, and **Response Cookies**.
  - Verification: `cargo fmt --check`, `cargo clippy --workspace --all-targets` (0 errors, 0 new warnings), and `cargo test --workspace` (60 passed, 0 failed) all pass.
- **2026-12-23 — Center Workspace Environment Editor & Full Environment CRUD**:
  - `core-storage`: Added `WorkspaceStore::rename_environment` and `WorkspaceStore::rename_collection` in [workspace.rs](file:///d:/projects/rustman/crates/core-storage/src/workspace.rs) (with test `rename_environment_and_collection_remove_old_slugs` in [storage.rs](file:///d:/projects/rustman/crates/core-storage/tests/storage.rs)) so renaming removes stale slug files/directories on disk.
  - `app-ui`:
    - [state.rs](file:///d:/projects/rustman/crates/app-ui/src/state.rs) & [session.rs](file:///d:/projects/rustman/crates/app-ui/src/session.rs): Added `ActiveWorkspaceView` (`Request(Uuid)` | `Environment(Uuid)`), `PromptAction::NewEnvironment` / `RenameEnvironment`, and backward-compatible `open_env_tabs` session persistence; removed `RightDrawerMode`.
    - [env_manager.rs](file:///d:/projects/rustman/crates/app-ui/src/env_manager.rs): Rebuilt the Environment Editor as a full-width center workspace view (`render_center_env_editor`) with inline environment renaming, active-environment toggle, duplicate/delete actions, variable filter bar, cyan `Switch` (`enabled`), `Variable`, `Value` (with Secret masking/reveal), `Type`, and `Description` columns.
    - [shell.rs](file:///d:/projects/rustman/crates/app-ui/src/shell.rs), [snippet_drawer.rs](file:///d:/projects/rustman/crates/app-ui/src/snippet_drawer.rs) & [command_palette.rs](file:///d:/projects/rustman/crates/app-ui/src/command_palette.rs): Preserved the 3-tab Left Sidebar (`Collections` | `Envs` | `History`), added `+` / `Import` and full context-menu CRUD (`Open in Tab`, `Set as Active`, `Rename`, `Duplicate`, `Delete`) to `Envs`, rendered `[ENV]` tabs in the top tab strip decoupled from `active_env_id`, focused the Right Drawer exclusively on Code Snippet, and added `New Environment` / updated `Open Environment Editor` in the Command Palette.
  - Verification: `cargo fmt --check`, `cargo clippy --workspace --all-targets` (0 errors; 4 pre-existing `dead_code` warnings), and `cargo test --workspace` (57 passed, 0 failed) all pass.
- **2026-12-23 — Fix Missing `Upload` and `Code` SVG Icon Assets**:
  - `app-ui`: Added `Upload` and `Code` to `icon_assets!(ExtraIcons, ...)` in [main.rs](file:///d:/projects/rustman/crates/app-ui/src/main.rs) to eliminate `ERROR : could not find asset at path "icons/upload.svg"` and `ERROR : could not find asset at path "icons/code.svg"`.
  - Verification: `cargo fmt --check`, `cargo clippy --workspace --all-targets` (0 errors; 4 pre-existing `dead_code` warnings), and `cargo test --workspace` (56 passed, 0 failed) all pass.
- **2026-12-23 — Remove Auto-Seeded Dummy Data & Fix Global `Ctrl+K` Shortcut**:
  - `app-ui`:
    - [state.rs](file:///d:/projects/rustman/crates/app-ui/src/state.rs): Replaced `load_or_seed_workspace` with `load_workspace` (removed `build_starter_collection` and `build_starter_env` so fresh workspaces no longer auto-seed `Getting Started`, `Production`, or `Local Dev`; existing files on disk are untouched). Updated tests with `load_workspace_returns_empty_without_seeding` and `find_request_in_collection_finds_nested_request`.
    - [shell.rs](file:///d:/projects/rustman/crates/app-ui/src/shell.rs): Added a root `focus_handle: FocusHandle` tracked on the top-level shell `div()` and focused on startup (`focus_handle.focus(window, cx)`), and registered `cx.intercept_keystrokes(...)` for `Ctrl+K` / `Cmd+K` so the Command Palette toggles from anywhere in the app (including when `window.focus` is `None` under `gpui_base::Root`, empty areas, or inside any `Input`/`Editor`).
  - Verification: `cargo fmt --check`, `cargo clippy --workspace --all-targets` (0 errors; 4 pre-existing `dead_code` warnings), and `cargo test --workspace` (56 passed, 0 failed) all pass.
- **2026-12-23 — Response Viewer Mouse Selection & Body/Scripts Syntax Highlighting + Full-Height Fix**:
  - `Cargo.toml`: Enabled `features = ["tree-sitter", "tree-sitter-javascript"]` on `gpui-kit` `1.1.0` so `Editor` widgets get native tree-sitter syntax highlighting for JSON and JavaScript (plus folding, mouse selection, and IME support).
  - `app-ui`:
    - [main.rs](file:///d:/projects/rustman/crates/app-ui/src/main.rs): Configured `comp.selection` and `comp.highlight_theme` (deserialized via `serde_json::from_str::<HighlightTheme>`) to align `Editor` colors with Obsidian Glass tokens.
    - [editor_panel.rs](file:///d:/projects/rustman/crates/app-ui/src/editor_panel.rs): Added `.h(relative(1.0))` and flex-column containers (`min_h_0`) to Body (JSON), Body (Raw), and Scripts editors so they fill 100% of the resizable pane height without clipping; enabled `.folding(true)` for JSON and JS editors.
    - [shell.rs](file:///d:/projects/rustman/crates/app-ui/src/shell.rs) & [response_panel.rs](file:///d:/projects/rustman/crates/app-ui/src/response_panel.rs): Replaced the static `uniform_list` Response Viewer body with a read-only `Editor` (`readonly(true)`, `h(relative(1.0))`, `line_number(true)`, `folding(true)`, `searchable(true)`) synced via `pending_response_sync`, enabling full mouse text selection and copying on both **JSON** and **Raw** modes while keeping the `> 2 MB` truncation banner and search bar.
  - Verification: `cargo fmt --check`, `cargo clippy --workspace --all-targets` (0 errors; 4 minor `dead_code` warnings for legacy `ParsedResponseBody` / `ObsidianTheme` helpers), and `cargo test --workspace` (55 passed, 0 failed) all pass.
- **2026-12-23 — Fix Debug Warnings, Missing Icons, Duplicate Query Params & Proxy Error Details**:
  - `core-model`: Moved `serde_json` from `[dependencies]` to `[dev-dependencies]` in [Cargo.toml](file:///d:/projects/rustman/crates/core-model/Cargo.toml) (used only in `#[cfg(test)]`), eliminating the `cargo::unused_dependencies` warning.
  - `core-http`: Added `format_error_chain` in [lib.rs](file:///d:/projects/rustman/crates/core-http/src/lib.rs) so `Transport`, `BodyRead`, `RequestBuild`, and `InvalidProxy` surface nested `source()` causes instead of only `reqwest::Error::to_string()`, and append `(via proxy {proxy})` when a per-request proxy is active.
  - `app-ui`: Composed `gpui_kit::assets::Assets` with `icon_assets!(ExtraIcons, [Layers, Clock, Zap, Save, Trash])` as `AppAssets` in [main.rs](file:///d:/projects/rustman/crates/app-ui/src/main.rs) to eliminate per-frame missing SVG `ERROR` logs; switched default fonts to `"Segoe UI"` and `"Cascadia Mono"` in [theme.rs](file:///d:/projects/rustman/crates/app-ui/src/theme.rs); added `strip_url_query` in [request_editor.rs](file:///d:/projects/rustman/crates/app-ui/src/request_editor.rs) and flushed/stripped mirrored query params before sending in [shell.rs](file:///d:/projects/rustman/crates/app-ui/src/shell.rs) to fix duplicate `?page=1&page=1`.
  - Verification: `cargo fmt --check`, `cargo clippy --workspace --all-targets`, and `cargo test --workspace` (55 passed, 0 failed) all pass.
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
