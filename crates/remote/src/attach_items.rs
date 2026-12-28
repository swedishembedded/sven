// Copyright (c) 2026 Martin Schröder <info@swedishembedded.com>
//
// SPDX-License-Identifier: Apache-2.0
//
// Swedish Embedded AB implements solutions for giving coding agents the
// context a person already has, for its clients. If your team needs
// expertise in agent runtimes connected to a service then you can procure
// our services by sending an email to info@swedishembedded.com.
//! What the person can attach to a message from the server sven is signed in
//! to, and the content of a chosen item (SL-SPEC-012 ATT-3, ATT-5): the same
//! two reads the server's own interface makes, at the address its discovery
//! document names (`attach_url`), with this computer's key.
//!
//! - `GET <attach_url>/choices?q=<text>`: `{choices: [{group, title, detail,
//!   reference, ...}], knowledgeAway}`;
//! - `GET <attach_url>/content?ref=<reference>`: the item's bytes, or a
//!   redirect to them. The key is never sent past the server's own origin:
//!   the redirect is followed without it.
//!
//! A server that names no `attach_url` offers nothing to attach.

use std::time::Duration;

use serde::Deserialize;
use tokio::sync::OnceCell;

use crate::client::{discover, http, same_origin};
use crate::login::RemoteLogin;

/// How long a search may take: a live search, so not long.
const CHOICES_TIMEOUT: Duration = Duration::from_secs(10);
/// How long reading one item may take.
const CONTENT_TIMEOUT: Duration = Duration::from_secs(60);
/// The most of an item read for a message.
pub const MAX_CONTENT_BYTES: usize = 16 * 1024 * 1024;
/// The most of a list of choices read.
const MAX_CHOICES_BYTES: usize = 1024 * 1024;

/// One thing that can be attached, as the server lists it.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
pub struct Choice {
    pub group: String,
    pub title: String,
    #[serde(default)]
    pub detail: String,
    pub reference: String,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Choices {
    choices: Vec<Choice>,
    #[serde(default)]
    knowledge_away: bool,
}

/// The server's attach reads, for the person sven is signed in as.
pub struct AttachClient {
    http: reqwest::Client,
    server: String,
    token: String,
    /// The server's `attach_url`, read once: none when it offers none.
    base: OnceCell<Option<String>>,
}

impl AttachClient {
    /// The client of `login`'s server.
    ///
    /// # Errors
    ///
    /// The HTTP client cannot be built.
    pub fn new(login: &RemoteLogin) -> anyhow::Result<Self> {
        Ok(Self {
            http: http()?,
            server: login.server.clone(),
            token: login.token.clone(),
            base: OnceCell::new(),
        })
    }

    /// The client of the signed-in server, or none without a sign-in.
    #[must_use]
    pub fn signed_in() -> Option<Self> {
        let login = crate::login::load().ok().flatten()?;
        Self::new(&login).ok()
    }

    async fn base(&self) -> Result<String, String> {
        let base = self
            .base
            .get_or_try_init(|| async {
                let found = discover(&self.server)
                    .await
                    .map_err(|e| format!("{} did not answer: {e:#}", self.server))?;
                // The key goes to the server's own origin and nowhere else.
                Ok::<_, String>(
                    found
                        .attach_url
                        .filter(|url| same_origin(&self.server, url)),
                )
            })
            .await?;
        base.clone()
            .ok_or_else(|| format!("{} offers nothing to attach", self.server))
    }

    /// What can be attached for `typed`, and whether part of the server did
    /// not answer.
    ///
    /// # Errors
    ///
    /// A sentence: the server offers nothing to attach, refused the key, or
    /// did not answer.
    pub async fn choices(&self, typed: &str) -> Result<(Vec<Choice>, bool), String> {
        let base = self.base().await?;
        let response = self
            .http
            .get(format!("{}/choices", base.trim_end_matches('/')))
            .query(&[("q", typed)])
            .bearer_auth(&self.token)
            .timeout(CHOICES_TIMEOUT)
            .send()
            .await
            .map_err(|e| format!("the server did not answer: {e}"))?;
        let status = response.status();
        let bytes = bounded(response, MAX_CHOICES_BYTES).await?;
        if !status.is_success() {
            return Err(refusal(status, &bytes));
        }
        let read: Choices = serde_json::from_slice(&bytes)
            .map_err(|e| format!("the server answered something else: {e}"))?;
        Ok((read.choices, read.knowledge_away))
    }

    /// The content of the item `reference`: its file name and bytes.
    ///
    /// # Errors
    ///
    /// A sentence: the item is not there or not the person's, is larger than
    /// [`MAX_CONTENT_BYTES`], or the server did not answer.
    pub async fn content(&self, reference: &str) -> Result<(String, Vec<u8>), String> {
        let base = self.base().await?;
        let response = self
            .http
            .get(format!("{}/content", base.trim_end_matches('/')))
            .query(&[("ref", reference)])
            .bearer_auth(&self.token)
            .timeout(CONTENT_TIMEOUT)
            .send()
            .await
            .map_err(|e| format!("{reference} could not be read: {e}"))?;
        let status = response.status();
        let name = file_name(&response, reference);
        let bytes = bounded(response, MAX_CONTENT_BYTES).await?;
        if !status.is_success() {
            return Err(format!("{reference}: {}", refusal(status, &bytes)));
        }
        Ok((name, bytes))
    }
}

/// The file name the answer gives (`content-disposition`), else one made
/// from the reference.
fn file_name(response: &reqwest::Response, reference: &str) -> String {
    let given = response
        .headers()
        .get(reqwest::header::CONTENT_DISPOSITION)
        .and_then(|v| v.to_str().ok())
        .and_then(|v| v.split("filename*=UTF-8''").nth(1))
        .map(|encoded| percent_decoded(encoded.split(';').next().unwrap_or(encoded)));
    let fallback = || format!("{}.md", reference.replace([':', '/'], "-"));
    // Only a plain name: never a path.
    given
        .filter(|name| {
            !name.is_empty() && !name.contains(['/', '\\']) && name != ".." && name != "."
        })
        .unwrap_or_else(fallback)
}

fn percent_decoded(text: &str) -> String {
    let bytes = text.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] == b'%' && i + 2 < bytes.len() {
            // From the bytes: a header may hold what is not a character boundary there.
            if let Some(byte) = std::str::from_utf8(&bytes[i + 1..i + 3])
                .ok()
                .and_then(|hex| u8::from_str_radix(hex, 16).ok())
            {
                out.push(byte);
                i += 3;
                continue;
            }
        }
        out.push(bytes[i]);
        i += 1;
    }
    String::from_utf8_lossy(&out).into_owned()
}

/// The body, at most `most` bytes; past it, a refusal.
async fn bounded(mut response: reqwest::Response, most: usize) -> Result<Vec<u8>, String> {
    let mut bytes = Vec::new();
    while let Some(chunk) = response
        .chunk()
        .await
        .map_err(|e| format!("the answer broke off: {e}"))?
    {
        if bytes.len() + chunk.len() > most {
            return Err(format!("the answer is larger than {} KiB", most / 1024));
        }
        bytes.extend_from_slice(&chunk);
    }
    Ok(bytes)
}

/// What a refusal says: the server's own `error`, or its status.
fn refusal(status: reqwest::StatusCode, body: &[u8]) -> String {
    #[derive(Deserialize)]
    struct Said {
        error: String,
    }
    match serde_json::from_slice::<Said>(body) {
        Ok(said) => said.error,
        Err(_) if status == reqwest::StatusCode::UNAUTHORIZED => {
            "the server refused this computer's key; sign in again with sven auth login".into()
        }
        Err(_) => format!("the server answered {status}"),
    }
}

#[cfg(test)]
mod tests {
    use std::sync::{Arc, Mutex};

    use tokio::io::{AsyncReadExt, AsyncWriteExt};
    use tokio::net::TcpListener;

    use super::AttachClient;

    /// A stand-in server on the loopback address: `answer` gets each request's
    /// head (method, target and headers, lower-cased header names) and gives
    /// the whole response. Every head is kept, in order.
    async fn serve(
        answer: impl Fn(&str, &str) -> String + Send + Sync + 'static,
    ) -> (String, Arc<Mutex<Vec<String>>>) {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let origin = format!("http://{}", listener.local_addr().unwrap());
        let heads = Arc::new(Mutex::new(Vec::new()));
        let kept = Arc::clone(&heads);
        let own = origin.clone();
        tokio::spawn(async move {
            loop {
                let Ok((mut socket, _)) = listener.accept().await else {
                    return;
                };
                let mut buffer = vec![0u8; 16 * 1024];
                let mut read = 0;
                while !String::from_utf8_lossy(&buffer[..read]).contains("\r\n\r\n") {
                    match socket.read(&mut buffer[read..]).await {
                        Ok(0) | Err(_) => break,
                        Ok(n) => read += n,
                    }
                }
                let head = String::from_utf8_lossy(&buffer[..read]).to_ascii_lowercase();
                kept.lock().unwrap().push(head.clone());
                let response = answer(&own, &head);
                let _ = socket.write_all(response.as_bytes()).await;
            }
        });
        (origin, heads)
    }

    fn reply(status: &str, headers: &str, body: &str) -> String {
        format!(
            "HTTP/1.1 {status}\r\n{headers}content-length: {}\r\nconnection: close\r\n\r\n{body}",
            body.len()
        )
    }

    fn discovery(origin: &str, attach: Option<&str>) -> String {
        let mut document = serde_json::json!({
            "protocol_version": sven_control::remote::REMOTE_PROTOCOL_VERSION,
            "authorize_url": format!("{origin}/connect"),
            "control_url": format!("{origin}/api/workspace"),
            "openai_base_url": format!("{origin}/v1"),
        });
        if let Some(attach) = attach {
            document["attach_url"] = serde_json::Value::String(attach.to_string());
        }
        reply(
            "200 OK",
            "content-type: application/json\r\n",
            &document.to_string(),
        )
    }

    fn client(origin: &str) -> AttachClient {
        AttachClient {
            http: crate::client::http().unwrap(),
            server: origin.to_string(),
            token: "k".into(),
            base: tokio::sync::OnceCell::new(),
        }
    }

    #[tokio::test]
    async fn lists_the_choices_and_reads_an_item_through_a_redirect_without_the_key() {
        let (storage, stored) =
            serve(|_, _| reply("200 OK", "content-type: text/plain\r\n", "red to the motor")).await;
        let (origin, heads) = serve(move |own, head| {
            if head.starts_with("get /.well-known/") {
                discovery(own, Some(&format!("{own}/api/chat/attach")))
            } else if head.starts_with("get /api/chat/attach/choices?q=pump ") {
                reply(
                    "200 OK",
                    "content-type: application/json\r\n",
                    r#"{"choices":[{"kind":"knowledge","group":"Your knowledge","title":"Pump spec","detail":"Document","reference":"entity:e1","name":"Pump spec","aside":null,"typeLabel":"Document","category":"knowledge","mediaType":null}],"knowledgeAway":true}"#,
                )
            } else if head.starts_with("get /api/chat/attach/content?ref=version%3af1 ") {
                reply("302 Found", &format!("location: {storage}/bucket/f1\r\n"), "")
            } else if head.starts_with("get /api/chat/attach/content?ref=conversation%3ac1 ") {
                reply("200 OK", "content-type: text/markdown\r\ncontent-disposition: attachment; filename*=UTF-8''Pump%20firmware.md\r\n", "# Pump firmware")
            } else {
                reply("404 Not Found", "content-type: application/json\r\n", r#"{"error":"that item is not there, or not yours to read","code":"not_found"}"#)
            }
        })
        .await;
        let attach = client(&origin);
        let (choices, away) = attach.choices("pump").await.unwrap();
        assert_eq!(choices.len(), 1);
        assert_eq!(
            (
                choices[0].group.as_str(),
                choices[0].reference.as_str(),
                away
            ),
            ("Your knowledge", "entity:e1", true)
        );
        assert_eq!(
            attach.content("conversation:c1").await.unwrap(),
            ("Pump firmware.md".to_string(), b"# Pump firmware".to_vec())
        );
        let (_, bytes) = attach.content("version:f1").await.unwrap();
        assert_eq!(bytes, b"red to the motor");
        assert!(
            heads
                .lock()
                .unwrap()
                .iter()
                .filter(|h| h.contains("/api/chat/attach/"))
                .all(|h| h.contains("authorization: bearer k\r\n")),
            "the server gets the key"
        );
        assert!(
            !stored.lock().unwrap()[0].contains("authorization"),
            "the key never leaves the server's origin"
        );
        let refused = attach.content("entity:gone").await.unwrap_err();
        assert!(refused.contains("not yours to read"), "{refused}");
    }

    #[tokio::test]
    async fn offers_nothing_where_the_server_names_no_attach_address_or_one_elsewhere() {
        let (none, _) = serve(|own, _| discovery(own, None)).await;
        assert!(client(&none)
            .choices("x")
            .await
            .unwrap_err()
            .contains("offers nothing to attach"));
        let (elsewhere, heads) =
            serve(|own, _| discovery(own, Some("https://other.example/api/chat/attach"))).await;
        assert!(client(&elsewhere)
            .choices("x")
            .await
            .unwrap_err()
            .contains("offers nothing to attach"));
        assert_eq!(
            heads.lock().unwrap().len(),
            1,
            "nothing is sent to another origin"
        );
    }
}
