//! Pure helpers for the Phase 05 Request Editor panels:
//! two-way URL <-> Params sync, Bulk Edit formatting/parsing, JSON validation/prettify,
//! and Content-Type header sync.

use core_model::KeyValueRow;

/// Splits a URL string into `(base_without_query_or_hash, optional_query_without_qmark, optional_fragment_with_hash)`.
///
/// Preserves `{{var}}` placeholders verbatim without percent-encoding them.
pub fn split_url_parts(url: &str) -> (&str, Option<&str>, &str) {
    let (before_hash, fragment) = match url.find('#') {
        Some(idx) => (&url[..idx], &url[idx..]),
        None => (url, ""),
    };
    let (base, query) = match before_hash.find('?') {
        Some(idx) => (&before_hash[..idx], Some(&before_hash[idx + 1..])),
        None => (before_hash, None),
    };
    (base, query, fragment)
}

/// Parses the query string of `url` into `KeyValueRow`s while preserving:
/// - disabled rows from `existing` (since disabled rows are omitted from the URL),
/// - `id` and `description` of matching enabled rows where possible.
pub fn parse_url_query_params(url: &str, existing: &[KeyValueRow]) -> Vec<KeyValueRow> {
    let (_, query_opt, _) = split_url_parts(url);

    let mut available_enabled: Vec<&KeyValueRow> = existing.iter().filter(|r| r.enabled).collect();
    let disabled_rows: Vec<KeyValueRow> = existing.iter().filter(|r| !r.enabled).cloned().collect();

    let mut result = Vec::new();

    if let Some(query) = query_opt
        && !query.is_empty()
    {
        for segment in query.split('&') {
            if segment.is_empty() {
                continue;
            }
            let (raw_key, raw_val) = match segment.split_once('=') {
                Some((k, v)) => (k, v),
                None => (segment, ""),
            };
            let key = raw_key.to_owned();
            let value = raw_val.to_owned();

            // Reuse metadata from an existing enabled row with the same key if available.
            if let Some(pos) = available_enabled.iter().position(|r| r.key == key) {
                let matched = available_enabled.remove(pos);
                let mut row = matched.clone();
                row.key = key;
                row.value = value;
                row.enabled = true;
                result.push(row);
            } else {
                result.push(KeyValueRow::new(key, value));
            }
        }
    }

    // Preserve disabled rows at the end so toggling off & editing the URL doesn't lose them.
    result.extend(disabled_rows);
    result
}

/// Rebuilds the URL query string from enabled rows with non-empty keys.
///
/// Leaves the base URL (including `{{baseUrl}}`) and any `#fragment` untouched.
pub fn sync_url_with_params(url: &str, params: &[KeyValueRow]) -> String {
    let (base, _, fragment) = split_url_parts(url);
    let pairs: Vec<String> = params
        .iter()
        .filter(|r| r.enabled && !r.key.trim().is_empty())
        .map(|r| {
            if r.value.is_empty() {
                format!("{}=", r.key.trim())
            } else {
                format!("{}={}", r.key.trim(), r.value)
            }
        })
        .collect();

    if pairs.is_empty() {
        format!("{base}{fragment}")
    } else {
        format!("{base}?{}{fragment}", pairs.join("&"))
    }
}

/// Removes the query string from `url` while preserving the base and any `#fragment`.
pub fn strip_url_query(url: &str) -> String {
    let (base, _, fragment) = split_url_parts(url);
    format!("{base}{fragment}")
}

/// Formats key-value rows into a multi-line `key: value` string for Bulk Edit mode.
/// Disabled rows are prefixed with `# ` so their toggle state survives round-trips.
pub fn format_kv_bulk(rows: &[KeyValueRow]) -> String {
    rows.iter()
        .map(|r| {
            let prefix = if r.enabled { "" } else { "# " };
            format!("{prefix}{}: {}", r.key, r.value)
        })
        .collect::<Vec<_>>()
        .join("\n")
}

/// Parses a multi-line `key: value` bulk edit buffer back into `KeyValueRow`s.
pub fn parse_kv_bulk(text: &str, existing: &[KeyValueRow]) -> Vec<KeyValueRow> {
    let mut available: Vec<&KeyValueRow> = existing.iter().collect();
    let mut result = Vec::new();

    for raw_line in text.lines() {
        let trimmed = raw_line.trim();
        if trimmed.is_empty() {
            continue;
        }
        let (enabled, body) = if let Some(rest) = trimmed.strip_prefix('#') {
            (false, rest.trim_start())
        } else {
            (true, trimmed)
        };
        let (key, value) = match body.split_once(':') {
            Some((k, v)) => (k.trim(), v.trim()),
            None => (body.trim(), ""),
        };
        if key.is_empty() {
            continue;
        }
        if let Some(pos) = available.iter().position(|r| r.key == key) {
            let matched = available.remove(pos);
            let mut row = matched.clone();
            row.key = key.to_owned();
            row.value = value.to_owned();
            row.enabled = enabled;
            result.push(row);
        } else {
            result.push(KeyValueRow::with_description(key, value, "", enabled));
        }
    }

    result
}

/// Validates JSON text. Empty/whitespace-only text is treated as valid.
pub fn validate_json(raw: &str) -> Result<(), String> {
    if raw.trim().is_empty() {
        return Ok(());
    }
    serde_json::from_str::<serde_json::Value>(raw)
        .map(|_| ())
        .map_err(|err| err.to_string())
}

/// Pretty-prints JSON text with 2-space indentation.
pub fn prettify_json(raw: &str) -> Result<String, String> {
    if raw.trim().is_empty() {
        return Ok(String::new());
    }
    let value: serde_json::Value = serde_json::from_str(raw).map_err(|err| err.to_string())?;
    serde_json::to_string_pretty(&value).map_err(|err| err.to_string())
}

/// Ensures an enabled `Content-Type: application/json` header exists without clobbering
/// an existing custom Content-Type value (e.g., `application/json; charset=utf-8`).
pub fn ensure_json_content_type(headers: &mut Vec<KeyValueRow>) -> bool {
    if let Some(existing) = headers
        .iter_mut()
        .find(|h| h.key.trim().eq_ignore_ascii_case("content-type"))
    {
        if !existing.enabled {
            existing.enabled = true;
            return true;
        }
        if existing.value.trim().is_empty() {
            existing.value = "application/json".to_owned();
            return true;
        }
        return false;
    }
    headers.push(KeyValueRow::new("Content-Type", "application/json"));
    true
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn url_params_roundtrip_preserves_vars_and_disabled_rows() {
        let existing = vec![
            KeyValueRow::with_description("page", "1", "Current page", true),
            KeyValueRow::with_description("filter", "unread", "Optional filter", false),
        ];

        let parsed = parse_url_query_params("{{baseUrl}}/items?page=2&limit=50#top", &existing);
        assert_eq!(parsed.len(), 3);
        assert_eq!(parsed[0].key, "page");
        assert_eq!(parsed[0].value, "2");
        assert_eq!(parsed[0].description, "Current page");
        assert!(parsed[0].enabled);

        assert_eq!(parsed[1].key, "limit");
        assert_eq!(parsed[1].value, "50");
        assert!(parsed[1].enabled);

        assert_eq!(parsed[2].key, "filter");
        assert_eq!(parsed[2].value, "unread");
        assert!(!parsed[2].enabled);

        let rebuilt = sync_url_with_params("{{baseUrl}}/items?page=2&limit=50#top", &parsed);
        assert_eq!(rebuilt, "{{baseUrl}}/items?page=2&limit=50#top");
    }

    #[test]
    fn sync_url_handles_empty_values_and_no_enabled_params() {
        let rows = vec![
            KeyValueRow::new("flag", ""),
            KeyValueRow::with_description("off", "1", "", false),
        ];
        assert_eq!(
            sync_url_with_params("https://example.com/test", &rows),
            "https://example.com/test?flag="
        );

        let all_disabled = vec![KeyValueRow::with_description("a", "1", "", false)];
        assert_eq!(
            sync_url_with_params("https://example.com/test?a=1", &all_disabled),
            "https://example.com/test"
        );
    }

    #[test]
    fn bulk_edit_roundtrip_preserves_disabled_and_descriptions() {
        let rows = vec![
            KeyValueRow::with_description("Accept", "application/json", "Response type", true),
            KeyValueRow::with_description("X-Debug", "1", "Enable debug", false),
        ];
        let text = format_kv_bulk(&rows);
        assert_eq!(text, "Accept: application/json\n# X-Debug: 1");

        let parsed = parse_kv_bulk(&text, &rows);
        assert_eq!(parsed.len(), 2);
        assert!(parsed[0].enabled);
        assert_eq!(parsed[0].description, "Response type");
        assert!(!parsed[1].enabled);
        assert_eq!(parsed[1].description, "Enable debug");
    }

    #[test]
    fn json_validate_and_prettify() {
        assert!(validate_json("").is_ok());
        assert!(validate_json(r#"{"a":1}"#).is_ok());
        assert!(validate_json(r#"{"a":}"#).is_err());
        assert_eq!(
            prettify_json(r#"{"a":1,"b":[2,3]}"#).unwrap(),
            "{\n  \"a\": 1,\n  \"b\": [\n    2,\n    3\n  ]\n}"
        );
    }

    #[test]
    fn strip_url_query_removes_query_and_preserves_fragment() {
        assert_eq!(
            strip_url_query("https://api.example.com/items?page=1&limit=10#top"),
            "https://api.example.com/items#top"
        );
        assert_eq!(
            strip_url_query("{{baseUrl}}/v1/users?foo={{bar}}"),
            "{{baseUrl}}/v1/users"
        );
        assert_eq!(
            strip_url_query("https://api.example.com/health"),
            "https://api.example.com/health"
        );
    }

    #[test]
    fn ensure_json_content_type_adds_or_enables_without_clobbering() {
        let mut headers = Vec::new();
        assert!(ensure_json_content_type(&mut headers));
        assert_eq!(headers.len(), 1);
        assert_eq!(headers[0].key, "Content-Type");
        assert_eq!(headers[0].value, "application/json");

        // Second call is a no-op
        assert!(!ensure_json_content_type(&mut headers));

        // Disabled header gets re-enabled
        headers[0].enabled = false;
        headers[0].value = "application/json; charset=utf-8".to_owned();
        assert!(ensure_json_content_type(&mut headers));
        assert!(headers[0].enabled);
        assert_eq!(headers[0].value, "application/json; charset=utf-8");
    }
}
