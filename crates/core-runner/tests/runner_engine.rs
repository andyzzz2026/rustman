//! Unit and integration tests for `core-runner`.

use std::net::SocketAddr;
use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::time::Duration;

use core_model::{Environment, HttpMethod, RequestSpec};
use core_runner::{
    FunctionalConfig, IterationData, LatencyHistogram, LoadProfile, PerformanceConfig,
    PerformanceThreshold, RequestRole, RunMode, RunnerConfig, RunnerEngine, RunnerError,
    RunnerProgressSnapshot, RunnerRequestItem, ThresholdMetric, ThresholdOp, export_snapshot_csv,
    export_snapshot_json,
};
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::TcpListener;
use tokio::sync::watch;
use tokio_util::sync::CancellationToken;
use uuid::Uuid;

async fn spawn_mock_http_server(
    handler: impl Fn(String) -> (&'static str, String) + Send + Sync + 'static,
) -> SocketAddr {
    let listener = TcpListener::bind("127.0.0.1:0").await.expect("bind");
    let addr = listener.local_addr().expect("addr");
    let handler = Arc::new(handler);

    tokio::spawn(async move {
        while let Ok((mut stream, _)) = listener.accept().await {
            let handler = Arc::clone(&handler);
            tokio::spawn(async move {
                let mut buf = [0u8; 4096];
                let Ok(n) = stream.read(&mut buf).await else {
                    return;
                };
                if n == 0 {
                    return;
                }
                let req_str = String::from_utf8_lossy(&buf[..n]);
                let target = req_str
                    .lines()
                    .next()
                    .and_then(|l| l.split_whitespace().nth(1))
                    .unwrap_or("/")
                    .to_owned();
                let (status, body) = handler(target);
                let resp = format!(
                    "HTTP/1.1 {status}\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
                    body.len()
                );
                let _ = stream.write_all(resp.as_bytes()).await;
                let _ = stream.flush().await;
            });
        }
    });

    addr
}

#[test]
fn load_profile_target_vus_fixed_and_ramp_up() {
    assert_eq!(LoadProfile::Fixed.target_vus_at(20, 60, 0), 20);
    assert_eq!(LoadProfile::Fixed.target_vus_at(20, 60, 59), 20);

    let ramp = LoadProfile::RampUp {
        initial_vus: 2,
        ramp_up_secs: 10,
    };
    assert_eq!(ramp.target_vus_at(20, 30, 0), 2);
    assert_eq!(ramp.target_vus_at(20, 30, 5), 11);
    assert_eq!(ramp.target_vus_at(20, 30, 10), 20);
    assert_eq!(ramp.target_vus_at(20, 30, 25), 20);

    let pts = ramp.preview_points(20, 30, 7);
    assert_eq!(pts.len(), 7);
    assert_eq!(pts.first().unwrap().1, 2);
    assert_eq!(pts.last().unwrap().1, 20);
}

#[test]
fn latency_histogram_percentiles_and_stats() {
    let mut hist = LatencyHistogram::new();
    for ms in 1..=100 {
        hist.record(ms);
    }
    assert_eq!(hist.count(), 100);
    assert_eq!(hist.min_ms(), 1);
    assert_eq!(hist.max_ms(), 100);
    assert_eq!(hist.avg_ms(), 50);
    assert_eq!(hist.percentile(50.0), 50);
    assert_eq!(hist.percentile(90.0), 90);
    assert_eq!(hist.percentile(95.0), 95);
    assert_eq!(hist.percentile(99.0), 99);

    // High-latency bucket test (> 1000ms)
    hist.record(2_500);
    assert_eq!(hist.max_ms(), 2_500);
}

#[tokio::test]
async fn runner_rejects_empty_selection() {
    let cfg = RunnerConfig {
        collection_id: Uuid::new_v4(),
        collection_name: "Empty".into(),
        requests: Vec::new(),
        mode: RunMode::Functional(FunctionalConfig::default()),
        iteration_data: None,
    };
    let (tx, _rx) = watch::channel(RunnerProgressSnapshot::default());
    let err = RunnerEngine::run(cfg, None, CancellationToken::new(), tx)
        .await
        .expect_err("should fail on empty requests");
    assert!(matches!(err, RunnerError::NoEnabledRequests));
}

#[tokio::test]
async fn functional_run_executes_iterations_and_chains_env_vars() {
    let addr = spawn_mock_http_server(|target| {
        if target == "/login" {
            ("200 OK", r#"{"token":"tok_abc"}"#.into())
        } else if target == "/me?token=tok_abc" {
            ("200 OK", r#"{"user":"alice"}"#.into())
        } else {
            ("404 Not Found", r#"{"error":"not found"}"#.into())
        }
    })
    .await;

    let mut login = RequestSpec::new(HttpMethod::Get, format!("http://{addr}/login"));
    login.name = "Login".into();
    login.post_response_script = r#"
        const data = pm.response.json();
        pm.environment.set("authToken", data.token);
        pm.test("got token", () => pm.expect(data.token).to.equal("tok_abc"));
    "#
    .into();

    let mut me = RequestSpec::new(
        HttpMethod::Get,
        format!("http://{addr}/me?token={{{{authToken}}}}"),
    );
    me.name = "Get Me".into();
    me.post_response_script = r#"
        pm.test("status 200", () => pm.response.to.have.status(200));
    "#
    .into();

    let cfg = RunnerConfig {
        collection_id: Uuid::new_v4(),
        collection_name: "Auth Flow".into(),
        requests: vec![
            RunnerRequestItem::from_spec(login),
            RunnerRequestItem::from_spec(me),
        ],
        mode: RunMode::Functional(FunctionalConfig {
            iterations: 2,
            delay_ms: 0,
            stop_on_error: false,
            persist_env_updates: true,
        }),
        iteration_data: None,
    };

    let (tx, _rx) = watch::channel(RunnerProgressSnapshot::default());
    let env = Environment::new("Local");
    let snap = RunnerEngine::run(cfg, Some(env), CancellationToken::new(), tx)
        .await
        .expect("functional run");

    assert!(!snap.is_running);
    let report = snap.functional.expect("functional report");
    assert_eq!(report.completed_iterations, 2);
    assert_eq!(report.total_requests, 4);
    assert_eq!(report.passed_requests, 4);
    assert_eq!(report.failed_requests, 0);
    assert_eq!(report.passed_tests, 4);
    assert_eq!(
        report.updated_env_vars.get("authToken").map(String::as_str),
        Some("tok_abc")
    );
}

#[tokio::test]
async fn performance_run_measures_throughput_errors_and_cancels_cleanly() {
    let counter = Arc::new(AtomicUsize::new(0));
    let counter_clone = Arc::clone(&counter);
    let addr = spawn_mock_http_server(move |_target| {
        let n = counter_clone.fetch_add(1, Ordering::Relaxed);
        if n.is_multiple_of(5) {
            ("500 Internal Server Error", r#"{"ok":false}"#.into())
        } else {
            ("200 OK", r#"{"ok":true}"#.into())
        }
    })
    .await;

    let mut req = RequestSpec::new(HttpMethod::Get, format!("http://{addr}/ping"));
    req.name = "Ping".into();

    let cfg = RunnerConfig {
        collection_id: Uuid::new_v4(),
        collection_name: "Load Test".into(),
        requests: vec![RunnerRequestItem::from_spec(req)],
        mode: RunMode::Performance(PerformanceConfig {
            profile: LoadProfile::Fixed,
            virtual_users: 4,
            duration_secs: 2,
            run_scripts: false,
            thresholds: Vec::new(),
        }),
        iteration_data: None,
    };

    let (tx, _rx) = watch::channel(RunnerProgressSnapshot::default());
    let snap = RunnerEngine::run(cfg, None, CancellationToken::new(), tx)
        .await
        .expect("performance run");

    assert!(!snap.is_running);
    let report = snap.performance.expect("performance report");
    assert!(report.total_requests > 0, "expected requests to execute");
    assert!(report.throughput_rps > 0.0);
    assert!(
        report.error_count > 0,
        "expected 500 responses counted as errors"
    );
    assert_eq!(report.per_request.len(), 1);
    assert!(!report.time_series.is_empty());

    // Verify immediate cancellation stops a long test early
    let cancel = CancellationToken::new();
    let cancel_trigger = cancel.clone();
    tokio::spawn(async move {
        tokio::time::sleep(Duration::from_millis(350)).await;
        cancel_trigger.cancel();
    });

    let long_cfg = RunnerConfig {
        collection_id: Uuid::new_v4(),
        collection_name: "Cancel Test".into(),
        requests: vec![RunnerRequestItem::from_spec(RequestSpec::new(
            HttpMethod::Get,
            format!("http://{addr}/ping"),
        ))],
        mode: RunMode::Performance(PerformanceConfig {
            profile: LoadProfile::Fixed,
            virtual_users: 2,
            duration_secs: 30,
            run_scripts: false,
            thresholds: Vec::new(),
        }),
        iteration_data: None,
    };
    let (tx2, _rx2) = watch::channel(RunnerProgressSnapshot::default());
    let cancelled_snap = RunnerEngine::run(long_cfg, None, cancel, tx2)
        .await
        .expect("cancelled run");
    assert!(cancelled_snap.cancelled);
    assert!(cancelled_snap.elapsed_ms < 5_000);
}

#[test]
fn load_profile_target_vus_spike_and_peak() {
    let spike = LoadProfile::Spike {
        base_vus: 3,
        spike_start_secs: 10,
        spike_duration_secs: 5,
    };
    assert_eq!(spike.label(), "Spike");
    assert_eq!(spike.target_vus_at(20, 30, 0), 3);
    assert_eq!(spike.target_vus_at(20, 30, 9), 3);
    assert_eq!(spike.target_vus_at(20, 30, 10), 20);
    assert_eq!(spike.target_vus_at(20, 30, 14), 20);
    assert_eq!(spike.target_vus_at(20, 30, 15), 3);
    assert_eq!(spike.target_vus_at(20, 30, 29), 3);

    let peak = LoadProfile::Peak {
        ramp_up_secs: 10,
        hold_secs: 10,
        ramp_down_secs: 10,
    };
    assert_eq!(peak.label(), "Peak");
    assert_eq!(peak.target_vus_at(21, 30, 0), 1);
    assert_eq!(peak.target_vus_at(21, 30, 5), 11);
    assert_eq!(peak.target_vus_at(21, 30, 10), 21);
    assert_eq!(peak.target_vus_at(21, 30, 19), 21);
    assert_eq!(peak.target_vus_at(21, 30, 20), 21);
    assert_eq!(peak.target_vus_at(21, 30, 25), 11);
    assert_eq!(peak.target_vus_at(21, 30, 30), 1);
}

#[test]
fn iteration_data_parses_csv_and_json() {
    let csv = "\u{feff}user,note\r\n\"alice, jr.\",\"said \"\"hi\"\"\"\r\nbob,plain\r\n\r\n";
    let parsed_csv = IterationData::parse_csv("users.csv", csv).expect("csv parse");
    assert_eq!(parsed_csv.file_name, "users.csv");
    assert_eq!(parsed_csv.columns, vec!["user", "note"]);
    assert_eq!(parsed_csv.row_count(), 2);
    assert_eq!(
        parsed_csv
            .row_for_index(0)
            .unwrap()
            .get("user")
            .map(String::as_str),
        Some("alice, jr.")
    );
    assert_eq!(
        parsed_csv
            .row_for_index(0)
            .unwrap()
            .get("note")
            .map(String::as_str),
        Some("said \"hi\"")
    );
    // Round-robin wrap
    assert_eq!(
        parsed_csv
            .row_for_index(2)
            .unwrap()
            .get("user")
            .map(String::as_str),
        Some("alice, jr.")
    );

    let json = r#"[
        {"id": 1, "name": "alpha", "active": true, "extra": null},
        {"id": 2, "name": "beta"}
    ]"#;
    let parsed_json = IterationData::parse_json("items.json", json).expect("json parse");
    assert_eq!(parsed_json.row_count(), 2);
    assert_eq!(
        parsed_json
            .row_for_index(0)
            .unwrap()
            .get("id")
            .map(String::as_str),
        Some("1")
    );
    assert_eq!(
        parsed_json
            .row_for_index(0)
            .unwrap()
            .get("active")
            .map(String::as_str),
        Some("true")
    );
    assert_eq!(
        parsed_json
            .row_for_index(0)
            .unwrap()
            .get("extra")
            .map(String::as_str),
        Some("")
    );
}

#[tokio::test]
async fn functional_run_executes_setup_main_teardown_and_iteration_data() {
    let seen = Arc::new(std::sync::Mutex::new(Vec::<String>::new()));
    let seen_clone = Arc::clone(&seen);
    let addr = spawn_mock_http_server(move |target| {
        if let Ok(mut guard) = seen_clone.lock() {
            guard.push(target.clone());
        }
        if target == "/setup" {
            ("200 OK", r#"{"token":"t42"}"#.into())
        } else {
            ("200 OK", r#"{"ok":true}"#.into())
        }
    })
    .await;

    let mut setup_item = RunnerRequestItem::from_spec(RequestSpec::new(
        HttpMethod::Get,
        format!("http://{addr}/setup"),
    ));
    setup_item.role = RequestRole::Setup;
    setup_item.spec.post_response_script = r#"
        pm.environment.set("tok", pm.response.json().token);
    "#
    .into();

    let mut main_item = RunnerRequestItem::from_spec(RequestSpec::new(
        HttpMethod::Get,
        format!("http://{addr}/item/{{{{user}}}}?tok={{{{tok}}}}"),
    ));
    main_item.role = RequestRole::Main;

    let mut teardown_item = RunnerRequestItem::from_spec(RequestSpec::new(
        HttpMethod::Get,
        format!("http://{addr}/teardown?tok={{{{tok}}}}"),
    ));
    teardown_item.role = RequestRole::Teardown;

    let data = IterationData::parse_csv("users.csv", "user\nalice\nbob\n").expect("csv");
    let cfg = RunnerConfig {
        collection_id: Uuid::new_v4(),
        collection_name: "Hooks & Data".into(),
        requests: vec![setup_item, main_item, teardown_item],
        mode: RunMode::Functional(FunctionalConfig {
            iterations: 2,
            delay_ms: 0,
            stop_on_error: false,
            persist_env_updates: false,
        }),
        iteration_data: Some(data),
    };

    let (tx, _rx) = watch::channel(RunnerProgressSnapshot::default());
    let snap = RunnerEngine::run(cfg.clone(), None, CancellationToken::new(), tx)
        .await
        .expect("run");

    let recorded = seen.lock().unwrap().clone();
    assert_eq!(
        recorded,
        vec![
            "/setup",
            "/item/alice?tok=t42",
            "/item/bob?tok=t42",
            "/teardown?tok=t42",
        ]
    );

    let report = snap.functional.as_ref().expect("functional report");
    assert_eq!(report.items.len(), 4);
    assert_eq!(report.items[0].role, RequestRole::Setup);
    assert_eq!(report.items[1].role, RequestRole::Main);
    assert_eq!(report.items[2].role, RequestRole::Main);
    assert_eq!(report.items[3].role, RequestRole::Teardown);

    // Export helpers smoke check
    let json_out = export_snapshot_json(&cfg, &snap).expect("json export");
    assert!(json_out.contains("Hooks & Data"));
    let csv_out = export_snapshot_csv(&snap);
    assert!(csv_out.starts_with("iteration,role,method,name,url,status,"));
    assert!(csv_out.contains("SETUP"));
    assert!(csv_out.contains("TEARDOWN"));
}

#[tokio::test]
async fn performance_run_propagates_setup_token_and_evaluates_thresholds() {
    let seen_tokens = Arc::new(std::sync::Mutex::new(0usize));
    let seen_teardown = Arc::new(AtomicUsize::new(0));
    let tokens_c = Arc::clone(&seen_tokens);
    let td_c = Arc::clone(&seen_teardown);

    let addr = spawn_mock_http_server(move |target| {
        if target == "/setup" {
            ("200 OK", r#"{"token":"perf_tok"}"#.into())
        } else if target == "/work?tok=perf_tok" {
            if let Ok(mut g) = tokens_c.lock() {
                *g += 1;
            }
            ("200 OK", r#"{"ok":true}"#.into())
        } else if target == "/teardown" {
            td_c.fetch_add(1, Ordering::Relaxed);
            ("200 OK", r#"{"done":true}"#.into())
        } else {
            ("404 Not Found", r#"{"err":"bad"}"#.into())
        }
    })
    .await;

    let mut setup = RunnerRequestItem::from_spec(RequestSpec::new(
        HttpMethod::Get,
        format!("http://{addr}/setup"),
    ));
    setup.role = RequestRole::Setup;
    setup.spec.post_response_script = r#"
        pm.environment.set("tok", pm.response.json().token);
    "#
    .into();

    let work = RunnerRequestItem::from_spec(RequestSpec::new(
        HttpMethod::Get,
        format!("http://{addr}/work?tok={{{{tok}}}}"),
    ));

    let mut teardown = RunnerRequestItem::from_spec(RequestSpec::new(
        HttpMethod::Get,
        format!("http://{addr}/teardown"),
    ));
    teardown.role = RequestRole::Teardown;

    let cfg = RunnerConfig {
        collection_id: Uuid::new_v4(),
        collection_name: "Perf Hooks & SLA".into(),
        requests: vec![setup, work, teardown],
        mode: RunMode::Performance(PerformanceConfig {
            profile: LoadProfile::Fixed,
            virtual_users: 2,
            duration_secs: 1,
            run_scripts: false,
            thresholds: vec![
                PerformanceThreshold {
                    metric: ThresholdMetric::ErrorRatePercent,
                    op: ThresholdOp::LessThanOrEqual,
                    value: 0.0,
                },
                PerformanceThreshold {
                    metric: ThresholdMetric::AvgResponseTimeMs,
                    op: ThresholdOp::LessThan,
                    value: -1.0, // Guaranteed FAIL
                },
            ],
        }),
        iteration_data: None,
    };

    let (tx, _rx) = watch::channel(RunnerProgressSnapshot::default());
    let snap = RunnerEngine::run(cfg.clone(), None, CancellationToken::new(), tx)
        .await
        .expect("perf run");

    assert!(
        *seen_tokens.lock().unwrap() > 0,
        "expected VUs to use setup token"
    );
    assert_eq!(
        seen_teardown.load(Ordering::Relaxed),
        1,
        "expected single teardown"
    );

    let perf = snap.performance.as_ref().expect("perf report");
    assert_eq!(perf.error_count, 0);
    assert_eq!(perf.threshold_results.len(), 2);
    assert!(perf.threshold_results[0].passed);
    assert!(!perf.threshold_results[1].passed);

    let csv_out = export_snapshot_csv(&snap);
    assert!(csv_out.contains("threshold_metric,operator,target,actual,passed"));
    assert!(csv_out.contains("Error rate,<=,0.00"));
}
