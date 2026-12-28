// Copyright (c) 2026 Martin Schröder <info@swedishembedded.com>
//
// SPDX-License-Identifier: Apache-2.0
//
// Swedish Embedded AB implements solutions for agents that run image, speech,
// vision and other models as their user for its clients. If your team needs
// expertise in multimodal model APIs then you can procure our services by
// sending an email to info@swedishembedded.com.
//! Running any model once through a service's invocation API: list what it
//! serves (`GET {base}/models`), run one (`POST {base}/invocations`), read a
//! file it made (`GET {base}/files/{id}/content`).
//!
//! What a model makes stays with the service and comes back as a handle
//! (`mcp-file://files/<id>`); bytes are fetched only when asked for. A request
//! may name the conversation it belongs to (`X-Sven-Session`), so the files
//! are that conversation's, and carries an idempotency key, so a repeat after
//! a restart answers the same files and is charged once.
//!
//! Every answer is checked: a handle is one this client can name again, a
//! name is a plain file name, sizes and texts are bounded.

use std::time::Duration;

use anyhow::{anyhow, bail, Context};
use serde_json::{json, Value};

/// How long a listing may take.
const LIST_TIMEOUT: Duration = Duration::from_secs(30);
/// How long one invocation may take (an image at a high resolution can take
/// minutes).
const INVOKE_TIMEOUT: Duration = Duration::from_secs(10 * 60);
/// How long a download may take.
const DOWNLOAD_TIMEOUT: Duration = Duration::from_secs(5 * 60);
/// The most text an answer's `text` carries into a tool result.
const MAX_TEXT_CHARS: usize = 200_000;
/// The most models a listing is read for.
const MAX_MODELS: usize = 5_000;

pub use crate::config::SESSION_HEADER;
/// The scheme of a handle the service keeps.
pub const HANDLE_PREFIX: &str = "mcp-file://files/";

/// One model a service lists, with what it reads and makes.
#[derive(Debug, Clone, PartialEq)]
pub struct ListedModel {
    pub id: String,
    pub name: Option<String>,
    pub description: Option<String>,
    /// What it reads (`text`, `image`, `audio`, `file`, `video`).
    pub input: Vec<String>,
    /// What it makes (`text`, `image`, `speech`, `audio`, `video`,
    /// `transcription`, `embeddings`).
    pub output: Vec<String>,
    /// Its price lines as listed (`prompt`, `completion`, `image`, ...).
    pub pricing: Vec<(String, String)>,
    /// The voices of a speech model.
    pub voices: Vec<String>,
    /// Its parameters as listed: a list of names (chat) or descriptors by
    /// name (an image model's enums and ranges).
    pub parameters: Value,
    /// Only a version that may keep data serves it, and the person has not
    /// allowed sharing data with it (`needs_data_sharing`): a call is
    /// refused until they do.
    pub needs_data_sharing: bool,
    /// What its licence says of commercial use, as its provider states it
    /// (`commercial_use`): allowed, not allowed, or None when not stated.
    pub commercial_use: Option<bool>,
}

impl ListedModel {
    /// The operations an invocation of this model can name, from what it
    /// reads and makes: `chat` for text out, `image`, `speech`, `audio`
    /// (music and sound from chat), `video`, `transcribe`.
    #[must_use]
    pub fn operations(&self) -> Vec<&'static str> {
        let makes = |kind: &str| self.output.iter().any(|o| o == kind);
        let mut ops = Vec::new();
        if makes("image") {
            ops.push("image");
        }
        if makes("speech") {
            ops.push("speech");
        }
        if makes("transcription") {
            ops.push("transcribe");
        }
        if makes("video") {
            ops.push("video");
        }
        if makes("audio") {
            ops.push("audio");
        }
        if makes("text") && !makes("image") && !makes("audio") {
            ops.push("chat");
        }
        ops
    }
}

/// One file a model made, by handle.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MadeFile {
    pub uri: String,
    pub name: String,
    pub mime_type: String,
    pub size: u64,
    /// An image's width and height in pixels, when the service says them.
    pub dimensions: Option<(u64, u64)>,
}

/// What one invocation answered.
#[derive(Debug, Clone, PartialEq)]
pub struct Invoked {
    pub id: String,
    pub text: Option<String>,
    pub outputs: Vec<MadeFile>,
    /// What it was charged, in micro-USD, when the service says.
    pub cost_micro_usd: Option<u64>,
    /// A chat's: why the model stopped; `length` is a cut-off at its output
    /// limit.
    pub finish_reason: Option<String>,
    /// What the service says the caller should know about the answer.
    pub warnings: Vec<String>,
}

/// A service's invocation API at its OpenAI-style base URL (ending in `/v1`).
#[derive(Debug, Clone)]
pub struct InvocationClient {
    base_url: String,
    api_key: String,
    session: Option<String>,
}

fn strings(value: &Value) -> Vec<String> {
    value
        .as_array()
        .map(|a| {
            a.iter()
                .filter_map(|v| v.as_str())
                .map(|s| s.chars().take(200).collect())
                .collect()
        })
        .unwrap_or_default()
}

fn text(value: &Value, max: usize) -> Option<String> {
    value.as_str().map(|s| s.chars().take(max).collect())
}

/// One entry of a `/models` listing, or none when it has no usable id.
fn listed(entry: &Value) -> Option<ListedModel> {
    let id = entry["id"].as_str()?;
    if id.is_empty() || id.len() > 200 || id.chars().any(char::is_control) {
        return None;
    }
    let pricing = entry["pricing"]
        .as_object()
        .map(|p| {
            p.iter()
                .filter_map(|(k, v)| {
                    let shown = match v {
                        Value::String(s) => s.clone(),
                        Value::Number(n) => n.to_string(),
                        _ => return None,
                    };
                    Some((
                        k.chars().take(40).collect(),
                        shown.chars().take(40).collect(),
                    ))
                })
                .take(32)
                .collect()
        })
        .unwrap_or_default();
    Some(ListedModel {
        id: id.to_owned(),
        name: text(&entry["name"], 200),
        description: text(&entry["description"], 1_000),
        input: strings(&entry["architecture"]["input_modalities"]),
        output: strings(&entry["architecture"]["output_modalities"]),
        pricing,
        voices: strings(&entry["supported_voices"])
            .into_iter()
            .take(500)
            .collect(),
        // An image model's descriptors (enums, ranges) when the service
        // gives them; the parameter names otherwise.
        parameters: if entry["image_parameters"].is_object() {
            image_parameters(&entry["image_parameters"])
        } else {
            entry["supported_parameters"].clone()
        },
        needs_data_sharing: entry["needs_data_sharing"].as_bool() == Some(true),
        commercial_use: commercial_use(&entry["commercial_use"]),
    })
}

/// The sven service's `image_parameters` (`{parameters, max_references,
/// provider_options?, streaming?}`) as the flat descriptors by name a
/// provider of one's own lists: its parameters, its provider options (given
/// in `params` too), and its reference limit as the `input_references` range
/// where only `max_references` states it. How it streams is not a parameter.
/// A parameter every run must give (`required`) says so; `prompt` is listed
/// where it is not a plain prompt (one the model does not read, or something
/// named), and what each image it needs is for (`references`) beside their
/// range.
fn image_parameters(listed: &Value) -> Value {
    let mut flat = listed["parameters"]
        .as_object()
        .cloned()
        .unwrap_or_default();
    for name in strings(&listed["required"]) {
        if let Some(spec) = flat.get_mut(&name).and_then(Value::as_object_mut) {
            spec.insert("required".into(), Value::Bool(true));
        }
    }
    if listed["prompt"]["used"].as_bool() == Some(false) {
        flat.insert(
            "prompt".into(),
            json!({ "type": "unused", "description": "this model reads no prompt: what it does is fixed, and only its inputs and parameters change it" }),
        );
    } else if let Some(means) = text(&listed["prompt"]["means"], 200) {
        flat.insert(
            "prompt".into(),
            json!({ "type": "text", "description": means }),
        );
    }
    if let Some(options) = listed.get("provider_options").filter(|o| o.is_object()) {
        flat.insert("provider_options".into(), options.clone());
    }
    if let Some(max) = listed["max_references"].as_u64().filter(|max| *max > 0) {
        flat.entry("input_references")
            .or_insert_with(|| json!({ "type": "range", "min": 0, "max": max }));
    }
    let order = strings(&listed["references"]);
    if let Some(range) = flat
        .get_mut("input_references")
        .and_then(Value::as_object_mut)
        .filter(|_| !order.is_empty())
    {
        range.insert("order".into(), json!(order));
    }
    Value::Object(flat)
}

/// What a listing's `commercial_use` says: `allowed`, `not_allowed`, or
/// nothing (not stated, or a value this version does not know).
pub fn commercial_use(value: &Value) -> Option<bool> {
    match value.as_str() {
        Some("allowed") => Some(true),
        Some("not_allowed") => Some(false),
        _ => None,
    }
}

/// The code a refusal names when the model may keep data and the person has
/// not allowed sharing data with it: asking them, and trying again, helps.
pub const DATA_SHARING_NOT_ALLOWED: &str = "data_sharing_not_allowed";

/// A service's refusal as an error: what was being done, the status, the
/// service's own code when it gives one (`error.code`, a stable name a caller
/// can act on, such as [`DATA_SHARING_NOT_ALLOWED`]) and its message.
pub(crate) fn refused(what: &str, status: u16, json: Option<&Value>, body: &str) -> anyhow::Error {
    let message = json
        .and_then(|j| {
            j["error"]["message"]
                .as_str()
                .or_else(|| j["error"].as_str())
        })
        .map_or_else(|| body.chars().take(200).collect::<String>(), str::to_owned);
    let message = crate::server_text::printable(&message);
    let code = json.and_then(|j| j["error"]["code"].as_str()).filter(|c| {
        !c.is_empty() && c.len() <= 64 && c.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'_')
    });
    match code {
        Some(code) => anyhow!("{what}: HTTP {status} {code}: {message}"),
        None => anyhow!("{what}: HTTP {status}: {message}"),
    }
}

/// A handle the service answered, if it is one this client can use again.
fn handle(value: &Value) -> anyhow::Result<MadeFile> {
    let uri = value["uri"]
        .as_str()
        .ok_or_else(|| anyhow!("an output has no uri"))?;
    let id = uri.strip_prefix(HANDLE_PREFIX).ok_or_else(|| {
        anyhow!(
            "an output is not a file of the service: {}",
            uri.chars().take(60).collect::<String>()
        )
    })?;
    if id.is_empty() || id.len() > 64 || !id.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'-')
    {
        bail!("an output names a file whose id cannot be used");
    }
    let name = value["name"].as_str().unwrap_or("output");
    let name: String = name
        .chars()
        .map(|c| {
            if c.is_ascii_alphanumeric() || matches!(c, '.' | '-' | '_') {
                c
            } else {
                '_'
            }
        })
        .take(100)
        .collect();
    let mime_type = value["mimeType"]
        .as_str()
        .unwrap_or("application/octet-stream");
    if mime_type.len() > 100 || !mime_type.contains('/') {
        bail!("an output has no usable type");
    }
    Ok(MadeFile {
        uri: uri.to_owned(),
        name: if name.trim_matches('.').is_empty() {
            "output".into()
        } else {
            name
        },
        mime_type: mime_type.to_owned(),
        size: value["size"].as_u64().unwrap_or(0),
        dimensions: value["width"].as_u64().zip(value["height"].as_u64()),
    })
}

/// The HTTP client every driver uses, for a caller that speaks a provider's
/// media APIs itself (`sven_tools_media`'s direct runs).
#[must_use]
pub fn http_client() -> reqwest::Client {
    crate::build_http_client()
}

impl InvocationClient {
    /// `session` names the conversation outputs belong to; none makes them
    /// the key's own, kept for a while to be fetched.
    #[must_use]
    pub fn new(base_url: &str, api_key: &str, session: Option<String>) -> Self {
        Self {
            base_url: base_url.trim_end_matches('/').to_owned(),
            api_key: api_key.to_owned(),
            session,
        }
    }

    /// Whether outputs belong to a conversation of the service.
    #[must_use]
    pub fn in_conversation(&self) -> bool {
        self.session.is_some()
    }

    fn get(&self, url: String) -> reqwest::RequestBuilder {
        let request = crate::build_http_client()
            .get(url)
            .bearer_auth(&self.api_key);
        match &self.session {
            Some(session) => request.header(SESSION_HEADER, session),
            None => request,
        }
    }

    async fn read(response: reqwest::Response, what: &str) -> anyhow::Result<Value> {
        let status = response.status();
        let body = response
            .text()
            .await
            .with_context(|| format!("{what}: reading the answer"))?;
        let json: Option<Value> = serde_json::from_str(&body).ok();
        if !status.is_success() {
            return Err(crate::invoke::refused(
                what,
                status.as_u16(),
                json.as_ref(),
                &body,
            ));
        }
        json.ok_or_else(|| anyhow!("{what}: the answer is not JSON"))
    }

    /// The models the service lists.
    ///
    /// # Errors
    /// The service cannot be reached or refuses.
    pub async fn models(&self) -> anyhow::Result<Vec<ListedModel>> {
        let response = self
            .get(format!("{}/models?output_modalities=all", self.base_url))
            .timeout(LIST_TIMEOUT)
            .send()
            .await
            .context("listing the models")?;
        let answer = Self::read(response, "listing the models").await?;
        Ok(answer["data"]
            .as_array()
            .map(|data| data.iter().take(MAX_MODELS).filter_map(listed).collect())
            .unwrap_or_default())
    }

    /// Records the person's answer to a request for `model`, which may keep
    /// data: for the next call only, or (`always`) from now on. Only a key
    /// the person issued may: the person's own sign-in.
    ///
    /// # Errors
    /// The service cannot be reached, or refuses (its organisation forbids
    /// sharing data, or the key is not the person's own).
    pub async fn allow_data_sharing(&self, model: &str, always: bool) -> anyhow::Result<()> {
        let response = crate::build_http_client()
            .post(format!("{}/data-sharing", self.base_url))
            .bearer_auth(&self.api_key)
            .timeout(LIST_TIMEOUT)
            .json(&serde_json::json!({ "model": model, "allow": if always { "always" } else { "once" } }))
            .send()
            .await
            .context("allowing the model")?;
        Self::read(response, "allowing the model").await.map(drop)
    }

    /// Run one invocation (`request` is the invocation's JSON body) under
    /// `idempotency_key`.
    ///
    /// # Errors
    /// The service cannot be reached, refuses (its message is kept), or
    /// answers outputs that are not files of its own.
    pub async fn invoke(&self, request: &Value, idempotency_key: &str) -> anyhow::Result<Invoked> {
        let mut post = crate::build_http_client()
            .post(format!("{}/invocations", self.base_url))
            .bearer_auth(&self.api_key)
            .header("idempotency-key", idempotency_key)
            .timeout(INVOKE_TIMEOUT)
            .json(request);
        if let Some(session) = &self.session {
            post = post.header(SESSION_HEADER, session);
        }
        let response = post.send().await.context("running the model")?;
        let answer = Self::read(response, "running the model").await?;
        invoked(&answer)
    }

    /// The bytes of file `uri` and its type, at most `max_bytes` of them.
    ///
    /// # Errors
    /// Not a handle of the service, unreachable, refused, or larger than
    /// `max_bytes`.
    pub async fn download(&self, uri: &str, max_bytes: u64) -> anyhow::Result<(Vec<u8>, String)> {
        let file =
            handle(&serde_json::json!({ "uri": uri, "mimeType": "application/octet-stream" }))?;
        let id = &file.uri[HANDLE_PREFIX.len()..];
        let mut response = self
            .get(format!("{}/files/{id}/content", self.base_url))
            .timeout(DOWNLOAD_TIMEOUT)
            .send()
            .await
            .context("fetching the file")?;
        if !response.status().is_success() {
            // A refusal is read for its message; it never answers bytes.
            Self::read(response, "fetching the file").await?;
            bail!("fetching the file: the service refused");
        }
        let mime = response
            .headers()
            .get(reqwest::header::CONTENT_TYPE)
            .and_then(|v| v.to_str().ok())
            .map_or_else(
                || "application/octet-stream".to_owned(),
                |v| v.split(';').next().unwrap_or(v).trim().to_owned(),
            );
        let mut bytes = Vec::new();
        while let Some(chunk) = response.chunk().await.context("fetching the file")? {
            if (bytes.len() + chunk.len()) as u64 > max_bytes {
                bail!("the file is larger than {max_bytes} bytes");
            }
            bytes.extend_from_slice(&chunk);
        }
        Ok((bytes, mime))
    }
}

/// An invocation's answer as read: its text, its files (only the service's
/// own), what it was charged, how it ended, and what to know about it. A
/// chat asked for JSON that the service found not to be that JSON says so as
/// a warning: only a `valid` check is taken as the JSON asked for.
fn invoked(answer: &Value) -> anyhow::Result<Invoked> {
    let outputs = answer["outputs"]
        .as_array()
        .map(|o| {
            o.iter()
                .take(64)
                .map(handle)
                .collect::<anyhow::Result<Vec<_>>>()
        })
        .transpose()?
        .unwrap_or_default();
    Ok(Invoked {
        id: text(&answer["id"], 100).unwrap_or_default(),
        text: text(&answer["text"], MAX_TEXT_CHARS),
        outputs,
        cost_micro_usd: answer["usage"]["cost_micro_usd"]
            .as_str()
            .and_then(|c| c.parse().ok()),
        finish_reason: text(&answer["finish_reason"], 40),
        warnings: answer["warnings"]
            .as_array()
            .map(|w| {
                w.iter()
                    .take(8)
                    .filter_map(|w| text(w, 300))
                    .collect::<Vec<_>>()
            })
            .unwrap_or_default()
            .into_iter()
            .chain(structured_warning(&answer["structured"]))
            .collect(),
    })
}

/// What a JSON answer's check says the caller must know, when it is not
/// `valid`.
fn structured_warning(check: &Value) -> Option<String> {
    let error = text(&check["error"], 500).unwrap_or_default();
    match check["status"].as_str()? {
        "valid" => None,
        "invalid" => Some(format!("the answer is not the JSON asked for ({error})")),
        _ => Some(format!(
            "the answer's JSON could not be checked against the schema ({error})"
        )),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn a_listing_says_what_each_model_reads_makes_and_can_be_run_as() {
        let image = listed(&json!({
            "id": "google/gemini-nano-banana-2.1",
            "architecture": { "input_modalities": ["image", "text"], "output_modalities": ["image", "text"] },
            "pricing": { "prompt": "0.0000015", "image": 0.04 },
            "supported_parameters": { "resolution": { "type": "enum", "values": ["1K", "2K"] } }
        }))
        .unwrap();
        assert_eq!(image.operations(), ["image"]);
        assert_eq!(
            image.pricing,
            vec![
                ("image".into(), "0.04".into()),
                ("prompt".into(), "0.0000015".into())
            ]
        );
        let speech = listed(&json!({
            "id": "openai/tts", "architecture": { "output_modalities": ["speech"] }, "supported_voices": ["alloy"]
        }))
        .unwrap();
        assert_eq!(
            (speech.operations(), speech.voices),
            (vec!["speech"], vec!["alloy".to_owned()])
        );
        let vision = listed(&json!({ "id": "v", "architecture": { "input_modalities": ["text", "image"], "output_modalities": ["text"] } })).unwrap();
        assert_eq!(vision.operations(), ["chat"]);
        assert!(listed(&json!({ "id": "" })).is_none());
        // The sven service lists an image model's descriptors under
        // `image_parameters`: read as flat as a provider of one's own lists
        // them, its provider options among them, nothing of how it streams.
        let served = listed(&json!({ "id": "i", "supported_parameters": ["n"], "image_parameters": {
            "parameters": { "aspect_ratio": { "type": "enum", "values": ["1:1"] }, "input_references": { "type": "range", "min": 1, "max": 64 } },
            "max_references": 64, "provider_options": { "google-vertex": {} }, "streaming": true
        } }))
        .unwrap();
        assert_eq!(
            served.parameters,
            json!({
                "aspect_ratio": { "type": "enum", "values": ["1:1"] },
                "input_references": { "type": "range", "min": 1, "max": 64 },
                "provider_options": { "google-vertex": {} }
            })
        );
        // What every run must give is marked, and a prompt nobody reads is said to be unused.
        let fixed = listed(&json!({ "id": "i", "image_parameters": {
            "parameters": { "color": { "type": "enum", "values": ["vivid"] } },
            "max_references": 2, "required": ["color"], "prompt": { "used": false }, "references": ["image_url", "mask_url"]
        } }))
        .unwrap();
        assert_eq!(
            fixed.parameters["input_references"]["order"],
            json!(["image_url", "mask_url"])
        );
        assert_eq!(fixed.parameters["color"]["required"], true);
        assert_eq!(fixed.parameters["prompt"]["type"], "unused");
        // A limit stated only as `max_references` is a range of references all the same.
        let bare = listed(
            &json!({ "id": "i", "image_parameters": { "parameters": {}, "max_references": 3 } }),
        )
        .unwrap();
        assert_eq!(
            bare.parameters,
            json!({ "input_references": { "type": "range", "min": 0, "max": 3 } })
        );
    }

    #[test]
    fn a_json_answer_the_service_found_wrong_is_said_to_be_so() {
        let answer = |structured: Value| {
            invoked(&json!({ "id": "inv_1", "text": "{}", "outputs": [], "warnings": [], "structured": structured })).unwrap()
        };
        assert!(answer(json!({ "status": "valid" })).warnings.is_empty());
        assert_eq!(
            answer(json!({ "status": "invalid", "error": "total: expected number" })).warnings,
            ["the answer is not the JSON asked for (total: expected number)"]
        );
        assert!(
            answer(json!({ "status": "unchecked", "error": "remote $ref" })).warnings[0]
                .contains("could not be checked")
        );
        assert!(answer(Value::Null).warnings.is_empty());
    }

    #[test]
    fn only_files_of_the_service_come_back_as_handles() {
        let made = handle(&json!({ "uri": "mcp-file://files/7b1d6c1e-2f0a", "name": "../image 1.png", "mimeType": "image/png", "size": 9 })).unwrap();
        assert_eq!((made.name.as_str(), made.size), (".._image_1.png", 9));
        assert!(
            handle(&json!({ "uri": "https://elsewhere/x.png", "mimeType": "image/png" })).is_err()
        );
        assert!(
            handle(&json!({ "uri": "mcp-file://files/../../etc", "mimeType": "image/png" }))
                .is_err()
        );
    }
}
