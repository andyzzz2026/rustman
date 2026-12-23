//! Collection Runner & Performance (Load) Testing engine for Rustman.
//!
//! Pure async Rust crate with zero UI dependencies (`cargo test -p core-runner`).

pub mod config;
pub mod data_file;
pub mod engine;
pub mod export;
pub mod metrics;

pub use config::{
    FunctionalConfig, LoadProfile, PerformanceConfig, PerformanceThreshold, RequestRole, RunMode,
    RunnerConfig, RunnerRequestItem, ThresholdMetric, ThresholdOp, flatten_collection_requests,
    flatten_folder_requests,
};
pub use data_file::{IterationData, IterationDataError};
pub use engine::{MAX_DURATION_SECS, MAX_VIRTUAL_USERS, RunnerEngine, RunnerError};
pub use export::{export_snapshot_csv, export_snapshot_json};
pub use metrics::{
    ErrorSummary, FunctionalItemResult, FunctionalReport, LatencyHistogram, PerformanceReport,
    RequestMetricsSummary, RunnerProgressSnapshot, ThresholdEvaluation, TimeSeriesBucket,
};
