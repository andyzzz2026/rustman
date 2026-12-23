//! Configuration types and load profile math for `core-runner`.

use crate::data_file::IterationData;
use core_model::{Collection, CollectionFolder, CollectionItem, RequestSpec};
use serde::{Deserialize, Serialize};
use uuid::Uuid;

/// Execution role of a request within a runner plan.
///
/// `Setup` requests run once before main execution, `Main` requests run across
/// iterations/VUs, and `Teardown` requests run once at the end.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum RequestRole {
    Setup,
    #[default]
    Main,
    Teardown,
}

impl RequestRole {
    /// Short badge label for UI pills and CSV exports.
    pub const fn label(self) -> &'static str {
        match self {
            Self::Setup => "SETUP",
            Self::Main => "MAIN",
            Self::Teardown => "TEARDOWN",
        }
    }

    /// Cycles `Setup -> Main -> Teardown -> Setup`.
    pub const fn next(self) -> Self {
        match self {
            Self::Setup => Self::Main,
            Self::Main => Self::Teardown,
            Self::Teardown => Self::Setup,
        }
    }
}

/// A single request entry in the runner execution order.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct RunnerRequestItem {
    pub id: Uuid,
    pub name: String,
    pub spec: RequestSpec,
    pub enabled: bool,
    #[serde(default)]
    pub role: RequestRole,
}

impl RunnerRequestItem {
    /// Creates an enabled `Main` runner item from a [`RequestSpec`].
    pub fn from_spec(spec: RequestSpec) -> Self {
        let name = if spec.name.trim().is_empty() {
            spec.url.clone()
        } else {
            spec.name.clone()
        };
        Self {
            id: spec.id,
            name,
            spec,
            enabled: true,
            role: RequestRole::Main,
        }
    }
}

/// Flattens all requests in a [`Collection`] in depth-first display order.
pub fn flatten_collection_requests(collection: &Collection) -> Vec<RunnerRequestItem> {
    let mut out = Vec::new();
    collect_items(&collection.items, &mut out);
    out
}

/// Flattens all requests in a [`CollectionFolder`] in depth-first display order.
pub fn flatten_folder_requests(folder: &CollectionFolder) -> Vec<RunnerRequestItem> {
    let mut out = Vec::new();
    collect_items(&folder.items, &mut out);
    out
}

fn collect_items(items: &[CollectionItem], out: &mut Vec<RunnerRequestItem>) {
    for item in items {
        match item {
            CollectionItem::Request(req) => out.push(RunnerRequestItem::from_spec((**req).clone())),
            CollectionItem::Folder(folder) => collect_items(&folder.items, out),
        }
    }
}

/// Load shaping profile for Performance (Load) Testing.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum LoadProfile {
    /// Keeps a constant number of virtual users throughout the entire duration.
    #[default]
    Fixed,
    /// Linearly ramps virtual users from `initial_vus` to `max_vus` over `ramp_up_secs`,
    /// then holds at `max_vus` for the remainder of the test.
    RampUp { initial_vus: u32, ramp_up_secs: u64 },
    /// Holds at `base_vus`, jumps to `max_vus` for `spike_duration_secs` starting at
    /// `spike_start_secs`, then returns to `base_vus`.
    Spike {
        base_vus: u32,
        spike_start_secs: u64,
        spike_duration_secs: u64,
    },
    /// Ramps up from `1` to `max_vus`, holds at peak for `hold_secs`, then ramps back
    /// down to `1` over `ramp_down_secs`.
    Peak {
        ramp_up_secs: u64,
        hold_secs: u64,
        ramp_down_secs: u64,
    },
}

impl LoadProfile {
    /// Human-readable label for UI dropdowns and reports.
    pub const fn label(&self) -> &'static str {
        match self {
            Self::Fixed => "Fixed",
            Self::RampUp { .. } => "Ramp up",
            Self::Spike { .. } => "Spike",
            Self::Peak { .. } => "Peak",
        }
    }

    /// Computes the target active Virtual User count at `elapsed_secs` (0-indexed).
    ///
    /// Shared by both the VU scheduler and the UI Load Profile preview chart.
    pub fn target_vus_at(&self, max_vus: u32, duration_secs: u64, elapsed_secs: u64) -> u32 {
        let max_vus = max_vus.max(1);
        if duration_secs == 0 {
            return max_vus;
        }
        match *self {
            Self::Fixed => max_vus,
            Self::RampUp {
                initial_vus,
                ramp_up_secs,
            } => {
                let start = initial_vus.clamp(1, max_vus);
                let ramp = ramp_up_secs.min(duration_secs);
                if ramp == 0 || elapsed_secs >= ramp {
                    return max_vus;
                }
                let progress = elapsed_secs as f64 / ramp as f64;
                let delta = (max_vus.saturating_sub(start)) as f64;
                let current = start as f64 + delta * progress;
                (current.round() as u32).clamp(start, max_vus)
            }
            Self::Spike {
                base_vus,
                spike_start_secs,
                spike_duration_secs,
            } => {
                let base = base_vus.clamp(1, max_vus);
                let spike_end = spike_start_secs.saturating_add(spike_duration_secs);
                if elapsed_secs >= spike_start_secs && elapsed_secs < spike_end {
                    max_vus
                } else {
                    base
                }
            }
            Self::Peak {
                ramp_up_secs,
                hold_secs,
                ramp_down_secs,
            } => {
                let hold_end = ramp_up_secs.saturating_add(hold_secs);
                if elapsed_secs < ramp_up_secs {
                    if ramp_up_secs == 0 {
                        return max_vus;
                    }
                    let progress = elapsed_secs as f64 / ramp_up_secs as f64;
                    let delta = (max_vus.saturating_sub(1)) as f64;
                    (1.0 + delta * progress).round().clamp(1.0, max_vus as f64) as u32
                } else if elapsed_secs < hold_end {
                    max_vus
                } else if ramp_down_secs > 0 {
                    let down_elapsed = elapsed_secs.saturating_sub(hold_end);
                    if down_elapsed >= ramp_down_secs {
                        1
                    } else {
                        let progress = down_elapsed as f64 / ramp_down_secs as f64;
                        let delta = (max_vus.saturating_sub(1)) as f64;
                        (max_vus as f64 - delta * progress)
                            .round()
                            .clamp(1.0, max_vus as f64) as u32
                    }
                } else {
                    1
                }
            }
        }
    }

    /// Generates evenly spaced `(elapsed_secs, target_vus)` points for preview charts.
    pub fn preview_points(
        &self,
        max_vus: u32,
        duration_secs: u64,
        samples: usize,
    ) -> Vec<(u64, u32)> {
        let count = samples.max(2);
        let dur = duration_secs.max(1);
        (0..count)
            .map(|idx| {
                let elapsed = if idx + 1 == count {
                    dur
                } else {
                    (dur * idx as u64) / (count as u64 - 1)
                };
                (elapsed, self.target_vus_at(max_vus, dur, elapsed))
            })
            .collect()
    }
}

/// Configuration for Functional (sequential) collection runs.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct FunctionalConfig {
    /// Number of full sequential passes over enabled requests.
    pub iterations: u32,
    /// Optional delay in milliseconds between consecutive requests.
    pub delay_ms: u64,
    /// Abort remaining requests/iterations upon the first transport error or failed test.
    pub stop_on_error: bool,
    /// Persist `pm.environment.set(...)` mutations back to the active environment.
    pub persist_env_updates: bool,
}

impl Default for FunctionalConfig {
    fn default() -> Self {
        Self {
            iterations: 1,
            delay_ms: 0,
            stop_on_error: false,
            persist_env_updates: false,
        }
    }
}

/// Metric evaluated by an SLA threshold (`Pass test if`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ThresholdMetric {
    AvgResponseTimeMs,
    P90ResponseTimeMs,
    P95ResponseTimeMs,
    P99ResponseTimeMs,
    ErrorRatePercent,
    MinThroughputRps,
}

impl ThresholdMetric {
    pub const ALL: [Self; 6] = [
        Self::AvgResponseTimeMs,
        Self::P90ResponseTimeMs,
        Self::P95ResponseTimeMs,
        Self::P99ResponseTimeMs,
        Self::ErrorRatePercent,
        Self::MinThroughputRps,
    ];

    pub const fn label(self) -> &'static str {
        match self {
            Self::AvgResponseTimeMs => "Avg response time",
            Self::P90ResponseTimeMs => "p90 response time",
            Self::P95ResponseTimeMs => "p95 response time",
            Self::P99ResponseTimeMs => "p99 response time",
            Self::ErrorRatePercent => "Error rate",
            Self::MinThroughputRps => "Throughput",
        }
    }

    pub const fn unit(self) -> &'static str {
        match self {
            Self::AvgResponseTimeMs
            | Self::P90ResponseTimeMs
            | Self::P95ResponseTimeMs
            | Self::P99ResponseTimeMs => "ms",
            Self::ErrorRatePercent => "%",
            Self::MinThroughputRps => "req/s",
        }
    }
}

/// Comparison operator for a [`PerformanceThreshold`].
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ThresholdOp {
    LessThan,
    LessThanOrEqual,
    GreaterThan,
    GreaterThanOrEqual,
}

impl ThresholdOp {
    pub const ALL: [Self; 4] = [
        Self::LessThan,
        Self::LessThanOrEqual,
        Self::GreaterThan,
        Self::GreaterThanOrEqual,
    ];

    pub const fn symbol(self) -> &'static str {
        match self {
            Self::LessThan => "<",
            Self::LessThanOrEqual => "<=",
            Self::GreaterThan => ">",
            Self::GreaterThanOrEqual => ">=",
        }
    }

    pub fn evaluate(self, actual: f64, target: f64) -> bool {
        match self {
            Self::LessThan => actual < target,
            Self::LessThanOrEqual => actual <= target,
            Self::GreaterThan => actual > target,
            Self::GreaterThanOrEqual => actual >= target,
        }
    }
}

/// Single SLA rule evaluated against the final/live [`crate::PerformanceReport`].
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct PerformanceThreshold {
    pub metric: ThresholdMetric,
    pub op: ThresholdOp,
    pub value: f64,
}

impl Default for PerformanceThreshold {
    fn default() -> Self {
        Self {
            metric: ThresholdMetric::P95ResponseTimeMs,
            op: ThresholdOp::LessThan,
            value: 500.0,
        }
    }
}

/// Configuration for Performance (load) testing runs.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct PerformanceConfig {
    pub profile: LoadProfile,
    /// Peak concurrent virtual users (`1..=500`).
    pub virtual_users: u32,
    /// Total test duration in seconds (`1..=3600`).
    pub duration_secs: u64,
    /// Whether to run QuickJS pre-request and post-response scripts during load testing.
    /// Defaults to `false` for maximum throughput and minimal CPU overhead.
    pub run_scripts: bool,
    /// Optional SLA pass/fail rules evaluated against aggregate metrics.
    #[serde(default)]
    pub thresholds: Vec<PerformanceThreshold>,
}

impl Default for PerformanceConfig {
    fn default() -> Self {
        Self {
            profile: LoadProfile::Fixed,
            virtual_users: 10,
            duration_secs: 30,
            run_scripts: false,
            thresholds: Vec::new(),
        }
    }
}

/// Active execution mode of a Collection Runner session.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "mode", rename_all = "snake_case")]
pub enum RunMode {
    Functional(FunctionalConfig),
    Performance(PerformanceConfig),
}

impl Default for RunMode {
    fn default() -> Self {
        Self::Functional(FunctionalConfig::default())
    }
}

/// Complete runnable configuration handed to [`crate::RunnerEngine`].
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct RunnerConfig {
    pub collection_id: Uuid,
    pub collection_name: String,
    pub requests: Vec<RunnerRequestItem>,
    pub mode: RunMode,
    #[serde(default)]
    pub iteration_data: Option<IterationData>,
}

impl RunnerConfig {
    /// Returns the enabled `Setup` requests in execution order.
    pub fn enabled_setup_requests(&self) -> Vec<&RunnerRequestItem> {
        self.requests
            .iter()
            .filter(|item| item.enabled && item.role == RequestRole::Setup)
            .collect()
    }

    /// Returns the enabled `Main` requests in execution order.
    pub fn enabled_main_requests(&self) -> Vec<&RunnerRequestItem> {
        self.requests
            .iter()
            .filter(|item| item.enabled && item.role == RequestRole::Main)
            .collect()
    }

    /// Returns the enabled `Teardown` requests in execution order.
    pub fn enabled_teardown_requests(&self) -> Vec<&RunnerRequestItem> {
        self.requests
            .iter()
            .filter(|item| item.enabled && item.role == RequestRole::Teardown)
            .collect()
    }
}
