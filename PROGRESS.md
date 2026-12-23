# PROGRESS.md — Project History & Current State

> **AGENT INSTRUCTION**: The initial 8 build phases are **COMPLETE** (their spec files have been removed). Future work comes from standalone user requests (features, fixes, refactors). After completing a request and passing the verification gate (`cargo fmt --check`, `cargo clippy --workspace --all-targets`, `cargo test --workspace`), append a brief entry under **Post-Launch Updates** below.

## Current Status
- **Baseline Release**: `v0.1.0` (all 8 initial build phases completed).
- **Future Work Mode**: Ad-hoc feature requests, bug fixes, and enhancements guided by `AGENTS.md` and `DESIGN_SYSTEM.md`.

## Post-Launch Updates
- *(No post-launch updates yet. Record new changes here.)*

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

---

## Handoff Notes

### Phase 01 Notes
- **Status**: Complete. `cargo fmt --check`, `cargo clippy --workspace --all-targets`, and `cargo test --workspace` (2 passed, 0 failed) all succeed.
- **Exact Locked Versions (`Cargo.lock`)**:
  - `gpui-kit = "1.1.0"` (umbrella facade; bundles `gpui`, `gpui-base`, `gpui-component`, and `gpui-kit-assets` Lucide icons)
  - `gpui = "0.3.0"`
  - `gpui-component = "1.1.0"`
  - `gpui-base = "1.1.0"`
  - `gpui-kit-assets = "1.1.0"`
  - `mimalloc = "0.1.52"` (`default-features = false`, registered as `#[global_allocator]` in `crates/app-ui/src/main.rs`)
  - `tokio = "1.55.0"`
  - `tracing-subscriber = "0.3.24"`
- **User Decisions Recorded**:
  - Window chrome: **standard OS frame** (not custom titlebar chrome).
  - Default local workspace directory (for Phase 03+): `%APPDATA%\Rustman\workspace`.
- **Key Files & APIs**:
  - Root [Cargo.toml](file:///d:/projects/rustman/Cargo.toml) (`edition = "2024"`, optimized `[profile.release]`: `opt-level = 3`, `lto = "thin"`, `codegen-units = 1`, `strip = true`, `panic = "abort"`).
  - 5 core crate stubs: `core-model`, `core-http`, `core-storage`, `core-codegen`, `core-script` (no GPUI deps).
  - `crates/app-ui/src/theme.rs`: `ObsidianTheme::dark()` with all `DESIGN_SYSTEM.md` color tokens & typography constants (`FONT_UI`, `FONT_MONO`, `TEXT_*_PX`, `CODE_LINE_HEIGHT`).
  - `crates/app-ui/src/main.rs`: `RustmanShell` launching a centered `1400×860` (min `1024×640`) `#0B0D12` window via `gpui_kit::open_window` with `gpui_kit::assets::Assets` and `tracing_subscriber` honoring `RUST_LOG`.
- **Caveats for Phase 02+**:
  - Always import `gpui_kit::TaskExt` when calling `.detach_and_log_err(cx)` on tasks returned by `gpui_kit::open_window`.
  - Phase 01 intentionally leaves unused core stub dependencies and unused `ObsidianTheme` fields/constants as compiler warnings until Phases 02–07 wire them up.
  - Note: `cargo run -p app-ui` was not interactively launched inside the headless check; please run it locally to visually confirm the `#0B0D12` window opens and exits cleanly on close.

### Phase 02 Notes
- **Status**: Complete. `cargo fmt --check`, `cargo clippy -p core-model -p core-http --all-targets -- -D warnings`, and `cargo test -p core-model -p core-http` (3 unit + 7 integration tests passed, 0 failed) all succeed.
- **Exact Locked Versions Added (`Cargo.lock`)**:
  - `bytes = "1.12.2"` (with `serde` feature)
  - `url = "2.5.9"` (with `serde` feature)
  - `reqwest = "0.12.28"` (`default-features = false`, features: `rustls-tls`, `gzip`, `brotli`, `deflate`, `multipart`, `stream`, `http2`, `charset`)
  - `tokio-util = "0.7.20"`
  - `uuid = "1.29.3"`, `serde = "1.0.230"`, `serde_json = "1.0.157"`, `thiserror = "2.0.21"`, `tokio = "1.55.0"`
- **Public API Summary**:
  - `core-model` ([lib.rs](file:///d:/projects/rustman/crates/core-model/src/lib.rs)):
    - `DEFAULT_TIMEOUT_MS` (`30_000`)
    - `HttpMethod` (`Get`, `Post`, `Put`, `Patch`, `Delete`, `Head`, `Options`, `ALL`, `as_str()`, `Display`, `FromStr`)
    - `KeyValueRow` (`id`, `key`, `value`, `description`, `enabled`, `new()`, `with_description()`)
    - `ApiKeyLocation` (`Header`, `Query`), `AuthConfig` (`None`, `Bearer`, `Basic`, `ApiKey`)
    - `MultipartField`, `MultipartFieldValue` (`Text`, `File`)
    - `RequestBody` (`None`, `Json`, `Raw`, `FormUrlEncoded`, `Multipart`)
    - `RequestSpec` (`id`, `name`, `method`, `url`, `params`, `headers`, `auth`, `body`, `pre_request_script`, `post_response_script`, `timeout_ms`, `follow_redirects`, `new()`)
    - `TimingBreakdown` (`dns_ms`, `tcp_ms`, `tls_ms`, `ttfb_ms`, `transfer_ms`, `total_ms`)
    - `HeaderEntry`, `CookieEntry`, `ResponseData` (`body_bytes: bytes::Bytes`, `size_bytes`, `is_truncated_preview`, `temp_file_path`)
  - `core-http` ([lib.rs](file:///d:/projects/rustman/crates/core-http/src/lib.rs)):
    - `DEFAULT_MAX_IN_MEMORY_BYTES` (`2 * 1024 * 1024`)
    - `HttpEngineConfig` (`max_in_memory_bytes`, `temp_dir`, `default_timeout_ms`, `pool_max_idle_per_host`)
    - `HttpError` (`InvalidUrl`, `InvalidHeaderName`, `InvalidHeaderValue`, `RequestBuild`, `Timeout`, `Cancelled`, `Transport`, `BodyRead`, `MultipartFile`, `Io`)
    - `HttpEngine::new() -> Result<Self, HttpError>`
    - `HttpEngine::with_config(config: HttpEngineConfig) -> Result<Self, HttpError>`
    - `HttpEngine::max_in_memory_bytes(&self) -> usize`
    - `HttpEngine::execute(&self, spec: &RequestSpec, cancel: CancellationToken) -> Result<ResponseData, HttpError>`
- **Behavior & Caveats for Phase 03+**:
  - `HttpEngine` keeps two pooled `reqwest::Client` instances (`client` with up to 10 redirects, `no_redirect_client` with `Policy::none()`) to honor `RequestSpec::follow_redirects` without rebuilding clients.
  - Enabled query params and `AuthConfig::ApiKey { add_to: Query }` are appended to the URL without clobbering existing query parameters. Default `Content-Type` (`application/json` or `Raw::content_type`) is only added if the request does not already specify a `Content-Type` header.
  - Oversized responses (> `max_in_memory_bytes`) stream the full payload to a temp file (`rustman-response-<uuid>.tmp`) and keep a bounded preview in `ResponseData::body_bytes`. Cancelled/timed-out/errored spills clean up the temp file automatically; callers own deleting `temp_file_path` after consumption when `execute` returns `Ok`.
  - `dns_ms`, `tcp_ms`, and `tls_ms` are currently `None` because `reqwest` 0.12 does not expose raw socket phase timestamps without a custom connector; `ttfb_ms`, `transfer_ms`, and `total_ms` are measured via `tokio::time::Instant`.
  - `cargo` emits manifest-level unused-dependency hints for `chrono` and `serde_json` in `core-model` (retained for Phase 03 storage models / unit tests).

### Phase 03 Notes
- **Status**: Complete. `cargo fmt --check`, `cargo clippy --workspace --all-targets`, `cargo clippy -p core-model -p core-storage --all-targets -- -D warnings`, and `cargo test --workspace` (17 passed, 0 failed) all succeed.
- **Exact Locked Versions Added (`Cargo.lock`)**:
  - `serde_yaml_ng = "0.10.0"`
  - `rusqlite = "0.32.1"` (with `bundled` feature; `libsqlite3-sys = "0.30.1"`)
  - `tempfile = "3.27.0"` (dev-dependency for isolated storage tests)
  - `chrono = "0.4.46"` (reused from workspace dependencies)
- **Public API Summary**:
  - `core-model` ([lib.rs](file:///d:/projects/rustman/crates/core-model/src/lib.rs)):
    - `EnvVariable` (`id`, `key`, `value`, `is_secret`, `enabled`, `description`, `new()`, `secret()`)
    - `Environment` (`id`, `name`, `variables`, `new()`)
    - `CollectionFolder` (`id`, `name`, `description`, `items`, `new()`)
    - `CollectionItem` (`Folder(CollectionFolder)`, `Request(Box<RequestSpec>)`)
    - `Collection` (`id`, `name`, `description`, `items`, `new()`)
  - `core-storage` ([lib.rs](file:///d:/projects/rustman/crates/core-storage/src/lib.rs)):
    - `StorageError` (`Io`, `Yaml`, `Json`, `Sqlite`, `InvalidName`, `NotFound`, `InvalidPostman`)
    - `WorkspaceStore` ([workspace.rs](file:///d:/projects/rustman/crates/core-storage/src/workspace.rs)): `open()`, `root()`, `collections_dir()`, `environments_dir()`, `db_path()`, `list_environments()`, `load_environment()`, `save_environment()`, `delete_environment()`, `list_collections()`, `load_collection()`, `save_collection()`, `delete_collection()`, `save_request()`, `delete_request()`, plus `atomic_write()` and `sanitize_name()`.
    - Variable interpolation ([variables.rs](file:///d:/projects/rustman/crates/core-storage/src/variables.rs)): `VariableContext`, `ResolveResult`, `resolve_variables()`, `resolve_string()` with precedence `runtime > active > global`, built-in `{{$timestamp}}`, `{{$guid}}`, `{{$randomInt}}`, and deduplicated unresolved reporting.
    - SQLite WAL store ([sqlite.rs](file:///d:/projects/rustman/crates/core-storage/src/sqlite.rs)): `DEFAULT_HISTORY_CAP` (`500`), `HistoryEntry`, `StoredCookie`, `SqliteStore` (`open()`, `open_in_memory()`, `journal_mode()`, `history_cap()`, `set_history_cap()`, `record_history()`, `list_history()`, `delete_history_entry()`, `clear_history()`, `set_cookie()`, `get_cookies_for_domain()`, `list_all_cookies()`, `delete_cookie()`, `clear_cookies_for_domain()`, `clear_all_cookies()`).
    - Postman v2.1 importer ([postman.rs](file:///d:/projects/rustman/crates/core-storage/src/postman.rs)): `parse_postman_collection()`, `parse_postman_environment()`, `import_postman_collection()`, `import_postman_environment()`.
- **Behavior & Caveats for Phase 04+**:
  - YAML layout under `<workspace_root>/`: `collections/<slug>/collection.yaml` + per-request `.yaml` + nested `<folder>/folder.yaml`, `environments/<slug>.yaml` (`is_secret: bool`), and `rustman.db`. Default Windows path recorded in Phase 01 is `%APPDATA%\Rustman\workspace`.
  - All YAML writes use sibling temp file + `sync_all()` + rename via `atomic_write()`. `sanitize_name()` guards against Windows-illegal characters and reserved device names (`CON`, `PRN`, `AUX`, `NUL`, `COM1..9`, `LPT1..9`).
  - `resolve_variables()` skips disabled `EnvVariable` entries and disabled query/header/form/multipart rows so disabled placeholders do not emit spurious unresolved warnings.
  - `SqliteStore` runs `PRAGMA journal_mode=WAL; PRAGMA synchronous=NORMAL; PRAGMA foreign_keys=ON;` and enforces the rolling history cap in the same transaction as each insert.
  - `save_collection()` rebuilds the collection directory so renamed/deleted items do not leave orphan YAML files; for single-request edits in the UI, prefer `save_request()` / `delete_request()` to avoid rewriting the whole tree.
  - `app-ui` was not modified in Phase 03 (out of scope).
  - Removed unused `tracing` dependency from `crates/core-storage/Cargo.toml` to keep the crate manifest clean.

### Phase 04 Notes
- **Status**: Complete. `cargo fmt --check`, `cargo clippy --workspace --all-targets`, and `cargo test --workspace` (21 passed, 0 failed) all succeed.
- **Exact Dependencies Added to `crates/app-ui/Cargo.toml`**:
  - `tokio` (workspace), `tokio-util` (workspace), `uuid` (workspace)
- **Key Files & APIs**:
  - `crates/app-ui/src/theme.rs`: Added `backdrop`, `method_color(HttpMethod)`, `status_color(u16)`, `send_button_gradient()`, and `tint(Hsla, f32)` helpers on `ObsidianTheme`.
  - `crates/app-ui/src/runtime.rs`: Lazy multi-thread Tokio runtime (`runtime::handle()`) for executing `core-http` requests off the GPUI UI thread.
  - `crates/app-ui/src/state.rs`: `SidebarMode`, `RequestEditorTab`, `TabSource`, `RequestTab`, `PromptAction`, `default_workspace_dir()` (`%APPDATA%\Rustman\workspace`), `load_or_seed_workspace()` (seeds starter collection & environments when empty), `format_bytes()`, `truncate_chars()`, and recursive folder/request tree helpers.
  - `crates/app-ui/src/shell.rs`: `RustmanShell` with:
    - `44px` top titlebar & floating rounded request tab strip (color-coded method prefix, dirty cyan dot, close button, `+` new tab, environment dropdown from `core-storage`, `Ctrl+K` stub button, right-drawer toggle).
    - Resizable & collapsible `240px` left sidebar (`Collections` | `Envs` | `History`), collapsible tree, right-click context menus (`New Request`, `New Folder`, `Import Postman JSON` via `cx.prompt_for_paths`, `Rename`, `Delete`), inline Obsidian Glass prompt modal, and clickable SQLite history list.
    - `48px` centered Command URL Bar with colored HTTP method dropdown, `gpui_kit::component::input::Input` URL bar, active params count badge, and cyan→indigo gradient **Send** button (`Ctrl+Enter`) switching to **Cancel** via `CancellationToken`.
    - Resizable 3-pane split layout (`h_resizable` + `v_resizable`) with Request Editor placeholder, Response Viewer placeholder (status badge, error banner, unresolved `{{var}}` warning, 64 KB raw preview cap), and collapsible Code Snippet drawer placeholder.
    - `26px` bottom status bar with **zero** RAM/memory/CPU telemetry (`Workspace: Local · Ready` / `Sending...`, `Press Ctrl+K to open command palette`, `UTF-8 · JSON · Connected`).
  - `crates/app-ui/src/main.rs`: Applies dark Obsidian Glass colors to `gpui_kit::component::theme::Theme`, registers keybindings (`Ctrl+Enter`, `Ctrl+T`, `Ctrl+W`, `Ctrl+K`), and mounts `RustmanShell`.
- **Behavior & Caveats for Phase 05+**:
  - `core-http` requests resolve `{{var}}` placeholders from the active environment before execution and persist successful executions to `SqliteStore` history.
  - `syntax_key`, `syntax_number`, `syntax_punctuation`, `syntax_comment`, and `CODE_LINE_HEIGHT` in `theme.rs` remain reserved for Phase 06 syntax highlighting.
  - Interactive visual launch (`cargo run -p app-ui`) should be verified locally on Windows to inspect font fallback, split drag handles, and IME typing in the URL input.

### Phase 05 Notes
- **Status**: Complete. `cargo fmt --check`, `cargo clippy --workspace --all-targets` (zero warnings in Phase 05 files), and `cargo test --workspace` (26 passed, 0 failed) all succeed.
- **Dependencies Added**:
  - `crates/app-ui/Cargo.toml`: `serde_json.workspace = true` (reused locked `serde_json = "1.0.157"`).
- **Key Files & APIs**:
  - `crates/app-ui/src/request_editor.rs`: Pure, unit-tested helpers:
    - `split_url_parts()`, `parse_url_query_params()`, `sync_url_with_params()` (two-way URL ↔ Params sync preserving `{{var}}` tokens, `#fragment`, disabled rows, and matching row IDs/descriptions).
    - `format_kv_bulk()`, `parse_kv_bulk()` (`key: value` multi-line Bulk Edit with `# ` prefix for disabled rows).
    - `validate_json()`, `prettify_json()`, `ensure_json_content_type()`.
  - `crates/app-ui/src/editor_panel.rs`: `RequestEditorInputs`, `KvTableKind`, `ScriptKind`, `KvRowInputs`, `MultipartRowInputs`, and `RustmanShell` methods:
    - Editor tab strip: `Params (N)`, `Headers (N)`, `Authorization`, `Body` (labeled `Body (JSON)` / `(Raw)` / `(Form)` / `(Multipart)` when active), `Scripts`, `Settings`, plus `Ctrl+S` save indicator button.
    - Reusable Key-Value table (`Params`, `Headers`, `x-www-form-urlencoded`) using `gpui_kit::component::switch::Switch` (`accent_cyan` active), `Key` | `Value` | `Description` | Delete, `+ Add ...` row, and `Bulk Edit` `Textarea` toggle.
    - `Authorization`: `No Auth`, `Bearer Token`, `Basic Auth`, `API Key` (`Header` / `Query`), `{{var}}` support, and secret masking toggle (`set_masked`).
    - `Body`: `None`, `JSON` (`Editor` with line numbers, `Prettify`, inline validation, automatic `Content-Type: application/json` header sync), `Raw` (`Content-Type` input + `Editor`), `x-www-form-urlencoded`, and `multipart/form-data` (Text / File toggle + `cx.prompt_for_paths` picker + description field).
    - `Scripts`: Pre-request & Post-response `Editor` panels persisting script text (QuickJS execution arrives in Phase 07).
    - `Settings`: validated `Timeout (ms)` input + `Follow Redirects` `Switch`.
    - `save_active_request()` bound to `Ctrl+S` / `Cmd+S`: persists atomically via `core-storage` (`WorkspaceStore::save_collection`), promotes `Scratch`/`HistorySnapshot` tabs into the first collection, and clears the tab's dirty dot.
  - `crates/app-ui/src/state.rs`: Added `RequestEditorTab::Scripts`.
  - `crates/app-ui/src/shell.rs`: Wired `SaveRequest` action, `RequestEditorInputs`, `pending_url_sync` / `pending_params_sync` loop-free sync flush in `render()`, and replaced the Phase 04 editor placeholder with `self.render_request_editor(cx)`.
- **Behavior & Caveats for Phase 06+**:
  - Two-way URL ↔ Params sync uses `pending_url_sync` / `pending_params_sync` flushed at the start of `Render::render` so `InputState::set_value` always has `&mut Window` and avoids subscription feedback loops.
  - `core-codegen` and `core-script` remain unused workspace deps in `app-ui` until Phases 06 and 07.
  - `syntax_key`, `syntax_number`, `syntax_punctuation`, `syntax_comment`, and `CODE_LINE_HEIGHT` in `theme.rs` remain reserved for Phase 06.

### Phase 06 Notes
- **Status**: Complete. `cargo fmt --check`, `cargo clippy --workspace --all-targets` (zero warnings in Phase 06 files), and `cargo test --workspace` (35 passed, 0 failed) all succeed.
- **Dependencies Added**: None (reused existing workspace dependencies; `core-codegen` uses zero-extra-dep percent-encoding and Base64 helpers).
- **Key Files & APIs**:
  - `crates/core-codegen/src/lib.rs`:
    - `SnippetLanguage` (`Curl`, `RustReqwest`, `JavaScriptFetch`, `PythonRequests`, `ALL`, `label()`, `short_label()`).
    - `build_full_url(&RequestSpec)` (merges enabled query params and `AuthConfig::ApiKey { add_to: Query }`, preserving `{{var}}` tokens and `#fragment`).
    - `build_effective_headers(&RequestSpec)` (enabled headers + Bearer/Basic/ApiKey auth + default `Content-Type` for JSON/Raw/FormUrlEncoded).
    - `generate_snippet(&RequestSpec, SnippetLanguage) -> String` (multi-line `\`-continued cURL with shell/quote escaping, Rust `reqwest` with `Cargo.toml` hint & collision-free raw strings, JS `fetch`, Python `requests`).
    - 7 unit tests in `core-codegen`.
  - `crates/app-ui/src/response_model.rs`:
    - `ResponseTab` (`Body`, `Headers`, `Cookies`, `TestResults`, `Timing`), `ResponseBodyMode` (`Json`, `Raw`), `TokenKind`, `SyntaxSpan`, `ResponseLine`.
    - `ParsedResponseBody::from_bytes(body_bytes, content_type, is_truncated)`: parses & flattens JSON into syntax-colored, foldable lines with cached `visible_json_indices` and lowercase search text; gracefully falls back to Raw lines for non-JSON or truncated payloads.
    - `toggle_fold()`, `find_matches()` (case-insensitive), `copy_text()`.
  - `crates/app-ui/src/response_panel.rs`:
    - Runs `ParsedResponseBody::from_bytes` off the UI thread via `runtime::handle()` + `tokio::task::spawn_blocking`.
    - Header bar with compact timing chips (`DNS`, `TCP`, `TLS`, `TTFB`) and color-coded status summary pill (`200 OK · 42 ms · 4.5 KB`).
    - Tabs: `Body`, `Headers (N)`, `Cookies (N)`, `Test Results` (placeholder for Phase 07), `Timing` (proportional horizontal bars).
    - Virtualized `Body` viewer via `gpui_kit::uniform_list` with line numbers, fold chevrons (`>` / `v`), Obsidian Glass syntax colors, `JSON`/`Raw` toggle, `Copy` with transient `Copied!` feedback, in-response search (`Ctrl+F` / `Cmd+F` with Prev/Next and match counter), and >2 MB truncated banner with `Save to File` (`cx.prompt_for_new_path`).
  - `crates/app-ui/src/snippet_drawer.rs`:
    - Live right Code Snippet Drawer resolving `{{var}}` from the active environment and calling `core-codegen::generate_snippet`.
    - Language dropdown (`Button::dropdown_menu_with_anchor`), `Copy` button with transient `Copied!` feedback, collapse button (`PanelRightClose`), and syntax-colored scrollable code view.
  - `crates/app-ui/src/state.rs`: Added `parsed_body: Option<Arc<ParsedResponseBody>>`, `parsing_response`, `response_search_matches`, `response_search_index` on `RequestTab`.
  - `crates/app-ui/src/shell.rs` & `crates/app-ui/src/main.rs`: Registered `FocusResponseSearch` (`Ctrl+F` / `Cmd+F`), wired `spawn_response_parse`, replaced Phase 04 placeholders with `render_response_viewer` and `render_right_drawer`.
- **Behavior & Caveats for Phase 07+**:
  - `Test Results` tab is wired as a clean placeholder waiting for QuickJS execution (`core-script`) in Phase 07.
  - `CODE_LINE_HEIGHT` in `theme.rs` and `core-script` dep in `app-ui/Cargo.toml` remain unused until Phase 07.
  - Interactive launch (`cargo run -p app-ui`) should be verified locally to confirm scrolling/folding feel on 1–2 MB JSON responses and native `Save to File` dialog behavior on Windows.

### Phase 07 Notes
- **Status**: Complete. `cargo fmt --check`, `cargo clippy --workspace --all-targets` (zero warnings in Phase 07 files), and `cargo test --workspace` (42 passed, 0 failed) all succeed.
- **Exact Locked Versions Added (`Cargo.lock`)**:
  - `rquickjs = "0.11.0"` (`rquickjs-core = "0.11.0"`, `rquickjs-sys = "0.11.0"`, features: `array-buffer`)
  - `relative-path = "2.1.0"`
- **Public API Summary**:
  - `core-script` ([lib.rs](file:///d:/projects/rustman/crates/core-script/src/lib.rs)):
    - `DEFAULT_TIMEOUT_MS` (`2_000`), `DEFAULT_MEMORY_LIMIT_BYTES` (`16 MiB`), `ScriptLimits`
    - `ScriptResponse::from_response_data(&ResponseData)`
    - `ScriptLogLevel`, `ScriptLogEntry`, `TestCaseResult`, `ScriptRunResult` (`summary_counts()`)
    - `env_to_map(Option<&Environment>) -> BTreeMap<String, String>`
    - `run_script(source, env_vars, response, limits) -> ScriptRunResult`
    - Exposes global `rustman` and Postman-compatible `pm` alias: `environment.{get,set,has,unset}`, `response.{code,status,responseTime,time,headers,text(),json(),to.have.status()}`, `test(name, fn)`, `expect(val).{to,not}.{equal,eql,match,include,have.status,be.below,be.above,be.a,be.ok}`, and `console.{log,warn,error}`.
    - 5 unit tests (no-op empty script, pass/fail assertions, `pm.*` alias + env mutation + `console.log`, infinite-loop timeout, syntax error).
  - `app-ui`:
    - [command_palette.rs](file:///d:/projects/rustman/crates/app-ui/src/command_palette.rs): `PaletteCommand`, `PaletteItem`, `fuzzy_score()`, floating `Ctrl+K` Command Palette overlay with autofocused input, keyboard navigation (`↑`, `↓`, `Enter`, `Esc`), and fuzzy search across saved requests, environments, and built-in actions (`New Request`, `Import Postman Collection`, `Toggle Code Snippet`, `Open Environment Manager`, `Open Settings`).
    - [env_manager.rs](file:///d:/projects/rustman/crates/app-ui/src/env_manager.rs): `EnvVarType`, `infer_env_var_type()`, `EnvManagerState`, right-drawer Environment Variables table (`Key`, `Value`, `Type`: `String | Secret | Number | Boolean`, eye/mask toggle for secrets, `+ Add Variable`, delete row, immediate YAML persistence via `WorkspaceStore::save_environment`).
    - [response_panel.rs](file:///d:/projects/rustman/crates/app-ui/src/response_panel.rs): `Test Results (X/Y Passed)` tab with `[PASS]` (emerald) / `[FAIL]` (red) badges, failure messages, durations, summary line, pre/post script errors, and captured `console.*` output.
    - [snippet_drawer.rs](file:///d:/projects/rustman/crates/app-ui/src/snippet_drawer.rs): Segmented right drawer header switching between `Snippet` and `Environment`.
    - [shell.rs](file:///d:/projects/rustman/crates/app-ui/src/shell.rs): Pre-request and post-response QuickJS execution off the UI thread (`tokio::task::spawn_blocking`), applying & persisting `updated_env_vars` to the active environment, auto-switching to `Test Results` when tests run, and wiring `Ctrl+K` + titlebar trigger.
- **Behavior & Caveats for Phase 08**:
  - `rquickjs` uses an `AtomicBool` `collecting` flag inside the interrupt handler to avoid re-entrant `RefCell` borrows when calling `__rustman_collect()` after a timeout or exception.
  - `CODE_LINE_HEIGHT` in `theme.rs` and manifest-level `chrono`/`serde_json` hints in `core-model` remain minor pre-existing warnings.
  - Interactive launch (`cargo run -p app-ui`) should be verified locally on Windows for `Ctrl+K` focus/IME handling, secret masking eye toggle, and live script execution UX.

### Phase 08 Notes
- **Status**: Complete. `cargo fmt --check`, `cargo clippy --workspace --all-targets -- -D warnings` (zero warnings), `cargo test --workspace` (45 passed, 0 failed), and `cargo build --release -p app-ui` (zero warnings) all succeed.
- **Exact Locked Versions Added (`Cargo.lock`)**:
  - `winres = "0.1.12"` (under `[target.'cfg(windows)'.build-dependencies]` in `crates/app-ui/Cargo.toml`)
  - `toml = "0.5.11"` (transitive build dependency of `winres`)
  - Reused locked `serde = "1.0.230"` (runtime) and `bytes = "1.12.2"` (dev-dependency) in `crates/app-ui/Cargo.toml`.
- **Key Changes & Artifacts**:
  - **Runtime Memory Hygiene** ([state.rs](file:///d:/projects/rustman/crates/app-ui/src/state.rs), [shell.rs](file:///d:/projects/rustman/crates/app-ui/src/shell.rs)):
    - Added `TAB_SUSPEND_AFTER` (`5 min`), `RequestTab::last_active_at`, `RequestTab::suspend_parsed_state()`, and `RequestTab::needs_lazy_reparse()`; background tabs inactive > 5 minutes drop `parsed_body` and `response_search_matches` while preserving raw `response` bytes / `temp_file_path` and lazily re-parsing on focus (`select_tab`).
    - Added `RequestTab::set_response()` and `impl Drop for RequestTab` to delete spilled `>2 MB` temp files automatically when responses are replaced or tabs close.
    - Verified `save_response_to_file()` copies from `temp_file_path` on a background executor without loading the full payload into RAM.
  - **Cold Startup & Session Persistence** ([session.rs](file:///d:/projects/rustman/crates/app-ui/src/session.rs), [shell.rs](file:///d:/projects/rustman/crates/app-ui/src/shell.rs)):
    - Deferred SQLite history loading (`spawn_initial_history_load`) off the UI thread after startup so the first frame paints without waiting on history queries.
    - QuickJS runtimes remain lazily created per script execution off the UI thread.
    - Added atomic `session.json` persistence (`SessionState::load` / `save_atomic`) saving open tabs (dirty inline specs only), active tab index, active environment ID, and sidebar/drawer state on mutations and `Drop for RustmanShell`.
  - **Windows Release Build & Hygiene** ([main.rs](file:///d:/projects/rustman/crates/app-ui/src/main.rs), [build.rs](file:///d:/projects/rustman/crates/app-ui/build.rs), [rustman.ico](file:///d:/projects/rustman/crates/app-ui/assets/rustman.ico)):
    - Added `#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]` to suppress the console window in release builds.
    - Generated multi-size Obsidian Glass icon (`16/32/48/64/256px` `rustman.ico`) and embedded icon + version metadata via `winres`.
    - Fixed `APP_VERSION` to derive from `env!("CARGO_PKG_VERSION")` (`v0.1.0`) to match binary metadata.
    - Removed unused `CODE_LINE_HEIGHT` (`theme.rs`) and unused `chrono` (`core-model/Cargo.toml`) warnings.
    - Final UI audit confirmed **zero** RAM/memory/CPU telemetry anywhere in `app-ui`.
  - **Packaging & Docs**:
    - [scripts/package-windows.ps1](file:///d:/projects/rustman/scripts/package-windows.ps1) builds and packages `rustman.exe`, `USER_GUIDE.md`, and `README.md` into `dist/rustman-v0.1.0-windows-x64.zip`.
    - [USER_GUIDE.md](file:///d:/projects/rustman/USER_GUIDE.md) documents shortcuts, Postman v2.1 import, local data layout, QuickJS scripting, `>2 MB` response handling, and Vietnamese IME tips.
- **Release Output**:
  - Binary: `target\release\app-ui.exe` (**24.57 MB**)
  - Portable Archive: `dist\rustman-v0.1.0-windows-x64.zip` (**10.65 MB**)
- **Manual Interactive QA Still Recommended**:
  - Launch `dist\rustman-v0.1.0-windows-x64.zip` (`rustman.exe`) interactively on Windows 10/11 to confirm no console window, cold-start time < 1 s, and idle Working Set in Task Manager.
  - Exercise Vietnamese IME (Unikey / EVKey — Telex & VNI) in the URL bar, Params table, JSON body editor, and Command Palette (`Ctrl+K`).
  - Run a 20-tab open/close + 50 large JSON request soak test while observing Working Set recovery in Task Manager.
  - Note: `cargo test --workspace` still emits a single non-fatal manifest hint for `serde_json` in `core-model/Cargo.toml` (used in `core-model` unit tests).
