//! cURL command parser for Rustman.
//!
//! Converts pasted single-line or multi-line `curl` commands (POSIX `\`,
//! Windows CMD `^`, or PowerShell `` ` `` continuations) into a [`RequestSpec`].

use core_model::{AuthConfig, HttpMethod, KeyValueRow, MultipartField, RequestBody, RequestSpec};

/// Result of parsing a `curl` command into a [`RequestSpec`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ParsedCurl {
    pub spec: RequestSpec,
    /// Non-fatal notes about skipped or unmapped flags.
    pub warnings: Vec<String>,
}

/// Errors returned by [`parse_curl`].
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum CurlParseError {
    #[error("input is not a cURL command")]
    NotCurlCommand,
    #[error("unclosed quote in cURL command")]
    UnclosedQuote,
    #[error("missing value for flag '{0}'")]
    MissingFlagValue(String),
    #[error("unsupported HTTP method '{0}'")]
    InvalidMethod(String),
    #[error("missing request URL in cURL command")]
    MissingUrl,
}

/// Returns `true` when `input` looks like a `curl` command rather than a plain URL.
pub fn looks_like_curl(input: &str) -> bool {
    let trimmed = input.trim_start();
    let lower = trimmed.to_ascii_lowercase();
    for prefix in ["curl.exe", "curl"] {
        if let Some(rest) = lower.strip_prefix(prefix) {
            return rest.starts_with(char::is_whitespace);
        }
    }
    false
}

/// Parses a `curl` command string into a [`ParsedCurl`] containing a [`RequestSpec`].
pub fn parse_curl(input: &str) -> Result<ParsedCurl, CurlParseError> {
    if !looks_like_curl(input) {
        return Err(CurlParseError::NotCurlCommand);
    }

    let tokens = tokenize_curl(input)?;
    let Some((first, args)) = tokens.split_first() else {
        return Err(CurlParseError::NotCurlCommand);
    };
    let lower_first = first.to_ascii_lowercase();
    if lower_first != "curl" && lower_first != "curl.exe" {
        return Err(CurlParseError::NotCurlCommand);
    }

    let mut method: Option<HttpMethod> = None;
    let mut url: Option<String> = None;
    let mut headers: Vec<KeyValueRow> = Vec::new();
    let mut auth = AuthConfig::None;
    let mut raw_data: Vec<(String, bool)> = Vec::new(); // (payload, is_urlencoded)
    let mut json_flag_used = false;
    let mut multipart_fields: Vec<MultipartField> = Vec::new();
    let mut get_mode = false;
    let mut follow_redirects = true;
    let mut timeout_ms: Option<u64> = None;
    let mut proxy: Option<String> = None;
    let mut warnings: Vec<String> = Vec::new();

    let mut i = 0;
    while i < args.len() {
        let tok = args[i].as_str();
        match tok {
            // Stop parsing flags after `--`
            "--" => {
                if let Some(next) = args.get(i + 1)
                    && url.is_none()
                {
                    url = Some(next.clone());
                }
                break;
            }
            // HTTP Method
            "-X" | "--request" => {
                let val = take_value(args, &mut i, tok)?;
                method = Some(parse_method(&val)?);
            }
            // Explicit URL
            "--url" => {
                let val = take_value(args, &mut i, tok)?;
                url = Some(val);
            }
            // Headers
            "-H" | "--header" => {
                let val = take_value(args, &mut i, tok)?;
                if let Some((k, v)) = val.split_once(':') {
                    let key = k.trim();
                    let value = v.trim();
                    if !key.is_empty() {
                        if key.eq_ignore_ascii_case("authorization")
                            && let Some(token) = strip_bearer_prefix(value)
                        {
                            auth = AuthConfig::Bearer {
                                token: token.to_owned(),
                            };
                        } else {
                            headers.push(KeyValueRow::new(key, value));
                        }
                    }
                } else if !val.trim().is_empty() {
                    warnings.push(format!("Ignored malformed header '{val}'"));
                }
            }
            // Shorthand headers
            "-A" | "--user-agent" => {
                let val = take_value(args, &mut i, tok)?;
                upsert_header(&mut headers, "User-Agent", val);
            }
            "-e" | "--referer" => {
                let val = take_value(args, &mut i, tok)?;
                upsert_header(&mut headers, "Referer", val);
            }
            "-b" | "--cookie" => {
                let val = take_value(args, &mut i, tok)?;
                upsert_header(&mut headers, "Cookie", val);
            }
            // Basic auth
            "-u" | "--user" => {
                let val = take_value(args, &mut i, tok)?;
                let (username, password) = match val.split_once(':') {
                    Some((u, p)) => (u.to_owned(), p.to_owned()),
                    None => (val, String::new()),
                };
                auth = AuthConfig::Basic { username, password };
            }
            // Request body data
            "-d" | "--data" | "--data-raw" | "--data-ascii" | "--data-binary" => {
                let val = take_value(args, &mut i, tok)?;
                raw_data.push((val, false));
            }
            "--data-urlencode" => {
                let val = take_value(args, &mut i, tok)?;
                raw_data.push((val, true));
            }
            "--json" => {
                let val = take_value(args, &mut i, tok)?;
                raw_data.push((val, false));
                json_flag_used = true;
                if !has_header(&headers, "content-type") {
                    headers.push(KeyValueRow::new("Content-Type", "application/json"));
                }
                if !has_header(&headers, "accept") {
                    headers.push(KeyValueRow::new("Accept", "application/json"));
                }
            }
            // Multipart form data
            "-F" | "--form" | "--form-string" => {
                let val = take_value(args, &mut i, tok)?;
                if let Some((k, v)) = val.split_once('=') {
                    let key = k.trim();
                    let raw_val = v.trim();
                    if tok != "--form-string"
                        && let Some(path) = raw_val.strip_prefix('@')
                    {
                        multipart_fields.push(MultipartField::file(key, path));
                    } else {
                        multipart_fields.push(MultipartField::text(key, raw_val));
                    }
                } else {
                    warnings.push(format!("Ignored malformed form field '{val}'"));
                }
            }
            // Get mode (append -d to query string)
            "-G" | "--get" => {
                get_mode = true;
            }
            // Head mode
            "-I" | "--head" => {
                method = Some(HttpMethod::Head);
            }
            // Redirects & timeout
            "-L" | "--location" => {
                follow_redirects = true;
            }
            "--max-redirs" => {
                let val = take_value(args, &mut i, tok)?;
                if let Ok(n) = val.trim().parse::<i32>() {
                    follow_redirects = n != 0;
                }
            }
            "-m" | "--max-time" => {
                let val = take_value(args, &mut i, tok)?;
                if let Ok(secs) = val.trim().parse::<f64>()
                    && secs > 0.0
                {
                    timeout_ms = Some((secs * 1000.0).round() as u64);
                }
            }
            // Proxy
            "-x" | "--proxy" => {
                let val = take_value(args, &mut i, tok)?;
                let trimmed = val.trim();
                if !trimmed.is_empty() {
                    proxy = Some(trimmed.to_owned());
                }
            }
            // Common flags that take no value and have no RequestSpec mapping
            "--compressed"
            | "-s"
            | "--silent"
            | "-S"
            | "--show-error"
            | "-v"
            | "--verbose"
            | "-i"
            | "--include"
            | "-k"
            | "--insecure"
            | "-g"
            | "--globoff"
            | "-f"
            | "--fail"
            | "--fail-with-body"
            | "--http1.0"
            | "--http1.1"
            | "--http2"
            | "--http3"
            | "-4"
            | "--ipv4"
            | "-6"
            | "--ipv6"
            | "-q"
            | "--disable"
            | "-n"
            | "--netrc"
            | "-O"
            | "--remote-name"
            | "-J"
            | "--remote-header-name"
            | "-#"
            | "--progress-bar" => {}
            // Common flags that consume one value we don't map
            "-o" | "--output" | "--connect-timeout" | "--cacert" | "--capath" | "--cert"
            | "--key" | "--proxy-user" | "-U" | "-c" | "--cookie-jar" | "-D" | "--dump-header"
            | "-w" | "--write-out" | "--resolve" | "--connect-to" | "--retry" | "--retry-delay"
            | "--retry-max-time" | "--interface" | "--ciphers" | "--tls-max" => {
                let _ = take_value(args, &mut i, tok)?;
            }
            // Attached short flags like -XPOST, -H"foo: bar", -xhttp://...
            _ if tok.starts_with("-X") && tok.len() > 2 => {
                method = Some(parse_method(&tok[2..])?);
            }
            _ if tok.starts_with("-x") && tok.len() > 2 => {
                let trimmed = tok[2..].trim();
                if !trimmed.is_empty() {
                    proxy = Some(trimmed.to_owned());
                }
            }
            _ if tok.starts_with("-H") && tok.len() > 2 => {
                let val = &tok[2..];
                if let Some((k, v)) = val.split_once(':') {
                    let key = k.trim();
                    let value = v.trim();
                    if !key.is_empty() {
                        if key.eq_ignore_ascii_case("authorization")
                            && let Some(token) = strip_bearer_prefix(value)
                        {
                            auth = AuthConfig::Bearer {
                                token: token.to_owned(),
                            };
                        } else {
                            headers.push(KeyValueRow::new(key, value));
                        }
                    }
                }
            }
            // Long flags with `=` syntax: --proxy=..., --request=..., --header=..., etc.
            _ if tok.starts_with("--") && tok.contains('=') => {
                if let Some((flag, val)) = tok.split_once('=') {
                    match flag {
                        "--request" => method = Some(parse_method(val)?),
                        "--url" => url = Some(val.to_owned()),
                        "--proxy" => {
                            let trimmed = val.trim();
                            if !trimmed.is_empty() {
                                proxy = Some(trimmed.to_owned());
                            }
                        }
                        "--max-time" => {
                            if let Ok(secs) = val.trim().parse::<f64>()
                                && secs > 0.0
                            {
                                timeout_ms = Some((secs * 1000.0).round() as u64);
                            }
                        }
                        "--max-redirs" => {
                            if let Ok(n) = val.trim().parse::<i32>() {
                                follow_redirects = n != 0;
                            }
                        }
                        "--header" => {
                            if let Some((k, v)) = val.split_once(':') {
                                let key = k.trim();
                                let value = v.trim();
                                if !key.is_empty() {
                                    if key.eq_ignore_ascii_case("authorization")
                                        && let Some(token) = strip_bearer_prefix(value)
                                    {
                                        auth = AuthConfig::Bearer {
                                            token: token.to_owned(),
                                        };
                                    } else {
                                        headers.push(KeyValueRow::new(key, value));
                                    }
                                }
                            }
                        }
                        "--data" | "--data-raw" | "--data-ascii" | "--data-binary" => {
                            raw_data.push((val.to_owned(), false));
                        }
                        "--data-urlencode" => {
                            raw_data.push((val.to_owned(), true));
                        }
                        "--json" => {
                            raw_data.push((val.to_owned(), false));
                            json_flag_used = true;
                        }
                        "--user-agent" => upsert_header(&mut headers, "User-Agent", val.to_owned()),
                        "--referer" => upsert_header(&mut headers, "Referer", val.to_owned()),
                        "--cookie" => upsert_header(&mut headers, "Cookie", val.to_owned()),
                        _ => warnings.push(format!("Ignored flag '{flag}'")),
                    }
                }
            }
            // Unknown flags
            _ if tok.starts_with('-') => {
                warnings.push(format!("Ignored flag '{tok}'"));
            }
            // Positional URL
            _ => {
                if url.is_none() {
                    url = Some(tok.to_owned());
                }
            }
        }
        i += 1;
    }

    let mut final_url = url.ok_or(CurlParseError::MissingUrl)?;

    // Resolve body vs query params (in -G mode, -d values append to query string)
    let mut body = RequestBody::None;
    let has_body_data = !raw_data.is_empty() || !multipart_fields.is_empty();

    if get_mode && !raw_data.is_empty() {
        let extra = raw_data
            .iter()
            .map(|(v, _)| v.as_str())
            .collect::<Vec<_>>()
            .join("&");
        let (before_hash, fragment) = match final_url.find('#') {
            Some(idx) => (&final_url[..idx], &final_url[idx..]),
            None => (final_url.as_str(), ""),
        };
        let sep = if before_hash.contains('?') { '&' } else { '?' };
        final_url = format!("{before_hash}{sep}{extra}{fragment}");
    } else if !multipart_fields.is_empty() {
        body = RequestBody::Multipart(multipart_fields);
    } else if !raw_data.is_empty() {
        let any_urlencoded = raw_data.iter().any(|(_, u)| *u);
        let content_type = header_value(&headers, "content-type")
            .unwrap_or_default()
            .to_ascii_lowercase();
        let combined = raw_data
            .iter()
            .map(|(v, _)| v.as_str())
            .collect::<Vec<_>>()
            .join("&");

        if json_flag_used
            || content_type.contains("application/json")
            || (!any_urlencoded && looks_like_json(&combined))
        {
            body = RequestBody::Json(combined);
        } else if any_urlencoded || content_type.contains("application/x-www-form-urlencoded") {
            body = RequestBody::FormUrlEncoded(parse_form_pairs(&combined));
        } else {
            body = RequestBody::Raw {
                content: combined,
                content_type: header_value(&headers, "content-type")
                    .unwrap_or("text/plain")
                    .to_owned(),
            };
        }
    }

    let resolved_method = method.unwrap_or({
        if !get_mode && has_body_data {
            HttpMethod::Post
        } else {
            HttpMethod::Get
        }
    });

    let params = parse_query_params(&final_url);

    let mut spec = RequestSpec::new(resolved_method, final_url);
    spec.params = params;
    spec.headers = headers;
    spec.auth = auth;
    spec.body = body;
    spec.follow_redirects = follow_redirects;
    spec.proxy = proxy;
    if let Some(ms) = timeout_ms {
        spec.timeout_ms = ms;
    }

    Ok(ParsedCurl { spec, warnings })
}

fn take_value(args: &[String], index: &mut usize, flag: &str) -> Result<String, CurlParseError> {
    *index += 1;
    args.get(*index)
        .cloned()
        .ok_or_else(|| CurlParseError::MissingFlagValue(flag.to_owned()))
}

fn parse_method(raw: &str) -> Result<HttpMethod, CurlParseError> {
    raw.parse::<HttpMethod>()
        .map_err(|_| CurlParseError::InvalidMethod(raw.to_owned()))
}

fn strip_bearer_prefix(value: &str) -> Option<&str> {
    let trimmed = value.trim();
    let (scheme, rest) = trimmed.split_once(char::is_whitespace)?;
    if scheme.eq_ignore_ascii_case("bearer") {
        let token = rest.trim();
        if !token.is_empty() {
            return Some(token);
        }
    }
    None
}

fn has_header(headers: &[KeyValueRow], name: &str) -> bool {
    headers
        .iter()
        .any(|h| h.key.trim().eq_ignore_ascii_case(name))
}

fn header_value<'a>(headers: &'a [KeyValueRow], name: &str) -> Option<&'a str> {
    headers
        .iter()
        .find(|h| h.key.trim().eq_ignore_ascii_case(name))
        .map(|h| h.value.as_str())
}

fn upsert_header(headers: &mut Vec<KeyValueRow>, name: &str, value: String) {
    if let Some(existing) = headers
        .iter_mut()
        .find(|h| h.key.trim().eq_ignore_ascii_case(name))
    {
        existing.value = value;
        existing.enabled = true;
    } else {
        headers.push(KeyValueRow::new(name, value));
    }
}

fn parse_query_params(url: &str) -> Vec<KeyValueRow> {
    let before_hash = match url.find('#') {
        Some(idx) => &url[..idx],
        None => url,
    };
    let Some(q_idx) = before_hash.find('?') else {
        return Vec::new();
    };
    let query = &before_hash[q_idx + 1..];
    parse_form_pairs(query)
}

fn parse_form_pairs(raw: &str) -> Vec<KeyValueRow> {
    let mut rows = Vec::new();
    for part in raw.split('&') {
        if part.is_empty() {
            continue;
        }
        let (k, v) = match part.split_once('=') {
            Some((k, v)) => (k, v),
            None => (part, ""),
        };
        rows.push(KeyValueRow::new(k, v));
    }
    rows
}

fn looks_like_json(text: &str) -> bool {
    let t = text.trim();
    if (t.starts_with('{') && t.ends_with('}')) || (t.starts_with('[') && t.ends_with(']')) {
        serde_json::from_str::<serde_json::Value>(t).is_ok()
    } else {
        false
    }
}

/// Tokenizes a shell-style `curl` command with POSIX, CMD, and PowerShell continuations.
fn tokenize_curl(input: &str) -> Result<Vec<String>, CurlParseError> {
    let normalized = normalize_line_continuations(input);
    let chars: Vec<char> = normalized.chars().collect();
    let mut tokens = Vec::new();
    let mut i = 0;

    while i < chars.len() {
        // Skip whitespace
        while i < chars.len() && chars[i].is_whitespace() {
            i += 1;
        }
        if i >= chars.len() {
            break;
        }

        let mut buf = String::new();
        while i < chars.len() && !chars[i].is_whitespace() {
            let ch = chars[i];
            match ch {
                '\'' => {
                    i += 1;
                    let mut closed = false;
                    while i < chars.len() {
                        if chars[i] == '\'' {
                            i += 1;
                            closed = true;
                            break;
                        }
                        buf.push(chars[i]);
                        i += 1;
                    }
                    if !closed {
                        return Err(CurlParseError::UnclosedQuote);
                    }
                }
                '"' => {
                    i += 1;
                    let mut closed = false;
                    while i < chars.len() {
                        let c = chars[i];
                        if c == '"' {
                            i += 1;
                            closed = true;
                            break;
                        }
                        if c == '\\' && i + 1 < chars.len() {
                            let next = chars[i + 1];
                            match next {
                                '"' | '\\' | '$' | '`' => {
                                    buf.push(next);
                                    i += 2;
                                }
                                'n' => {
                                    buf.push('\n');
                                    i += 2;
                                }
                                'r' => {
                                    buf.push('\r');
                                    i += 2;
                                }
                                't' => {
                                    buf.push('\t');
                                    i += 2;
                                }
                                _ => {
                                    buf.push('\\');
                                    buf.push(next);
                                    i += 2;
                                }
                            }
                        } else {
                            buf.push(c);
                            i += 1;
                        }
                    }
                    if !closed {
                        return Err(CurlParseError::UnclosedQuote);
                    }
                }
                '$' if chars.get(i + 1) == Some(&'\'') => {
                    // ANSI-C quoting $'...' (common in Chrome DevTools exports)
                    i += 2;
                    let mut closed = false;
                    while i < chars.len() {
                        let c = chars[i];
                        if c == '\'' {
                            i += 1;
                            closed = true;
                            break;
                        }
                        if c == '\\' && i + 1 < chars.len() {
                            let next = chars[i + 1];
                            match next {
                                'n' => buf.push('\n'),
                                'r' => buf.push('\r'),
                                't' => buf.push('\t'),
                                '\\' => buf.push('\\'),
                                '\'' => buf.push('\''),
                                '"' => buf.push('"'),
                                other => {
                                    buf.push('\\');
                                    buf.push(other);
                                }
                            }
                            i += 2;
                        } else {
                            buf.push(c);
                            i += 1;
                        }
                    }
                    if !closed {
                        return Err(CurlParseError::UnclosedQuote);
                    }
                }
                '\\' if i + 1 < chars.len() => {
                    buf.push(chars[i + 1]);
                    i += 2;
                }
                _ => {
                    buf.push(ch);
                    i += 1;
                }
            }
        }
        tokens.push(buf);
    }

    Ok(tokens)
}

/// Replaces `\<newline>`, `^<newline>`, and `` `<newline> `` with a single space.
fn normalize_line_continuations(input: &str) -> String {
    let mut out = String::with_capacity(input.len());
    let chars: Vec<char> = input.chars().collect();
    let mut i = 0;
    while i < chars.len() {
        let ch = chars[i];
        if matches!(ch, '\\' | '^' | '`') {
            if chars.get(i + 1) == Some(&'\r') && chars.get(i + 2) == Some(&'\n') {
                out.push(' ');
                i += 3;
                continue;
            }
            if chars.get(i + 1) == Some(&'\n') {
                out.push(' ');
                i += 2;
                continue;
            }
        }
        out.push(ch);
        i += 1;
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn looks_like_curl_avoids_false_positives() {
        assert!(looks_like_curl("curl https://example.com"));
        assert!(looks_like_curl("  CURL -X POST https://example.com"));
        assert!(looks_like_curl("curl.exe 'https://example.com'"));
        assert!(!looks_like_curl("https://curl.se/docs/manpage.html"));
        assert!(!looks_like_curl("curl"));
        assert!(!looks_like_curl(""));
    }

    #[test]
    fn parses_vieclam24h_multiline_curl_with_proxy_and_bearer() {
        let input = r#"curl 'https://api.mobile.qc.sieuviet-team.com/notification/mobile/seeker/notification?page=1' \
-H 'Host: api.mobile.qc.sieuviet-team.com' \
-H 'Authorization: Bearer eyJ0eXAiOiJKV1Qi.payload.sig' \
-H 'app-version: 2.30.0' \
-H 'app-name: VIECLAM24H-MOBILE-APP' \
-H 'os: IOS' \
-H 'Accept-Language: vi-VN,vi;q=0.9' \
-H 'x-api-version: 1.0' \
-H 'Accept: application/json, text/plain, /' \
-H 'User-Agent: Vieclam24hQA/7 CFNetwork/3860.700.2 Darwin/25.6.0' \
-H 'lang: vi' \
-H 'Connection: keep-alive' \
-H 'os-version: 26.6.2' \
-H 'Pragma: no-cache' \
-H 'Cache-Control: no-cache' \
--proxy http://localhost:9090"#;

        let parsed = parse_curl(input).expect("valid curl");
        assert!(parsed.warnings.is_empty());
        assert_eq!(parsed.spec.method, HttpMethod::Get);
        assert_eq!(
            parsed.spec.url,
            "https://api.mobile.qc.sieuviet-team.com/notification/mobile/seeker/notification?page=1"
        );
        assert_eq!(parsed.spec.params.len(), 1);
        assert_eq!(parsed.spec.params[0].key, "page");
        assert_eq!(parsed.spec.params[0].value, "1");
        assert_eq!(parsed.spec.proxy.as_deref(), Some("http://localhost:9090"));
        assert_eq!(
            parsed.spec.auth,
            AuthConfig::Bearer {
                token: "eyJ0eXAiOiJKV1Qi.payload.sig".to_owned()
            }
        );
        // 13 remaining headers (Authorization extracted to AuthConfig::Bearer)
        assert_eq!(parsed.spec.headers.len(), 13);
        assert!(
            parsed
                .spec
                .headers
                .iter()
                .any(|h| h.key == "app-version" && h.value == "2.30.0")
        );
    }

    #[test]
    fn parses_post_json_and_infers_method() {
        let input = r#"curl https://api.example.com/items \
  -H "Content-Type: application/json" \
  --data-raw '{"name":"Rustman","active":true}'"#;
        let parsed = parse_curl(input).expect("valid curl");
        assert_eq!(parsed.spec.method, HttpMethod::Post);
        assert_eq!(
            parsed.spec.body,
            RequestBody::Json(r#"{"name":"Rustman","active":true}"#.to_owned())
        );
    }

    #[test]
    fn parses_get_flag_and_appends_data_to_query_params() {
        let input = r#"curl -G "https://api.example.com/search" -d "q=rust" -d "page=2""#;
        let parsed = parse_curl(input).expect("valid curl");
        assert_eq!(parsed.spec.method, HttpMethod::Get);
        assert_eq!(
            parsed.spec.url,
            "https://api.example.com/search?q=rust&page=2"
        );
        assert_eq!(parsed.spec.params.len(), 2);
        assert_eq!(parsed.spec.body, RequestBody::None);
    }

    #[test]
    fn parses_form_urlencoded_and_multipart() {
        let form = parse_curl(
            r#"curl -X POST https://example.com/login --data-urlencode "user=ada" --data-urlencode "role=admin""#,
        )
        .expect("form");
        assert!(matches!(form.spec.body, RequestBody::FormUrlEncoded(ref rows) if rows.len() == 2));

        let mp = parse_curl(
            r#"curl -X POST https://example.com/upload -F "note=hello" -F "file=@report.pdf""#,
        )
        .expect("multipart");
        assert!(matches!(mp.spec.body, RequestBody::Multipart(ref fields) if fields.len() == 2));
    }

    #[test]
    fn handles_windows_cmd_and_powershell_continuations() {
        let cmd = "curl -X PUT ^\r\n  \"https://example.com/a\" ^\r\n  -H \"X-Test: 1\"";
        let parsed_cmd = parse_curl(cmd).expect("cmd");
        assert_eq!(parsed_cmd.spec.method, HttpMethod::Put);
        assert_eq!(parsed_cmd.spec.url, "https://example.com/a");
        assert_eq!(parsed_cmd.spec.headers.len(), 1);

        let ps =
            "curl.exe `\r\n  'https://example.com/b' `\r\n  --max-time 15 `\r\n  --max-redirs 0";
        let parsed_ps = parse_curl(ps).expect("powershell");
        assert_eq!(parsed_ps.spec.url, "https://example.com/b");
        assert_eq!(parsed_ps.spec.timeout_ms, 15_000);
        assert!(!parsed_ps.spec.follow_redirects);
    }

    #[test]
    fn returns_errors_for_invalid_inputs() {
        assert_eq!(
            parse_curl("https://example.com"),
            Err(CurlParseError::NotCurlCommand)
        );
        assert_eq!(
            parse_curl("curl 'https://example.com"),
            Err(CurlParseError::UnclosedQuote)
        );
        assert_eq!(
            parse_curl("curl -H"),
            Err(CurlParseError::MissingFlagValue("-H".to_owned()))
        );
        assert_eq!(
            parse_curl("curl -X TRACE https://example.com"),
            Err(CurlParseError::InvalidMethod("TRACE".to_owned()))
        );
        assert_eq!(
            parse_curl("curl -H 'Accept: */*'"),
            Err(CurlParseError::MissingUrl)
        );
    }
}
