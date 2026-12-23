//! `{{variable}}` interpolation engine for Rustman requests.
//!
//! Precedence (highest to lowest):
//! 1. Runtime / request-scoped variables
//! 2. Active environment variables
//! 3. Global environment variables
//!
//! Built-in dynamic variables:
//! - `{{$timestamp}}` — current Unix timestamp in seconds
//! - `{{$guid}}` — random UUID v4
//! - `{{$randomInt}}` — random integer in `0..1000`

use std::collections::{HashMap, HashSet};

use chrono::Utc;
use core_model::{
    AuthConfig, Environment, KeyValueRow, MultipartField, MultipartFieldValue, RequestBody,
    RequestSpec,
};
use uuid::Uuid;

/// Variable scopes supplied to [`resolve_variables`].
#[derive(Debug, Default)]
pub struct VariableContext<'a> {
    pub global_env: Option<&'a Environment>,
    pub active_env: Option<&'a Environment>,
    pub runtime_vars: Option<&'a HashMap<String, String>>,
}

impl<'a> VariableContext<'a> {
    /// Builds a flattened lookup map honoring precedence: runtime > active > global.
    /// Disabled environment variables are skipped.
    pub fn build_map(&self) -> HashMap<&str, &str> {
        let mut map = HashMap::new();

        if let Some(env) = self.global_env {
            for var in &env.variables {
                if var.enabled && !var.key.is_empty() {
                    map.insert(var.key.as_str(), var.value.as_str());
                }
            }
        }

        if let Some(env) = self.active_env {
            for var in &env.variables {
                if var.enabled && !var.key.is_empty() {
                    map.insert(var.key.as_str(), var.value.as_str());
                }
            }
        }

        if let Some(runtime) = self.runtime_vars {
            for (key, value) in runtime {
                if !key.is_empty() {
                    map.insert(key.as_str(), value.as_str());
                }
            }
        }

        map
    }
}

/// Output of [`resolve_variables`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ResolveResult {
    /// Resolved copy of the request specification ready for HTTP execution.
    pub spec: RequestSpec,
    /// Deduplicated list of variable names that could not be resolved (for non-blocking UI warnings).
    pub unresolved: Vec<String>,
}

/// Resolves all `{{var_name}}` placeholders across a [`RequestSpec`]'s URL, enabled params,
/// enabled headers, auth configuration, and body.
pub fn resolve_variables(spec: &RequestSpec, ctx: &VariableContext<'_>) -> ResolveResult {
    let vars = ctx.build_map();
    let mut unresolved = Vec::new();
    let mut seen_unresolved = HashSet::new();

    let mut resolve = |input: &str| -> String {
        resolve_with_map(input, &vars, &mut unresolved, &mut seen_unresolved)
    };

    let mut out = spec.clone();
    out.url = resolve(&spec.url);

    for row in &mut out.params {
        if row.enabled {
            resolve_row(row, &mut resolve);
        }
    }

    for row in &mut out.headers {
        if row.enabled {
            resolve_row(row, &mut resolve);
        }
    }

    out.auth = match &spec.auth {
        AuthConfig::None => AuthConfig::None,
        AuthConfig::Bearer { token } => AuthConfig::Bearer {
            token: resolve(token),
        },
        AuthConfig::Basic { username, password } => AuthConfig::Basic {
            username: resolve(username),
            password: resolve(password),
        },
        AuthConfig::ApiKey { key, value, add_to } => AuthConfig::ApiKey {
            key: resolve(key),
            value: resolve(value),
            add_to: *add_to,
        },
    };

    out.body = match &spec.body {
        RequestBody::None => RequestBody::None,
        RequestBody::Json(raw) => RequestBody::Json(resolve(raw)),
        RequestBody::Raw {
            content,
            content_type,
        } => RequestBody::Raw {
            content: resolve(content),
            content_type: resolve(content_type),
        },
        RequestBody::FormUrlEncoded(rows) => RequestBody::FormUrlEncoded(
            rows.iter()
                .cloned()
                .map(|mut row| {
                    if row.enabled {
                        resolve_row(&mut row, &mut resolve);
                    }
                    row
                })
                .collect(),
        ),
        RequestBody::Multipart(fields) => RequestBody::Multipart(
            fields
                .iter()
                .cloned()
                .map(|mut field| {
                    if field.enabled {
                        resolve_multipart_field(&mut field, &mut resolve);
                    }
                    field
                })
                .collect(),
        ),
    };

    ResolveResult {
        spec: out,
        unresolved,
    }
}

/// Resolves `{{var_name}}` placeholders in a single string and returns `(resolved, unresolved)`.
pub fn resolve_string(input: &str, ctx: &VariableContext<'_>) -> (String, Vec<String>) {
    let vars = ctx.build_map();
    let mut unresolved = Vec::new();
    let mut seen_unresolved = HashSet::new();
    let resolved = resolve_with_map(input, &vars, &mut unresolved, &mut seen_unresolved);
    (resolved, unresolved)
}

fn resolve_row(row: &mut KeyValueRow, resolve: &mut impl FnMut(&str) -> String) {
    row.key = resolve(&row.key);
    row.value = resolve(&row.value);
}

fn resolve_multipart_field(field: &mut MultipartField, resolve: &mut impl FnMut(&str) -> String) {
    field.key = resolve(&field.key);
    if let MultipartFieldValue::Text(ref mut text) = field.value {
        *text = resolve(text);
    }
}

fn resolve_with_map(
    input: &str,
    vars: &HashMap<&str, &str>,
    unresolved: &mut Vec<String>,
    seen_unresolved: &mut HashSet<String>,
) -> String {
    if !input.contains("{{") {
        return input.to_owned();
    }

    let mut out = String::with_capacity(input.len());
    let mut rest = input;

    while let Some(start) = rest.find("{{") {
        out.push_str(&rest[..start]);
        let after_open = &rest[start + 2..];

        if let Some(end) = after_open.find("}}") {
            let raw_name = &after_open[..end];
            let name = raw_name.trim();

            if name.is_empty() {
                out.push_str(&rest[start..start + 2 + end + 2]);
            } else if let Some(dynamic) = resolve_dynamic(name) {
                out.push_str(&dynamic);
            } else if let Some(val) = vars.get(name) {
                out.push_str(val);
            } else {
                out.push_str("{{");
                out.push_str(raw_name);
                out.push_str("}}");
                if seen_unresolved.insert(name.to_owned()) {
                    unresolved.push(name.to_owned());
                }
            }
            rest = &after_open[end + 2..];
        } else {
            out.push_str(&rest[start..]);
            rest = "";
            break;
        }
    }

    out.push_str(rest);
    out
}

fn resolve_dynamic(name: &str) -> Option<String> {
    match name {
        "$timestamp" => Some(Utc::now().timestamp().to_string()),
        "$guid" => Some(Uuid::new_v4().to_string()),
        "$randomInt" => {
            let num = (Uuid::new_v4().as_u128() % 1000) as u32;
            Some(num.to_string())
        }
        _ => None,
    }
}
