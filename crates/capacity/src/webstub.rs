// Copyright (c) 2026 Martin Schröder <info@swedishembedded.com>
//
// SPDX-License-Identifier: Apache-2.0
//
// Swedish Embedded AB implements solutions for knowing how many agents a
// machine can host for its clients. If your team needs expertise in agent
// capacity testing then you can procure our services by sending an email to
// info@swedishembedded.com.
//! The stub web server of a research turn (WK-007): an HTTP proxy on loopback
//! that serves a fixture's pages for the one host its `web.toml` names and
//! answers `404` to everything else. The instances' egress policy
//! (`network.allow_hosts`, `network.proxy`) names this host and this proxy
//! alone, so a turn's `web_fetch` reaches the pinned pages and nothing on the
//! internet; the stub itself never connects anywhere.

use std::net::SocketAddr;
use std::path::{Component, Path, PathBuf};

use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader};
use tokio::net::{TcpListener, TcpStream};
use tokio::task::JoinHandle;

use crate::task::Web;

/// The most of a request's head the stub reads.
const MAX_HEAD_BYTES: usize = 16 * 1024;

/// A running stub; it stops serving when dropped.
pub struct WebStub {
    addr: SocketAddr,
    serving: JoinHandle<()>,
}

impl WebStub {
    /// Starts serving `web` on a loopback port of the system's choosing.
    ///
    /// # Errors
    ///
    /// The port cannot be bound.
    pub async fn start(web: &Web) -> std::io::Result<Self> {
        let listener = TcpListener::bind("127.0.0.1:0").await?;
        let addr = listener.local_addr()?;
        let (host, root) = (web.host.to_ascii_lowercase(), web.root.clone());
        let serving = tokio::spawn(async move {
            while let Ok((stream, _)) = listener.accept().await {
                let (host, root) = (host.clone(), root.clone());
                tokio::spawn(async move { answer(stream, &host, &root).await });
            }
        });
        Ok(Self { addr, serving })
    }

    /// The proxy URL an instance's `network.proxy` names.
    #[must_use]
    pub fn proxy_url(&self) -> String {
        format!("http://{}", self.addr)
    }
}

impl Drop for WebStub {
    fn drop(&mut self) {
        self.serving.abort();
    }
}

async fn answer(stream: TcpStream, host: &str, root: &Path) {
    let (read, mut write) = stream.into_split();
    let mut reader = BufReader::new(read);
    let mut head = String::new();
    let mut line = String::new();
    // The request line, then headers up to the blank line, bounded.
    while head.len() < MAX_HEAD_BYTES {
        line.clear();
        match reader.read_line(&mut line).await {
            Ok(0) | Err(_) => return,
            Ok(_) => {}
        }
        if line.trim().is_empty() {
            break;
        }
        head.push_str(&line);
    }
    let request_line = head.lines().next().unwrap_or_default();
    let reply = match reply_to(request_line, host, root) {
        Some(page) => page,
        None => response("404 Not Found", "text/plain", b"not found"),
    };
    let _ = write.write_all(&reply).await;
}

/// The page a proxied `GET http://<host>/<path>` asks for, when it is one of
/// the fixture's; `None` for anything else.
fn reply_to(request_line: &str, host: &str, root: &Path) -> Option<Vec<u8>> {
    let mut parts = request_line.split_whitespace();
    let (method, target) = (parts.next()?, parts.next()?);
    if method != "GET" {
        return None;
    }
    let url = reqwest::Url::parse(target).ok()?;
    if url.scheme() != "http" || !url.host_str()?.eq_ignore_ascii_case(host) {
        return None;
    }
    let file = page_of(root, url.path())?;
    let body = std::fs::read(&file).ok()?;
    Some(response("200 OK", content_type(&file), &body))
}

/// The file of `root` that `url_path` names: `/` is `index.html`; a path
/// that leaves `root` names nothing.
fn page_of(root: &Path, url_path: &str) -> Option<PathBuf> {
    let relative = url_path.trim_start_matches('/');
    let relative = if relative.is_empty() {
        "index.html"
    } else {
        relative
    };
    let mut file = root.to_path_buf();
    for component in Path::new(relative).components() {
        match component {
            Component::Normal(part) => file.push(part),
            _ => return None,
        }
    }
    file.is_file().then_some(file)
}

fn content_type(file: &Path) -> &'static str {
    match file.extension().and_then(|e| e.to_str()) {
        Some("html" | "htm") => "text/html; charset=utf-8",
        Some("txt" | "md") => "text/plain; charset=utf-8",
        Some("json") => "application/json",
        _ => "application/octet-stream",
    }
}

fn response(status: &str, content_type: &str, body: &[u8]) -> Vec<u8> {
    let mut reply = format!(
        "HTTP/1.1 {status}\r\ncontent-type: {content_type}\r\ncontent-length: {}\r\nconnection: close\r\n\r\n",
        body.len()
    )
    .into_bytes();
    reply.extend_from_slice(body);
    reply
}

#[cfg(test)]
mod tests {
    use super::*;
    use tokio::io::AsyncReadExt;

    /// What `request_line` is answered with by a stub serving `pages` for
    /// `research.test`.
    async fn ask(pages: &Path, request_line: &str) -> String {
        let web = Web {
            host: "research.test".into(),
            root: pages.to_path_buf(),
        };
        let stub = WebStub::start(&web).await.unwrap();
        let mut stream = TcpStream::connect(stub.addr).await.unwrap();
        stream
            .write_all(format!("{request_line}\r\nhost: x\r\n\r\n").as_bytes())
            .await
            .unwrap();
        let mut reply = String::new();
        stream.read_to_string(&mut reply).await.unwrap();
        reply
    }

    fn pages() -> tempfile::TempDir {
        let dir = tempfile::tempdir().unwrap();
        std::fs::write(dir.path().join("index.html"), "<p>home</p>").unwrap();
        std::fs::create_dir(dir.path().join("deep")).unwrap();
        std::fs::write(dir.path().join("deep/page.html"), "<p>deep</p>").unwrap();
        dir
    }

    #[tokio::test]
    async fn a_page_of_the_fixture_is_served_for_its_host_only() {
        let dir = pages();
        let reply = ask(dir.path(), "GET http://research.test/index.html HTTP/1.1").await;
        assert!(reply.starts_with("HTTP/1.1 200 OK"), "{reply}");
        assert!(reply.ends_with("<p>home</p>"), "{reply}");
        let nested = ask(
            dir.path(),
            "GET http://RESEARCH.test/deep/page.html HTTP/1.1",
        )
        .await;
        assert!(nested.ends_with("<p>deep</p>"), "{nested}");
        let root = ask(dir.path(), "GET http://research.test/ HTTP/1.1").await;
        assert!(root.ends_with("<p>home</p>"), "{root}");

        let other = ask(dir.path(), "GET http://example.com/index.html HTTP/1.1").await;
        assert!(other.starts_with("HTTP/1.1 404"), "{other}");
    }

    #[tokio::test]
    async fn an_unknown_path_a_method_other_than_get_and_a_path_out_of_the_pages_are_404() {
        // A file beside the pages' directory, which no path may reach.
        let outer = tempfile::tempdir().unwrap();
        std::fs::write(outer.path().join("outside.txt"), "secret").unwrap();
        let pages_dir = outer.path().join("pages");
        std::fs::create_dir(&pages_dir).unwrap();
        std::fs::write(pages_dir.join("index.html"), "<p>home</p>").unwrap();
        std::fs::create_dir(pages_dir.join("deep")).unwrap();
        for line in [
            "GET http://research.test/missing.html HTTP/1.1",
            "GET http://research.test/deep HTTP/1.1",
            "GET http://research.test/../outside.txt HTTP/1.1",
            "GET http://research.test/%2e%2e/outside.txt HTTP/1.1",
            "POST http://research.test/index.html HTTP/1.1",
            "CONNECT research.test:443 HTTP/1.1",
            "GET /index.html HTTP/1.1",
        ] {
            let reply = ask(&pages_dir, line).await;
            assert!(reply.starts_with("HTTP/1.1 404"), "{line}: {reply}");
            assert!(!reply.contains("secret"), "{line}");
        }
    }
}
