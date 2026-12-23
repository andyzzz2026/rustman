//! Shared domain models for Rustman.

use std::fmt;
use std::path::PathBuf;
use std::str::FromStr;

use bytes::Bytes;
use serde::{Deserialize, Serialize};
use uuid::Uuid;

/// Default request timeout in milliseconds (30 seconds).
pub const DEFAULT_TIMEOUT_MS: u64 = 30_000;

/// Supported HTTP methods.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default, Serialize, Deserialize)]
#[serde(rename_all = "UPPERCASE")]
pub enum HttpMethod {
    #[default]
    Get,
    Post,
    Put,
    Patch,
    Delete,
    Head,
    Options,
}

impl HttpMethod {
    /// Returns the uppercase HTTP verb string.
    pub const fn as_str(&self) -> &'static str {
        match self {
            Self::Get => "GET",
            Self::Post => "POST",
            Self::Put => "PUT",
            Self::Patch => "PATCH",
            Self::Delete => "DELETE",
            Self::Head => "HEAD",
            Self::Options => "OPTIONS",
        }
    }

    /// All supported HTTP methods in display order.
    pub const ALL: [Self; 7] = [
        Self::Get,
        Self::Post,
        Self::Put,
        Self::Patch,
        Self::Delete,
        Self::Head,
        Self::Options,
    ];
}

impl fmt::Display for HttpMethod {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.as_str())
    }
}

/// Error returned when parsing an unsupported HTTP method string.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
#[error("unsupported HTTP method: {0}")]
pub struct ParseHttpMethodError(pub String);

impl FromStr for HttpMethod {
    type Err = ParseHttpMethodError;

    fn from_str(s: &str) -> Result<Self, Self::Err> {
        match s.trim().to_ascii_uppercase().as_str() {
            "GET" => Ok(Self::Get),
            "POST" => Ok(Self::Post),
            "PUT" => Ok(Self::Put),
            "PATCH" => Ok(Self::Patch),
            "DELETE" => Ok(Self::Delete),
            "HEAD" => Ok(Self::Head),
            "OPTIONS" => Ok(Self::Options),
            other => Err(ParseHttpMethodError(other.to_owned())),
        }
    }
}

/// A toggleable key-value row used for query params, headers, and form data.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct KeyValueRow {
    pub id: Uuid,
    pub key: String,
    pub value: String,
    #[serde(default)]
    pub description: String,
    #[serde(default = "default_true")]
    pub enabled: bool,
}

impl KeyValueRow {
    /// Creates a new enabled key-value row with a random UUID.
    pub fn new(key: impl Into<String>, value: impl Into<String>) -> Self {
        Self {
            id: Uuid::new_v4(),
            key: key.into(),
            value: value.into(),
            description: String::new(),
            enabled: true,
        }
    }

    /// Creates a new row with description and explicit enabled state.
    pub fn with_description(
        key: impl Into<String>,
        value: impl Into<String>,
        description: impl Into<String>,
        enabled: bool,
    ) -> Self {
        Self {
            id: Uuid::new_v4(),
            key: key.into(),
            value: value.into(),
            description: description.into(),
            enabled,
        }
    }
}

impl Default for KeyValueRow {
    fn default() -> Self {
        Self::new("", "")
    }
}

/// Where an API key should be attached to an outgoing request.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ApiKeyLocation {
    #[default]
    Header,
    Query,
}

/// Authentication configuration for a request.
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum AuthConfig {
    #[default]
    None,
    Bearer {
        token: String,
    },
    Basic {
        username: String,
        password: String,
    },
    ApiKey {
        key: String,
        value: String,
        #[serde(default)]
        add_to: ApiKeyLocation,
    },
}

/// Value of a multipart form-data field.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum MultipartFieldValue {
    Text(String),
    File {
        path: PathBuf,
        #[serde(default)]
        file_name: Option<String>,
        #[serde(default)]
        content_type: Option<String>,
    },
}

/// A single field in a `multipart/form-data` request body.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct MultipartField {
    pub id: Uuid,
    pub key: String,
    #[serde(default)]
    pub description: String,
    #[serde(default = "default_true")]
    pub enabled: bool,
    pub value: MultipartFieldValue,
}

impl MultipartField {
    /// Creates an enabled text multipart field.
    pub fn text(key: impl Into<String>, value: impl Into<String>) -> Self {
        Self {
            id: Uuid::new_v4(),
            key: key.into(),
            description: String::new(),
            enabled: true,
            value: MultipartFieldValue::Text(value.into()),
        }
    }

    /// Creates an enabled file multipart field.
    pub fn file(key: impl Into<String>, path: impl Into<PathBuf>) -> Self {
        Self {
            id: Uuid::new_v4(),
            key: key.into(),
            description: String::new(),
            enabled: true,
            value: MultipartFieldValue::File {
                path: path.into(),
                file_name: None,
                content_type: None,
            },
        }
    }
}

/// Request body payload variants.
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(tag = "mode", content = "data", rename_all = "snake_case")]
pub enum RequestBody {
    #[default]
    None,
    Json(String),
    Raw {
        content: String,
        content_type: String,
    },
    FormUrlEncoded(Vec<KeyValueRow>),
    Multipart(Vec<MultipartField>),
}

/// Complete specification of an HTTP request.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct RequestSpec {
    pub id: Uuid,
    pub name: String,
    #[serde(default)]
    pub method: HttpMethod,
    pub url: String,
    #[serde(default)]
    pub params: Vec<KeyValueRow>,
    #[serde(default)]
    pub headers: Vec<KeyValueRow>,
    #[serde(default)]
    pub auth: AuthConfig,
    #[serde(default)]
    pub body: RequestBody,
    #[serde(default)]
    pub pre_request_script: String,
    #[serde(default)]
    pub post_response_script: String,
    #[serde(default = "default_timeout_ms")]
    pub timeout_ms: u64,
    #[serde(default = "default_true")]
    pub follow_redirects: bool,
    #[serde(default)]
    pub proxy: Option<String>,
}

impl RequestSpec {
    /// Creates a new request specification with sensible defaults.
    pub fn new(method: HttpMethod, url: impl Into<String>) -> Self {
        let url = url.into();
        Self {
            id: Uuid::new_v4(),
            name: url.clone(),
            method,
            url,
            params: Vec::new(),
            headers: Vec::new(),
            auth: AuthConfig::None,
            body: RequestBody::None,
            pre_request_script: String::new(),
            post_response_script: String::new(),
            timeout_ms: DEFAULT_TIMEOUT_MS,
            follow_redirects: true,
            proxy: None,
        }
    }
}

impl Default for RequestSpec {
    fn default() -> Self {
        Self::new(HttpMethod::Get, "")
    }
}

/// Phase timing breakdown for an HTTP request execution (in milliseconds).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
pub struct TimingBreakdown {
    pub dns_ms: Option<u64>,
    pub tcp_ms: Option<u64>,
    pub tls_ms: Option<u64>,
    pub ttfb_ms: u64,
    pub transfer_ms: u64,
    pub total_ms: u64,
}

/// A single response HTTP header pair.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct HeaderEntry {
    pub name: String,
    pub value: String,
}

/// A parsed cookie from a `Set-Cookie` response header.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct CookieEntry {
    pub name: String,
    pub value: String,
    #[serde(default)]
    pub domain: Option<String>,
    #[serde(default)]
    pub path: Option<String>,
    #[serde(default)]
    pub http_only: bool,
    #[serde(default)]
    pub secure: bool,
    pub raw: String,
}

/// Materialized HTTP response returned by `core-http`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ResponseData {
    pub status: u16,
    pub status_text: String,
    pub headers: Vec<HeaderEntry>,
    pub cookies: Vec<CookieEntry>,
    pub body_bytes: Bytes,
    pub content_type: Option<String>,
    pub size_bytes: u64,
    pub timing: TimingBreakdown,
    pub is_truncated_preview: bool,
    pub temp_file_path: Option<PathBuf>,
}

/// A single variable entry inside an [`Environment`].
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct EnvVariable {
    pub id: Uuid,
    pub key: String,
    pub value: String,
    #[serde(default)]
    pub is_secret: bool,
    #[serde(default = "default_true")]
    pub enabled: bool,
    #[serde(default)]
    pub description: String,
}

impl EnvVariable {
    /// Creates an enabled plain-text environment variable.
    pub fn new(key: impl Into<String>, value: impl Into<String>) -> Self {
        Self {
            id: Uuid::new_v4(),
            key: key.into(),
            value: value.into(),
            is_secret: false,
            enabled: true,
            description: String::new(),
        }
    }

    /// Creates an enabled secret environment variable (masked in UI).
    pub fn secret(key: impl Into<String>, value: impl Into<String>) -> Self {
        Self {
            id: Uuid::new_v4(),
            key: key.into(),
            value: value.into(),
            is_secret: true,
            enabled: true,
            description: String::new(),
        }
    }
}

/// A named collection of environment variables (e.g. Global, Local, Staging).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Environment {
    pub id: Uuid,
    pub name: String,
    #[serde(default)]
    pub variables: Vec<EnvVariable>,
}

impl Environment {
    /// Creates an empty environment with the given name.
    pub fn new(name: impl Into<String>) -> Self {
        Self {
            id: Uuid::new_v4(),
            name: name.into(),
            variables: Vec::new(),
        }
    }
}

/// A nested folder inside a [`Collection`].
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct CollectionFolder {
    pub id: Uuid,
    pub name: String,
    #[serde(default)]
    pub description: String,
    #[serde(default)]
    pub items: Vec<CollectionItem>,
}

impl CollectionFolder {
    /// Creates an empty folder with the given name.
    pub fn new(name: impl Into<String>) -> Self {
        Self {
            id: Uuid::new_v4(),
            name: name.into(),
            description: String::new(),
            items: Vec::new(),
        }
    }
}

/// A node inside a [`Collection`] or [`CollectionFolder`].
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum CollectionItem {
    Folder(CollectionFolder),
    Request(Box<RequestSpec>),
}

/// A group of API requests and nested folders saved in the workspace.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Collection {
    pub id: Uuid,
    pub name: String,
    #[serde(default)]
    pub description: String,
    #[serde(default)]
    pub items: Vec<CollectionItem>,
}

impl Collection {
    /// Creates an empty collection with the given name.
    pub fn new(name: impl Into<String>) -> Self {
        Self {
            id: Uuid::new_v4(),
            name: name.into(),
            description: String::new(),
            items: Vec::new(),
        }
    }
}

const fn default_true() -> bool {
    true
}

const fn default_timeout_ms() -> u64 {
    DEFAULT_TIMEOUT_MS
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn http_method_roundtrip_and_parse() {
        for method in HttpMethod::ALL {
            let parsed: HttpMethod = method.as_str().parse().expect("valid method");
            assert_eq!(parsed, method);
            let json = serde_json::to_string(&method).expect("serialize");
            assert_eq!(json, format!("\"{}\"", method.as_str()));
            let back: HttpMethod = serde_json::from_str(&json).expect("deserialize");
            assert_eq!(back, method);
        }
        assert!("TRACE".parse::<HttpMethod>().is_err());
    }

    #[test]
    fn request_spec_serde_roundtrip() {
        let mut spec = RequestSpec::new(HttpMethod::Post, "https://api.example.com/items");
        spec.params.push(KeyValueRow::new("page", "1"));
        spec.headers
            .push(KeyValueRow::with_description("X-Env", "dev", "env", true));
        spec.auth = AuthConfig::Bearer {
            token: "secret-token".into(),
        };
        spec.body = RequestBody::Json(r#"{"ok":true}"#.into());

        let json = serde_json::to_string(&spec).expect("serialize request spec");
        let decoded: RequestSpec = serde_json::from_str(&json).expect("deserialize request spec");
        assert_eq!(decoded, spec);
    }

    #[test]
    fn response_data_serde_roundtrip() {
        let resp = ResponseData {
            status: 200,
            status_text: "OK".into(),
            headers: vec![HeaderEntry {
                name: "content-type".into(),
                value: "application/json".into(),
            }],
            cookies: vec![],
            body_bytes: Bytes::from_static(br#"{"hello":"world"}"#),
            content_type: Some("application/json".into()),
            size_bytes: 17,
            timing: TimingBreakdown {
                dns_ms: None,
                tcp_ms: None,
                tls_ms: None,
                ttfb_ms: 12,
                transfer_ms: 2,
                total_ms: 14,
            },
            is_truncated_preview: false,
            temp_file_path: None,
        };

        let json = serde_json::to_string(&resp).expect("serialize response");
        let decoded: ResponseData = serde_json::from_str(&json).expect("deserialize response");
        assert_eq!(decoded, resp);
    }
}
