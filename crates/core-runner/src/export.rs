//! JSON and CSV report export helpers for Collection Runner snapshots.

use chrono::{DateTime, Utc};
use serde::Serialize;

use crate::config::RunnerConfig;
use crate::metrics::RunnerProgressSnapshot;

#[derive(Serialize)]
struct RunnerExportDocument<'a> {
    collection_name: &'a str,
    exported_at: DateTime<Utc>,
    config: &'a RunnerConfig,
    snapshot: &'a RunnerProgressSnapshot,
}

/// Serializes a runner configuration and snapshot to pretty-printed JSON.
pub fn export_snapshot_json(
    config: &RunnerConfig,
    snapshot: &RunnerProgressSnapshot,
) -> Result<String, serde_json::Error> {
    let doc = RunnerExportDocument {
        collection_name: &config.collection_name,
        exported_at: Utc::now(),
        config,
        snapshot,
    };
    serde_json::to_string_pretty(&doc)
}

/// Formats a runner snapshot as CSV (per-item rows for Functional, per-request breakdown +
/// summary and SLA thresholds for Performance).
pub fn export_snapshot_csv(snapshot: &RunnerProgressSnapshot) -> String {
    let mut out = String::new();

    if let Some(func) = snapshot.functional.as_ref() {
        out.push_str(
            "iteration,role,method,name,url,status,duration_ms,size_bytes,passed,tests_passed,tests_failed,error\n",
        );
        for item in &func.items {
            let status = item.status.map(|s| s.to_string()).unwrap_or_default();
            let tests_passed = item.tests.iter().filter(|t| t.passed).count();
            let tests_failed = item.tests.iter().filter(|t| !t.passed).count();
            let error = item.error.as_deref().unwrap_or("");
            let line = format!(
                "{},{},{},{},{},{},{},{},{},{},{},{}\n",
                item.iteration,
                item.role.label(),
                item.method.as_str(),
                escape_csv(&item.name),
                escape_csv(&item.url),
                status,
                item.duration_ms,
                item.size_bytes,
                item.passed,
                tests_passed,
                tests_failed,
                escape_csv(error),
            );
            out.push_str(&line);
        }
        return out;
    }

    if let Some(perf) = snapshot.performance.as_ref() {
        out.push_str(
            "method,name,total,errors,error_rate_pct,rps,min_ms,avg_ms,p90_ms,p95_ms,p99_ms,max_ms,bytes_received\n",
        );
        for req in &perf.per_request {
            let line = format!(
                "{},{},{},{},{:.2},{:.2},{},{},{},{},{},{},{}\n",
                req.method.as_str(),
                escape_csv(&req.name),
                req.total,
                req.errors,
                req.error_rate_pct,
                req.rps,
                req.min_ms,
                req.avg_ms,
                req.p90_ms,
                req.p95_ms,
                req.p99_ms,
                req.max_ms,
                req.bytes_received,
            );
            out.push_str(&line);
        }

        out.push_str("\nmetric,value\n");
        out.push_str(&format!("duration_ms,{}\n", perf.duration_ms));
        out.push_str(&format!("peak_vus,{}\n", perf.peak_vus));
        out.push_str(&format!("total_requests,{}\n", perf.total_requests));
        out.push_str(&format!("error_count,{}\n", perf.error_count));
        out.push_str(&format!("error_rate_pct,{:.2}\n", perf.error_rate_pct));
        out.push_str(&format!("throughput_rps,{:.2}\n", perf.throughput_rps));
        out.push_str(&format!("min_ms,{}\n", perf.min_ms));
        out.push_str(&format!("avg_ms,{}\n", perf.avg_ms));
        out.push_str(&format!("p50_ms,{}\n", perf.p50_ms));
        out.push_str(&format!("p90_ms,{}\n", perf.p90_ms));
        out.push_str(&format!("p95_ms,{}\n", perf.p95_ms));
        out.push_str(&format!("p99_ms,{}\n", perf.p99_ms));
        out.push_str(&format!("max_ms,{}\n", perf.max_ms));
        out.push_str(&format!("total_bytes,{}\n", perf.total_bytes));

        if !perf.threshold_results.is_empty() {
            out.push_str("\nthreshold_metric,operator,target,actual,passed\n");
            for ev in &perf.threshold_results {
                let line = format!(
                    "{},{},{:.2},{:.2},{}\n",
                    escape_csv(ev.threshold.metric.label()),
                    ev.threshold.op.symbol(),
                    ev.threshold.value,
                    ev.actual_value,
                    ev.passed,
                );
                out.push_str(&line);
            }
        }
    }

    out
}

fn escape_csv(value: &str) -> String {
    if value.contains([',', '"', '\n', '\r']) {
        let escaped = value.replace('"', "\"\"");
        format!("\"{escaped}\"")
    } else {
        value.to_owned()
    }
}
