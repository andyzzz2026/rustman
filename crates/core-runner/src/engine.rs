//! Execution engine for Functional and Performance (Load) collection runs.

use std::collections::{BTreeMap, HashMap};
use std::sync::Arc;
use std::sync::atomic::{AtomicU32, AtomicUsize, Ordering};
use std::time::Duration;

use core_http::{ExecuteOptions, HttpEngine, HttpEngineConfig, HttpError};
use core_model::{Environment, HttpMethod};
use core_script::{ScriptLimits, ScriptResponse, env_to_map, run_script};
use core_storage::{VariableContext, resolve_variables};
use tokio::sync::{mpsc, watch};
use tokio::time::Instant;
use tokio_util::sync::CancellationToken;
use uuid::Uuid;

use crate::config::{
    FunctionalConfig, PerformanceConfig, PerformanceThreshold, RunMode, RunnerConfig,
    RunnerRequestItem, ThresholdMetric,
};
use crate::data_file::IterationData;
use crate::metrics::{
    ErrorSummary, FunctionalItemResult, FunctionalReport, LatencyHistogram, PerformanceReport,
    RequestMetricsSummary, RunnerProgressSnapshot, ThresholdEvaluation, TimeSeriesBucket,
};

/// Maximum concurrent virtual users allowed in a single local Performance run.
pub const MAX_VIRTUAL_USERS: u32 = 500;

/// Maximum duration in seconds allowed in a single Performance run (60 minutes).
pub const MAX_DURATION_SECS: u64 = 3_600;

/// Maximum per-second latency samples retained for 1-second p95 calculation.
const MAX_SECOND_SAMPLES: usize = 4_096;

/// Errors returned before or during runner startup.
#[derive(Debug, thiserror::Error)]
pub enum RunnerError {
    #[error("no enabled requests selected for runner")]
    NoEnabledRequests,
    #[error("failed to initialize HTTP engine: {0}")]
    HttpInit(#[from] HttpError),
}

/// Stateless orchestrator that executes a [`RunnerConfig`] and publishes live
/// [`RunnerProgressSnapshot`] updates over a `tokio::sync::watch` channel.
pub struct RunnerEngine;

impl RunnerEngine {
    /// Executes `config` in either Functional or Performance mode.
    ///
    /// Live snapshots are published to `progress_tx` (at ~4 Hz in Performance mode and
    /// after every request in Functional mode). Returns the final snapshot on completion
    /// or cancellation.
    pub async fn run(
        config: RunnerConfig,
        active_env: Option<Environment>,
        cancel: CancellationToken,
        progress_tx: watch::Sender<RunnerProgressSnapshot>,
    ) -> Result<RunnerProgressSnapshot, RunnerError> {
        let setup_items: Vec<RunnerRequestItem> = config
            .enabled_setup_requests()
            .into_iter()
            .cloned()
            .collect();
        let main_items: Vec<RunnerRequestItem> = config
            .enabled_main_requests()
            .into_iter()
            .cloned()
            .collect();
        let teardown_items: Vec<RunnerRequestItem> = config
            .enabled_teardown_requests()
            .into_iter()
            .cloned()
            .collect();
        if main_items.is_empty() {
            return Err(RunnerError::NoEnabledRequests);
        }

        let iteration_data = config.iteration_data;

        match config.mode {
            RunMode::Functional(func_cfg) => {
                Self::run_functional(
                    setup_items,
                    main_items,
                    teardown_items,
                    func_cfg,
                    active_env,
                    iteration_data,
                    cancel,
                    progress_tx,
                )
                .await
            }
            RunMode::Performance(perf_cfg) => {
                Self::run_performance(
                    setup_items,
                    main_items,
                    teardown_items,
                    perf_cfg,
                    active_env,
                    iteration_data,
                    cancel,
                    progress_tx,
                )
                .await
            }
        }
    }

    #[allow(clippy::too_many_arguments)]
    async fn execute_functional_item(
        http: &HttpEngine,
        item: &RunnerRequestItem,
        iter_idx: u32,
        active_env: Option<&Environment>,
        runtime_env: &mut BTreeMap<String, String>,
        updated_env_vars: &mut BTreeMap<String, String>,
        data_row: Option<&HashMap<String, String>>,
        cancel: &CancellationToken,
    ) -> Option<FunctionalItemResult> {
        if cancel.is_cancelled() {
            return None;
        }

        // 1. Pre-request script
        if !item.spec.pre_request_script.trim().is_empty() {
            let pre_res = run_script(
                &item.spec.pre_request_script,
                runtime_env,
                None,
                ScriptLimits::default(),
            );
            for (k, v) in pre_res.updated_env_vars {
                runtime_env.insert(k.clone(), v.clone());
                updated_env_vars.insert(k, v);
            }
        }

        // 2. Resolve {{var}} using current runtime env overlay + iteration data row
        let mut runtime_map: HashMap<String, String> = runtime_env
            .iter()
            .map(|(k, v)| (k.clone(), v.clone()))
            .collect();
        if let Some(row) = data_row {
            for (k, v) in row {
                runtime_map.insert(k.clone(), v.clone());
            }
        }
        let var_ctx = VariableContext {
            global_env: None,
            active_env,
            runtime_vars: Some(&runtime_map),
        };
        let resolved = resolve_variables(&item.spec, &var_ctx);

        // 3. Execute HTTP request
        let req_started = Instant::now();
        let exec_res = http.execute(&resolved.spec, cancel.clone()).await;

        let item_result = match exec_res {
            Ok(resp) => {
                let script_res = if !item.spec.post_response_script.trim().is_empty() {
                    let script_resp = ScriptResponse::from_response_data(&resp);
                    let res = run_script(
                        &item.spec.post_response_script,
                        runtime_env,
                        Some(&script_resp),
                        ScriptLimits::default(),
                    );
                    for (k, v) in &res.updated_env_vars {
                        runtime_env.insert(k.clone(), v.clone());
                        updated_env_vars.insert(k.clone(), v.clone());
                    }
                    Some(res)
                } else {
                    None
                };

                let (tests, script_err) = match script_res {
                    Some(res) => (res.tests, res.error),
                    None => (Vec::new(), None),
                };

                let tests_all_passed = tests.iter().all(|t| t.passed);
                let http_ok = resp.status < 400;
                let passed = script_err.is_none()
                    && if tests.is_empty() {
                        http_ok
                    } else {
                        tests_all_passed
                    };

                // Clean up any spilled temp file immediately (runner doesn't display full body)
                if let Some(path) = resp.temp_file_path.as_ref() {
                    let _ = tokio::fs::remove_file(path).await;
                }

                FunctionalItemResult {
                    iteration: iter_idx,
                    role: item.role,
                    request_id: item.id,
                    name: item.name.clone(),
                    method: resolved.spec.method,
                    url: resolved.spec.url,
                    status: Some(resp.status),
                    status_text: resp.status_text,
                    duration_ms: resp.timing.total_ms,
                    size_bytes: resp.size_bytes,
                    tests,
                    error: script_err,
                    passed,
                }
            }
            Err(HttpError::Cancelled) => return None,
            Err(err) => FunctionalItemResult {
                iteration: iter_idx,
                role: item.role,
                request_id: item.id,
                name: item.name.clone(),
                method: resolved.spec.method,
                url: resolved.spec.url,
                status: None,
                status_text: String::new(),
                duration_ms: req_started.elapsed().as_millis() as u64,
                size_bytes: 0,
                tests: Vec::new(),
                error: Some(err.to_string()),
                passed: false,
            },
        };

        Some(item_result)
    }

    fn record_functional_item(
        report: &mut FunctionalReport,
        item_result: FunctionalItemResult,
        started: Instant,
        updated_env_vars: &BTreeMap<String, String>,
        cancel: &CancellationToken,
        progress_tx: &watch::Sender<RunnerProgressSnapshot>,
    ) -> bool {
        report.total_requests += 1;
        if item_result.passed {
            report.passed_requests += 1;
        } else {
            report.failed_requests += 1;
        }
        for tc in &item_result.tests {
            report.total_tests += 1;
            if tc.passed {
                report.passed_tests += 1;
            } else {
                report.failed_tests += 1;
            }
        }
        let item_failed = !item_result.passed;
        report.items.push(item_result);
        report.duration_ms = started.elapsed().as_millis() as u64;
        report.updated_env_vars = updated_env_vars.clone();

        let _ = progress_tx.send(RunnerProgressSnapshot {
            is_running: true,
            cancelled: cancel.is_cancelled(),
            elapsed_ms: report.duration_ms,
            active_vus: 1,
            functional: Some(report.clone()),
            performance: None,
        });
        item_failed
    }

    #[allow(clippy::too_many_arguments)]
    async fn run_functional(
        setup_items: Vec<RunnerRequestItem>,
        main_items: Vec<RunnerRequestItem>,
        teardown_items: Vec<RunnerRequestItem>,
        cfg: FunctionalConfig,
        active_env: Option<Environment>,
        iteration_data: Option<IterationData>,
        cancel: CancellationToken,
        progress_tx: watch::Sender<RunnerProgressSnapshot>,
    ) -> Result<RunnerProgressSnapshot, RunnerError> {
        let http = HttpEngine::new()?;
        let iterations = cfg.iterations.max(1);
        let started = Instant::now();

        let mut runtime_env: BTreeMap<String, String> = env_to_map(active_env.as_ref());
        let mut updated_env_vars: BTreeMap<String, String> = BTreeMap::new();

        let mut report = FunctionalReport {
            total_iterations: iterations,
            ..Default::default()
        };

        let _ = progress_tx.send(RunnerProgressSnapshot {
            is_running: true,
            cancelled: false,
            elapsed_ms: 0,
            active_vus: 1,
            functional: Some(report.clone()),
            performance: None,
        });

        let mut abort_main = false;

        // Phase A: Setup hooks (run once before iteration 1)
        for item in &setup_items {
            let Some(res) = Self::execute_functional_item(
                &http,
                item,
                0,
                active_env.as_ref(),
                &mut runtime_env,
                &mut updated_env_vars,
                None,
                &cancel,
            )
            .await
            else {
                abort_main = true;
                break;
            };
            let failed = Self::record_functional_item(
                &mut report,
                res,
                started,
                &updated_env_vars,
                &cancel,
                &progress_tx,
            );
            if failed && cfg.stop_on_error {
                abort_main = true;
                break;
            }
        }

        // Phase B: Main requests across iterations
        if !abort_main {
            'outer: for iter_idx in 1..=iterations {
                let data_row = iteration_data
                    .as_ref()
                    .and_then(|d| d.row_for_index((iter_idx - 1) as usize));

                for (req_idx, item) in main_items.iter().enumerate() {
                    let Some(res) = Self::execute_functional_item(
                        &http,
                        item,
                        iter_idx,
                        active_env.as_ref(),
                        &mut runtime_env,
                        &mut updated_env_vars,
                        data_row,
                        &cancel,
                    )
                    .await
                    else {
                        break 'outer;
                    };

                    let failed = Self::record_functional_item(
                        &mut report,
                        res,
                        started,
                        &updated_env_vars,
                        &cancel,
                        &progress_tx,
                    );
                    if failed && cfg.stop_on_error {
                        break 'outer;
                    }

                    // Delay between requests (skip after very last request)
                    let is_last = iter_idx == iterations && req_idx + 1 == main_items.len();
                    if cfg.delay_ms > 0 && !is_last {
                        tokio::select! {
                            biased;
                            () = cancel.cancelled() => break 'outer,
                            () = tokio::time::sleep(Duration::from_millis(cfg.delay_ms)) => {}
                        }
                    }
                }

                report.completed_iterations = iter_idx;
            }
        }

        // Phase C: Teardown hooks (run once at end, even after stop_on_error, unless cancelled)
        if !cancel.is_cancelled() {
            for item in &teardown_items {
                let Some(res) = Self::execute_functional_item(
                    &http,
                    item,
                    report.completed_iterations,
                    active_env.as_ref(),
                    &mut runtime_env,
                    &mut updated_env_vars,
                    None,
                    &cancel,
                )
                .await
                else {
                    break;
                };
                Self::record_functional_item(
                    &mut report,
                    res,
                    started,
                    &updated_env_vars,
                    &cancel,
                    &progress_tx,
                );
            }
        }

        report.duration_ms = started.elapsed().as_millis() as u64;
        report.updated_env_vars = updated_env_vars;

        let final_snapshot = RunnerProgressSnapshot {
            is_running: false,
            cancelled: cancel.is_cancelled(),
            elapsed_ms: report.duration_ms,
            active_vus: 0,
            functional: Some(report),
            performance: None,
        };
        let _ = progress_tx.send(final_snapshot.clone());
        Ok(final_snapshot)
    }

    #[allow(clippy::too_many_arguments)]
    async fn run_performance(
        setup_items: Vec<RunnerRequestItem>,
        main_items: Vec<RunnerRequestItem>,
        teardown_items: Vec<RunnerRequestItem>,
        cfg: PerformanceConfig,
        active_env: Option<Environment>,
        iteration_data: Option<IterationData>,
        cancel: CancellationToken,
        progress_tx: watch::Sender<RunnerProgressSnapshot>,
    ) -> Result<RunnerProgressSnapshot, RunnerError> {
        let max_vus = cfg.virtual_users.clamp(1, MAX_VIRTUAL_USERS);
        let duration_secs = cfg.duration_secs.clamp(1, MAX_DURATION_SECS);
        let pool_size = (max_vus as usize).clamp(16, 256);

        let http = Arc::new(HttpEngine::with_config(HttpEngineConfig {
            pool_max_idle_per_host: pool_size,
            ..Default::default()
        })?);

        let mut base_env_map = env_to_map(active_env.as_ref());
        let mut hook_env_updates = BTreeMap::new();

        // Phase A: Execute Setup hooks once before spawning VUs so auth tokens / vars are shared
        if !setup_items.is_empty() {
            for item in &setup_items {
                if cancel.is_cancelled() {
                    break;
                }
                let _ = Self::execute_functional_item(
                    &http,
                    item,
                    0,
                    active_env.as_ref(),
                    &mut base_env_map,
                    &mut hook_env_updates,
                    None,
                    &cancel,
                )
                .await;
            }
        }

        let items = Arc::new(main_items);
        let active_env_arc = Arc::new(active_env);
        let base_env_arc = Arc::new(base_env_map.clone());
        let iteration_data_arc = iteration_data.map(Arc::new);
        let data_counter = Arc::new(AtomicUsize::new(0));
        let thresholds = Arc::new(cfg.thresholds);

        let started = Instant::now();
        let active_vus_counter = Arc::new(AtomicU32::new(0));
        let (sample_tx, sample_rx) = mpsc::unbounded_channel::<SampleEvent>();

        // Spawn Aggregator task
        let agg_items = Arc::clone(&items);
        let agg_active_vus = Arc::clone(&active_vus_counter);
        let agg_progress_tx = progress_tx.clone();
        let agg_cancel = cancel.clone();
        let agg_thresholds = Arc::clone(&thresholds);
        let agg_handle = tokio::spawn(run_aggregator(
            sample_rx,
            agg_items,
            started,
            agg_active_vus,
            agg_thresholds,
            agg_progress_tx,
            agg_cancel,
        ));

        // Master token for all VUs (cancelled when duration elapses OR user stops)
        let run_done = cancel.child_token();
        let mut vu_tokens: Vec<CancellationToken> = Vec::with_capacity(max_vus as usize);
        let mut vu_handles = Vec::with_capacity(max_vus as usize);

        let mut tick = tokio::time::interval(Duration::from_secs(1));
        tick.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);

        let mut elapsed_sec = 0u64;
        while elapsed_sec < duration_secs {
            tokio::select! {
                biased;
                () = cancel.cancelled() => break,
                _ = tick.tick() => {
                    let target = cfg.profile.target_vus_at(max_vus, duration_secs, elapsed_sec) as usize;
                    // Scale up
                    while vu_tokens.len() < target {
                        let vu_token = run_done.child_token();
                        vu_tokens.push(vu_token.clone());
                        let h = tokio::spawn(run_virtual_user(
                            Arc::clone(&http),
                            Arc::clone(&items),
                            Arc::clone(&active_env_arc),
                            Arc::clone(&base_env_arc),
                            iteration_data_arc.clone(),
                            Arc::clone(&data_counter),
                            cfg.run_scripts,
                            started,
                            vu_token,
                            sample_tx.clone(),
                            Arc::clone(&active_vus_counter),
                        ));
                        vu_handles.push(h);
                    }
                    // Scale down (if profile decreases VUs)
                    while vu_tokens.len() > target {
                        if let Some(tok) = vu_tokens.pop() {
                            tok.cancel();
                        }
                    }
                    elapsed_sec += 1;
                }
            }
        }

        // Let the final second's VUs run until `duration_secs` elapses (or cancelled).
        if !cancel.is_cancelled() {
            tokio::select! {
                biased;
                () = cancel.cancelled() => {},
                _ = tick.tick() => {},
            }
        }

        // Stop all VUs and wait briefly for graceful drain
        run_done.cancel();
        for handle in vu_handles {
            let _ = handle.await;
        }
        drop(sample_tx);

        let final_report = agg_handle.await.unwrap_or_default();

        // Phase C: Execute Teardown hooks once after VUs drain (unless user cancelled)
        if !cancel.is_cancelled() && !teardown_items.is_empty() {
            for item in &teardown_items {
                if cancel.is_cancelled() {
                    break;
                }
                let _ = Self::execute_functional_item(
                    &http,
                    item,
                    0,
                    active_env_arc.as_ref().as_ref(),
                    &mut base_env_map,
                    &mut hook_env_updates,
                    None,
                    &cancel,
                )
                .await;
            }
        }

        let final_snapshot = RunnerProgressSnapshot {
            is_running: false,
            cancelled: cancel.is_cancelled(),
            elapsed_ms: started.elapsed().as_millis() as u64,
            active_vus: 0,
            functional: None,
            performance: Some(final_report),
        };
        let _ = progress_tx.send(final_snapshot.clone());
        Ok(final_snapshot)
    }
}

struct SampleEvent {
    elapsed_sec: u64,
    request_id: Uuid,
    request_name: String,
    duration_ms: u64,
    bytes_received: u64,
    error_key: Option<String>,
}

#[allow(clippy::too_many_arguments)]
async fn run_virtual_user(
    http: Arc<HttpEngine>,
    items: Arc<Vec<RunnerRequestItem>>,
    active_env: Arc<Option<Environment>>,
    base_env_map: Arc<BTreeMap<String, String>>,
    iteration_data: Option<Arc<IterationData>>,
    data_counter: Arc<AtomicUsize>,
    run_scripts: bool,
    started: Instant,
    vu_cancel: CancellationToken,
    sample_tx: mpsc::UnboundedSender<SampleEvent>,
    active_vus_counter: Arc<AtomicU32>,
) {
    struct VuGuard(Arc<AtomicU32>);
    impl Drop for VuGuard {
        fn drop(&mut self) {
            self.0.fetch_sub(1, Ordering::Relaxed);
        }
    }

    active_vus_counter.fetch_add(1, Ordering::Relaxed);
    let _guard = VuGuard(active_vus_counter);

    let mut vu_env: BTreeMap<String, String> = (*base_env_map).clone();
    let has_shared_setup_vars = !base_env_map.is_empty();

    while !vu_cancel.is_cancelled() {
        let data_row = iteration_data.as_deref().and_then(|d| {
            if d.rows.is_empty() {
                None
            } else {
                d.row_for_index(data_counter.fetch_add(1, Ordering::Relaxed))
            }
        });

        for item in items.iter() {
            if vu_cancel.is_cancelled() {
                break;
            }

            if run_scripts && !item.spec.pre_request_script.trim().is_empty() {
                let pre_res = run_script(
                    &item.spec.pre_request_script,
                    &vu_env,
                    None,
                    ScriptLimits::default(),
                );
                for (k, v) in pre_res.updated_env_vars {
                    vu_env.insert(k, v);
                }
            }

            let runtime_map: Option<HashMap<String, String>> =
                if run_scripts || has_shared_setup_vars || data_row.is_some() {
                    let mut map: HashMap<String, String> =
                        vu_env.iter().map(|(k, v)| (k.clone(), v.clone())).collect();
                    if let Some(row) = data_row {
                        for (k, v) in row {
                            map.insert(k.clone(), v.clone());
                        }
                    }
                    Some(map)
                } else {
                    None
                };
            let var_ctx = VariableContext {
                global_env: None,
                active_env: active_env.as_ref().as_ref(),
                runtime_vars: runtime_map.as_ref(),
            };
            let resolved = resolve_variables(&item.spec, &var_ctx);

            let has_post_script = run_scripts && !item.spec.post_response_script.trim().is_empty();
            let req_started = Instant::now();
            let res = http
                .execute_with_options(
                    &resolved.spec,
                    ExecuteOptions {
                        discard_body: !has_post_script,
                    },
                    vu_cancel.clone(),
                )
                .await;

            match res {
                Ok(resp) => {
                    let mut error_key = if resp.status >= 400 {
                        Some(format!("HTTP {} {}", resp.status, resp.status_text))
                    } else {
                        None
                    };

                    if has_post_script {
                        let script_resp = ScriptResponse::from_response_data(&resp);
                        let script_res = run_script(
                            &item.spec.post_response_script,
                            &vu_env,
                            Some(&script_resp),
                            ScriptLimits::default(),
                        );
                        for (k, v) in script_res.updated_env_vars {
                            vu_env.insert(k, v);
                        }
                        if let Some(err) = script_res.error {
                            error_key = Some(format!("Script error: {err}"));
                        } else if script_res.tests.iter().any(|t| !t.passed) {
                            error_key = Some("Assertion failed".to_owned());
                        }
                    }

                    if let Some(path) = resp.temp_file_path.as_ref() {
                        let _ = tokio::fs::remove_file(path).await;
                    }

                    let _ = sample_tx.send(SampleEvent {
                        elapsed_sec: started.elapsed().as_secs(),
                        request_id: item.id,
                        request_name: item.name.clone(),
                        duration_ms: resp.timing.total_ms,
                        bytes_received: resp.size_bytes,
                        error_key,
                    });
                }
                Err(HttpError::Cancelled) => break,
                Err(err) => {
                    let _ = sample_tx.send(SampleEvent {
                        elapsed_sec: started.elapsed().as_secs(),
                        request_id: item.id,
                        request_name: item.name.clone(),
                        duration_ms: req_started.elapsed().as_millis() as u64,
                        bytes_received: 0,
                        error_key: Some(classify_http_error(&err)),
                    });
                }
            }
        }
    }
}

fn classify_http_error(err: &HttpError) -> String {
    match err {
        HttpError::Timeout { timeout_ms } => format!("Timeout ({timeout_ms} ms)"),
        HttpError::InvalidUrl(m) => format!("Invalid URL: {m}"),
        HttpError::InvalidProxy(m) => format!("Invalid Proxy: {m}"),
        HttpError::Transport(m) => {
            let short = m.chars().take(80).collect::<String>();
            format!("Network: {short}")
        }
        other => other.to_string(),
    }
}

struct PerRequestAcc {
    request_id: Uuid,
    name: String,
    method: HttpMethod,
    hist: LatencyHistogram,
    errors: u64,
    bytes_received: u64,
}

#[derive(Default)]
struct SecondBucketAcc {
    active_vus: u32,
    requests: u64,
    errors: u64,
    sum_ms: u128,
    samples: Vec<u64>,
}

async fn run_aggregator(
    mut sample_rx: mpsc::UnboundedReceiver<SampleEvent>,
    items: Arc<Vec<RunnerRequestItem>>,
    started: Instant,
    active_vus_counter: Arc<AtomicU32>,
    thresholds: Arc<Vec<PerformanceThreshold>>,
    progress_tx: watch::Sender<RunnerProgressSnapshot>,
    cancel: CancellationToken,
) -> PerformanceReport {
    let mut overall_hist = LatencyHistogram::new();
    let mut total_errors = 0u64;
    let mut total_bytes = 0u64;
    let mut peak_vus = 0u32;

    let mut per_req_order: Vec<Uuid> = Vec::with_capacity(items.len());
    let mut per_req: HashMap<Uuid, PerRequestAcc> = HashMap::with_capacity(items.len());
    for item in items.iter() {
        per_req_order.push(item.id);
        per_req.insert(
            item.id,
            PerRequestAcc {
                request_id: item.id,
                name: item.name.clone(),
                method: item.spec.method,
                hist: LatencyHistogram::new(),
                errors: 0,
                bytes_received: 0,
            },
        );
    }

    let mut second_buckets: BTreeMap<u64, SecondBucketAcc> = BTreeMap::new();
    let mut error_counts: BTreeMap<String, (u64, String)> = BTreeMap::new();

    let mut emit_tick = tokio::time::interval(Duration::from_millis(250));
    emit_tick.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);

    loop {
        tokio::select! {
            biased;
            maybe_sample = sample_rx.recv() => {
                match maybe_sample {
                    Some(sample) => {
                        let cur_vus = active_vus_counter.load(Ordering::Relaxed);
                        if cur_vus > peak_vus {
                            peak_vus = cur_vus;
                        }
                        overall_hist.record(sample.duration_ms);
                        total_bytes = total_bytes.saturating_add(sample.bytes_received);

                        let sec_acc = second_buckets.entry(sample.elapsed_sec).or_default();
                        sec_acc.active_vus = sec_acc.active_vus.max(cur_vus);
                        sec_acc.requests += 1;
                        sec_acc.sum_ms += sample.duration_ms as u128;
                        if sec_acc.samples.len() < MAX_SECOND_SAMPLES {
                            sec_acc.samples.push(sample.duration_ms);
                        }

                        if let Some(acc) = per_req.get_mut(&sample.request_id) {
                            acc.hist.record(sample.duration_ms);
                            acc.bytes_received = acc.bytes_received.saturating_add(sample.bytes_received);
                            if sample.error_key.is_some() {
                                acc.errors += 1;
                            }
                        }

                        if let Some(err_key) = sample.error_key {
                            total_errors += 1;
                            sec_acc.errors += 1;
                            error_counts
                                .entry(err_key)
                                .and_modify(|(c, _)| *c += 1)
                                .or_insert((1, sample.request_name));
                        }
                    }
                    None => break,
                }
            }
            _ = emit_tick.tick() => {
                let cur_vus = active_vus_counter.load(Ordering::Relaxed);
                if cur_vus > peak_vus {
                    peak_vus = cur_vus;
                }
                let elapsed_sec = started.elapsed().as_secs();
                let sec_acc = second_buckets.entry(elapsed_sec).or_default();
                sec_acc.active_vus = sec_acc.active_vus.max(cur_vus);

                let report = build_performance_report(
                    started.elapsed().as_millis() as u64,
                    peak_vus,
                    &overall_hist,
                    total_errors,
                    total_bytes,
                    &second_buckets,
                    &per_req_order,
                    &per_req,
                    &error_counts,
                    &thresholds,
                );
                let _ = progress_tx.send(RunnerProgressSnapshot {
                    is_running: true,
                    cancelled: cancel.is_cancelled(),
                    elapsed_ms: report.duration_ms,
                    active_vus: cur_vus,
                    functional: None,
                    performance: Some(report),
                });
            }
        }
    }

    build_performance_report(
        started.elapsed().as_millis() as u64,
        peak_vus,
        &overall_hist,
        total_errors,
        total_bytes,
        &second_buckets,
        &per_req_order,
        &per_req,
        &error_counts,
        &thresholds,
    )
}

#[allow(clippy::too_many_arguments)]
fn build_performance_report(
    duration_ms: u64,
    peak_vus: u32,
    overall_hist: &LatencyHistogram,
    total_errors: u64,
    total_bytes: u64,
    second_buckets: &BTreeMap<u64, SecondBucketAcc>,
    per_req_order: &[Uuid],
    per_req: &HashMap<Uuid, PerRequestAcc>,
    error_counts: &BTreeMap<String, (u64, String)>,
    thresholds: &[PerformanceThreshold],
) -> PerformanceReport {
    let total_requests = overall_hist.count();
    let duration_secs = (duration_ms as f64 / 1000.0).max(0.001);
    let throughput_rps = total_requests as f64 / duration_secs;
    let error_rate_pct = if total_requests == 0 {
        0.0
    } else {
        (total_errors as f64 / total_requests as f64) * 100.0
    };

    let time_series: Vec<TimeSeriesBucket> = second_buckets
        .iter()
        .map(|(&elapsed_sec, acc)| {
            let avg_ms = if acc.requests == 0 {
                0
            } else {
                (acc.sum_ms / acc.requests as u128) as u64
            };
            let p95_ms = compute_small_p95(&acc.samples);
            TimeSeriesBucket {
                elapsed_sec,
                active_vus: acc.active_vus,
                requests: acc.requests,
                errors: acc.errors,
                avg_ms,
                p95_ms,
            }
        })
        .collect();

    let per_request: Vec<RequestMetricsSummary> = per_req_order
        .iter()
        .filter_map(|id| per_req.get(id))
        .map(|acc| {
            let total = acc.hist.count();
            let err_pct = if total == 0 {
                0.0
            } else {
                (acc.errors as f64 / total as f64) * 100.0
            };
            RequestMetricsSummary {
                request_id: acc.request_id,
                name: acc.name.clone(),
                method: acc.method,
                total,
                errors: acc.errors,
                error_rate_pct: err_pct,
                rps: total as f64 / duration_secs,
                min_ms: acc.hist.min_ms(),
                avg_ms: acc.hist.avg_ms(),
                p90_ms: acc.hist.percentile(90.0),
                p95_ms: acc.hist.percentile(95.0),
                p99_ms: acc.hist.percentile(99.0),
                max_ms: acc.hist.max_ms(),
                bytes_received: acc.bytes_received,
            }
        })
        .collect();

    let mut errors: Vec<ErrorSummary> = error_counts
        .iter()
        .map(|(key, (count, sample_request))| ErrorSummary {
            key: key.clone(),
            count: *count,
            sample_request: sample_request.clone(),
        })
        .collect();
    errors.sort_by_key(|a| std::cmp::Reverse(a.count));

    let avg_ms = overall_hist.avg_ms();
    let p90_ms = overall_hist.percentile(90.0);
    let p95_ms = overall_hist.percentile(95.0);
    let p99_ms = overall_hist.percentile(99.0);

    let threshold_results: Vec<ThresholdEvaluation> = thresholds
        .iter()
        .map(|th| {
            let actual_value = match th.metric {
                ThresholdMetric::AvgResponseTimeMs => avg_ms as f64,
                ThresholdMetric::P90ResponseTimeMs => p90_ms as f64,
                ThresholdMetric::P95ResponseTimeMs => p95_ms as f64,
                ThresholdMetric::P99ResponseTimeMs => p99_ms as f64,
                ThresholdMetric::ErrorRatePercent => error_rate_pct,
                ThresholdMetric::MinThroughputRps => throughput_rps,
            };
            ThresholdEvaluation {
                threshold: th.clone(),
                actual_value,
                passed: th.op.evaluate(actual_value, th.value),
            }
        })
        .collect();

    PerformanceReport {
        duration_ms,
        peak_vus,
        total_requests,
        error_count: total_errors,
        error_rate_pct,
        throughput_rps,
        min_ms: overall_hist.min_ms(),
        avg_ms,
        p50_ms: overall_hist.percentile(50.0),
        p90_ms,
        p95_ms,
        p99_ms,
        max_ms: overall_hist.max_ms(),
        total_bytes,
        time_series,
        per_request,
        errors,
        threshold_results,
    }
}

fn compute_small_p95(samples: &[u64]) -> u64 {
    if samples.is_empty() {
        return 0;
    }
    let mut sorted = samples.to_vec();
    sorted.sort_unstable();
    let idx = (((sorted.len() as f64) * 0.95).ceil() as usize)
        .saturating_sub(1)
        .min(sorted.len() - 1);
    sorted[idx]
}
