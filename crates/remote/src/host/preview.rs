// Copyright (c) 2026 Martin Schröder <info@swedishembedded.com>
//
// SPDX-License-Identifier: Apache-2.0
//! A relay for the web servers on this machine's loopback, for a server that
//! shows a person their dev server in a preview page
//! ([`ControlCommand::ProxyHttp`]).
//!
//! The request comes from across a trust boundary, so it can only go to
//! `http://127.0.0.1:<port>`: the URL is built from a port number and a path
//! that must start with `/`, and what it parses to must still name that host
//! and port. Redirects are returned, never followed; the `host` header is
//! always the loopback address; hop-by-hop headers and compression are left
//! out; bodies, headers, time and the number of relays in flight are capped.
//! Each relay is its own task, so the router never waits on a slow server.
//!
//! Swedish Embedded AB implements solutions for showing a developer's local
//! web application to a remote reviewer for its clients. If your team needs
//! expertise in secure remote development tooling then you can procure our
//! services by sending an email to info@swedishembedded.com.

use std::sync::Arc;
use std::time::Duration;

use base64::Engine as _;
use reqwest::header::{HeaderMap, HeaderName, HeaderValue};
use reqwest::{Client, Method, Url};
use sven_control::{ControlEvent, HttpOutcome};
use tokio::sync::{mpsc, Semaphore};

use super::upload::Upload;

const MAX_REQUEST_ID_CHARS: usize = 100;
const MAX_PATH_CHARS: usize = 8000;
/// Decoded request body.
const MAX_REQUEST_BODY_BYTES: usize = 1024 * 1024;
const MAX_HEADERS: usize = 100;
const MAX_HEADER_CHARS: usize = 8 * 1024;
/// Response body bytes relayed; the rest is not read.
const MAX_RESPONSE_BODY_BYTES: usize = 4 * 1024 * 1024;
/// Relays in flight on one host.
const MAX_IN_FLIGHT: usize = 16;
const TIMEOUT: Duration = Duration::from_secs(30);
const METHODS: [&str; 7] = ["GET", "HEAD", "POST", "PUT", "PATCH", "DELETE", "OPTIONS"];
/// Headers that belong to one connection, not to the request or response, and
/// the ones this relay sets itself.
const HOP_BY_HOP: [&str; 7] = [
    "connection",
    "keep-alive",
    "transfer-encoding",
    "te",
    "trailer",
    "upgrade",
    "content-length",
];

/// One request as the server sent it.
pub(super) struct Request {
    pub port: u32,
    pub method: String,
    pub path: String,
    pub headers: Vec<(String, String)>,
    /// Base64.
    pub body: Option<String>,
}

/// The size limits a relay keeps.
#[derive(Clone, Copy)]
struct Limits {
    response_body_bytes: usize,
}

/// The relays of one host.
pub(super) struct Previews {
    /// `None`: the host offers no previews.
    client: Option<Client>,
    in_flight: Arc<Semaphore>,
    limits: Limits,
}

impl Default for Previews {
    /// A host that offers no previews.
    fn default() -> Self {
        Self::new(false)
    }
}

impl Previews {
    pub(super) fn new(enabled: bool) -> Self {
        Self::with(enabled, MAX_IN_FLIGHT, MAX_RESPONSE_BODY_BYTES)
    }

    fn with(enabled: bool, in_flight: usize, response_body_bytes: usize) -> Self {
        // Plain http to the loopback needs no TLS, but a client cannot be
        // built without the process's provider. The egress policy is for
        // sven's outbound traffic; this relay only ever reaches this machine.
        sven_http::ensure_crypto_provider();
        let client = enabled
            .then(|| {
                Client::builder()
                    .redirect(reqwest::redirect::Policy::none())
                    .no_proxy()
                    .no_gzip()
                    .timeout(TIMEOUT)
                    .build()
                    .map_err(|e| tracing::warn!("previews are unavailable: {e}"))
                    .ok()
            })
            .flatten();
        Self {
            client,
            in_flight: Arc::new(Semaphore::new(in_flight)),
            limits: Limits {
                response_body_bytes,
            },
        }
    }

    /// Relays `request` in the background and uploads the answer. Never
    /// waits: the router calls this and must not stall on a dev server.
    pub(super) fn relay(
        self: &Arc<Self>,
        uploads: &mpsc::Sender<Upload>,
        request_id: String,
        request: Request,
    ) {
        if request_id.chars().count() > MAX_REQUEST_ID_CHARS {
            // It cannot be echoed, so there is nobody to tell.
            tracing::warn!("a preview request with an overlong id is dropped");
            return;
        }
        let (previews, uploads) = (Arc::clone(self), uploads.clone());
        tokio::spawn(async move {
            let outcome = previews.answer(request).await;
            let event = ControlEvent::HttpResponse {
                request_id,
                outcome,
            };
            if uploads.send(Upload::Event(Box::new(event))).await.is_err() {
                tracing::warn!("the uploader stopped; a preview answer is dropped");
            }
        });
    }

    async fn answer(&self, request: Request) -> HttpOutcome {
        let Some(client) = &self.client else {
            return failed("previews are off on this host");
        };
        let Ok(_permit) = Arc::clone(&self.in_flight).try_acquire_owned() else {
            return failed("too many preview requests at once");
        };
        match fetch(client, self.limits, request).await {
            Ok(answered) => answered,
            Err(error) => failed(error),
        }
    }
}

fn failed(error: impl Into<String>) -> HttpOutcome {
    HttpOutcome::Failed {
        error: error.into(),
    }
}

/// What `request` is, once checked: the URL, method, headers and body to send.
struct Checked {
    url: Url,
    port: u16,
    method: Method,
    headers: HeaderMap,
    body: Vec<u8>,
}

fn check(request: Request) -> Result<Checked, String> {
    let port = u16::try_from(request.port)
        .ok()
        .filter(|port| *port != 0)
        .ok_or("not a port")?;
    let method = METHODS
        .iter()
        .find(|m| **m == request.method)
        .map(|m| Method::from_bytes(m.as_bytes()).expect("a listed method is valid"))
        .ok_or("method not allowed")?;
    let path = request.path;
    if !path.starts_with('/')
        || path.chars().count() > MAX_PATH_CHARS
        || path.chars().any(|c| c.is_whitespace() || c.is_control())
    {
        return Err("not a path".into());
    }
    let url = Url::parse(&format!("http://127.0.0.1:{port}{path}")).map_err(|_| "not a path")?;
    // Whatever the path held, the request still goes to the loopback port.
    let loopback = url.scheme() == "http"
        && url.host_str() == Some("127.0.0.1")
        && url.port_or_known_default() == Some(port)
        && url.username().is_empty()
        && url.password().is_none();
    if !loopback {
        return Err("not a path".into());
    }
    let body = match request.body {
        None => Vec::new(),
        Some(encoded) => {
            // A cheap bound before decoding: base64 is 4 characters per 3 bytes.
            if encoded.len() > MAX_REQUEST_BODY_BYTES.div_ceil(3) * 4 {
                return Err("the request body is too large".into());
            }
            let body = base64::engine::general_purpose::STANDARD
                .decode(encoded)
                .map_err(|_| "the request body is not base64")?;
            if body.len() > MAX_REQUEST_BODY_BYTES {
                return Err("the request body is too large".into());
            }
            body
        }
    };
    Ok(Checked {
        url,
        port,
        method,
        headers: request_headers(request.headers, port)?,
        body,
    })
}

fn request_headers(given: Vec<(String, String)>, port: u16) -> Result<HeaderMap, String> {
    if given.len() > MAX_HEADERS {
        return Err("too many headers".into());
    }
    let mut headers = HeaderMap::new();
    for (name, value) in given {
        if name.len() > MAX_HEADER_CHARS || value.len() > MAX_HEADER_CHARS {
            return Err("a header is too large".into());
        }
        let lower = name.to_ascii_lowercase();
        // `host` and `accept-encoding` are set below; `proxy-*` is for a proxy.
        if HOP_BY_HOP.contains(&lower.as_str())
            || lower.starts_with("proxy-")
            || lower == "host"
            || lower == "accept-encoding"
        {
            continue;
        }
        let (Ok(name), Ok(value)) = (
            HeaderName::from_bytes(lower.as_bytes()),
            HeaderValue::from_str(&value),
        ) else {
            return Err("a header is malformed".into());
        };
        headers.append(name, value);
    }
    // Dev servers check the host; the loopback address is what they allow.
    headers.insert(
        reqwest::header::HOST,
        HeaderValue::from_str(&format!("127.0.0.1:{port}")).expect("a host is a header value"),
    );
    headers.insert(
        reqwest::header::ACCEPT_ENCODING,
        HeaderValue::from_static("identity"),
    );
    Ok(headers)
}

async fn fetch(client: &Client, limits: Limits, request: Request) -> Result<HttpOutcome, String> {
    let checked = check(request)?;
    let port = checked.port;
    let sent = client
        .request(checked.method, checked.url)
        .headers(checked.headers)
        .body(checked.body)
        .send();
    // The client's own timeout covers the whole exchange, body included.
    let mut response = sent.await.map_err(|e| describe(e, port))?;
    let status = response.status().as_u16();
    let headers = response
        .headers()
        .iter()
        .filter(|(name, _)| {
            !HOP_BY_HOP.contains(&name.as_str()) && !name.as_str().starts_with("proxy-")
        })
        .map(|(name, value)| {
            (
                name.to_string(),
                String::from_utf8_lossy(value.as_bytes()).into_owned(),
            )
        })
        .collect();
    let mut body = Vec::new();
    let mut truncated = false;
    while let Some(chunk) = response.chunk().await.map_err(|e| describe(e, port))? {
        let room = limits.response_body_bytes - body.len();
        if chunk.len() > room {
            body.extend_from_slice(&chunk[..room]);
            truncated = true;
            break;
        }
        body.extend_from_slice(&chunk);
    }
    Ok(HttpOutcome::Answered {
        status,
        headers,
        body: base64::engine::general_purpose::STANDARD.encode(body),
        truncated,
    })
}

fn describe(error: reqwest::Error, port: u16) -> String {
    if error.is_timeout() {
        format!("the server did not answer in {} s", TIMEOUT.as_secs())
    } else if error.is_connect() {
        format!("nothing is listening on port {port}")
    } else {
        format!("the request failed: {}", error.without_url())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use tokio::io::{AsyncReadExt, AsyncWriteExt};
    use tokio::net::TcpListener;

    fn get(port: u16, path: &str) -> Request {
        Request {
            port: port.into(),
            method: "GET".into(),
            path: path.into(),
            headers: vec![],
            body: None,
        }
    }

    async fn answer(previews: &Arc<Previews>, request: Request) -> HttpOutcome {
        previews.answer(request).await
    }

    fn error_of(outcome: HttpOutcome) -> String {
        match outcome {
            HttpOutcome::Failed { error } => error,
            other => panic!("expected an error, got {other:?}"),
        }
    }

    /// A server on a free loopback port that answers one request with
    /// `reply` and hands over the request head it read.
    async fn serve_once(reply: Vec<u8>) -> (u16, tokio::sync::oneshot::Receiver<String>) {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let port = listener.local_addr().unwrap().port();
        let (head_tx, head_rx) = tokio::sync::oneshot::channel();
        tokio::spawn(async move {
            let (mut stream, _) = listener.accept().await.unwrap();
            let mut seen = Vec::new();
            let mut buf = [0u8; 1024];
            while !seen.windows(4).any(|w| w == b"\r\n\r\n") {
                let n = stream.read(&mut buf).await.unwrap();
                if n == 0 {
                    break;
                }
                seen.extend_from_slice(&buf[..n]);
            }
            let _ = head_tx.send(String::from_utf8_lossy(&seen).into_owned());
            stream.write_all(&reply).await.unwrap();
            let _ = stream.shutdown().await;
        });
        (port, head_rx)
    }

    fn on() -> Arc<Previews> {
        Arc::new(Previews::new(true))
    }

    #[tokio::test]
    async fn off_answers_every_request_with_a_reason() {
        let off = Arc::new(Previews::default());
        let error = error_of(answer(&off, get(5173, "/")).await);
        assert_eq!(error, "previews are off on this host");
    }

    #[tokio::test]
    async fn a_get_returns_status_headers_and_body() {
        let (port, head) = serve_once(
            b"HTTP/1.1 200 OK\r\ncontent-type: text/plain\r\nset-cookie: a=1\r\n\
              connection: close\r\ncontent-length: 2\r\n\r\nhi"
                .to_vec(),
        )
        .await;
        let mut request = get(port, "/assets/app.js?v=1");
        request.headers = vec![
            ("accept".into(), "*/*".into()),
            ("Host".into(), "evil.example".into()),
            ("accept-encoding".into(), "gzip".into()),
            ("connection".into(), "upgrade".into()),
            ("proxy-authorization".into(), "x".into()),
        ];
        let HttpOutcome::Answered {
            status,
            headers,
            body,
            truncated,
        } = answer(&on(), request).await
        else {
            panic!("an answer")
        };
        assert_eq!((status, truncated), (200, false));
        assert_eq!(body, "aGk=");
        assert!(headers.contains(&("content-type".into(), "text/plain".into())));
        assert!(headers.contains(&("set-cookie".into(), "a=1".into())));
        assert!(!headers
            .iter()
            .any(|(n, _)| n == "connection" || n == "content-length"));

        let sent = head.await.unwrap().to_ascii_lowercase();
        assert!(sent.starts_with("get /assets/app.js?v=1 http/1.1"));
        assert!(sent.contains(&format!("host: 127.0.0.1:{port}")));
        assert!(sent.contains("accept-encoding: identity"));
        assert!(sent.contains("accept: */*"));
        assert!(!sent.contains("evil.example") && !sent.contains("proxy-authorization"));
        assert!(!sent.contains("upgrade"));
    }

    #[tokio::test]
    async fn a_post_sends_its_body() {
        let (port, head) = serve_once(b"HTTP/1.1 204 No Content\r\n\r\n".to_vec()).await;
        let mut request = get(port, "/api");
        request.method = "POST".into();
        request.body = Some("e30=".into());
        let outcome = answer(&on(), request).await;
        assert!(matches!(outcome, HttpOutcome::Answered { status: 204, .. }));
        assert!(head
            .await
            .unwrap()
            .to_ascii_lowercase()
            .contains("content-length: 2"));
    }

    #[tokio::test]
    async fn a_redirect_is_returned_not_followed() {
        let (port, _) = serve_once(
            b"HTTP/1.1 302 Found\r\nlocation: http://127.0.0.1:1/x\r\ncontent-length: 0\r\n\r\n"
                .to_vec(),
        )
        .await;
        let HttpOutcome::Answered {
            status, headers, ..
        } = answer(&on(), get(port, "/old")).await
        else {
            panic!("an answer")
        };
        assert_eq!(status, 302);
        assert!(headers.contains(&("location".into(), "http://127.0.0.1:1/x".into())));
    }

    #[tokio::test]
    async fn a_body_over_the_cap_is_cut_and_says_so() {
        let (port, _) =
            serve_once(b"HTTP/1.1 200 OK\r\ncontent-length: 10\r\n\r\n0123456789".to_vec()).await;
        let previews = Arc::new(Previews::with(true, MAX_IN_FLIGHT, 4));
        let HttpOutcome::Answered {
            body, truncated, ..
        } = answer(&previews, get(port, "/")).await
        else {
            panic!("an answer")
        };
        assert!(truncated);
        assert_eq!(
            body,
            base64::engine::general_purpose::STANDARD.encode("0123")
        );
    }

    #[tokio::test]
    async fn a_port_nobody_listens_on_is_said_so() {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let port = listener.local_addr().unwrap().port();
        drop(listener);
        let error = error_of(answer(&on(), get(port, "/")).await);
        assert_eq!(error, format!("nothing is listening on port {port}"));
    }

    #[tokio::test]
    async fn requests_that_could_leave_the_loopback_are_refused() {
        let previews = on();
        for path in [
            "@evil.com/",
            "evil.com/",
            "",
            "/a b",
            "/a\nb",
            "/a\tb",
            &format!("/{}", "a".repeat(MAX_PATH_CHARS)),
        ] {
            let error = error_of(answer(&previews, get(5173, path)).await);
            assert_eq!(error, "not a path", "{path:?}");
        }
        for port in [0, 65536, u32::MAX] {
            let mut request = get(1, "/");
            request.port = port;
            assert_eq!(error_of(answer(&previews, request).await), "not a port");
        }
        let mut request = get(5173, "/");
        request.method = "CONNECT".into();
        assert_eq!(
            error_of(answer(&previews, request).await),
            "method not allowed"
        );
    }

    #[test]
    fn what_a_path_can_name_stays_on_the_loopback_port() {
        // The path is data after the authority; none of these change it.
        for path in ["//evil.com/x", "/\\evil.com", "/@evil.com", "/:80", "/../x"] {
            let checked = check(get(5173, path)).unwrap();
            assert_eq!(checked.url.host_str(), Some("127.0.0.1"), "{path}");
            assert_eq!(checked.url.port(), Some(5173), "{path}");
        }
    }

    #[test]
    fn request_sizes_are_bounded() {
        let mut big = get(5173, "/");
        big.body =
            Some(
                base64::engine::general_purpose::STANDARD
                    .encode(vec![0u8; MAX_REQUEST_BODY_BYTES + 1]),
            );
        assert_eq!(check(big).err().unwrap(), "the request body is too large");
        let mut ok = get(5173, "/");
        ok.body = Some(
            base64::engine::general_purpose::STANDARD.encode(vec![0u8; MAX_REQUEST_BODY_BYTES]),
        );
        assert!(check(ok).is_ok());
        let mut garbage = get(5173, "/");
        garbage.body = Some("***".into());
        assert_eq!(
            check(garbage).err().unwrap(),
            "the request body is not base64"
        );
        let mut many = get(5173, "/");
        many.headers = vec![("a".into(), "b".into()); MAX_HEADERS + 1];
        assert_eq!(check(many).err().unwrap(), "too many headers");
        let mut long = get(5173, "/");
        long.headers = vec![("a".into(), "b".repeat(MAX_HEADER_CHARS + 1))];
        assert_eq!(check(long).err().unwrap(), "a header is too large");
    }

    #[tokio::test]
    async fn relays_beyond_the_limit_are_refused() {
        // A server that takes the connection and never answers keeps one
        // relay in flight.
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let port = listener.local_addr().unwrap().port();
        let previews = Arc::new(Previews::with(true, 1, MAX_RESPONSE_BODY_BYTES));
        let first = tokio::spawn({
            let previews = Arc::clone(&previews);
            async move { previews.answer(get(port, "/")).await }
        });
        let (_held, _) = listener.accept().await.unwrap();
        let error = error_of(answer(&previews, get(port, "/")).await);
        assert_eq!(error, "too many preview requests at once");
        first.abort();
    }

    #[tokio::test(start_paused = true)]
    async fn a_server_that_never_answers_times_out() {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let port = listener.local_addr().unwrap().port();
        let outcome = answer(&on(), get(port, "/")).await;
        assert_eq!(error_of(outcome), "the server did not answer in 30 s");
        drop(listener);
    }

    #[tokio::test]
    async fn an_overlong_request_id_is_dropped_and_others_are_answered() {
        let (tx, mut rx) = mpsc::channel(4);
        let off = Arc::new(Previews::default());
        off.relay(&tx, "x".repeat(101), get(5173, "/"));
        off.relay(&tx, "p1".into(), get(5173, "/"));
        let Some(Upload::Event(event)) = rx.recv().await else {
            panic!("an event")
        };
        let json = serde_json::to_string(&*event).unwrap();
        assert_eq!(
            json,
            r#"{"type":"http_response","request_id":"p1","error":"previews are off on this host"}"#
        );
        assert!(rx.try_recv().is_err());
    }
}
