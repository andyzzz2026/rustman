# Handoff: Collection Runner & Performance Testing — Phase 2

> Use this document to start a fresh conversation for **Phase 2** of Rustman's Collection Runner & Performance (Load) Testing feature without carrying over Phase 1 context.

## 1. What Phase 1 Already Built (Verified & Passing)

All Phase 1 code is merged, formatted, clippy-clean (0 new warnings), and passing `cargo test --workspace` (66 tests).

| Crate / File | Implemented Capabilities |
| :--- | :--- |
| `crates/core-http/src/lib.rs` | `ExecuteOptions { discard_body: bool }` and `HttpEngine::execute_with_options` (drains stream to measure exact TTFB/transfer/bytes without buffering or spilling temp files). |
| `crates/core-runner/src/config.rs` | `RequestRole` (`Setup`, `Main`, `Teardown` — enum already defined!), `RunnerRequestItem`, `LoadProfile` (`Fixed`, `RampUp`), `FunctionalConfig`, `PerformanceConfig` (`run_scripts: bool` default `false`), `RunMode`, `RunnerConfig`, `flatten_collection_requests`, `flatten_folder_requests`. |
| `crates/core-runner/src/metrics.rs` | `LatencyHistogram` (O(1) constant memory, 1ms resolution < 1s, <1% error up to 600s), `FunctionalItemResult`, `FunctionalReport`, `TimeSeriesBucket`, `RequestMetricsSummary`, `ErrorSummary`, `PerformanceReport`, `RunnerProgressSnapshot`. |
| `crates/core-runner/src/engine.rs` | `RunnerEngine::run` with `run_functional` (iterations, delay, `stop_on_error`, `persist_env_updates`, QuickJS pre/post scripts) and `run_performance` (VU scheduler scaling up/down per second via `LoadProfile::target_vus_at`, `mpsc` sample aggregator, 4 Hz `watch` snapshots, `CancellationToken`). |
| `crates/app-ui/src/state.rs` | `ActiveWorkspaceView::Runner(Uuid)`, `RunnerTab`, `RunnerViewMode`, `PerfResultTab`, `FunctionalResultFilter`. |
| `crates/app-ui/src/runner_panel.rs` | Full Obsidian Glass `[RUN]` workspace view: 2-column Config (`Run order` switches/up-down/Reset + `Run type` Functional/Performance, `Fixed`/`Ramp up`, `Load Profile Preview` chart, `Run scripts` toggle) + Live/Completed Results (KPI cards, Live Throughput & p95 charts, `TableId::RunnerBreakdown` resizable table, Errors tab). |
| `crates/app-ui/src/shell.rs`, `command_palette.rs`, `main.rs`, `runtime.rs`, `data_table.rs` | `[RUN]` top tabs, `Run Collection` / `Run Folder` sidebar context menus, `Open Collection Runner` Command Palette command, `Play` icon asset, scaled Tokio worker threads (`clamp(2, 8)`). |

### Locked Design Decisions from Phase 1
- **QuickJS scripts in Performance Mode**: Default **OFF** (`run_scripts: false`) with a UI toggle.
- **Runner History**: Session-scoped in memory (NOT persisted to SQLite) + on-demand **Export Report (JSON / CSV)** in Phase 2.
- **Hard Constraint (`AGENTS.md`)**: NEVER render RAM/CPU/thread telemetry anywhere in UI.

---

## 2. Phase 2 Scope (Remaining Tasks)

### A. `core-runner` Additions
1. **`Spike` & `Peak` Load Profiles** (`crates/core-runner/src/config.rs`):
   - Add variants to `LoadProfile`:
     - `Spike { base_vus: u32, spike_start_secs: u64, spike_duration_secs: u64 }`
     - `Peak { ramp_up_secs: u64, hold_secs: u64, ramp_down_secs: u64 }`
   - Implement `label()` and `target_vus_at(...)` for both (the VU scheduler and UI preview chart already consume `target_vus_at` and `preview_points` automatically!).
   - Add unit tests in `crates/core-runner/tests/runner_engine.rs`.

2. **`+ Setup` & `+ Teardown` Lifecycle Execution** (`crates/core-runner/src/engine.rs`):
   - `RequestRole::Setup` and `RequestRole::Teardown` already exist in `config.rs`.
   - In `run_functional`: execute enabled `Setup` requests once before iteration 1 (propagating env updates), execute `Main` requests across iterations, and execute enabled `Teardown` requests once at the end (even on `stop_on_error`, unless cancelled).
   - In `run_performance`: execute enabled `Setup` requests once before spawning VUs (sharing any `pm.environment.set` mutations like auth tokens into `base_env_map` for all VUs), then execute `Teardown` once after VUs drain.
   - Add integration tests verifying Setup -> Main -> Teardown order and shared token propagation.

3. **`Iteration Data` (CSV / JSON Data-Driven Testing)** (`crates/core-runner/src/data_file.rs` — NEW):
   - Parse `.csv` (header row + quoted field handling) and `.json` (array of JSON objects) into `IterationData { file_name: String, rows: Vec<HashMap<String, String>> }`.
   - Add `pub iteration_data: Option<IterationData>` to `RunnerConfig`.
   - In `run_functional`: row `(iter_idx - 1) % rows.len()` overlays `VariableContext::runtime_vars`.
   - In `run_performance`: atomic round-robin counter `AtomicUsize` picks the next row per VU iteration and overlays `VariableContext::runtime_vars`.
   - Add unit tests for CSV (quoted commas/escapes) & JSON parsing + integration test with `{{var}}` substitution.

4. **SLA Thresholds (`Pass test if`)** (`crates/core-runner/src/config.rs`, `metrics.rs`, `engine.rs`):
   - Add `PerformanceThreshold { metric: ThresholdMetric, op: ThresholdOp, value: f64 }` to `PerformanceConfig`:
     - `ThresholdMetric`: `AvgResponseTimeMs`, `P90ResponseTimeMs`, `P95ResponseTimeMs`, `P99ResponseTimeMs`, `ErrorRatePercent`, `MinThroughputRps`.
     - `ThresholdOp`: `LessThan`, `LessThanOrEqual`, `GreaterThan`, `GreaterThanOrEqual`.
   - Add `ThresholdEvaluation { threshold, actual_value, passed }` and `pub threshold_results: Vec<ThresholdEvaluation>` to `PerformanceReport`.
   - Evaluate thresholds in `build_performance_report` and test PASS/FAIL cases.

5. **Report Export (JSON & CSV)** (`crates/core-runner/src/export.rs` — NEW):
   - `export_snapshot_json(config: &RunnerConfig, snapshot: &RunnerProgressSnapshot) -> Result<String, serde_json::Error>`
   - `export_snapshot_csv(snapshot: &RunnerProgressSnapshot) -> String` (for Functional: per-item rows; for Performance: per-request breakdown + summary).

### B. `app-ui` Additions (`crates/app-ui/src/runner_panel.rs` & `state.rs`)
1. **Load Profile Dropdown & Inputs**: Add `Spike` and `Peak` options + numeric `InputState`s (`base_vus`, `spike_start_secs`, `spike_duration_secs`, `hold_secs`, `ramp_down_secs`) synced via `sync_runner_inputs`. Preview chart updates automatically.
2. **Setup / Teardown Controls**: In `Run order` left column, add role pill (`SETUP` / `MAIN` / `TEARDOWN`) clickable to cycle or select role on each request, plus header filter/hint.
3. **Iteration Data Picker**: Add `Iteration data` section in right column with file picker (`cx.prompt_for_paths` for `.csv` / `.json`), displaying filename + row count + column preview + `Clear` button.
4. **`Pass test if` (SLA Thresholds)**: Collapsible section in Performance config to add/remove threshold rules, and display overall `SLA PASS` / `SLA FAIL` badge + per-rule breakdown in Performance Results.
5. **Export Report Button**: In Runner top toolbar (when results exist), add `Export JSON` / `Export CSV` dropdown using native save prompt (`cx.prompt_for_new_path`) writing via `core_storage::atomic_write`.

---

## 3. Suggested Prompt to Start Phase 2

> Read `AGENTS.md`, `DESIGN_SYSTEM.md`, and `docs/RUNNER_PHASE2_HANDOFF.md`, then implement Phase 2 of the Collection Runner & Performance Testing feature (`Spike`/`Peak` profiles, `Setup`/`Teardown` hooks, CSV/JSON `Iteration data`, `Pass test if` SLA thresholds, and JSON/CSV Report Export). Run the full verification gate (`cargo fmt --check`, `cargo clippy --workspace --all-targets`, `cargo test --workspace`) and update `PROGRESS.md` when done.
