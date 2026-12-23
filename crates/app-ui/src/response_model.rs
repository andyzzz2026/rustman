//! Indexed response body model with JSON syntax tokens, code folding, and search.
//!
//! Designed to be built off the GPUI UI thread so parsing and flattening 1–2 MB
//! JSON payloads never causes UI stalls.

use std::collections::HashSet;

use serde_json::Value;

/// Active tab inside the Response Viewer pane.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum ResponseTab {
    #[default]
    Body,
    Headers,
    Cookies,
    TestResults,
    Timing,
}

/// Active display mode inside the Response `Body` tab.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum ResponseBodyMode {
    #[default]
    Json,
    Raw,
}

/// Syntax token category mapped to `ObsidianTheme` colors.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TokenKind {
    Key,
    String,
    Number,
    Bool,
    Null,
    Punctuation,
    Plain,
}

/// A single styled span inside a response line.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SyntaxSpan {
    pub text: String,
    pub kind: TokenKind,
}

impl SyntaxSpan {
    pub fn new(text: impl Into<String>, kind: TokenKind) -> Self {
        Self {
            text: text.into(),
            kind,
        }
    }
}

/// One virtualized line in the Response Viewer.
#[derive(Debug, Clone)]
pub struct ResponseLine {
    /// 1-indexed line number.
    pub line_no: usize,
    /// Syntax-colored spans making up this line.
    pub spans: Vec<SyntaxSpan>,
    /// Inclusive line index of the closing brace/bracket when this line opens a non-empty block.
    pub fold_end: Option<usize>,
    /// Short summary rendered when this block is collapsed (e.g. `... 4 keys }`).
    pub fold_summary: Option<String>,
    /// Plain lowercase string for fast case-insensitive search.
    pub search_lower: String,
}

/// Parsed, indexed response body cached per tab.
#[derive(Debug, Clone, Default)]
pub struct ParsedResponseBody {
    pub is_json: bool,
    pub json_lines: Vec<ResponseLine>,
    pub raw_lines: Vec<ResponseLine>,
    pub folded: HashSet<usize>,
    pub visible_json_indices: Vec<usize>,
}

impl ParsedResponseBody {
    /// Parses `body_bytes` into syntax-highlighted, foldable JSON lines (when valid JSON)
    /// plus raw fallback lines. Safe to call on a background Tokio worker thread.
    pub fn from_bytes(body_bytes: &[u8], content_type: Option<&str>, is_truncated: bool) -> Self {
        let raw_text = String::from_utf8_lossy(body_bytes);
        let raw_lines = build_raw_lines(&raw_text);

        let looks_like_json = content_type.is_some_and(|ct| {
            let lower = ct.to_ascii_lowercase();
            lower.contains("application/json") || lower.contains("+json")
        }) || {
            let trimmed = raw_text.trim_start();
            trimmed.starts_with('{') || trimmed.starts_with('[')
        };

        if !is_truncated
            && looks_like_json
            && let Ok(value) = serde_json::from_slice::<Value>(body_bytes)
        {
            let json_lines = flatten_json(&value);
            let visible_json_indices = (0..json_lines.len()).collect();
            return Self {
                is_json: true,
                json_lines,
                raw_lines,
                folded: HashSet::new(),
                visible_json_indices,
            };
        }

        Self {
            is_json: false,
            json_lines: Vec::new(),
            raw_lines,
            folded: HashSet::new(),
            visible_json_indices: Vec::new(),
        }
    }

    /// Returns the number of currently visible lines for `mode`.
    pub fn visible_len(&self, mode: ResponseBodyMode) -> usize {
        if self.is_json && mode == ResponseBodyMode::Json {
            self.visible_json_indices.len()
        } else {
            self.raw_lines.len()
        }
    }

    /// Looks up the underlying [`ResponseLine`] for a visible row index.
    pub fn visible_line(
        &self,
        mode: ResponseBodyMode,
        visible_idx: usize,
    ) -> Option<&ResponseLine> {
        if self.is_json && mode == ResponseBodyMode::Json {
            let actual_idx = *self.visible_json_indices.get(visible_idx)?;
            self.json_lines.get(actual_idx)
        } else {
            self.raw_lines.get(visible_idx)
        }
    }

    /// Maps a visible row index to the actual line index in `json_lines` (when in JSON mode).
    pub fn actual_json_index(&self, visible_idx: usize) -> Option<usize> {
        self.visible_json_indices.get(visible_idx).copied()
    }

    /// Toggles the fold state of a collapsible JSON line index and recomputes visible indices.
    pub fn toggle_fold(&mut self, line_idx: usize) {
        if !self.is_json {
            return;
        }
        let Some(line) = self.json_lines.get(line_idx) else {
            return;
        };
        if line.fold_end.is_none() {
            return;
        }
        if !self.folded.remove(&line_idx) {
            self.folded.insert(line_idx);
        }
        self.recompute_visible_indices();
    }

    /// Returns whether `line_idx` is currently folded.
    pub fn is_folded(&self, line_idx: usize) -> bool {
        self.folded.contains(&line_idx)
    }

    /// Recomputes `visible_json_indices` after fold changes.
    fn recompute_visible_indices(&mut self) {
        self.visible_json_indices.clear();
        let mut idx = 0;
        let len = self.json_lines.len();
        while idx < len {
            self.visible_json_indices.push(idx);
            if self.folded.contains(&idx)
                && let Some(end) = self.json_lines[idx].fold_end
            {
                idx = end.saturating_add(1);
                continue;
            }
            idx += 1;
        }
    }

    /// Returns visible row indices matching `query` (case-insensitive).
    pub fn find_matches(&self, mode: ResponseBodyMode, query: &str) -> Vec<usize> {
        let needle = query.trim().to_ascii_lowercase();
        if needle.is_empty() {
            return Vec::new();
        }
        let mut matches = Vec::new();
        if self.is_json && mode == ResponseBodyMode::Json {
            for (vis_idx, &actual_idx) in self.visible_json_indices.iter().enumerate() {
                if let Some(line) = self.json_lines.get(actual_idx)
                    && line.search_lower.contains(&needle)
                {
                    matches.push(vis_idx);
                }
            }
        } else {
            for (idx, line) in self.raw_lines.iter().enumerate() {
                if line.search_lower.contains(&needle) {
                    matches.push(idx);
                }
            }
        }
        matches
    }

    /// Returns plain text of the response body (pretty JSON when in JSON mode).
    pub fn copy_text(&self, mode: ResponseBodyMode) -> String {
        let lines = if self.is_json && mode == ResponseBodyMode::Json {
            &self.json_lines
        } else {
            &self.raw_lines
        };
        let mut out = String::new();
        for (i, line) in lines.iter().enumerate() {
            for span in &line.spans {
                out.push_str(&span.text);
            }
            if i + 1 < lines.len() {
                out.push('\n');
            }
        }
        out
    }
}

fn build_raw_lines(text: &str) -> Vec<ResponseLine> {
    if text.is_empty() {
        return Vec::new();
    }
    text.lines()
        .enumerate()
        .map(|(i, line)| ResponseLine {
            line_no: i + 1,
            spans: vec![SyntaxSpan::new(line, TokenKind::Plain)],
            fold_end: None,
            fold_summary: None,
            search_lower: line.to_ascii_lowercase(),
        })
        .collect()
}

fn flatten_json(value: &Value) -> Vec<ResponseLine> {
    let mut lines = Vec::new();
    flatten_value(&mut lines, value, 0, None, false);
    lines
}

fn push_line(
    lines: &mut Vec<ResponseLine>,
    spans: Vec<SyntaxSpan>,
    fold_end: Option<usize>,
    fold_summary: Option<String>,
) -> usize {
    let idx = lines.len();
    let mut plain = String::new();
    for s in &spans {
        plain.push_str(&s.text);
    }
    lines.push(ResponseLine {
        line_no: idx + 1,
        spans,
        fold_end,
        fold_summary,
        search_lower: plain.to_ascii_lowercase(),
    });
    idx
}

fn indent_str(depth: usize) -> String {
    "  ".repeat(depth)
}

fn push_key_prefix(spans: &mut Vec<SyntaxSpan>, depth: usize, key: Option<&str>) {
    if depth > 0 {
        spans.push(SyntaxSpan::new(indent_str(depth), TokenKind::Plain));
    }
    if let Some(k) = key {
        let quoted = serde_json::to_string(k).unwrap_or_else(|_| format!("\"{k}\""));
        spans.push(SyntaxSpan::new(quoted, TokenKind::Key));
        spans.push(SyntaxSpan::new(": ", TokenKind::Punctuation));
    }
}

fn flatten_value(
    lines: &mut Vec<ResponseLine>,
    value: &Value,
    depth: usize,
    key: Option<&str>,
    trailing_comma: bool,
) {
    match value {
        Value::Object(map) => {
            if map.is_empty() {
                let mut spans = Vec::new();
                push_key_prefix(&mut spans, depth, key);
                spans.push(SyntaxSpan::new(
                    if trailing_comma { "{}," } else { "{}" },
                    TokenKind::Punctuation,
                ));
                push_line(lines, spans, None, None);
                return;
            }

            let mut open_spans = Vec::new();
            push_key_prefix(&mut open_spans, depth, key);
            open_spans.push(SyntaxSpan::new("{", TokenKind::Punctuation));
            let open_idx = push_line(lines, open_spans, None, None);

            let count = map.len();
            for (i, (k, v)) in map.iter().enumerate() {
                flatten_value(lines, v, depth + 1, Some(k), i + 1 < count);
            }

            let mut close_spans = Vec::new();
            if depth > 0 {
                close_spans.push(SyntaxSpan::new(indent_str(depth), TokenKind::Plain));
            }
            close_spans.push(SyntaxSpan::new(
                if trailing_comma { "}," } else { "}" },
                TokenKind::Punctuation,
            ));
            let close_idx = push_line(lines, close_spans, None, None);

            let summary = if count == 1 {
                format!("… 1 key }}{}", if trailing_comma { "," } else { "" })
            } else {
                format!("… {count} keys }}{}", if trailing_comma { "," } else { "" })
            };
            lines[open_idx].fold_end = Some(close_idx);
            lines[open_idx].fold_summary = Some(summary);
        }
        Value::Array(arr) => {
            if arr.is_empty() {
                let mut spans = Vec::new();
                push_key_prefix(&mut spans, depth, key);
                spans.push(SyntaxSpan::new(
                    if trailing_comma { "[]," } else { "[]" },
                    TokenKind::Punctuation,
                ));
                push_line(lines, spans, None, None);
                return;
            }

            let mut open_spans = Vec::new();
            push_key_prefix(&mut open_spans, depth, key);
            open_spans.push(SyntaxSpan::new("[", TokenKind::Punctuation));
            let open_idx = push_line(lines, open_spans, None, None);

            let count = arr.len();
            for (i, item) in arr.iter().enumerate() {
                flatten_value(lines, item, depth + 1, None, i + 1 < count);
            }

            let mut close_spans = Vec::new();
            if depth > 0 {
                close_spans.push(SyntaxSpan::new(indent_str(depth), TokenKind::Plain));
            }
            close_spans.push(SyntaxSpan::new(
                if trailing_comma { "]," } else { "]" },
                TokenKind::Punctuation,
            ));
            let close_idx = push_line(lines, close_spans, None, None);

            let summary = if count == 1 {
                format!("… 1 item ]{}", if trailing_comma { "," } else { "" })
            } else {
                format!("… {count} items ]{}", if trailing_comma { "," } else { "" })
            };
            lines[open_idx].fold_end = Some(close_idx);
            lines[open_idx].fold_summary = Some(summary);
        }
        Value::String(s) => {
            let mut spans = Vec::new();
            push_key_prefix(&mut spans, depth, key);
            let quoted = serde_json::to_string(s).unwrap_or_else(|_| format!("\"{s}\""));
            spans.push(SyntaxSpan::new(quoted, TokenKind::String));
            if trailing_comma {
                spans.push(SyntaxSpan::new(",", TokenKind::Punctuation));
            }
            push_line(lines, spans, None, None);
        }
        Value::Number(n) => {
            let mut spans = Vec::new();
            push_key_prefix(&mut spans, depth, key);
            spans.push(SyntaxSpan::new(n.to_string(), TokenKind::Number));
            if trailing_comma {
                spans.push(SyntaxSpan::new(",", TokenKind::Punctuation));
            }
            push_line(lines, spans, None, None);
        }
        Value::Bool(b) => {
            let mut spans = Vec::new();
            push_key_prefix(&mut spans, depth, key);
            spans.push(SyntaxSpan::new(
                if *b { "true" } else { "false" },
                TokenKind::Bool,
            ));
            if trailing_comma {
                spans.push(SyntaxSpan::new(",", TokenKind::Punctuation));
            }
            push_line(lines, spans, None, None);
        }
        Value::Null => {
            let mut spans = Vec::new();
            push_key_prefix(&mut spans, depth, key);
            spans.push(SyntaxSpan::new("null", TokenKind::Null));
            if trailing_comma {
                spans.push(SyntaxSpan::new(",", TokenKind::Punctuation));
            }
            push_line(lines, spans, None, None);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn json_flatten_supports_folding_and_search() {
        let json = br#"{"status":"success","data":{"items":[1,2,3],"ok":true}}"#;
        let mut parsed = ParsedResponseBody::from_bytes(json, Some("application/json"), false);
        assert!(parsed.is_json);
        let full_len = parsed.visible_len(ResponseBodyMode::Json);
        assert!(full_len >= 8);

        // Line 2 is `"data": {`
        let data_line_idx = parsed
            .json_lines
            .iter()
            .position(|l| l.search_lower.contains("\"data\": {"))
            .expect("data line");
        assert!(parsed.json_lines[data_line_idx].fold_end.is_some());

        parsed.toggle_fold(data_line_idx);
        let folded_len = parsed.visible_len(ResponseBodyMode::Json);
        assert!(folded_len < full_len);

        let matches = parsed.find_matches(ResponseBodyMode::Json, "STATUS");
        assert_eq!(matches.len(), 1);

        // Unfolding restores all lines.
        parsed.toggle_fold(data_line_idx);
        assert_eq!(parsed.visible_len(ResponseBodyMode::Json), full_len);
    }

    #[test]
    fn non_json_and_truncated_fall_back_to_raw() {
        let text = b"line one\nline two";
        let parsed = ParsedResponseBody::from_bytes(text, Some("text/plain"), false);
        assert!(!parsed.is_json);
        assert_eq!(parsed.visible_len(ResponseBodyMode::Json), 2);
        assert_eq!(parsed.find_matches(ResponseBodyMode::Raw, "TWO"), vec![1]);

        let json = br#"{"partial": true}"#;
        let truncated = ParsedResponseBody::from_bytes(json, Some("application/json"), true);
        assert!(!truncated.is_json);
        assert_eq!(truncated.visible_len(ResponseBodyMode::Raw), 1);
    }
}
