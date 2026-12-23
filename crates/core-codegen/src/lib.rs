//! Code snippet generator for Rustman.
//!
//! Converts a [`RequestSpec`] (typically with `{{var}}` placeholders already
//! resolved) into copy-ready snippets for cURL, Rust (`reqwest`),
//! JavaScript (`fetch`), and Python (`requests`).

use std::fmt::Write as _;

pub mod curl_parser;
pub use curl_parser::{CurlParseError, ParsedCurl, looks_like_curl, parse_curl};

use core_model::{
    ApiKeyLocation, AuthConfig, DEFAULT_TIMEOUT_MS, HttpMethod, MultipartFieldValue, RequestBody,
    RequestSpec,
};

/// Target language / library for generated HTTP request snippets.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default)]
pub enum SnippetLanguage {
    #[default]
    Curl,
    RustReqwest,
    JavaScriptFetch,
    PythonRequests,
}

impl SnippetLanguage {
    /// All supported snippet languages in display order.
    pub const ALL: [Self; 4] = [
        Self::Curl,
        Self::RustReqwest,
        Self::JavaScriptFetch,
        Self::PythonRequests,
    ];

    /// Full human-readable label for menus.
    pub const fn label(&self) -> &'static str {
        match self {
            Self::Curl => "cURL",
            Self::RustReqwest => "Rust (reqwest)",
            Self::JavaScriptFetch => "JavaScript (fetch)",
            Self::PythonRequests => "Python (requests)",
        }
    }

    /// Compact label for drawer dropdown trigger.
    pub const fn short_label(&self) -> &'static str {
        match self {
            Self::Curl => "cURL",
            Self::RustReqwest => "Rust",
            Self::JavaScriptFetch => "JS",
            Self::PythonRequests => "Python",
        }
    }
}

/// Generates a properly escaped request snippet for the given [`SnippetLanguage`].
pub fn generate_snippet(spec: &RequestSpec, language: SnippetLanguage) -> String {
    match language {
        SnippetLanguage::Curl => generate_curl(spec),
        SnippetLanguage::RustReqwest => generate_rust_reqwest(spec),
        SnippetLanguage::JavaScriptFetch => generate_js_fetch(spec),
        SnippetLanguage::PythonRequests => generate_python_requests(spec),
    }
}

/// Builds the full request URL with enabled query parameters and query API keys merged.
pub fn build_full_url(spec: &RequestSpec) -> String {
    let raw_url = spec.url.trim();
    let (without_fragment, fragment) = match raw_url.find('#') {
        Some(idx) => (&raw_url[..idx], Some(&raw_url[idx..])),
        None => (raw_url, None),
    };
    let (base, existing_query) = match without_fragment.find('?') {
        Some(idx) => (&without_fragment[..idx], Some(&without_fragment[idx + 1..])),
        None => (without_fragment, None),
    };

    let mut pairs: Vec<(String, String)> = Vec::new();
    if let Some(q) = existing_query
        && !q.is_empty()
    {
        for part in q.split('&') {
            if part.is_empty() {
                continue;
            }
            if let Some((k, v)) = part.split_once('=') {
                pairs.push((k.to_owned(), v.to_owned()));
            } else {
                pairs.push((part.to_owned(), String::new()));
            }
        }
    }

    // Append enabled query params that are not already present verbatim.
    for row in &spec.params {
        if !row.enabled || row.key.trim().is_empty() {
            continue;
        }
        let encoded_key = encode_query_component(&row.key);
        let encoded_val = encode_query_component(&row.value);
        if !pairs.iter().any(|(k, v)| {
            (k == &row.key || k == &encoded_key) && (v == &row.value || v == &encoded_val)
        }) {
            pairs.push((encoded_key, encoded_val));
        }
    }

    if let AuthConfig::ApiKey {
        key,
        value,
        add_to: ApiKeyLocation::Query,
    } = &spec.auth
        && !key.trim().is_empty()
    {
        let encoded_key = encode_query_component(key);
        let encoded_val = encode_query_component(value);
        if !pairs.iter().any(|(k, _)| k == key || k == &encoded_key) {
            pairs.push((encoded_key, encoded_val));
        }
    }

    let mut out = base.to_owned();
    if !pairs.is_empty() {
        out.push('?');
        for (i, (k, v)) in pairs.iter().enumerate() {
            if i > 0 {
                out.push('&');
            }
            out.push_str(k);
            if !v.is_empty() {
                out.push('=');
                out.push_str(v);
            }
        }
    }
    if let Some(frag) = fragment {
        out.push_str(frag);
    }
    out
}

/// Builds the effective outgoing header list including auth and default `Content-Type`.
pub fn build_effective_headers(spec: &RequestSpec) -> Vec<(String, String)> {
    let mut headers: Vec<(String, String)> = spec
        .headers
        .iter()
        .filter(|h| h.enabled && !h.key.trim().is_empty())
        .map(|h| (h.key.trim().to_owned(), h.value.clone()))
        .collect();

    let has_header = |name: &str, list: &[(String, String)]| {
        list.iter().any(|(k, _)| k.eq_ignore_ascii_case(name))
    };

    match &spec.auth {
        AuthConfig::None => {}
        AuthConfig::Bearer { token } => {
            if !token.is_empty() && !has_header("Authorization", &headers) {
                headers.push(("Authorization".to_owned(), format!("Bearer {token}")));
            }
        }
        AuthConfig::Basic { username, password } => {
            if !has_header("Authorization", &headers) {
                let encoded = encode_base64(format!("{username}:{password}").as_bytes());
                headers.push(("Authorization".to_owned(), format!("Basic {encoded}")));
            }
        }
        AuthConfig::ApiKey {
            key,
            value,
            add_to: ApiKeyLocation::Header,
        } => {
            if !key.trim().is_empty() && !has_header(key.trim(), &headers) {
                headers.push((key.trim().to_owned(), value.clone()));
            }
        }
        AuthConfig::ApiKey {
            add_to: ApiKeyLocation::Query,
            ..
        } => {}
    }

    match &spec.body {
        RequestBody::Json(_) => {
            if !has_header("Content-Type", &headers) {
                headers.push(("Content-Type".to_owned(), "application/json".to_owned()));
            }
        }
        RequestBody::Raw { content_type, .. } => {
            let ct = content_type.trim();
            if !ct.is_empty() && !has_header("Content-Type", &headers) {
                headers.push(("Content-Type".to_owned(), ct.to_owned()));
            }
        }
        RequestBody::FormUrlEncoded(_) => {
            if !has_header("Content-Type", &headers) {
                headers.push((
                    "Content-Type".to_owned(),
                    "application/x-www-form-urlencoded".to_owned(),
                ));
            }
        }
        RequestBody::None | RequestBody::Multipart(_) => {}
    }

    headers
}

// ---------------------------------------------------------------------------
// cURL
// ---------------------------------------------------------------------------

fn generate_curl(spec: &RequestSpec) -> String {
    let url = build_full_url(spec);
    let headers = build_effective_headers(spec);
    let mut lines: Vec<String> = Vec::new();

    let mut first = format!(
        "curl -X {} \"{}\"",
        spec.method.as_str(),
        escape_double_quoted(&url)
    );
    if !spec.follow_redirects {
        first.push_str(" --max-redirs 0");
    }
    if spec.timeout_ms > 0 && spec.timeout_ms != DEFAULT_TIMEOUT_MS {
        let secs = spec.timeout_ms.div_ceil(1000);
        let _ = write!(first, " --max-time {secs}");
    }
    if let Some(proxy) = spec
        .proxy
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
    {
        let _ = write!(first, " --proxy \"{}\"", escape_double_quoted(proxy));
    }
    lines.push(first);

    for (key, value) in headers {
        // For multipart requests, cURL generates the boundary header automatically.
        if matches!(spec.body, RequestBody::Multipart(_))
            && key.eq_ignore_ascii_case("Content-Type")
        {
            continue;
        }
        lines.push(format!(
            "  -H \"{}\"",
            escape_double_quoted(&format!("{key}: {value}"))
        ));
    }

    match &spec.body {
        RequestBody::None => {}
        RequestBody::Json(body) => {
            if !body.is_empty() {
                lines.push(format!("  -d \"{}\"", escape_double_quoted(body)));
            }
        }
        RequestBody::Raw { content, .. } => {
            if !content.is_empty() {
                lines.push(format!(
                    "  --data-raw \"{}\"",
                    escape_double_quoted(content)
                ));
            }
        }
        RequestBody::FormUrlEncoded(rows) => {
            for row in rows {
                if !row.enabled || row.key.trim().is_empty() {
                    continue;
                }
                lines.push(format!(
                    "  --data-urlencode \"{}\"",
                    escape_double_quoted(&format!("{}={}", row.key, row.value))
                ));
            }
        }
        RequestBody::Multipart(fields) => {
            for field in fields {
                if !field.enabled || field.key.trim().is_empty() {
                    continue;
                }
                match &field.value {
                    MultipartFieldValue::Text(val) => {
                        lines.push(format!(
                            "  -F \"{}\"",
                            escape_double_quoted(&format!("{}={val}", field.key))
                        ));
                    }
                    MultipartFieldValue::File { path, .. } => {
                        lines.push(format!(
                            "  -F \"{}\"",
                            escape_double_quoted(&format!("{}=@{}", field.key, path.display()))
                        ));
                    }
                }
            }
        }
    }

    if lines.len() == 1 {
        return lines.remove(0);
    }

    let mut out = String::new();
    for (i, line) in lines.iter().enumerate() {
        out.push_str(line);
        if i + 1 < lines.len() {
            out.push_str(" \\\n");
        }
    }
    out
}

// ---------------------------------------------------------------------------
// Rust (reqwest)
// ---------------------------------------------------------------------------

fn generate_rust_reqwest(spec: &RequestSpec) -> String {
    let url = build_full_url(spec);
    let headers = build_effective_headers(spec);
    let mut out = String::new();

    out.push_str("// Cargo.toml:\n");
    if matches!(spec.body, RequestBody::Multipart(_)) {
        out.push_str("// reqwest = { version = \"0.12\", default-features = false, features = [\"rustls-tls\", \"multipart\"] }\n");
    } else {
        out.push_str("// reqwest = { version = \"0.12\", default-features = false, features = [\"rustls-tls\"] }\n");
    }
    out.push_str("// tokio = { version = \"1\", features = [\"full\"] }\n\n");

    out.push_str("#[tokio::main]\n");
    out.push_str("async fn main() -> Result<(), Box<dyn std::error::Error>> {\n");

    let needs_custom_client =
        !spec.follow_redirects || (spec.timeout_ms > 0 && spec.timeout_ms != DEFAULT_TIMEOUT_MS);
    if needs_custom_client {
        out.push_str("    let client = reqwest::Client::builder()\n");
        if !spec.follow_redirects {
            out.push_str("        .redirect(reqwest::redirect::Policy::none())\n");
        }
        if spec.timeout_ms > 0 && spec.timeout_ms != DEFAULT_TIMEOUT_MS {
            let _ = writeln!(
                out,
                "        .timeout(std::time::Duration::from_millis({}))",
                spec.timeout_ms
            );
        }
        out.push_str("        .build()?;\n\n");
    } else {
        out.push_str("    let client = reqwest::Client::new();\n\n");
    }

    if let RequestBody::Multipart(fields) = &spec.body {
        out.push_str("    let form = reqwest::multipart::Form::new()\n");
        for field in fields {
            if !field.enabled || field.key.trim().is_empty() {
                continue;
            }
            match &field.value {
                MultipartFieldValue::Text(val) => {
                    let _ = writeln!(
                        out,
                        "        .text({}, {})",
                        rust_string(&field.key),
                        rust_string(val)
                    );
                }
                MultipartFieldValue::File { path, .. } => {
                    let _ = writeln!(
                        out,
                        "        .file({}, {}).await?",
                        rust_string(&field.key),
                        rust_string(&path.display().to_string())
                    );
                }
            }
        }
        out.push_str("    ;\n\n");
    }

    let method_expr = match spec.method {
        HttpMethod::Get => "client.get",
        HttpMethod::Post => "client.post",
        HttpMethod::Put => "client.put",
        HttpMethod::Patch => "client.patch",
        HttpMethod::Delete => "client.delete",
        HttpMethod::Head => "client.head",
        HttpMethod::Options => {
            let _ = writeln!(
                out,
                "    let response = client\n        .request(reqwest::Method::OPTIONS, {})",
                rust_string(&url)
            );
            ""
        }
    };
    if !method_expr.is_empty() {
        let _ = writeln!(
            out,
            "    let response = {method_expr}({})",
            rust_string(&url)
        );
    }

    for (key, value) in headers {
        if matches!(spec.body, RequestBody::Multipart(_))
            && key.eq_ignore_ascii_case("Content-Type")
        {
            continue;
        }
        let _ = writeln!(
            out,
            "        .header({}, {})",
            rust_string(&key),
            rust_string(&value)
        );
    }

    match &spec.body {
        RequestBody::None => {}
        RequestBody::Json(body) => {
            if !body.is_empty() {
                let _ = writeln!(out, "        .body({})", rust_raw_string(body));
            }
        }
        RequestBody::Raw { content, .. } => {
            if !content.is_empty() {
                let _ = writeln!(out, "        .body({})", rust_raw_string(content));
            }
        }
        RequestBody::FormUrlEncoded(rows) => {
            let active: Vec<_> = rows
                .iter()
                .filter(|r| r.enabled && !r.key.trim().is_empty())
                .collect();
            if !active.is_empty() {
                out.push_str("        .form(&[\n");
                for row in active {
                    let _ = writeln!(
                        out,
                        "            ({}, {}),",
                        rust_string(&row.key),
                        rust_string(&row.value)
                    );
                }
                out.push_str("        ])\n");
            }
        }
        RequestBody::Multipart(_) => {
            out.push_str("        .multipart(form)\n");
        }
    }

    out.push_str("        .send()\n");
    out.push_str("        .await?;\n\n");
    out.push_str("    println!(\"Status: {}\", response.status());\n");
    out.push_str("    println!(\"{}\", response.text().await?);\n");
    out.push_str("    Ok(())\n");
    out.push('}');
    out
}

// ---------------------------------------------------------------------------
// JavaScript (fetch)
// ---------------------------------------------------------------------------

fn generate_js_fetch(spec: &RequestSpec) -> String {
    let url = build_full_url(spec);
    let headers = build_effective_headers(spec);
    let mut out = String::new();

    if let RequestBody::FormUrlEncoded(rows) = &spec.body {
        let active: Vec<_> = rows
            .iter()
            .filter(|r| r.enabled && !r.key.trim().is_empty())
            .collect();
        out.push_str("const body = new URLSearchParams({\n");
        for row in active {
            let _ = writeln!(out, "  {}: {},", js_string(&row.key), js_string(&row.value));
        }
        out.push_str("});\n\n");
    } else if let RequestBody::Multipart(fields) = &spec.body {
        out.push_str("const formData = new FormData();\n");
        for field in fields {
            if !field.enabled || field.key.trim().is_empty() {
                continue;
            }
            match &field.value {
                MultipartFieldValue::Text(val) => {
                    let _ = writeln!(
                        out,
                        "formData.append({}, {});",
                        js_string(&field.key),
                        js_string(val)
                    );
                }
                MultipartFieldValue::File { path, .. } => {
                    let _ = writeln!(
                        out,
                        "// Attach file from {}\nformData.append({}, fileBlob);",
                        path.display(),
                        js_string(&field.key)
                    );
                }
            }
        }
        out.push('\n');
    }

    let _ = writeln!(out, "const response = await fetch({}, {{", js_string(&url));
    let _ = writeln!(out, "  method: {},", js_string(spec.method.as_str()));
    if !spec.follow_redirects {
        out.push_str("  redirect: \"manual\",\n");
    }

    let filtered_headers: Vec<_> = headers
        .into_iter()
        .filter(|(k, _)| {
            !(matches!(spec.body, RequestBody::Multipart(_))
                && k.eq_ignore_ascii_case("Content-Type"))
        })
        .collect();
    if !filtered_headers.is_empty() {
        out.push_str("  headers: {\n");
        for (k, v) in filtered_headers {
            let _ = writeln!(out, "    {}: {},", js_string(&k), js_string(&v));
        }
        out.push_str("  },\n");
    }

    match &spec.body {
        RequestBody::None => {}
        RequestBody::Json(body) => {
            if !body.is_empty() {
                let _ = writeln!(out, "  body: {},", js_string(body));
            }
        }
        RequestBody::Raw { content, .. } => {
            if !content.is_empty() {
                let _ = writeln!(out, "  body: {},", js_string(content));
            }
        }
        RequestBody::FormUrlEncoded(_) => {
            out.push_str("  body,\n");
        }
        RequestBody::Multipart(_) => {
            out.push_str("  body: formData,\n");
        }
    }

    out.push_str("});\n\n");
    out.push_str("const data = await response.text();\n");
    out.push_str("console.log(response.status, data);");
    out
}

// ---------------------------------------------------------------------------
// Python (requests)
// ---------------------------------------------------------------------------

fn generate_python_requests(spec: &RequestSpec) -> String {
    let url = build_full_url(spec);
    let headers = build_effective_headers(spec);
    let mut out = String::new();

    out.push_str("import requests\n\n");
    let _ = writeln!(out, "url = {}", py_string(&url));

    let filtered_headers: Vec<_> = headers
        .into_iter()
        .filter(|(k, _)| {
            !(matches!(spec.body, RequestBody::Multipart(_))
                && k.eq_ignore_ascii_case("Content-Type"))
        })
        .collect();
    if !filtered_headers.is_empty() {
        out.push_str("headers = {\n");
        for (k, v) in &filtered_headers {
            let _ = writeln!(out, "    {}: {},", py_string(k), py_string(v));
        }
        out.push_str("}\n");
    }

    let mut kwargs: Vec<String> = Vec::new();
    if !filtered_headers.is_empty() {
        kwargs.push("headers=headers".to_owned());
    }

    match &spec.body {
        RequestBody::None => {}
        RequestBody::Json(body) => {
            if !body.is_empty() {
                let _ = writeln!(out, "payload = {}", py_string(body));
                kwargs.push("data=payload".to_owned());
            }
        }
        RequestBody::Raw { content, .. } => {
            if !content.is_empty() {
                let _ = writeln!(out, "payload = {}", py_string(content));
                kwargs.push("data=payload".to_owned());
            }
        }
        RequestBody::FormUrlEncoded(rows) => {
            let active: Vec<_> = rows
                .iter()
                .filter(|r| r.enabled && !r.key.trim().is_empty())
                .collect();
            if !active.is_empty() {
                out.push_str("payload = {\n");
                for row in active {
                    let _ = writeln!(
                        out,
                        "    {}: {},",
                        py_string(&row.key),
                        py_string(&row.value)
                    );
                }
                out.push_str("}\n");
                kwargs.push("data=payload".to_owned());
            }
        }
        RequestBody::Multipart(fields) => {
            let mut text_fields = Vec::new();
            let mut file_fields = Vec::new();
            for field in fields {
                if !field.enabled || field.key.trim().is_empty() {
                    continue;
                }
                match &field.value {
                    MultipartFieldValue::Text(v) => {
                        text_fields.push((field.key.as_str(), v.as_str()))
                    }
                    MultipartFieldValue::File { path, .. } => {
                        file_fields.push((field.key.as_str(), path.display().to_string()))
                    }
                }
            }
            if !text_fields.is_empty() {
                out.push_str("payload = {\n");
                for (k, v) in text_fields {
                    let _ = writeln!(out, "    {}: {},", py_string(k), py_string(v));
                }
                out.push_str("}\n");
                kwargs.push("data=payload".to_owned());
            }
            if !file_fields.is_empty() {
                out.push_str("files = [\n");
                for (k, p) in file_fields {
                    let _ = writeln!(
                        out,
                        "    ({}, open({}, \"rb\")),",
                        py_string(k),
                        py_string(&p)
                    );
                }
                out.push_str("]\n");
                kwargs.push("files=files".to_owned());
            }
        }
    }

    if !spec.follow_redirects {
        kwargs.push("allow_redirects=False".to_owned());
    }
    if spec.timeout_ms > 0 && spec.timeout_ms != DEFAULT_TIMEOUT_MS {
        let secs = spec.timeout_ms as f64 / 1000.0;
        kwargs.push(format!("timeout={secs:.1}"));
    }

    out.push('\n');
    if kwargs.is_empty() {
        let _ = writeln!(
            out,
            "response = requests.request({}, url)",
            py_string(spec.method.as_str())
        );
    } else {
        let _ = writeln!(
            out,
            "response = requests.request({}, url, {})",
            py_string(spec.method.as_str()),
            kwargs.join(", ")
        );
    }
    out.push_str("print(response.status_code, response.text)");
    out
}

// ---------------------------------------------------------------------------
// Escaping & encoding helpers
// ---------------------------------------------------------------------------

fn escape_double_quoted(input: &str) -> String {
    let mut out = String::with_capacity(input.len());
    for ch in input.chars() {
        match ch {
            '\\' => out.push_str("\\\\"),
            '"' => out.push_str("\\\""),
            '$' => out.push_str("\\$"),
            '`' => out.push_str("\\`"),
            '\n' => out.push_str("\\n"),
            '\r' => out.push_str("\\r"),
            _ => out.push(ch),
        }
    }
    out
}

fn rust_string(input: &str) -> String {
    let mut out = String::with_capacity(input.len() + 2);
    out.push('"');
    for ch in input.chars() {
        match ch {
            '\\' => out.push_str("\\\\"),
            '"' => out.push_str("\\\""),
            '\n' => out.push_str("\\n"),
            '\r' => out.push_str("\\r"),
            '\t' => out.push_str("\\t"),
            _ => out.push(ch),
        }
    }
    out.push('"');
    out
}

fn rust_raw_string(input: &str) -> String {
    if !input.contains('"') && !input.contains('\\') && !input.contains('\n') {
        return rust_string(input);
    }
    let mut hashes = "#".to_owned();
    while input.contains(&format!("\"{hashes}")) {
        hashes.push('#');
    }
    format!("r{hashes}\"{input}\"{hashes}")
}

fn js_string(input: &str) -> String {
    let mut out = String::with_capacity(input.len() + 2);
    out.push('"');
    for ch in input.chars() {
        match ch {
            '\\' => out.push_str("\\\\"),
            '"' => out.push_str("\\\""),
            '\n' => out.push_str("\\n"),
            '\r' => out.push_str("\\r"),
            '\t' => out.push_str("\\t"),
            _ => out.push(ch),
        }
    }
    out.push('"');
    out
}

fn py_string(input: &str) -> String {
    js_string(input)
}

/// Encodes a query key/value while preserving `{{var}}` tokens verbatim.
fn encode_query_component(input: &str) -> String {
    let mut out = String::with_capacity(input.len());
    let bytes = input.as_bytes();
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] == b'{'
            && bytes.get(i + 1) == Some(&b'{')
            && let Some(rel_end) = input[i..].find("}}")
        {
            out.push_str(&input[i..i + rel_end + 2]);
            i += rel_end + 2;
            continue;
        }
        let ch = bytes[i];
        if ch.is_ascii_alphanumeric() || matches!(ch, b'-' | b'_' | b'.' | b'~') {
            out.push(ch as char);
        } else if ch == b' ' {
            out.push_str("%20");
        } else {
            let _ = write!(out, "%{ch:02X}");
        }
        i += 1;
    }
    out
}

fn encode_base64(input: &[u8]) -> String {
    const TABLE: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    let mut out = String::with_capacity(input.len().div_ceil(3) * 4);
    for chunk in input.chunks(3) {
        let b0 = chunk[0] as u32;
        let b1 = chunk.get(1).copied().unwrap_or(0) as u32;
        let b2 = chunk.get(2).copied().unwrap_or(0) as u32;
        let n = (b0 << 16) | (b1 << 8) | b2;
        out.push(TABLE[((n >> 18) & 0x3f) as usize] as char);
        out.push(TABLE[((n >> 12) & 0x3f) as usize] as char);
        if chunk.len() > 1 {
            out.push(TABLE[((n >> 6) & 0x3f) as usize] as char);
        } else {
            out.push('=');
        }
        if chunk.len() > 2 {
            out.push(TABLE[(n & 0x3f) as usize] as char);
        } else {
            out.push('=');
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use core_model::{KeyValueRow, MultipartField};

    fn sample_get() -> RequestSpec {
        let mut spec = RequestSpec::new(HttpMethod::Get, "https://api.example.com/v2/items");
        spec.params.push(KeyValueRow::new("page", "1"));
        spec.params
            .push(KeyValueRow::with_description("filter", "unread", "", false));
        spec.headers
            .push(KeyValueRow::new("Accept", "application/json"));
        spec.auth = AuthConfig::Bearer {
            token: "tok_live_123".to_owned(),
        };
        spec
    }

    #[test]
    fn curl_get_matches_multiline_continuation_format() {
        let spec = sample_get();
        let out = generate_snippet(&spec, SnippetLanguage::Curl);
        assert!(out.starts_with("curl -X GET \"https://api.example.com/v2/items?page=1\" \\\n"));
        assert!(out.contains("  -H \"Accept: application/json\" \\\n"));
        assert!(out.contains("  -H \"Authorization: Bearer tok_live_123\""));
        assert!(!out.contains("filter=unread"));
    }

    #[test]
    fn curl_escapes_quotes_json_body_and_shell_chars() {
        let mut spec = RequestSpec::new(HttpMethod::Post, "https://api.example.com/echo");
        spec.headers
            .push(KeyValueRow::new("X-Custom", "say \"hi\" $USER `id`"));
        spec.body = RequestBody::Json("{\"msg\":\"hello \\\"world\\\"\",\"ok\":true}".to_owned());

        let out = generate_snippet(&spec, SnippetLanguage::Curl);
        assert!(out.contains(r#"-H "X-Custom: say \"hi\" \$USER \`id\`""#));
        assert!(out.contains("Content-Type: application/json"));
        assert!(out.contains(r#"-d "{\"msg\":\"hello \\\"world\\\"\",\"ok\":true}""#));
    }

    #[test]
    fn rust_reqwest_includes_cargo_hint_and_raw_body() {
        let mut spec = RequestSpec::new(HttpMethod::Post, "https://api.example.com/posts");
        spec.body = RequestBody::Json("{\n  \"title\": \"Rustman\"\n}".to_owned());

        let out = generate_snippet(&spec, SnippetLanguage::RustReqwest);
        assert!(out.contains("// Cargo.toml:"));
        assert!(out.contains("reqwest = {"));
        assert!(out.contains("client.post(\"https://api.example.com/posts\")"));
        assert!(out.contains("r#\""));
        assert!(out.contains(".header(\"Content-Type\", \"application/json\")"));
    }

    #[test]
    fn javascript_fetch_escapes_headers_and_body() {
        let mut spec = RequestSpec::new(HttpMethod::Put, "https://api.example.com/user");
        spec.headers.push(KeyValueRow::new("X-Tag", "a\"b\\c"));
        spec.body = RequestBody::Json("{\"name\":\"Ada\"}".to_owned());

        let out = generate_snippet(&spec, SnippetLanguage::JavaScriptFetch);
        assert!(out.contains("await fetch(\"https://api.example.com/user\""));
        assert!(out.contains("method: \"PUT\""));
        assert!(out.contains(r#""X-Tag": "a\"b\\c""#));
        assert!(out.contains(r#"body: "{\"name\":\"Ada\"}""#));
    }

    #[test]
    fn python_requests_supports_basic_auth_and_form_data() {
        let mut spec = RequestSpec::new(HttpMethod::Post, "https://api.example.com/login");
        spec.auth = AuthConfig::Basic {
            username: "admin".to_owned(),
            password: "secret".to_owned(),
        };
        spec.body = RequestBody::FormUrlEncoded(vec![
            KeyValueRow::new("grant_type", "client_credentials"),
            KeyValueRow::with_description("unused", "no", "", false),
        ]);

        let out = generate_snippet(&spec, SnippetLanguage::PythonRequests);
        assert!(out.contains("import requests"));
        assert!(out.contains("Basic YWRtaW46c2VjcmV0"));
        assert!(out.contains("\"grant_type\": \"client_credentials\""));
        assert!(!out.contains("unused"));
        assert!(out.contains("data=payload"));
    }

    #[test]
    fn multipart_and_query_api_key_work_across_curl() {
        let mut spec = RequestSpec::new(HttpMethod::Post, "https://api.example.com/upload?v=1");
        spec.auth = AuthConfig::ApiKey {
            key: "api_key".to_owned(),
            value: "k_123".to_owned(),
            add_to: ApiKeyLocation::Query,
        };
        spec.body = RequestBody::Multipart(vec![
            MultipartField::text("note", "hi"),
            MultipartField::file("file", "report.pdf"),
        ]);

        let out = generate_snippet(&spec, SnippetLanguage::Curl);
        assert!(out.contains("https://api.example.com/upload?v=1&api_key=k_123"));
        assert!(out.contains("-F \"note=hi\""));
        assert!(out.contains("-F \"file=@report.pdf\""));
    }

    #[test]
    fn url_preserves_template_variables() {
        let mut spec = RequestSpec::new(HttpMethod::Get, "{{baseUrl}}/users");
        spec.params.push(KeyValueRow::new("token", "{{apiToken}}"));
        assert_eq!(
            build_full_url(&spec),
            "{{baseUrl}}/users?token={{apiToken}}"
        );
    }
}
