//! CSV and JSON iteration data parsing for data-driven collection runs.

use std::collections::{HashMap, HashSet};
use std::path::Path;

use serde::{Deserialize, Serialize};
use serde_json::Value;

/// Errors produced while loading or parsing an iteration data file.
#[derive(Debug, thiserror::Error)]
pub enum IterationDataError {
    #[error("failed to read data file: {0}")]
    Io(#[from] std::io::Error),
    #[error("unsupported data file format '{0}' (expected .csv or .json)")]
    UnsupportedFormat(String),
    #[error("failed to parse JSON data file: {0}")]
    JsonParse(#[from] serde_json::Error),
    #[error("data file is empty")]
    EmptyFile,
    #[error("invalid data file format: {0}")]
    InvalidFormat(String),
}

/// Parsed rows from a CSV or JSON iteration data file.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct IterationData {
    pub file_name: String,
    pub columns: Vec<String>,
    pub rows: Vec<HashMap<String, String>>,
}

impl IterationData {
    /// Loads and parses an iteration data file (`.csv` or `.json`) from disk.
    pub fn from_path(path: &Path) -> Result<Self, IterationDataError> {
        let content = std::fs::read_to_string(path)?;
        let file_name = path
            .file_name()
            .and_then(|n| n.to_str())
            .unwrap_or("data")
            .to_owned();
        let ext = path
            .extension()
            .and_then(|e| e.to_str())
            .map(|e| e.to_ascii_lowercase())
            .unwrap_or_default();

        match ext.as_str() {
            "csv" => Self::parse_csv(file_name, &content),
            "json" => Self::parse_json(file_name, &content),
            other => Err(IterationDataError::UnsupportedFormat(other.to_owned())),
        }
    }

    /// Parses RFC 4180-style CSV text with header row and quoted field handling.
    pub fn parse_csv(
        file_name: impl Into<String>,
        content: &str,
    ) -> Result<Self, IterationDataError> {
        let content = content.strip_prefix('\u{feff}').unwrap_or(content);
        let records = parse_csv_records(content);
        let mut iter = records
            .into_iter()
            .filter(|r| !(r.is_empty() || (r.len() == 1 && r[0].trim().is_empty())));

        let Some(header_row) = iter.next() else {
            return Err(IterationDataError::EmptyFile);
        };
        let columns: Vec<String> = header_row
            .into_iter()
            .map(|h| h.trim().to_owned())
            .collect();
        if columns.is_empty() || columns.iter().all(|c| c.is_empty()) {
            return Err(IterationDataError::EmptyFile);
        }

        let mut rows = Vec::new();
        for record in iter {
            let mut map = HashMap::with_capacity(columns.len());
            for (idx, col) in columns.iter().enumerate() {
                if col.is_empty() {
                    continue;
                }
                let val = record.get(idx).cloned().unwrap_or_default();
                map.insert(col.clone(), val);
            }
            rows.push(map);
        }

        Ok(Self {
            file_name: file_name.into(),
            columns: columns.into_iter().filter(|c| !c.is_empty()).collect(),
            rows,
        })
    }

    /// Parses a JSON array of flat objects into iteration data rows.
    pub fn parse_json(
        file_name: impl Into<String>,
        content: &str,
    ) -> Result<Self, IterationDataError> {
        let content = content.strip_prefix('\u{feff}').unwrap_or(content);
        let value: Value = serde_json::from_str(content)?;
        let Some(arr) = value.as_array() else {
            return Err(IterationDataError::InvalidFormat(
                "JSON root must be an array of objects".to_owned(),
            ));
        };
        if arr.is_empty() {
            return Err(IterationDataError::EmptyFile);
        }

        let mut columns = Vec::new();
        let mut seen = HashSet::new();
        let mut rows = Vec::with_capacity(arr.len());

        for (idx, item) in arr.iter().enumerate() {
            let Some(obj) = item.as_object() else {
                return Err(IterationDataError::InvalidFormat(format!(
                    "row {idx} must be a JSON object"
                )));
            };
            let mut map = HashMap::with_capacity(obj.len());
            for (k, v) in obj {
                if seen.insert(k.clone()) {
                    columns.push(k.clone());
                }
                map.insert(k.clone(), json_value_to_string(v));
            }
            rows.push(map);
        }

        Ok(Self {
            file_name: file_name.into(),
            columns,
            rows,
        })
    }

    /// Number of data rows available for iteration.
    pub fn row_count(&self) -> usize {
        self.rows.len()
    }

    /// Returns the data row for `index` using round-robin wrap-around.
    pub fn row_for_index(&self, index: usize) -> Option<&HashMap<String, String>> {
        if self.rows.is_empty() {
            None
        } else {
            self.rows.get(index % self.rows.len())
        }
    }
}

fn json_value_to_string(value: &Value) -> String {
    match value {
        Value::Null => String::new(),
        Value::String(s) => s.clone(),
        Value::Bool(b) => b.to_string(),
        Value::Number(n) => n.to_string(),
        other => other.to_string(),
    }
}

fn parse_csv_records(input: &str) -> Vec<Vec<String>> {
    let mut records = Vec::new();
    let mut row = Vec::new();
    let mut field = String::new();
    let mut in_quotes = false;
    let mut chars = input.chars().peekable();

    while let Some(ch) = chars.next() {
        if in_quotes {
            if ch == '"' {
                if chars.peek() == Some(&'"') {
                    field.push('"');
                    let _ = chars.next();
                } else {
                    in_quotes = false;
                }
            } else {
                field.push(ch);
            }
        } else {
            match ch {
                '"' if field.is_empty() => {
                    in_quotes = true;
                }
                ',' => {
                    row.push(std::mem::take(&mut field));
                }
                '\r' => {
                    if chars.peek() == Some(&'\n') {
                        let _ = chars.next();
                    }
                    row.push(std::mem::take(&mut field));
                    records.push(std::mem::take(&mut row));
                }
                '\n' => {
                    row.push(std::mem::take(&mut field));
                    records.push(std::mem::take(&mut row));
                }
                other => {
                    field.push(other);
                }
            }
        }
    }

    if !field.is_empty() || !row.is_empty() {
        row.push(field);
        records.push(row);
    }

    records
}
