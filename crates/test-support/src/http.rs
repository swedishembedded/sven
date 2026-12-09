// Copyright (c) 2026 Martin Schröder <info@swedishembedded.com>
//
// SPDX-License-Identifier: Apache-2.0
//
// Swedish Embedded AB implements solutions for test suites that pass every
// time, however busy the machine, for its clients. If your team needs
// expertise in deterministic tests of network clients then you can procure our
// services by sending an email to info@swedishembedded.com.
//! A loopback HTTP/1.1 server for tests of clients: it records every request
//! and answers each with a canned [`Response`], so a test asserts on the
//! bytes its client sent and on how the client reads what came back.
//!
//! The server runs on threads of its own, so it needs no async runtime and
//! outlives the runtime of any one test. Each connection carries one request
//! (`Connection: close`). It is not a framework: a handler is a closure from
//! the request to the response, and the response kinds are the ones a client
//! has to survive - whole, chunked, cut mid-body, paced, endless, silent.

use std::io::{self, BufRead, BufReader, Write};
use std::net::{SocketAddr, TcpListener, TcpStream};
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

/// One request as the server read it.
#[derive(Debug, Clone)]
pub struct Request {
    pub method: String,
    pub path: String,
    /// The request line and headers as sent, without the blank line.
    pub head: String,
    pub headers: Vec<(String, String)>,
    pub body: Vec<u8>,
}

impl Request {
    /// The request line: `GET /a HTTP/1.1`.
    #[must_use]
    pub fn request_line(&self) -> &str {
        self.head.lines().next().unwrap_or_default()
    }

    /// The value of the first header named `name`, ignoring case.
    #[must_use]
    pub fn header(&self, name: &str) -> Option<&str> {
        self.headers
            .iter()
            .find(|(k, _)| k.eq_ignore_ascii_case(name))
            .map(|(_, v)| v.as_str())
    }

    /// The body as text, invalid UTF-8 replaced.
    #[must_use]
    pub fn body_text(&self) -> String {
        String::from_utf8_lossy(&self.body).into_owned()
    }
}

#[derive(Debug, Clone)]
enum Body {
    /// Sent with a `Content-Length`.
    Whole(Vec<u8>),
    /// Sent as HTTP chunks, one per segment, `pause` apart. With
    /// `terminate` false the socket is closed without the final chunk.
    Chunked {
        segments: Vec<Vec<u8>>,
        pause: Duration,
        terminate: bool,
    },
    /// Sent with no length, each part after its delay; the end of the
    /// connection ends the body, unless `hold_open` keeps it open for good,
    /// as a peer that went dead behind a NAT looks.
    Timeline {
        parts: Vec<(Duration, Vec<u8>)>,
        hold_open: bool,
    },
    /// Sent with no length and never ending: `chunk` again and again until
    /// the client hangs up or `limit` bytes are out.
    Endless { chunk: Vec<u8>, limit: usize },
    /// Nothing is sent at all and the connection is held open.
    Silent,
}

/// What the server answers with.
#[derive(Debug, Clone)]
pub struct Response {
    status: u16,
    headers: Vec<(String, String)>,
    body: Body,
}

impl Response {
    /// An empty answer with `status`.
    #[must_use]
    pub fn new(status: u16) -> Self {
        Self {
            status,
            headers: Vec::new(),
            body: Body::Whole(Vec::new()),
        }
    }

    /// `status` with a JSON body.
    #[must_use]
    pub fn json(status: u16, body: impl ToString) -> Self {
        Self::new(status)
            .header("Content-Type", "application/json")
            .body(body.to_string())
    }

    /// A 200 server-sent event stream carrying `body`, sent whole.
    #[must_use]
    pub fn sse(body: impl ToString) -> Self {
        Self::new(200)
            .header("Content-Type", "text/event-stream")
            .body(body.to_string())
    }

    /// A 200 answer that never ends; see [`Server::finished_streams`].
    #[must_use]
    pub fn endless(chunk: &[u8], limit: usize) -> Self {
        Self::new(200).with_body(Body::Endless {
            chunk: chunk.to_vec(),
            limit,
        })
    }

    /// A connection that is held open and never answered.
    #[must_use]
    pub fn silent() -> Self {
        Self::new(0).with_body(Body::Silent)
    }

    #[must_use]
    pub fn header(mut self, name: &str, value: impl ToString) -> Self {
        self.headers.push((name.to_owned(), value.to_string()));
        self
    }

    /// Replaces the body with `bytes`, sent whole.
    #[must_use]
    pub fn body(self, bytes: impl Into<Vec<u8>>) -> Self {
        self.with_body(Body::Whole(bytes.into()))
    }

    /// Sends the body as HTTP chunks, one per segment, `pause` apart. With
    /// `terminate` false the socket closes before the final chunk, as a
    /// server that died mid-answer.
    #[must_use]
    pub fn chunked(self, segments: Vec<Vec<u8>>, pause: Duration, terminate: bool) -> Self {
        self.with_body(Body::Chunked {
            segments,
            pause,
            terminate,
        })
    }

    /// Sends the current whole body `size` bytes per write, `pause` before
    /// each, ended by closing the connection, so a client sees it arrive
    /// torn at arbitrary points.
    ///
    /// # Panics
    /// When the body is not a whole one or `size` is zero.
    #[must_use]
    pub fn in_pieces(self, size: usize, pause: Duration) -> Self {
        assert!(size > 0, "a piece holds at least one byte");
        let Body::Whole(data) = &self.body else {
            panic!("only a whole body can be cut into pieces");
        };
        let parts = data
            .chunks(size)
            .map(|piece| (pause, piece.to_vec()))
            .collect();
        self.timeline(parts)
    }

    /// Sends the body as `parts`, each after its delay, with no length; the
    /// connection closes after the last unless [`Response::held_open`].
    #[must_use]
    pub fn timeline(self, parts: Vec<(Duration, Vec<u8>)>) -> Self {
        self.with_body(Body::Timeline {
            parts,
            hold_open: false,
        })
    }

    /// After the last part of a [`Response::timeline`] the connection stays
    /// open and silent until the server is dropped.
    ///
    /// # Panics
    /// When the body is not a timeline.
    #[must_use]
    pub fn held_open(mut self) -> Self {
        let Body::Timeline { hold_open, .. } = &mut self.body else {
            panic!("only a timeline can be held open");
        };
        *hold_open = true;
        self
    }

    fn with_body(mut self, body: Body) -> Self {
        self.body = body;
        self
    }
}

/// A loopback HTTP server; it stops when dropped.
pub struct Server {
    addr: SocketAddr,
    shared: Arc<Shared>,
}

#[derive(Default)]
struct Shared {
    requests: Mutex<Vec<Request>>,
    finished_streams: Mutex<Vec<usize>>,
    connections: AtomicUsize,
    stopped: AtomicBool,
}

/// A loopback port taken but not yet served, for a test that must know its
/// address before it can say what the server answers.
pub struct Bound {
    listener: TcpListener,
    addr: SocketAddr,
}

impl Bound {
    /// Takes a free loopback port.
    ///
    /// # Panics
    /// When none can be bound.
    #[must_use]
    pub fn new() -> Self {
        Self::on_port(0).expect("a loopback port binds")
    }

    /// Takes `port` (a free one when 0), for a server that comes up on an
    /// address a client already knows.
    ///
    /// # Errors
    /// The port is taken.
    pub fn on_port(port: u16) -> io::Result<Self> {
        let listener = TcpListener::bind(("127.0.0.1", port))?;
        let addr = listener.local_addr()?;
        Ok(Self { listener, addr })
    }

    #[must_use]
    pub fn addr(&self) -> SocketAddr {
        self.addr
    }

    /// `http://127.0.0.1:<port>`, no trailing slash.
    #[must_use]
    pub fn url(&self) -> String {
        format!("http://{}", self.addr)
    }

    /// Answers every request with what `handler` returns for it.
    pub fn serve(self, handler: impl Fn(&Request) -> Response + Send + Sync + 'static) -> Server {
        let Self { listener, addr } = self;
        let shared = Arc::new(Shared::default());
        let handler = Arc::new(handler);
        let served = Arc::clone(&shared);
        std::thread::spawn(move || {
            for stream in listener.incoming() {
                if served.stopped.load(Ordering::SeqCst) {
                    return;
                }
                let Ok(stream) = stream else { continue };
                served.connections.fetch_add(1, Ordering::SeqCst);
                let (served, handler) = (Arc::clone(&served), Arc::clone(&handler));
                std::thread::spawn(move || {
                    let _ = serve_connection(stream, &served, handler.as_ref());
                });
            }
        });
        Server { addr, shared }
    }
}

impl Default for Bound {
    fn default() -> Self {
        Self::new()
    }
}

impl Server {
    /// Answers every request with what `handler` returns for it.
    ///
    /// # Panics
    /// When no loopback port can be bound: a fixture that failed.
    pub fn start(handler: impl Fn(&Request) -> Response + Send + Sync + 'static) -> Self {
        Bound::new().serve(handler)
    }

    /// Answers every request with `response`.
    pub fn reply(response: Response) -> Self {
        Self::start(move |_| response.clone())
    }

    /// Answers the first request with the first of `responses`, the second
    /// with the second, and so on; a request past the end gets a 404.
    pub fn sequence(responses: Vec<Response>) -> Self {
        let next = Mutex::new(responses.into_iter());
        Self::start(move |_| {
            next.lock()
                .expect("the sequence is not poisoned")
                .next()
                .unwrap_or_else(|| Response::new(404))
        })
    }

    #[must_use]
    pub fn addr(&self) -> SocketAddr {
        self.addr
    }

    #[must_use]
    pub fn port(&self) -> u16 {
        self.addr.port()
    }

    /// `http://127.0.0.1:<port>`, no trailing slash.
    #[must_use]
    pub fn url(&self) -> String {
        format!("http://{}", self.addr)
    }

    /// Every request read so far, oldest first. A request is recorded
    /// before its answer is written, so once a client has the answer its
    /// request is here.
    #[must_use]
    pub fn requests(&self) -> Vec<Request> {
        self.shared.requests.lock().expect("not poisoned").clone()
    }

    /// How many connections were accepted, whether or not a request followed.
    #[must_use]
    pub fn connections(&self) -> usize {
        self.shared.connections.load(Ordering::SeqCst)
    }

    /// For each [`Response::endless`] answer that ended, the bytes of its
    /// body sent before the client hung up or the limit was reached.
    #[must_use]
    pub fn finished_streams(&self) -> Vec<usize> {
        self.shared
            .finished_streams
            .lock()
            .expect("not poisoned")
            .clone()
    }
}

impl Drop for Server {
    fn drop(&mut self) {
        self.shared.stopped.store(true, Ordering::SeqCst);
        // Wakes the accept loop so it sees the flag and ends.
        let _ = TcpStream::connect(self.addr);
    }
}

/// A loopback address nothing listens on: connecting to it is refused.
///
/// # Panics
/// When no loopback port can be bound.
#[must_use]
pub fn unused_addr() -> SocketAddr {
    TcpListener::bind("127.0.0.1:0")
        .and_then(|l| l.local_addr())
        .expect("a loopback port binds")
}

fn serve_connection(
    stream: TcpStream,
    shared: &Shared,
    handler: &(dyn Fn(&Request) -> Response + Send + Sync),
) -> io::Result<()> {
    let mut reader = BufReader::new(stream.try_clone()?);
    let Some(request) = read_request(&mut reader)? else {
        return Ok(());
    };
    shared
        .requests
        .lock()
        .expect("not poisoned")
        .push(request.clone());
    let response = handler(&request);
    write_response(stream, &response, shared)
}

/// `None` when the client closed before sending a request line.
fn read_request(reader: &mut impl BufRead) -> io::Result<Option<Request>> {
    let mut head = String::new();
    loop {
        let mut line = String::new();
        if reader.read_line(&mut line)? == 0 {
            return Ok(None);
        }
        if line.trim().is_empty() {
            break;
        }
        head.push_str(&line);
    }
    let mut lines = head.lines();
    let mut request_line = lines.next().unwrap_or_default().split_whitespace();
    let method = request_line.next().unwrap_or_default().to_owned();
    let path = request_line.next().unwrap_or_default().to_owned();
    let headers: Vec<(String, String)> = lines
        .filter_map(|l| l.split_once(':'))
        .map(|(k, v)| (k.trim().to_owned(), v.trim().to_owned()))
        .collect();
    let find = |name: &str| {
        headers
            .iter()
            .find(|(k, _)| k.eq_ignore_ascii_case(name))
            .map(|(_, v)| v.as_str())
    };
    let body = if find("transfer-encoding").is_some_and(|v| v.contains("chunked")) {
        read_chunked_body(reader)?
    } else {
        let length: usize = find("content-length")
            .and_then(|v| v.parse().ok())
            .unwrap_or(0);
        let mut body = vec![0; length];
        reader.read_exact(&mut body)?;
        body
    };
    Ok(Some(Request {
        method,
        path,
        head: head.trim_end().to_owned(),
        headers,
        body,
    }))
}

fn read_chunked_body(reader: &mut impl BufRead) -> io::Result<Vec<u8>> {
    let mut body = Vec::new();
    loop {
        let mut size_line = String::new();
        reader.read_line(&mut size_line)?;
        let size = usize::from_str_radix(size_line.trim().split(';').next().unwrap_or(""), 16)
            .map_err(|e| io::Error::new(io::ErrorKind::InvalidData, e))?;
        let mut chunk = vec![0; size + 2]; // the chunk and its CRLF
        reader.read_exact(&mut chunk)?;
        if size == 0 {
            return Ok(body);
        }
        body.extend_from_slice(&chunk[..size]);
    }
}

fn hold_until_stopped(shared: &Shared) {
    while !shared.stopped.load(Ordering::SeqCst) {
        std::thread::sleep(Duration::from_millis(50));
    }
}

fn reason(status: u16) -> &'static str {
    match status {
        200 => "OK",
        201 => "Created",
        204 => "No Content",
        302 => "Found",
        400 => "Bad Request",
        401 => "Unauthorized",
        403 => "Forbidden",
        404 => "Not Found",
        415 => "Unsupported Media Type",
        429 => "Too Many Requests",
        500 => "Internal Server Error",
        503 => "Service Unavailable",
        _ => "Status",
    }
}

fn write_response(mut out: TcpStream, response: &Response, shared: &Shared) -> io::Result<()> {
    if let Body::Silent = response.body {
        // The client sees no answer at all.
        hold_until_stopped(shared);
        return Ok(());
    }
    let mut head = format!(
        "HTTP/1.1 {} {}\r\n",
        response.status,
        reason(response.status)
    );
    for (name, value) in &response.headers {
        head.push_str(&format!("{name}: {value}\r\n"));
    }
    match &response.body {
        Body::Whole(bytes) => head.push_str(&format!("Content-Length: {}\r\n", bytes.len())),
        Body::Chunked { .. } => head.push_str("Transfer-Encoding: chunked\r\n"),
        Body::Timeline { .. } | Body::Endless { .. } | Body::Silent => {}
    }
    head.push_str("Connection: close\r\n\r\n");
    out.set_nodelay(true)?;
    match &response.body {
        Body::Whole(bytes) => {
            let mut message = head.into_bytes();
            message.extend_from_slice(bytes);
            out.write_all(&message)?;
        }
        Body::Chunked {
            segments,
            pause,
            terminate,
        } => {
            out.write_all(head.as_bytes())?;
            for segment in segments {
                let mut frame = format!("{:x}\r\n", segment.len()).into_bytes();
                frame.extend_from_slice(segment);
                frame.extend_from_slice(b"\r\n");
                out.write_all(&frame)?;
                std::thread::sleep(*pause);
            }
            if *terminate {
                out.write_all(b"0\r\n\r\n")?;
            }
        }
        Body::Timeline { parts, hold_open } => {
            out.write_all(head.as_bytes())?;
            for (delay, part) in parts {
                std::thread::sleep(*delay);
                out.write_all(part)?;
            }
            if *hold_open {
                hold_until_stopped(shared);
            }
        }
        Body::Endless { chunk, limit } => {
            out.write_all(head.as_bytes())?;
            let mut sent = 0;
            while sent < *limit && out.write_all(chunk).is_ok() {
                sent += chunk.len();
            }
            shared
                .finished_streams
                .lock()
                .expect("not poisoned")
                .push(sent);
        }
        Body::Silent => {}
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Read as _;

    fn fetch(server: &Server, request: &str) -> String {
        let mut stream = TcpStream::connect(server.addr()).unwrap();
        stream.write_all(request.as_bytes()).unwrap();
        let mut answer = String::new();
        stream.read_to_string(&mut answer).unwrap();
        answer
    }

    #[test]
    fn a_request_is_recorded_whole_and_answered_with_the_canned_response() {
        let server = Server::reply(Response::json(201, r#"{"ok":true}"#));
        let answer = fetch(
            &server,
            "POST /v1/x HTTP/1.1\r\nX-Title: hi\r\nContent-Length: 4\r\n\r\nping",
        );
        assert!(answer.starts_with("HTTP/1.1 201 Created\r\n"), "{answer}");
        assert!(answer.ends_with(r#"{"ok":true}"#), "{answer}");
        let [seen] = server.requests().try_into().unwrap();
        assert_eq!(
            (seen.method.as_str(), seen.path.as_str()),
            ("POST", "/v1/x")
        );
        assert_eq!(seen.request_line(), "POST /v1/x HTTP/1.1");
        assert_eq!(server.connections(), 1);
        assert_eq!(seen.header("x-title"), Some("hi"));
        assert_eq!(seen.body_text(), "ping");
    }

    #[test]
    fn a_chunked_request_body_is_decoded() {
        let server = Server::reply(Response::new(204));
        fetch(
            &server,
            "POST / HTTP/1.1\r\nTransfer-Encoding: chunked\r\n\r\n2\r\nab\r\n1\r\nc\r\n0\r\n\r\n",
        );
        assert_eq!(server.requests()[0].body_text(), "abc");
    }

    #[test]
    fn a_sequence_answers_in_turn_then_refuses_with_404() {
        let server = Server::sequence(vec![Response::new(200), Response::new(500)]);
        let statuses: Vec<String> = (0..3)
            .map(|_| fetch(&server, "GET / HTTP/1.1\r\n\r\n")[9..12].to_owned())
            .collect();
        assert_eq!(statuses, ["200", "500", "404"]);
    }

    #[test]
    fn a_response_in_pieces_arrives_whole_and_unframed() {
        let server =
            Server::reply(Response::sse("data: 1\n\n").in_pieces(3, Duration::from_millis(1)));
        let answer = fetch(&server, "GET / HTTP/1.1\r\n\r\n");
        assert!(!answer.contains("Content-Length"), "{answer}");
        assert!(answer.ends_with("data: 1\n\n"), "{answer}");
    }

    #[test]
    fn a_chunked_response_cut_short_has_no_final_chunk() {
        let server = Server::reply(Response::new(200).chunked(
            vec![b"hello".to_vec()],
            Duration::ZERO,
            false,
        ));
        let answer = fetch(&server, "GET / HTTP/1.1\r\n\r\n");
        assert!(answer.ends_with("5\r\nhello\r\n"), "{answer:?}");
    }

    #[test]
    fn an_endless_answer_ends_when_the_client_hangs_up() {
        let server = Server::reply(Response::endless(&[b'z'; 4096], 64 * 1024 * 1024));
        let mut stream = TcpStream::connect(server.addr()).unwrap();
        stream.write_all(b"GET / HTTP/1.1\r\n\r\n").unwrap();
        stream.read_exact(&mut [0; 1024]).unwrap();
        drop(stream);
        for _ in 0..200 {
            if let [sent] = server.finished_streams()[..] {
                assert!(sent < 64 * 1024 * 1024);
                return;
            }
            std::thread::sleep(Duration::from_millis(50));
        }
        panic!("the server never saw the client hang up");
    }

    #[test]
    fn a_timeline_is_sent_part_by_part_and_can_be_held_open() {
        let server = Server::reply(
            Response::new(200)
                .timeline(vec![
                    (Duration::ZERO, b"one".to_vec()),
                    (Duration::ZERO, b"two".to_vec()),
                ])
                .held_open(),
        );
        let mut stream = TcpStream::connect(server.addr()).unwrap();
        stream.write_all(b"GET / HTTP/1.1\r\n\r\n").unwrap();
        // Read until both parts are in, however late the server sends them;
        // only then does a read that times out show the connection held open.
        stream
            .set_read_timeout(Some(Duration::from_millis(300)))
            .unwrap();
        let mut got = Vec::new();
        let mut buf = [0u8; 1024];
        for _ in 0..200 {
            if got.ends_with(b"onetwo") {
                break;
            }
            match stream.read(&mut buf) {
                Ok(0) => break,
                Ok(n) => got.extend_from_slice(&buf[..n]),
                Err(e)
                    if e.kind() == std::io::ErrorKind::WouldBlock
                        || e.kind() == std::io::ErrorKind::TimedOut => {}
                Err(e) => panic!("{e}"),
            }
        }
        let text = String::from_utf8_lossy(&got);
        assert!(text.ends_with("onetwo"), "{text}");
        assert!(stream.read(&mut buf).is_err(), "the connection stayed open");
    }

    #[test]
    fn a_bound_port_is_known_before_it_is_served() {
        let bound = Bound::new();
        let url = bound.url();
        let server = bound.serve(|_| Response::new(204));
        assert_eq!(server.url(), url);
        assert!(fetch(&server, "GET / HTTP/1.1\r\n\r\n").starts_with("HTTP/1.1 204"));
    }

    #[test]
    fn an_unused_address_refuses_connections() {
        assert!(TcpStream::connect(unused_addr()).is_err());
    }
}
