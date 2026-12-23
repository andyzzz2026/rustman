//! Bounded-memory latency histogram and live/final reporting types for `core-runner`.

use std::collections::BTreeMap;

use crate::config::{PerformanceThreshold, RequestRole};
use core_model::HttpMethod;
use core_script::TestCaseResult;
use serde::{Deserialize, Serialize};
use uuid::Uuid;

// Fixed-size multi-resolution histogram covering 0..600_000 ms (~26 KB fixed RAM):
// - [0, 1_000) ms:         1 ms resolution  (1_000 buckets)
// - [1_000, 10_000) ms:   10 ms resolution  (  900 buckets)
// - [10_000, 100_000) ms: 100 ms resolution (  900 buckets)
// - [100_000, 600_000) ms: 1_000 ms resolution (500 buckets)
// - >= 600_000 ms:        overflow bucket   (    1 bucket)
const B0_LEN: usize = 1_000;
const B1_LEN: usize = 900;
const B2_LEN: usize = 900;
const B3_LEN: usize = 500;
const TOTAL_BUCKETS: usize = B0_LEN + B1_LEN + B2_LEN + B3_LEN + 1;

/// Constant-memory (`O(1)`) latency histogram with 1 ms accuracy below 1 second
/// and < 1% relative error up to 600 seconds.
#[derive(Debug, Clone)]
pub struct LatencyHistogram {
    buckets: Vec<u64>,
    count: u64,
    sum_ms: u128,
    min_ms: u64,
    max_ms: u64,
}

impl Default for LatencyHistogram {
    fn default() -> Self {
        Self::new()
    }
}

impl LatencyHistogram {
    /// Creates an empty histogram.
    pub fn new() -> Self {
        Self {
            buckets: vec![0; TOTAL_BUCKETS],
            count: 0,
            sum_ms: 0,
            min_ms: u64::MAX,
            max_ms: 0,
        }
    }

    /// Records a single latency observation in milliseconds.
    pub fn record(&mut self, ms: u64) {
        let idx = Self::bucket_index(ms);
        self.buckets[idx] = self.buckets[idx].saturating_add(1);
        self.count = self.count.saturating_add(1);
        self.sum_ms = self.sum_ms.saturating_add(ms as u128);
        if ms < self.min_ms {
            self.min_ms = ms;
        }
        if ms > self.max_ms {
            self.max_ms = ms;
        }
    }

    /// Total recorded samples.
    pub const fn count(&self) -> u64 {
        self.count
    }

    /// Minimum recorded latency in ms (`0` if empty).
    pub const fn min_ms(&self) -> u64 {
        if self.count == 0 { 0 } else { self.min_ms }
    }

    /// Maximum recorded latency in ms (`0` if empty).
    pub const fn max_ms(&self) -> u64 {
        self.max_ms
    }

    /// Arithmetic mean latency in ms (`0` if empty).
    pub const fn avg_ms(&self) -> u64 {
        if self.count == 0 {
            0
        } else {
            (self.sum_ms / self.count as u128) as u64
        }
    }

    /// Computes the latency at percentile `p` in `0.0..=100.0` (e.g., `95.0` for p95).
    pub fn percentile(&self, p: f64) -> u64 {
        if self.count == 0 {
            return 0;
        }
        let clamped = p.clamp(0.0, 100.0);
        let target = ((clamped / 100.0) * self.count as f64).ceil().max(1.0) as u64;
        let mut cumulative = 0u64;
        for (idx, &freq) in self.buckets.iter().enumerate() {
            if freq == 0 {
                continue;
            }
            cumulative = cumulative.saturating_add(freq);
            if cumulative >= target {
                return Self::bucket_upper_ms(idx).min(self.max_ms);
            }
        }
        self.max_ms
    }

    fn bucket_index(ms: u64) -> usize {
        if ms < 1_000 {
            ms as usize
        } else if ms < 10_000 {
            B0_LEN + ((ms - 1_000) / 10) as usize
        } else if ms < 100_000 {
            B0_LEN + B1_LEN + ((ms - 10_000) / 100) as usize
        } else if ms < 600_000 {
            B0_LEN + B1_LEN + B2_LEN + ((ms - 100_000) / 1_000) as usize
        } else {
            TOTAL_BUCKETS - 1
        }
    }

    fn bucket_upper_ms(idx: usize) -> u64 {
        if idx < B0_LEN {
            idx as u64
        } else if idx < B0_LEN + B1_LEN {
            1_000 + ((idx - B0_LEN) as u64) * 10 + 5
        } else if idx < B0_LEN + B1_LEN + B2_LEN {
            10_000 + ((idx - B0_LEN - B1_LEN) as u64) * 100 + 50
        } else if idx < B0_LEN + B1_LEN + B2_LEN + B3_LEN {
            100_000 + ((idx - B0_LEN - B1_LEN - B2_LEN) as u64) * 1_000 + 500
        } else {
            600_000
        }
    }
}

/// Outcome of a single request execution inside a Functional run.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct FunctionalItemResult {
    pub iteration: u32,
    #[serde(default)]
    pub role: RequestRole,
    pub request_id: Uuid,
    pub name: String,
    pub method: HttpMethod,
    pub url: String,
    pub status: Option<u16>,
    pub status_text: String,
    pub duration_ms: u64,
    pub size_bytes: u64,
    pub tests: Vec<TestCaseResult>,
    pub error: Option<String>,
    pub passed: bool,
}

/// Aggregated report for a Functional collection run.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct FunctionalReport {
    pub total_iterations: u32,
    pub completed_iterations: u32,
    pub total_requests: u64,
    pub passed_requests: u64,
    pub failed_requests: u64,
    pub total_tests: u64,
    pub passed_tests: u64,
    pub failed_tests: u64,
    pub duration_ms: u64,
    pub items: Vec<FunctionalItemResult>,
    pub updated_env_vars: BTreeMap<String, String>,
}

/// One-second time-series bucket for live and final Performance charts.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct TimeSeriesBucket {
    pub elapsed_sec: u64,
    pub active_vus: u32,
    pub requests: u64,
    pub errors: u64,
    pub avg_ms: u64,
    pub p95_ms: u64,
}

/// Per-request breakdown inside a Performance run.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct RequestMetricsSummary {
    pub request_id: Uuid,
    pub name: String,
    pub method: HttpMethod,
    pub total: u64,
    pub errors: u64,
    pub error_rate_pct: f64,
    pub rps: f64,
    pub min_ms: u64,
    pub avg_ms: u64,
    pub p90_ms: u64,
    pub p95_ms: u64,
    pub p99_ms: u64,
    pub max_ms: u64,
    pub bytes_received: u64,
}

/// Grouped error count observed during a Performance run.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ErrorSummary {
    pub key: String,
    pub count: u64,
    pub sample_request: String,
}

/// Result of evaluating a single [`PerformanceThreshold`] rule.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ThresholdEvaluation {
    pub threshold: PerformanceThreshold,
    pub actual_value: f64,
    pub passed: bool,
}

/// Aggregated report for a Performance (load) test run.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct PerformanceReport {
    pub duration_ms: u64,
    pub peak_vus: u32,
    pub total_requests: u64,
    pub error_count: u64,
    pub error_rate_pct: f64,
    pub throughput_rps: f64,
    pub min_ms: u64,
    pub avg_ms: u64,
    pub p50_ms: u64,
    pub p90_ms: u64,
    pub p95_ms: u64,
    pub p99_ms: u64,
    pub max_ms: u64,
    pub total_bytes: u64,
    pub time_series: Vec<TimeSeriesBucket>,
    pub per_request: Vec<RequestMetricsSummary>,
    pub errors: Vec<ErrorSummary>,
    #[serde(default)]
    pub threshold_results: Vec<ThresholdEvaluation>,
}

/// Live or final snapshot emitted by [`crate::RunnerEngine`] over a `watch` channel.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct RunnerProgressSnapshot {
    pub is_running: bool,
    pub cancelled: bool,
    pub elapsed_ms: u64,
    pub active_vus: u32,
    pub functional: Option<FunctionalReport>,
    pub performance: Option<PerformanceReport>,
}
