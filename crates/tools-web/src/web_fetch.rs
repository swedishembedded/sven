// Copyright (c) 2024-2026 Martin Schröder <info@swedishembedded.com>
//
// SPDX-License-Identifier: Apache-2.0
use anyhow::Context;
use async_trait::async_trait;
use serde_json::{json, Value};

use sven_hsm::ToolCapability;

use sven_tool_api::policy::ApprovalPolicy;
use sven_tool_api::tool::{Tool, ToolCall, ToolDisplay, ToolOutput};

use crate::provenance::{attach_web_provenance, now_unix};

/// Default character ceiling for fetched page content.
/// 20 K chars ≈ 5,000 tokens - fits comfortably within a 40 K-token context window.
pub(crate) const DEFAULT_MAX_CHARS: usize = 20_000;

pub struct WebFetchTool {
    /// Cap applied when the caller does not pass `max_chars`, from
    /// `tools.web.fetch_max_chars`.
    default_max_chars: usize,
    /// Only the public internet is reachable (`tools.web.public_only`; see
    /// [`sven_http::public_net`]).
    public_only: bool,
}

impl WebFetchTool {
    /// A tool whose default cap comes from config.
    #[must_use]
    pub fn new(default_max_chars: usize) -> Self {
        Self {
            default_max_chars,
            public_only: false,
        }
    }

    /// The same tool, reaching only the public internet.
    #[must_use]
    pub fn public_only(mut self) -> Self {
        self.public_only = true;
        self
    }
}

impl Default for WebFetchTool {
    fn default() -> Self {
        Self::new(DEFAULT_MAX_CHARS)
    }
}

#[async_trait]
impl Tool for WebFetchTool {
    fn name(&self) -> &str {
        "web_fetch"
    }

    fn summary(&self) -> &str {
        "Fetch a web page by URL and return it as readable text."
    }

    fn description(&self) -> &str {
        "Fetch an http(s) web page and return it as readable text (HTML becomes markdown).\n\
         Read-only; no authentication."
    }

    fn parameters_schema(&self) -> Value {
        json!({
            "type": "object",
            "properties": {
                "url": {
                    "type": "string",
                    "description": "http or https URL"
                },
                "max_chars": {
                    "type": "integer",
                    "description": "Size of one part (default 20000, tools.web.fetch_max_chars; at most 100000)"
                },
                "offset": {
                    "type": "integer",
                    "description": "Where to start, as the previous part said, to read a long page part by part; default 0"
                }
            },
            "required": ["url"],
            "additionalProperties": false
        })
    }

    fn default_policy(&self) -> ApprovalPolicy {
        ApprovalPolicy::Auto
    }
    fn kernel_capability(&self) -> ToolCapability {
        ToolCapability::NetworkAccess
    }

    async fn execute(&self, call: &ToolCall) -> ToolOutput {
        let url = match call.args.get("url").and_then(|v| v.as_str()) {
            Some(u) => u.to_string(),
            None => return ToolOutput::err(&call.id, "missing 'url'"),
        };
        let max_chars = output_chars(
            call.args.get("max_chars").and_then(|v| v.as_u64()),
            self.default_max_chars,
        );
        let offset = call
            .args
            .get("offset")
            .and_then(|v| v.as_u64())
            .map_or(0, |n| usize::try_from(n).unwrap_or(usize::MAX));
        match fetch_url(&url, offset, max_chars, self.public_only).await {
            // Provenance names exactly what was fetched: this tool never
            // writes memory itself - it only attaches the provenance of what
            // it returned.
            Ok(content) => {
                attach_web_provenance(ToolOutput::ok(&call.id, content), &url, now_unix())
            }
            Err(e) => ToolOutput::err(&call.id, format!("fetch error: {e}")),
        }
    }
}

/// The most of a response body read, after decompression: the rest is never
/// downloaded. Many hosted agents share one memory budget, so one page (or a
/// small body that decompresses to gigabytes) must not take it.
const MAX_BODY_BYTES: usize = 4 * 1024 * 1024;

/// The most characters returned, whatever `max_chars` the model asks for.
const MAX_OUTPUT_CHARS: usize = 100_000;

/// The characters to return: what the model asked for, else the configured
/// default, never more than [`MAX_OUTPUT_CHARS`].
fn output_chars(requested: Option<u64>, default: usize) -> usize {
    requested
        .map_or(default, |n| usize::try_from(n).unwrap_or(usize::MAX))
        .min(MAX_OUTPUT_CHARS)
}

/// The body of `response`, read up to [`MAX_BODY_BYTES`] as it arrives, and
/// whether it went on past that.
async fn capped_body(mut response: reqwest::Response) -> anyhow::Result<(String, bool)> {
    let mut body = Vec::new();
    let mut cut = false;
    while let Some(chunk) = response.chunk().await? {
        let room = MAX_BODY_BYTES - body.len();
        if chunk.len() > room {
            body.extend_from_slice(&chunk[..room]);
            cut = true;
            break;
        }
        body.extend_from_slice(&chunk);
    }
    Ok((String::from_utf8_lossy(&body).into_owned(), cut))
}

async fn fetch_url(
    url: &str,
    offset: usize,
    max_chars: usize,
    public_only: bool,
) -> anyhow::Result<String> {
    let max_chars = max_chars.min(MAX_OUTPUT_CHARS);
    let client = crate::client::web_client(std::time::Duration::from_secs(30), public_only)?;
    let parsed = crate::client::checked_url(url, public_only)?;
    let response = client
        .get(parsed)
        .send()
        .await
        .map_err(|e| crate::client::request_error(&e))?;
    let content_type = response
        .headers()
        .get("content-type")
        .and_then(|v| v.to_str().ok())
        .unwrap_or("")
        .to_lowercase();

    let (body, body_cut) = capped_body(response).await?;

    let content = if content_type.contains("html") {
        html_to_text(&body)?
    } else if content_type.contains("json") {
        match serde_json::from_str::<Value>(&body) {
            Ok(v) => serde_json::to_string_pretty(&v).unwrap_or(body),
            Err(_) => body,
        }
    } else {
        body
    };

    // The model picks both the URL and the window, so the offsets are
    // model-influenced and land mid-character on any non-ASCII page: round
    // them down to a character boundary. Offsets are bytes of the text as
    // converted.
    let start = content.floor_char_boundary(offset.min(content.len()));
    let mut end = content.floor_char_boundary(start.saturating_add(max_chars).min(content.len()));
    // A part is never empty while there is text left, whatever `max_chars`.
    if end == start && start < content.len() {
        end = start + content[start..].chars().next().map_or(0, char::len_utf8);
    }
    let mut page = content[start..end].to_string();
    if end < content.len() {
        let of = if body_cut { "at least " } else { "" };
        page.push_str(&format!(
            "\n[part of a page of {of}{} bytes: {start}-{end} are shown; \
             call web_fetch(url={url:?}, offset={end}) for the next part]",
            content.len()
        ));
    }
    if body_cut {
        page.push_str(&format!(
            "\n[the page is larger than {MAX_BODY_BYTES} bytes: only its first {MAX_BODY_BYTES} \
             bytes were read, and this tool reads no more than that]"
        ));
    }
    Ok(page)
}

/// Convert HTML to plain text using html2text.
fn html_to_text(html: &str) -> anyhow::Result<String> {
    html2text::from_read(html.as_bytes(), 100).context("the page's HTML cannot be read as text")
}

impl ToolDisplay for WebFetchTool {
    fn display_name(&self) -> &str {
        "WebFetch"
    }
    fn icon(&self) -> &str {
        "🔗"
    }
    fn category(&self) -> &str {
        "web"
    }
    fn collapsed_summary(&self, args: &serde_json::Value) -> String {
        sven_tool_api::tool_summary::tool_smart_summary("web_fetch", args)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use sven_test_support::http::{Response, Server};

    /// A link's address is the page's to choose, and the text reaches a
    /// terminal: a control sequence in it must not (RUSTSEC-2026-0736).
    #[test]
    fn html_to_text_escapes_a_control_sequence_in_a_links_address() {
        let text =
            html_to_text("<a href=\"https://example.org/\u{1b}]0;x\u{7}\">a link</a>").unwrap();
        assert!(text.contains("example.org"), "{text:?}");
        assert!(!text.contains(['\u{1b}', '\u{7}']), "{text:?}");
    }

    #[test]
    fn html_to_text_strips_tags() {
        let html = "<html><body><h1>Hello</h1><p>World</p></body></html>";
        let text = html_to_text(html).unwrap();
        assert!(text.contains("Hello"));
        assert!(text.contains("World"));
        assert!(!text.contains("<h1>"));
    }

    #[test]
    fn schema_requires_url() {
        use sven_tool_api::tool::Tool;
        let t = WebFetchTool::default();
        let schema = t.parameters_schema();
        let required = schema["required"].as_array().unwrap();
        assert!(required.iter().any(|v| v.as_str() == Some("url")));
    }

    /// A failed fetch carries no provenance claim - there is nothing this
    /// tool can honestly say it fetched. Uses a malformed URL so the failure
    /// happens at request construction, before any real network I/O.
    #[tokio::test]
    async fn a_failed_fetch_attaches_no_provenance() {
        use sven_tool_api::tool::ToolCall;

        let t = WebFetchTool::default();
        let call = ToolCall {
            id: "call-1".into(),
            name: "web_fetch".into(),
            args: json!({"url": "not a url", "max_chars": 100}),
        };
        let out = t.execute(&call).await;
        assert!(out.is_error, "a malformed URL must fail: {}", out.content);
        assert!(out.provenance.is_none());
    }

    /// A page that never ends (or a body decompressing to gigabytes) is read
    /// only up to [`MAX_BODY_BYTES`]: the hosted runner holds many agents in
    /// one memory budget, and one page must not take it.
    #[tokio::test]
    async fn an_endless_page_is_read_only_up_to_the_cap() {
        // Far past the cap; the reader must stop and hang up first.
        let server = Server::reply(
            Response::endless(&[b'a'; 64 * 1024], 4 * MAX_BODY_BYTES)
                .header("content-type", "text/plain"),
        );
        let address = server.addr();
        let text = fetch_url(&format!("http://{address}/"), 0, usize::MAX, false)
            .await
            .unwrap();
        assert!(
            text.contains("larger than"),
            "{}",
            &text[text.len().saturating_sub(200)..]
        );
        assert!(text.len() <= MAX_OUTPUT_CHARS + 600, "{}", text.len());
    }

    /// A page longer than `max_chars` is given in parts: each says that it is
    /// a part, how much of the page it holds, and the exact call that gives
    /// the next one; the last says nothing.
    #[tokio::test]
    async fn a_long_page_is_read_part_by_part_with_the_call_that_gives_the_next() {
        let page: String = (0..300).map(|n| format!("row {n:04}\n")).collect(); // 2700 chars
        let server = Server::reply(
            Response::new(200)
                .header("content-type", "text/plain")
                .body(page.clone()),
        );
        let url = format!("http://{}/", server.addr());

        let first = fetch_url(&url, 0, 1000, false).await.unwrap();
        assert!(first.starts_with(&page[..1000]), "{first}");
        assert!(first.contains("part of a page of 2700 bytes"), "{first}");
        assert!(
            first.contains(&format!("web_fetch(url={url:?}, offset=1000)")),
            "{first}"
        );

        let last = fetch_url(&url, 2000, 1000, false).await.unwrap();
        assert_eq!(
            last,
            &page[2000..],
            "the last part is the rest, with no notice"
        );
    }

    /// Offsets are in bytes and parts never split a character: on a page of
    /// two-byte characters, parts of an odd size still walk the page to its
    /// end, and together they are the page.
    #[tokio::test]
    async fn parts_of_a_page_of_multi_byte_characters_together_are_the_page() {
        let page = "é".repeat(1500); // 3000 bytes
        let server = Server::reply(
            Response::new(200)
                .header("content-type", "text/plain")
                .body(page.clone()),
        );
        let url = format!("http://{}/", server.addr());
        let mut joined = String::new();
        let mut offset = 0;
        let mut parts = 0;
        loop {
            let got = fetch_url(&url, offset, 1001, false).await.unwrap();
            parts += 1;
            match got.split_once("\n[part of a page") {
                Some((text, notice)) => {
                    joined.push_str(text);
                    let next: usize = notice
                        .split_once("offset=")
                        .and_then(|(_, rest)| rest.split_once(')'))
                        .map(|(n, _)| n.parse().unwrap())
                        .expect("the next call");
                    assert_eq!(next, joined.len(), "the next part starts where this ended");
                    offset = next;
                }
                None => {
                    joined.push_str(&got);
                    break;
                }
            }
        }
        assert!(parts >= 3, "{parts}");
        assert_eq!(joined, page);
    }

    /// The model chooses `max_chars`; an absurd value is clamped.
    #[test]
    fn a_model_cannot_raise_the_output_past_the_ceiling() {
        assert_eq!(output_chars(Some(u64::MAX), 20_000), MAX_OUTPUT_CHARS);
        assert_eq!(output_chars(Some(500), 20_000), 500);
        assert_eq!(output_chars(None, 20_000), 20_000);
    }
}
