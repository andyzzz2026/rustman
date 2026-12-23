//! Async, pooled, cancellable HTTP execution engine for Rustman.

use std::path::PathBuf;
use std::time::Duration;

use bytes::BytesMut;
use core_model::{
    ApiKeyLocation, AuthConfig, CookieEntry, DEFAULT_TIMEOUT_MS, HeaderEntry, HttpMethod,
    MultipartFieldValue, RequestBody, RequestSpec, ResponseData, TimingBreakdown,
};
use reqwest::header::{CONTENT_TYPE, HeaderMap, HeaderName, HeaderValue, SET_COOKIE};
use reqwest::{Client, Method, redirect};
use tokio::fs::{self, File};
use tokio::io::AsyncWriteExt;
use tokio::time::Instant;
use tokio_util::sync::CancellationToken;
use url::Url;
use uuid::Uuid;

/// Default upper bound for in-memory response body buffers (2 MiB).
pub const DEFAULT_MAX_IN_MEMORY_BYTES: usize = 2 * 1024 * 1024;

/// Configuration for [`HttpEngine`].
#[derive(Debug, Clone)]
pub struct HttpEngineConfig {
    /// Maximum response body bytes kept in memory before spilling to a temp file.
    pub max_in_memory_bytes: usize,
    /// Directory where oversized response bodies are spilled. Defaults to `std::env::temp_dir()`.
    pub temp_dir: Option<PathBuf>,
    /// Fallback timeout when `RequestSpec::timeout_ms` is `0`.
    pub default_timeout_ms: u64,
    /// Maximum idle pooled connections per host.
    pub pool_max_idle_per_host: usize,
}

impl Default for HttpEngineConfig {
    fn default() -> Self {
        Self {
            max_in_memory_bytes: DEFAULT_MAX_IN_MEMORY_BYTES,
            temp_dir: None,
            default_timeout_ms: DEFAULT_TIMEOUT_MS,
            pool_max_idle_per_host: 16,
        }
    }
}

/// Errors produced while building or executing an HTTP request.
#[derive(Debug, thiserror::Error)]
pub enum HttpError {
    #[error("invalid URL: {0}")]
    InvalidUrl(String),
    #[error("invalid proxy URL: {0}")]
    InvalidProxy(String),
    #[error("invalid header name '{name}': {message}")]
    InvalidHeaderName { name: String, message: String },
    #[error("invalid header value for '{name}': {message}")]
    InvalidHeaderValue { name: String, message: String },
    #[error("failed to build HTTP request: {0}")]
    RequestBuild(String),
    #[error("request timed out after {timeout_ms} ms")]
    Timeout { timeout_ms: u64 },
    #[error("request was cancelled")]
    Cancelled,
    #[error("network error: {0}")]
    Transport(String),
    #[error("failed while reading response body: {0}")]
    BodyRead(String),
    #[error("failed to read multipart file '{path}': {source}")]
    MultipartFile {
        path: PathBuf,
        #[source]
        source: std::io::Error,
    },
    #[error("I/O error: {0}")]
    Io(#[from] std::io::Error),
}

/// Per-call execution options for [`HttpEngine::execute_with_options`].
#[derive(Debug, Clone, Copy, Default)]
pub struct ExecuteOptions {
    /// When `true`, drains the response body stream to measure exact transfer time
    /// and byte count without retaining bytes in memory or spilling to a temp file.
    /// Ideal for high-concurrency Performance / Load testing when scripts are disabled.
    pub discard_body: bool,
}

/// Shared pooled HTTP executor backed by `reqwest` + `rustls-tls`.
#[derive(Clone)]
pub struct HttpEngine {
    client: Client,
    no_redirect_client: Client,
    config: HttpEngineConfig,
}

impl HttpEngine {
    /// Creates an engine with [`HttpEngineConfig::default()`].
    pub fn new() -> Result<Self, HttpError> {
        Self::with_config(HttpEngineConfig::default())
    }

    /// Creates an engine with custom configuration.
    pub fn with_config(config: HttpEngineConfig) -> Result<Self, HttpError> {
        let client = build_client(
            config.pool_max_idle_per_host,
            redirect::Policy::limited(10),
            None,
        )?;
        let no_redirect_client = build_client(
            config.pool_max_idle_per_host,
            redirect::Policy::none(),
            None,
        )?;
        Ok(Self {
            client,
            no_redirect_client,
            config,
        })
    }

    /// Returns the configured in-memory response body limit in bytes.
    pub const fn max_in_memory_bytes(&self) -> usize {
        self.config.max_in_memory_bytes
    }

    /// Executes `spec` with live cancellation support and bounded in-memory buffering.
    pub async fn execute(
        &self,
        spec: &RequestSpec,
        cancel: CancellationToken,
    ) -> Result<ResponseData, HttpError> {
        self.execute_with_options(spec, ExecuteOptions::default(), cancel)
            .await
    }

    /// Executes `spec` with custom [`ExecuteOptions`], live cancellation, and phase timing.
    pub async fn execute_with_options(
        &self,
        spec: &RequestSpec,
        options: ExecuteOptions,
        cancel: CancellationToken,
    ) -> Result<ResponseData, HttpError> {
        let url = build_target_url(spec)?;
        let method = to_reqwest_method(spec.method);
        let proxy_url = spec
            .proxy
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty());
        let proxy_client;
        let client = if let Some(proxy_url) = proxy_url {
            let redirect_policy = if spec.follow_redirects {
                redirect::Policy::limited(10)
            } else {
                redirect::Policy::none()
            };
            proxy_client = build_client(
                self.config.pool_max_idle_per_host,
                redirect_policy,
                Some(proxy_url),
            )?;
            &proxy_client
        } else if spec.follow_redirects {
            &self.client
        } else {
            &self.no_redirect_client
        };

        let mut builder = client.request(method, url);
        let (headers, has_content_type) = build_headers(spec)?;
        builder = builder.headers(headers);
        builder = apply_auth(builder, &spec.auth);
        builder = apply_body(builder, &spec.body, has_content_type).await?;

        let timeout_ms = if spec.timeout_ms > 0 {
            spec.timeout_ms
        } else {
            self.config.default_timeout_ms
        };
        let deadline = Instant::now() + Duration::from_millis(timeout_ms);
        let started = Instant::now();

        let send_future = builder.send();
        let mut response = tokio::select! {
            biased;
            () = cancel.cancelled() => return Err(HttpError::Cancelled),
            () = tokio::time::sleep_until(deadline) => return Err(HttpError::Timeout { timeout_ms }),
            res = send_future => res.map_err(|err| {
                if err.is_timeout() {
                    HttpError::Timeout { timeout_ms }
                } else {
                    let mut detail = format_error_chain(&err);
                    if let Some(proxy) = proxy_url {
                        detail.push_str(&format!(" (via proxy {proxy})"));
                    }
                    HttpError::Transport(detail)
                }
            })?,
        };

        let headers_received = Instant::now();
        let ttfb_ms = headers_received.duration_since(started).as_millis() as u64;

        let status = response.status();
        let status_code = status.as_u16();
        let status_text = status.canonical_reason().unwrap_or("").to_owned();
        let raw_headers = response.headers().clone();
        let headers = collect_headers(&raw_headers);
        let cookies = collect_cookies(&raw_headers);
        let content_type = raw_headers
            .get(CONTENT_TYPE)
            .and_then(|v| v.to_str().ok())
            .map(str::to_owned);

        let (body_bytes, size_bytes, is_truncated_preview, temp_file_path) = if options.discard_body
        {
            let size = drain_body(&mut response, deadline, timeout_ms, &cancel).await?;
            (bytes::Bytes::new(), size, false, None)
        } else {
            read_body_with_spill(
                &mut response,
                self.config.max_in_memory_bytes,
                self.config.temp_dir.as_deref(),
                deadline,
                timeout_ms,
                &cancel,
            )
            .await?
        };

        let finished = Instant::now();
        let transfer_ms = finished.duration_since(headers_received).as_millis() as u64;
        let total_ms = finished.duration_since(started).as_millis() as u64;

        Ok(ResponseData {
            status: status_code,
            status_text,
            headers,
            cookies,
            body_bytes,
            content_type,
            size_bytes,
            timing: TimingBreakdown {
                dns_ms: None,
                tcp_ms: None,
                tls_ms: None,
                ttfb_ms,
                transfer_ms,
                total_ms,
            },
            is_truncated_preview,
            temp_file_path,
        })
    }
}

fn build_client(
    pool_max_idle_per_host: usize,
    redirect_policy: redirect::Policy,
    proxy_url: Option<&str>,
) -> Result<Client, HttpError> {
    let mut builder = Client::builder()
        .use_rustls_tls()
        .gzip(true)
        .brotli(true)
        .deflate(true)
        .pool_max_idle_per_host(pool_max_idle_per_host)
        .redirect(redirect_policy);
    if let Some(proxy_url) = proxy_url {
        let proxy = reqwest::Proxy::all(proxy_url)
            .map_err(|err| HttpError::InvalidProxy(format_error_chain(&err)))?;
        builder = builder.proxy(proxy);
    }
    builder
        .build()
        .map_err(|err| HttpError::RequestBuild(format_error_chain(&err)))
}

fn format_error_chain(err: &dyn std::error::Error) -> String {
    let mut msg = err.to_string();
    let mut source = err.source();
    while let Some(cause) = source {
        let part = cause.to_string();
        if !part.is_empty() && !msg.contains(&part) {
            msg.push_str(": ");
            msg.push_str(&part);
        }
        source = cause.source();
    }
    msg
}

const fn to_reqwest_method(method: HttpMethod) -> Method {
    match method {
        HttpMethod::Get => Method::GET,
        HttpMethod::Post => Method::POST,
        HttpMethod::Put => Method::PUT,
        HttpMethod::Patch => Method::PATCH,
        HttpMethod::Delete => Method::DELETE,
        HttpMethod::Head => Method::HEAD,
        HttpMethod::Options => Method::OPTIONS,
    }
}

fn build_target_url(spec: &RequestSpec) -> Result<Url, HttpError> {
    let trimmed = spec.url.trim();
    if trimmed.is_empty() {
        return Err(HttpError::InvalidUrl("URL must not be empty".to_owned()));
    }

    let mut url = Url::parse(trimmed).map_err(|err| HttpError::InvalidUrl(err.to_string()))?;

    let extra_query: Vec<(&str, &str)> = spec
        .params
        .iter()
        .filter(|row| row.enabled && !row.key.trim().is_empty())
        .map(|row| (row.key.as_str(), row.value.as_str()))
        .collect();

    let api_key_query = match &spec.auth {
        AuthConfig::ApiKey {
            key,
            value,
            add_to: ApiKeyLocation::Query,
        } if !key.trim().is_empty() => Some((key.as_str(), value.as_str())),
        _ => None,
    };

    if !extra_query.is_empty() || api_key_query.is_some() {
        let mut pairs = url.query_pairs_mut();
        for (k, v) in extra_query {
            pairs.append_pair(k, v);
        }
        if let Some((k, v)) = api_key_query {
            pairs.append_pair(k, v);
        }
    }

    Ok(url)
}

fn build_headers(spec: &RequestSpec) -> Result<(HeaderMap, bool), HttpError> {
    let mut map = HeaderMap::new();
    let mut has_content_type = false;

    for row in &spec.headers {
        if !row.enabled || row.key.trim().is_empty() {
            continue;
        }
        let name = HeaderName::from_bytes(row.key.trim().as_bytes()).map_err(|err| {
            HttpError::InvalidHeaderName {
                name: row.key.clone(),
                message: err.to_string(),
            }
        })?;
        let value =
            HeaderValue::from_str(&row.value).map_err(|err| HttpError::InvalidHeaderValue {
                name: row.key.clone(),
                message: err.to_string(),
            })?;
        if name == CONTENT_TYPE {
            has_content_type = true;
        }
        map.append(name, value);
    }

    if let AuthConfig::ApiKey {
        key,
        value,
        add_to: ApiKeyLocation::Header,
    } = &spec.auth
        && !key.trim().is_empty()
    {
        let name = HeaderName::from_bytes(key.trim().as_bytes()).map_err(|err| {
            HttpError::InvalidHeaderName {
                name: key.clone(),
                message: err.to_string(),
            }
        })?;
        let value = HeaderValue::from_str(value).map_err(|err| HttpError::InvalidHeaderValue {
            name: key.clone(),
            message: err.to_string(),
        })?;
        if name == CONTENT_TYPE {
            has_content_type = true;
        }
        map.append(name, value);
    }

    Ok((map, has_content_type))
}

fn apply_auth(builder: reqwest::RequestBuilder, auth: &AuthConfig) -> reqwest::RequestBuilder {
    match auth {
        AuthConfig::Bearer { token } => builder.bearer_auth(token),
        AuthConfig::Basic { username, password } => builder.basic_auth(username, Some(password)),
        AuthConfig::None | AuthConfig::ApiKey { .. } => builder,
    }
}

async fn apply_body(
    mut builder: reqwest::RequestBuilder,
    body: &RequestBody,
    has_content_type: bool,
) -> Result<reqwest::RequestBuilder, HttpError> {
    match body {
        RequestBody::None => Ok(builder),
        RequestBody::Json(content) => {
            if !has_content_type {
                builder =
                    builder.header(CONTENT_TYPE, HeaderValue::from_static("application/json"));
            }
            Ok(builder.body(content.clone()))
        }
        RequestBody::Raw {
            content,
            content_type,
        } => {
            if !has_content_type && !content_type.trim().is_empty() {
                let value = HeaderValue::from_str(content_type.trim()).map_err(|err| {
                    HttpError::InvalidHeaderValue {
                        name: "Content-Type".to_owned(),
                        message: err.to_string(),
                    }
                })?;
                builder = builder.header(CONTENT_TYPE, value);
            }
            Ok(builder.body(content.clone()))
        }
        RequestBody::FormUrlEncoded(rows) => {
            let pairs: Vec<(&str, &str)> = rows
                .iter()
                .filter(|r| r.enabled && !r.key.trim().is_empty())
                .map(|r| (r.key.as_str(), r.value.as_str()))
                .collect();
            Ok(builder.form(&pairs))
        }
        RequestBody::Multipart(fields) => {
            let mut form = reqwest::multipart::Form::new();
            for field in fields {
                if !field.enabled || field.key.trim().is_empty() {
                    continue;
                }
                match &field.value {
                    MultipartFieldValue::Text(text) => {
                        form = form.text(field.key.clone(), text.clone());
                    }
                    MultipartFieldValue::File {
                        path,
                        file_name,
                        content_type,
                    } => {
                        let bytes =
                            fs::read(path)
                                .await
                                .map_err(|source| HttpError::MultipartFile {
                                    path: path.clone(),
                                    source,
                                })?;
                        let mut part = reqwest::multipart::Part::bytes(bytes);
                        let name = file_name
                            .clone()
                            .or_else(|| path.file_name().map(|n| n.to_string_lossy().into_owned()));
                        if let Some(name) = name {
                            part = part.file_name(name);
                        }
                        if let Some(mime) = content_type {
                            part = part.mime_str(mime).map_err(|err| {
                                HttpError::RequestBuild(format!(
                                    "invalid multipart MIME type '{mime}': {err}"
                                ))
                            })?;
                        }
                        form = form.part(field.key.clone(), part);
                    }
                }
            }
            Ok(builder.multipart(form))
        }
    }
}

async fn drain_body(
    response: &mut reqwest::Response,
    deadline: Instant,
    timeout_ms: u64,
    cancel: &CancellationToken,
) -> Result<u64, HttpError> {
    let mut size_bytes: u64 = 0;
    loop {
        let chunk_opt = tokio::select! {
            biased;
            () = cancel.cancelled() => return Err(HttpError::Cancelled),
            () = tokio::time::sleep_until(deadline) => return Err(HttpError::Timeout { timeout_ms }),
            res = response.chunk() => res.map_err(|err| HttpError::BodyRead(format_error_chain(&err)))?,
        };
        let Some(chunk) = chunk_opt else {
            break;
        };
        size_bytes = size_bytes.saturating_add(chunk.len() as u64);
    }
    Ok(size_bytes)
}

async fn read_body_with_spill(
    response: &mut reqwest::Response,
    max_in_memory_bytes: usize,
    temp_dir: Option<&std::path::Path>,
    deadline: Instant,
    timeout_ms: u64,
    cancel: &CancellationToken,
) -> Result<(bytes::Bytes, u64, bool, Option<PathBuf>), HttpError> {
    let mut preview = BytesMut::new();
    let mut size_bytes: u64 = 0;
    let mut is_truncated = false;
    let mut spill_file: Option<File> = None;
    let mut temp_path: Option<PathBuf> = None;

    let result: Result<(), HttpError> = async {
        loop {
            let chunk_opt = tokio::select! {
                biased;
                () = cancel.cancelled() => return Err(HttpError::Cancelled),
                () = tokio::time::sleep_until(deadline) => return Err(HttpError::Timeout { timeout_ms }),
                res = response.chunk() => res.map_err(|err| HttpError::BodyRead(format_error_chain(&err)))?,
            };

            let Some(chunk) = chunk_opt else {
                break;
            };

            size_bytes = size_bytes.saturating_add(chunk.len() as u64);

            if !is_truncated {
                let next_len = preview.len().saturating_add(chunk.len());
                if next_len <= max_in_memory_bytes {
                    preview.extend_from_slice(&chunk);
                } else {
                    let remaining = max_in_memory_bytes.saturating_sub(preview.len());
                    preview.extend_from_slice(&chunk[..remaining]);
                    is_truncated = true;

                    let dir = temp_dir
                        .map(PathBuf::from)
                        .unwrap_or_else(std::env::temp_dir);
                    fs::create_dir_all(&dir).await?;
                    let path = dir.join(format!("rustman-response-{}.tmp", Uuid::new_v4()));
                    let mut file = File::create(&path).await?;
                    file.write_all(&preview).await?;
                    file.write_all(&chunk[remaining..]).await?;
                    temp_path = Some(path);
                    spill_file = Some(file);
                }
            } else if let Some(file) = spill_file.as_mut() {
                file.write_all(&chunk).await?;
            }
        }

        if let Some(file) = spill_file.as_mut() {
            file.flush().await?;
        }
        Ok(())
    }
    .await;

    if let Err(err) = result {
        if let Some(path) = temp_path {
            let _ = fs::remove_file(path).await;
        }
        return Err(err);
    }

    Ok((preview.freeze(), size_bytes, is_truncated, temp_path))
}

fn collect_headers(headers: &HeaderMap) -> Vec<HeaderEntry> {
    headers
        .iter()
        .map(|(name, value)| HeaderEntry {
            name: name.as_str().to_owned(),
            value: value.to_str().unwrap_or("<non-utf8>").to_owned(),
        })
        .collect()
}

fn collect_cookies(headers: &HeaderMap) -> Vec<CookieEntry> {
    headers
        .get_all(SET_COOKIE)
        .iter()
        .filter_map(|val| val.to_str().ok())
        .filter_map(parse_set_cookie)
        .collect()
}

fn parse_set_cookie(raw: &str) -> Option<CookieEntry> {
    let mut parts = raw.split(';');
    let first = parts.next()?.trim();
    let (name, value) = first.split_once('=')?;
    let name = name.trim();
    if name.is_empty() {
        return None;
    }

    let mut domain = None;
    let mut path = None;
    let mut http_only = false;
    let mut secure = false;

    for attr in parts {
        let attr = attr.trim();
        if attr.is_empty() {
            continue;
        }
        if let Some((k, v)) = attr.split_once('=') {
            match k.trim().to_ascii_lowercase().as_str() {
                "domain" => domain = Some(v.trim().to_owned()),
                "path" => path = Some(v.trim().to_owned()),
                _ => {}
            }
        } else {
            match attr.to_ascii_lowercase().as_str() {
                "httponly" => http_only = true,
                "secure" => secure = true,
                _ => {}
            }
        }
    }

    Some(CookieEntry {
        name: name.to_owned(),
        value: value.trim().to_owned(),
        domain,
        path,
        http_only,
        secure,
        raw: raw.to_owned(),
    })
}

#[cfg(test)]
mod tests {
    use super::format_error_chain;

    #[derive(Debug)]
    struct DummyError {
        msg: &'static str,
        source: Option<Box<DummyError>>,
    }

    impl std::fmt::Display for DummyError {
        fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
            f.write_str(self.msg)
        }
    }

    impl std::error::Error for DummyError {
        fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
            self.source.as_deref().map(|s| s as _)
        }
    }

    #[test]
    fn format_error_chain_includes_nested_sources() {
        let err = DummyError {
            msg: "error sending request",
            source: Some(Box::new(DummyError {
                msg: "tcp connect error",
                source: Some(Box::new(DummyError {
                    msg: "connection refused",
                    source: None,
                })),
            })),
        };
        assert_eq!(
            format_error_chain(&err),
            "error sending request: tcp connect error: connection refused"
        );
    }

    #[test]
    fn format_error_chain_skips_duplicate_message() {
        let err = DummyError {
            msg: "outer: inner",
            source: Some(Box::new(DummyError {
                msg: "inner",
                source: None,
            })),
        };
        assert_eq!(format_error_chain(&err), "outer: inner");
    }
}
