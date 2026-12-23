//! Embedded QuickJS scripting sandbox for Rustman.
//!
//! Provides a timeout- and memory-bounded QuickJS runtime exposing the
//! `rustman.*` API (and Postman-compatible `pm.*` alias) for pre-request and
//! post-response scripts.

use std::collections::BTreeMap;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};

use core_model::{Environment, ResponseData};
use rquickjs::{Context, Runtime};
use serde::{Deserialize, Serialize};

/// Default script execution timeout (2 seconds).
pub const DEFAULT_TIMEOUT_MS: u64 = 2_000;

/// Default QuickJS heap memory limit (16 MiB).
pub const DEFAULT_MEMORY_LIMIT_BYTES: usize = 16 * 1024 * 1024;

/// Default QuickJS max call stack size (1 MiB).
const DEFAULT_MAX_STACK_SIZE_BYTES: usize = 1024 * 1024;

/// Configuration limits for a single sandboxed script execution.
#[derive(Debug, Clone, Copy)]
pub struct ScriptLimits {
    /// Maximum wall-clock duration before interrupting execution.
    pub timeout: Duration,
    /// Maximum QuickJS heap allocation in bytes.
    pub memory_limit_bytes: usize,
}

impl Default for ScriptLimits {
    fn default() -> Self {
        Self {
            timeout: Duration::from_millis(DEFAULT_TIMEOUT_MS),
            memory_limit_bytes: DEFAULT_MEMORY_LIMIT_BYTES,
        }
    }
}

/// Snapshot of an HTTP response exposed as `rustman.response` / `pm.response`.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ScriptResponse {
    pub code: u16,
    pub status: String,
    #[serde(rename = "responseTime")]
    pub response_time: u64,
    pub headers: BTreeMap<String, String>,
    pub body: String,
}

impl ScriptResponse {
    /// Builds a script-visible response snapshot from a `core_model::ResponseData`.
    pub fn from_response_data(resp: &ResponseData) -> Self {
        let mut headers = BTreeMap::new();
        for h in &resp.headers {
            headers.insert(h.name.to_ascii_lowercase(), h.value.clone());
        }
        Self {
            code: resp.status,
            status: resp.status_text.clone(),
            response_time: resp.timing.total_ms,
            headers,
            body: String::from_utf8_lossy(&resp.body_bytes).into_owned(),
        }
    }
}

/// Log severity level captured from `console.*` calls inside a script.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum ScriptLogLevel {
    Log,
    Warn,
    Error,
}

/// A single structured log line emitted by `console.log` / `warn` / `error`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ScriptLogEntry {
    pub level: ScriptLogLevel,
    pub message: String,
}

/// Outcome of a single `rustman.test(name, fn)` / `pm.test(name, fn)` call.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct TestCaseResult {
    pub name: String,
    pub passed: bool,
    pub error: Option<String>,
    pub duration_ms: u64,
}

/// Combined result returned after running a pre-request or post-response script.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct ScriptRunResult {
    pub tests: Vec<TestCaseResult>,
    pub updated_env_vars: BTreeMap<String, String>,
    pub logs: Vec<ScriptLogEntry>,
    pub error: Option<String>,
}

impl ScriptRunResult {
    /// Returns `(passed_count, total_count)`.
    pub fn summary_counts(&self) -> (usize, usize) {
        let passed = self.tests.iter().filter(|t| t.passed).count();
        (passed, self.tests.len())
    }
}

#[derive(Debug, Serialize)]
struct BootstrapPayload<'a> {
    env: &'a BTreeMap<String, String>,
    response: Option<&'a ScriptResponse>,
}

#[derive(Debug, Default, Deserialize)]
struct CollectedPayload {
    tests: Vec<TestCaseResult>,
    updated_env_vars: BTreeMap<String, String>,
    logs: Vec<ScriptLogEntry>,
}

const BOOTSTRAP_JS: &str = r#"
(function(initJson) {
    const init = JSON.parse(initJson);
    const envStore = Object.assign(Object.create(null), init.env || {});
    const updatedEnv = Object.create(null);
    const tests = [];
    const logs = [];

    function formatArg(arg) {
        if (arg === undefined) return "undefined";
        if (arg === null) return "null";
        if (typeof arg === "string") return arg;
        try {
            return JSON.stringify(arg);
        } catch (_) {
            return String(arg);
        }
    }

    function pushLog(level, args) {
        logs.push({
            level: level,
            message: Array.prototype.map.call(args, formatArg).join(" ")
        });
    }

    globalThis.console = {
        log: function() { pushLog("log", arguments); },
        warn: function() { pushLog("warn", arguments); },
        error: function() { pushLog("error", arguments); }
    };

    function deepEqual(a, b) {
        if (a === b) return true;
        if (a === null || b === null || typeof a !== "object" || typeof b !== "object") {
            return false;
        }
        const ka = Object.keys(a);
        const kb = Object.keys(b);
        if (ka.length !== kb.length) return false;
        for (let i = 0; i < ka.length; i++) {
            const k = ka[i];
            if (!Object.prototype.hasOwnProperty.call(b, k)) return false;
            if (!deepEqual(a[k], b[k])) return false;
        }
        return true;
    }

    function fail(msg) {
        throw new Error(msg);
    }

    function makeExpect(actual, negate) {
        function assert(cond, msg, negMsg) {
            const ok = negate ? !cond : cond;
            if (!ok) {
                fail(negate ? negMsg : msg);
            }
        }

        const chain = {
            equal: function(expected) {
                assert(
                    actual === expected,
                    "Expected " + formatArg(actual) + " to equal " + formatArg(expected),
                    "Expected " + formatArg(actual) + " not to equal " + formatArg(expected)
                );
                return chain;
            },
            eql: function(expected) {
                assert(
                    deepEqual(actual, expected),
                    "Expected " + formatArg(actual) + " to deeply equal " + formatArg(expected),
                    "Expected " + formatArg(actual) + " not to deeply equal " + formatArg(expected)
                );
                return chain;
            },
            match: function(pattern) {
                const regex = pattern instanceof RegExp ? pattern : new RegExp(pattern);
                const str = actual === undefined || actual === null ? "" : String(actual);
                assert(
                    regex.test(str),
                    "Expected " + formatArg(actual) + " to match " + String(regex),
                    "Expected " + formatArg(actual) + " not to match " + String(regex)
                );
                return chain;
            },
            include: function(item) {
                let found = false;
                if (typeof actual === "string") {
                    found = actual.indexOf(String(item)) !== -1;
                } else if (Array.isArray(actual)) {
                    found = actual.indexOf(item) !== -1;
                } else if (actual && typeof actual === "object") {
                    found = Object.prototype.hasOwnProperty.call(actual, item);
                }
                assert(
                    found,
                    "Expected " + formatArg(actual) + " to include " + formatArg(item),
                    "Expected " + formatArg(actual) + " not to include " + formatArg(item)
                );
                return chain;
            },
            have: {
                status: function(expected) {
                    const code = (actual && typeof actual === "object" && "code" in actual)
                        ? actual.code
                        : actual;
                    assert(
                        code === expected,
                        "Expected status " + formatArg(expected) + " but got " + formatArg(code),
                        "Expected status not to be " + formatArg(expected)
                    );
                    return chain;
                }
            },
            be: {
                below: function(threshold) {
                    assert(
                        typeof actual === "number" && actual < threshold,
                        "Expected " + formatArg(actual) + " to be below " + formatArg(threshold),
                        "Expected " + formatArg(actual) + " not to be below " + formatArg(threshold)
                    );
                    return chain;
                },
                above: function(threshold) {
                    assert(
                        typeof actual === "number" && actual > threshold,
                        "Expected " + formatArg(actual) + " to be above " + formatArg(threshold),
                        "Expected " + formatArg(actual) + " not to be above " + formatArg(threshold)
                    );
                    return chain;
                },
                a: function(typeName) {
                    const actualType = Array.isArray(actual) ? "array" : typeof actual;
                    assert(
                        actualType === String(typeName).toLowerCase(),
                        "Expected type " + typeName + " but got " + actualType,
                        "Expected type not to be " + typeName
                    );
                    return chain;
                }
            }
        };

        Object.defineProperty(chain.be, "ok", {
            get: function() {
                assert(
                    Boolean(actual),
                    "Expected " + formatArg(actual) + " to be truthy",
                    "Expected " + formatArg(actual) + " to be falsy"
                );
                return chain;
            }
        });

        const api = { to: chain };
        if (!negate) {
            Object.defineProperty(api, "not", {
                get: function() {
                    return makeExpect(actual, true);
                }
            });
        }
        return api;
    }

    let responseObj = undefined;
    if (init.response) {
        const raw = init.response;
        const headersMap = raw.headers || {};
        responseObj = {
            code: raw.code,
            status: raw.status,
            responseTime: raw.responseTime,
            time: raw.responseTime,
            headers: headersMap,
            text: function() {
                return raw.body;
            },
            json: function() {
                return JSON.parse(raw.body);
            },
            to: {
                have: {
                    status: function(expected) {
                        if (raw.code !== expected) {
                            fail("Expected status " + expected + " but got " + raw.code);
                        }
                    }
                }
            }
        };
    }

    const rustmanApi = {
        environment: {
            get: function(key) {
                const k = String(key);
                return Object.prototype.hasOwnProperty.call(envStore, k) ? envStore[k] : undefined;
            },
            set: function(key, value) {
                const k = String(key);
                const v = value === undefined || value === null ? "" : String(value);
                envStore[k] = v;
                updatedEnv[k] = v;
            },
            has: function(key) {
                return Object.prototype.hasOwnProperty.call(envStore, String(key));
            },
            unset: function(key) {
                const k = String(key);
                delete envStore[k];
                updatedEnv[k] = "";
            }
        },
        response: responseObj,
        test: function(name, fn) {
            const start = Date.now();
            try {
                fn();
                tests.push({
                    name: String(name),
                    passed: true,
                    error: null,
                    duration_ms: Math.max(0, Date.now() - start)
                });
            } catch (err) {
                tests.push({
                    name: String(name),
                    passed: false,
                    error: err && err.message ? String(err.message) : String(err),
                    duration_ms: Math.max(0, Date.now() - start)
                });
            }
        },
        expect: function(value) {
            return makeExpect(value, false);
        }
    };

    globalThis.rustman = rustmanApi;
    globalThis.pm = rustmanApi;

    globalThis.__rustman_collect = function() {
        return JSON.stringify({
            tests: tests,
            updated_env_vars: updatedEnv,
            logs: logs
        });
    };
})(__rustman_init_json);
"#;

/// Builds a key-value map of enabled environment variables for script execution.
pub fn env_to_map(env: Option<&Environment>) -> BTreeMap<String, String> {
    let mut map = BTreeMap::new();
    if let Some(env) = env {
        for var in &env.variables {
            if var.enabled && !var.key.trim().is_empty() {
                map.insert(var.key.clone(), var.value.clone());
            }
        }
    }
    map
}

/// Executes a pre-request or post-response JavaScript snippet inside a sandboxed QuickJS runtime.
///
/// Empty or whitespace-only scripts return an empty [`ScriptRunResult`] immediately.
pub fn run_script(
    source: &str,
    env_vars: &BTreeMap<String, String>,
    response: Option<&ScriptResponse>,
    limits: ScriptLimits,
) -> ScriptRunResult {
    if source.trim().is_empty() {
        return ScriptRunResult::default();
    }

    let runtime = match Runtime::new() {
        Ok(rt) => rt,
        Err(err) => {
            return ScriptRunResult {
                error: Some(format!("Failed to initialize QuickJS runtime: {err}")),
                ..Default::default()
            };
        }
    };

    runtime.set_memory_limit(limits.memory_limit_bytes);
    runtime.set_max_stack_size(DEFAULT_MAX_STACK_SIZE_BYTES);

    let timed_out = Arc::new(AtomicBool::new(false));
    let timed_out_flag = Arc::clone(&timed_out);
    let collecting = Arc::new(AtomicBool::new(false));
    let collecting_flag = Arc::clone(&collecting);
    let start = Instant::now();
    let timeout = limits.timeout;
    runtime.set_interrupt_handler(Some(Box::new(move || {
        if collecting_flag.load(Ordering::SeqCst) {
            return false;
        }
        if start.elapsed() >= timeout {
            timed_out_flag.store(true, Ordering::SeqCst);
            true
        } else {
            false
        }
    })));

    let context = match Context::full(&runtime) {
        Ok(ctx) => ctx,
        Err(err) => {
            return ScriptRunResult {
                error: Some(format!("Failed to initialize QuickJS context: {err}")),
                ..Default::default()
            };
        }
    };

    let init_json = match serde_json::to_string(&BootstrapPayload {
        env: env_vars,
        response,
    }) {
        Ok(s) => s,
        Err(err) => {
            return ScriptRunResult {
                error: Some(format!("Failed to serialize script context: {err}")),
                ..Default::default()
            };
        }
    };

    let mut result = ScriptRunResult::default();

    context.with(|ctx| {
        if let Err(err) = ctx.globals().set("__rustman_init_json", init_json) {
            result.error = Some(format!("Failed to bind script context: {err}"));
            return;
        }

        if let Err(err) = ctx.eval::<(), _>(BOOTSTRAP_JS) {
            result.error = Some(format_js_error(&ctx, err, false, timeout));
            return;
        }

        if let Err(err) = ctx.eval::<(), _>(source) {
            let did_timeout = timed_out.load(Ordering::SeqCst);
            result.error = Some(format_js_error(&ctx, err, did_timeout, timeout));
        }

        // Bypass the timeout interrupt while collecting results so logs/tests
        // recorded before a timeout or error are still returned.
        collecting.store(true, Ordering::SeqCst);

        if let Ok(collected_json) = ctx.eval::<String, _>("__rustman_collect()")
            && let Ok(collected) = serde_json::from_str::<CollectedPayload>(&collected_json)
        {
            result.tests = collected.tests;
            result.updated_env_vars = collected.updated_env_vars;
            result.logs = collected.logs;
        }
    });

    result
}

fn format_js_error(
    ctx: &rquickjs::Ctx<'_>,
    err: rquickjs::Error,
    timed_out: bool,
    timeout: Duration,
) -> String {
    if timed_out {
        return format!("Script timed out after {} ms", timeout.as_millis());
    }
    if err.is_exception() {
        let caught = ctx.catch();
        if let Some(exc) = caught.as_exception() {
            if let Some(msg) = exc.message() {
                return msg;
            }
            return exc.to_string();
        }
        return format!("{caught:?}");
    }
    err.to_string()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sample_response() -> ScriptResponse {
        let mut headers = BTreeMap::new();
        headers.insert("content-type".to_owned(), "application/json".to_owned());
        ScriptResponse {
            code: 201,
            status: "Created".to_owned(),
            response_time: 78,
            headers,
            body: r#"{"id":"notif_12345","status":"sent","count":3}"#.to_owned(),
        }
    }

    #[test]
    fn empty_script_is_noop() {
        let env = BTreeMap::new();
        let res = run_script("   \n  ", &env, None, ScriptLimits::default());
        assert!(res.error.is_none());
        assert!(res.tests.is_empty());
        assert!(res.updated_env_vars.is_empty());
        assert!(res.logs.is_empty());
    }

    #[test]
    fn rustman_tests_and_assertions_pass_and_fail() {
        let env = BTreeMap::new();
        let resp = sample_response();
        let script = r#"
            rustman.test("Status is 201 Created", () => {
                rustman.response.to.have.status(201);
            });
            rustman.test("Notification ID generated", () => {
                const body = rustman.response.json();
                rustman.expect(body.id).to.match(/^notif_/);
                rustman.expect(body.status).to.equal("sent");
            });
            rustman.test("Timing is within 150ms SLA", () => {
                rustman.expect(rustman.response.time).to.be.below(150);
            });
            rustman.test("Intentional failure", () => {
                const body = rustman.response.json();
                rustman.expect(body.count).to.equal(99);
            });
        "#;

        let res = run_script(script, &env, Some(&resp), ScriptLimits::default());
        assert!(res.error.is_none(), "unexpected error: {:?}", res.error);
        assert_eq!(res.summary_counts(), (3, 4));
        assert!(res.tests[0].passed);
        assert!(res.tests[1].passed);
        assert!(res.tests[2].passed);
        assert!(!res.tests[3].passed);
        assert!(
            res.tests[3]
                .error
                .as_deref()
                .is_some_and(|e| e.contains("Expected 3 to equal 99"))
        );
    }

    #[test]
    fn pm_alias_and_env_mutation_and_console_log() {
        let mut env = BTreeMap::new();
        env.insert("baseUrl".to_owned(), "https://api.example.com".to_owned());

        let resp = sample_response();
        let script = r#"
            const base = pm.environment.get("baseUrl");
            const data = pm.response.json();
            pm.environment.set("lastNotifId", data.id);
            console.log("Saved", data.id, "for", base);
            pm.test("pm.expect status", () => {
                pm.expect(pm.response).to.have.status(201);
                pm.expect(pm.environment.get("lastNotifId")).to.equal("notif_12345");
            });
        "#;

        let res = run_script(script, &env, Some(&resp), ScriptLimits::default());
        assert!(res.error.is_none(), "unexpected error: {:?}", res.error);
        assert_eq!(res.summary_counts(), (1, 1));
        assert_eq!(
            res.updated_env_vars.get("lastNotifId").map(String::as_str),
            Some("notif_12345")
        );
        assert_eq!(res.logs.len(), 1);
        assert_eq!(res.logs[0].level, ScriptLogLevel::Log);
        assert!(res.logs[0].message.contains("notif_12345"));
    }

    #[test]
    fn infinite_loop_times_out_safely() {
        let env = BTreeMap::new();
        let limits = ScriptLimits {
            timeout: Duration::from_millis(120),
            memory_limit_bytes: DEFAULT_MEMORY_LIMIT_BYTES,
        };
        let res = run_script("while (true) {}", &env, None, limits);
        assert!(
            res.error
                .as_deref()
                .is_some_and(|e| e.contains("timed out")),
            "expected timeout error, got: {:?}",
            res.error
        );
    }

    #[test]
    fn syntax_error_is_reported_gracefully() {
        let env = BTreeMap::new();
        let res = run_script("function broken( {", &env, None, ScriptLimits::default());
        assert!(res.error.is_some());
    }
}
