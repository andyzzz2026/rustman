//! Shared Tokio runtime helper for running `core-http` and disk I/O off the UI thread.

use std::sync::OnceLock;

use tokio::runtime::{Builder, Runtime};

static RUNTIME: OnceLock<Result<Runtime, String>> = OnceLock::new();

/// Returns a handle to the shared multi-thread Tokio runtime.
pub fn handle() -> Result<tokio::runtime::Handle, String> {
    let result = RUNTIME.get_or_init(|| {
        Builder::new_multi_thread()
            .worker_threads(2)
            .thread_name("rustman-io")
            .enable_all()
            .build()
            .map_err(|err| format!("Failed to initialize async runtime: {err}"))
    });
    match result {
        Ok(rt) => Ok(rt.handle().clone()),
        Err(msg) => Err(msg.clone()),
    }
}
