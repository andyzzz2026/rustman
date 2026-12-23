//! Integration tests for `core-http` against an ephemeral local mock server.

use std::collections::HashMap;
use std::net::SocketAddr;
use std::time::Duration;

use core_http::{DEFAULT_MAX_IN_MEMORY_BYTES, HttpEngine, HttpError};
use core_model::{AuthConfig, HttpMethod, KeyValueRow, RequestBody, RequestSpec};
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::{TcpListener, TcpStream};
use tokio_util::sync::CancellationToken;

struct ParsedRequest {
    method: String,
    target: String,
    headers: HashMap<String, String>,
    body: Vec<u8>,
}

async fn spawn_mock_server<F, Fut>(handler: F) -> SocketAddr
where
    F: Fn(ParsedRequest, TcpStream) -> Fut + Send + Sync + 'static,
    Fut: std::future::Future<Output = ()> + Send + 'static,
{
    let listener = TcpListener::bind("127.0.0.1:0").await.expect("bind mock");
    let addr = listener.local_addr().expect("local addr");
    let handler = std::sync::Arc::new(handler);

    tokio::spawn(async move {
        while let Ok((mut stream, _)) = listener.accept().await {
            let handler = handler.clone();
            tokio::spawn(async move {
                if let Some(req) = read_http_request(&mut stream).await {
                    handler(req, stream).await;
                }
            });
        }
    });

    addr
}

async fn read_http_request(stream: &mut TcpStream) -> Option<ParsedRequest> {
    let mut buf = Vec::with_capacity(4096);
    let mut tmp = [0u8; 4096];

    let header_end = loop {
        let n = stream.read(&mut tmp).await.ok()?;
        if n == 0 {
            return None;
        }
        buf.extend_from_slice(&tmp[..n]);
        if let Some(pos) = find_subslice(&buf, b"\r\n\r\n") {
            break pos;
        }
    };

    let head = String::from_utf8_lossy(&buf[..header_end]);
    let mut lines = head.split("\r\n");
    let start_line = lines.next()?;
    let mut parts = start_line.split_whitespace();
    let method = parts.next()?.to_owned();
    let target = parts.next()?.to_owned();

    let mut headers = HashMap::new();
    for line in lines {
        if let Some((k, v)) = line.split_once(':') {
            headers.insert(k.trim().to_ascii_lowercase(), v.trim().to_owned());
        }
    }

    let content_length: usize = headers
        .get("content-length")
        .and_then(|v| v.parse().ok())
        .unwrap_or(0);

    let body_start = header_end + 4;
    let mut body = buf[body_start..].to_vec();
    while body.len() < content_length {
        let n = stream.read(&mut tmp).await.ok()?;
        if n == 0 {
            break;
        }
        body.extend_from_slice(&tmp[..n]);
    }
    body.truncate(content_length);

    Some(ParsedRequest {
        method,
        target,
        headers,
        body,
    })
}

fn find_subslice(haystack: &[u8], needle: &[u8]) -> Option<usize> {
    haystack.windows(needle.len()).position(|w| w == needle)
}

async fn write_response(
    stream: &mut TcpStream,
    status: &str,
    extra_headers: &[(&str, &str)],
    body: &[u8],
) {
    let mut head = format!(
        "HTTP/1.1 {status}\r\nContent-Length: {}\r\nConnection: close\r\n",
        body.len()
    );
    for (k, v) in extra_headers {
        head.push_str(&format!("{k}: {v}\r\n"));
    }
    head.push_str("\r\n");
    let _ = stream.write_all(head.as_bytes()).await;
    let _ = stream.write_all(body).await;
    let _ = stream.flush().await;
}

#[tokio::test]
async fn get_merges_query_params_without_clobbering_existing() {
    let addr = spawn_mock_server(|req, mut stream| async move {
        let body = format!("{} {}", req.method, req.target);
        write_response(
            &mut stream,
            "200 OK",
            &[("Content-Type", "text/plain")],
            body.as_bytes(),
        )
        .await;
    })
    .await;

    let engine = HttpEngine::new().expect("engine");
    let mut spec = RequestSpec::new(HttpMethod::Get, format!("http://{addr}/items?existing=1"));
    spec.params = vec![
        KeyValueRow::new("page", "2"),
        KeyValueRow::with_description("ignored", "nope", "disabled", false),
        KeyValueRow::new("q", "hello world"),
    ];

    let resp = engine
        .execute(&spec, CancellationToken::new())
        .await
        .expect("execute");

    assert_eq!(resp.status, 200);
    assert_eq!(resp.status_text, "OK");
    assert_eq!(
        std::str::from_utf8(&resp.body_bytes).expect("utf8"),
        "GET /items?existing=1&page=2&q=hello+world"
    );
    assert!(!resp.is_truncated_preview);
    assert!(resp.temp_file_path.is_none());
    assert!(resp.timing.total_ms >= resp.timing.ttfb_ms);
}

#[tokio::test]
async fn post_json_sets_default_content_type_and_sends_body() {
    let addr = spawn_mock_server(|req, mut stream| async move {
        let ct = req.headers.get("content-type").cloned().unwrap_or_default();
        let body = serde_json::json!({
            "method": req.method,
            "content_type": ct,
            "body": String::from_utf8_lossy(&req.body),
        });
        let payload = serde_json::to_vec(&body).expect("json");
        write_response(
            &mut stream,
            "201 Created",
            &[("Content-Type", "application/json")],
            &payload,
        )
        .await;
    })
    .await;

    let engine = HttpEngine::new().expect("engine");
    let mut spec = RequestSpec::new(HttpMethod::Post, format!("http://{addr}/users"));
    spec.body = RequestBody::Json(r#"{"name":"alice"}"#.into());

    let resp = engine
        .execute(&spec, CancellationToken::new())
        .await
        .expect("execute");

    assert_eq!(resp.status, 201);
    let parsed: serde_json::Value = serde_json::from_slice(&resp.body_bytes).expect("json");
    assert_eq!(parsed["method"], "POST");
    assert_eq!(parsed["content_type"], "application/json");
    assert_eq!(parsed["body"], r#"{"name":"alice"}"#);
}

#[tokio::test]
async fn bearer_auth_and_custom_headers_are_forwarded() {
    let addr = spawn_mock_server(|req, mut stream| async move {
        let auth = req
            .headers
            .get("authorization")
            .cloned()
            .unwrap_or_default();
        let custom = req
            .headers
            .get("x-rustman-test")
            .cloned()
            .unwrap_or_default();
        let ct = req.headers.get("content-type").cloned().unwrap_or_default();
        let body = format!("{auth}|{custom}|{ct}");
        write_response(
            &mut stream,
            "200 OK",
            &[
                ("Content-Type", "text/plain"),
                ("Set-Cookie", "sid=abc123; Path=/; HttpOnly; Secure"),
            ],
            body.as_bytes(),
        )
        .await;
    })
    .await;

    let engine = HttpEngine::new().expect("engine");
    let mut spec = RequestSpec::new(HttpMethod::Post, format!("http://{addr}/secure"));
    spec.auth = AuthConfig::Bearer {
        token: "tok-999".into(),
    };
    spec.headers = vec![
        KeyValueRow::new("X-Rustman-Test", "enabled"),
        KeyValueRow::with_description("X-Disabled", "skip", "", false),
        KeyValueRow::new("Content-Type", "application/vnd.custom+json"),
    ];
    spec.body = RequestBody::Json("{}".into());

    let resp = engine
        .execute(&spec, CancellationToken::new())
        .await
        .expect("execute");

    assert_eq!(resp.status, 200);
    assert_eq!(
        std::str::from_utf8(&resp.body_bytes).expect("utf8"),
        "Bearer tok-999|enabled|application/vnd.custom+json"
    );
    assert_eq!(resp.cookies.len(), 1);
    assert_eq!(resp.cookies[0].name, "sid");
    assert_eq!(resp.cookies[0].value, "abc123");
    assert!(resp.cookies[0].http_only);
    assert!(resp.cookies[0].secure);
}

#[tokio::test]
async fn timeout_returns_timeout_error() {
    let addr = spawn_mock_server(|_req, mut stream| async move {
        tokio::time::sleep(Duration::from_millis(500)).await;
        write_response(&mut stream, "200 OK", &[], b"late").await;
    })
    .await;

    let engine = HttpEngine::new().expect("engine");
    let mut spec = RequestSpec::new(HttpMethod::Get, format!("http://{addr}/slow"));
    spec.timeout_ms = 80;

    let err = engine
        .execute(&spec, CancellationToken::new())
        .await
        .expect_err("expected timeout");
    assert!(
        matches!(err, HttpError::Timeout { timeout_ms: 80 }),
        "{err:?}"
    );
}

#[tokio::test]
async fn cancellation_token_aborts_in_flight_request() {
    let addr = spawn_mock_server(|_req, mut stream| async move {
        tokio::time::sleep(Duration::from_secs(5)).await;
        write_response(&mut stream, "200 OK", &[], b"never").await;
    })
    .await;

    let engine = HttpEngine::new().expect("engine");
    let mut spec = RequestSpec::new(HttpMethod::Get, format!("http://{addr}/hang"));
    spec.timeout_ms = 10_000;

    let cancel = CancellationToken::new();
    let trigger = cancel.clone();
    tokio::spawn(async move {
        tokio::time::sleep(Duration::from_millis(60)).await;
        trigger.cancel();
    });

    let err = engine
        .execute(&spec, cancel)
        .await
        .expect_err("expected cancellation");
    assert!(matches!(err, HttpError::Cancelled), "{err:?}");
}

#[tokio::test]
async fn oversized_response_spills_to_temp_file_with_bounded_preview() {
    let total_size = DEFAULT_MAX_IN_MEMORY_BYTES + 512 * 1024;
    let payload: Vec<u8> = (0..total_size).map(|i| b'a' + (i % 26) as u8).collect();
    let server_payload = payload.clone();

    let addr = spawn_mock_server(move |_req, mut stream| {
        let data = server_payload.clone();
        async move {
            write_response(
                &mut stream,
                "200 OK",
                &[("Content-Type", "application/octet-stream")],
                &data,
            )
            .await;
        }
    })
    .await;

    let engine = HttpEngine::new().expect("engine");
    let spec = RequestSpec::new(HttpMethod::Get, format!("http://{addr}/big"));

    let resp = engine
        .execute(&spec, CancellationToken::new())
        .await
        .expect("execute");

    assert_eq!(resp.status, 200);
    assert!(resp.is_truncated_preview);
    assert_eq!(resp.size_bytes, total_size as u64);
    assert_eq!(resp.body_bytes.len(), DEFAULT_MAX_IN_MEMORY_BYTES);
    assert_eq!(
        &resp.body_bytes[..],
        &payload[..DEFAULT_MAX_IN_MEMORY_BYTES]
    );

    let temp_path = resp.temp_file_path.expect("temp file path");
    let disk_bytes = tokio::fs::read(&temp_path).await.expect("read temp file");
    let _ = tokio::fs::remove_file(&temp_path).await;
    assert_eq!(disk_bytes.len(), total_size);
    assert_eq!(disk_bytes, payload);
}

#[tokio::test]
async fn follow_redirects_flag_is_respected() {
    let addr = spawn_mock_server(|req, mut stream| async move {
        if req.target == "/old" {
            write_response(&mut stream, "302 Found", &[("Location", "/new")], b"").await;
        } else {
            write_response(&mut stream, "200 OK", &[], b"arrived").await;
        }
    })
    .await;

    let engine = HttpEngine::new().expect("engine");

    let mut no_follow = RequestSpec::new(HttpMethod::Get, format!("http://{addr}/old"));
    no_follow.follow_redirects = false;
    let resp = engine
        .execute(&no_follow, CancellationToken::new())
        .await
        .expect("no follow");
    assert_eq!(resp.status, 302);

    let mut follow = RequestSpec::new(HttpMethod::Get, format!("http://{addr}/old"));
    follow.follow_redirects = true;
    let resp = engine
        .execute(&follow, CancellationToken::new())
        .await
        .expect("follow");
    assert_eq!(resp.status, 200);
    assert_eq!(&resp.body_bytes[..], b"arrived");
}

#[tokio::test]
async fn discard_body_measures_size_without_buffering_or_spilling() {
    let payload = vec![b'x'; 64 * 1024];
    let payload_len = payload.len();
    let addr = spawn_mock_server(move |_req, mut stream| {
        let body = payload.clone();
        async move {
            write_response(
                &mut stream,
                "200 OK",
                &[("Content-Type", "text/plain")],
                &body,
            )
            .await;
        }
    })
    .await;

    let engine = HttpEngine::with_config(core_http::HttpEngineConfig {
        max_in_memory_bytes: 1024,
        ..Default::default()
    })
    .expect("engine");

    let spec = RequestSpec::new(HttpMethod::Get, format!("http://{addr}/drain"));
    let resp = engine
        .execute_with_options(
            &spec,
            core_http::ExecuteOptions { discard_body: true },
            CancellationToken::new(),
        )
        .await
        .expect("discard body response");

    assert_eq!(resp.status, 200);
    assert_eq!(resp.size_bytes, payload_len as u64);
    assert!(resp.body_bytes.is_empty());
    assert!(!resp.is_truncated_preview);
    assert!(resp.temp_file_path.is_none());
}
