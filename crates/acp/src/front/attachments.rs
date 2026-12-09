// Copyright (c) 2026 Martin Schröder <info@swedishembedded.com>
//
// SPDX-License-Identifier: Apache-2.0
//! What a prompt sent to the host front carries besides its words: pictures
//! the person pasted and files they attached from their editor. Each goes to
//! the conversation as an attachment (uploaded to its server, as `sven rc
//! attach` sends a picture), so every place the conversation is open shows
//! it and the turn's model reads it; what is text stays in the message.

use std::path::{Path, PathBuf};

use agent_client_protocol::{ContentBlock, EmbeddedResourceResource};
use base64::Engine as _;
use sven_remote::client::UploadSource;
use sven_remote::RemoteClient;
use uuid::Uuid;

/// The largest picture a prompt may carry.
const MAX_IMAGE_BYTES: usize = 20 * 1024 * 1024;

/// A prompt split into the message's text and what is attached to it.
#[derive(Debug, Default, PartialEq, Eq)]
pub(crate) struct Prompt {
    pub(crate) text: String,
    pub(crate) images: Vec<(String, Vec<u8>)>,
    pub(crate) files: Vec<PathBuf>,
}

/// Splits `blocks`: text blocks and the text of embedded resources make the
/// message, pictures and local files (`file://` links) are attached, and a
/// link to anything else is named in the message.
pub(crate) fn split(blocks: &[ContentBlock]) -> anyhow::Result<Prompt> {
    let mut prompt = Prompt::default();
    let mut parts = Vec::new();
    for block in blocks {
        match block {
            ContentBlock::Text(t) => parts.push(t.text.clone()),
            ContentBlock::Resource(resource) => {
                if let EmbeddedResourceResource::TextResourceContents(text) = &resource.resource {
                    parts.push(format!(
                        "<file uri=\"{}\">\n{}\n</file>",
                        text.uri, text.text
                    ));
                }
            }
            ContentBlock::ResourceLink(link) => match local_file(&link.uri) {
                Some(path) => prompt.files.push(path),
                None => parts.push(format!("@{}", link.uri)),
            },
            ContentBlock::Image(image) => {
                let bytes = base64::engine::general_purpose::STANDARD
                    .decode(image.data.as_bytes())
                    .map_err(|e| anyhow::anyhow!("a picture is not base64: {e}"))?;
                anyhow::ensure!(
                    bytes.len() <= MAX_IMAGE_BYTES,
                    "a picture is larger than {} MiB",
                    MAX_IMAGE_BYTES / 1024 / 1024
                );
                prompt.images.push((image.mime_type.clone(), bytes));
            }
            _ => {}
        }
    }
    prompt.text = parts.join("\n\n");
    Ok(prompt)
}

/// The local path a `file://` link names.
fn local_file(uri: &str) -> Option<PathBuf> {
    let path = uri.strip_prefix("file://")?;
    let decoded = percent_decode(path);
    let path = PathBuf::from(decoded);
    path.is_absolute().then_some(path)
}

fn percent_decode(text: &str) -> String {
    let bytes = text.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] == b'%' && i + 2 < bytes.len() {
            if let Ok(byte) = u8::from_str_radix(&text[i + 1..i + 3], 16) {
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

fn extension_of(mime: &str) -> &'static str {
    match mime {
        "image/png" => "png",
        "image/jpeg" => "jpg",
        "image/gif" => "gif",
        "image/webp" => "webp",
        _ => "bin",
    }
}

/// Uploads `prompt`'s pictures and files to conversation `session`; their
/// ids at the server, in order.
pub(crate) async fn upload(
    client: &RemoteClient,
    session: Uuid,
    prompt: &Prompt,
) -> anyhow::Result<Vec<String>> {
    let mut ids = Vec::new();
    for path in &prompt.files {
        let mime = sven_tool_api::files::media_type_of(path);
        ids.push(
            client
                .upload_to_conversation(session, UploadSource::open(path, mime)?)
                .await?,
        );
    }
    if prompt.images.is_empty() {
        return Ok(ids);
    }
    let dir = sven_roots::cache_dir()
        .ok_or_else(|| anyhow::anyhow!("no cache directory for pasted pictures"))?
        .join("sven")
        .join("pasted");
    std::fs::create_dir_all(&dir)?;
    for (index, (mime, bytes)) in prompt.images.iter().enumerate() {
        let path = dir.join(format!(
            "pasted-{}-{}.{}",
            Uuid::new_v4(),
            index + 1,
            extension_of(mime)
        ));
        write_private(&path, bytes)?;
        let result = async {
            let source = UploadSource::open(&path, mime)?;
            client.upload_to_conversation(session, source).await
        }
        .await;
        let _ = std::fs::remove_file(&path);
        ids.push(result?);
    }
    Ok(ids)
}

fn write_private(path: &Path, bytes: &[u8]) -> std::io::Result<()> {
    use std::io::Write as _;
    let mut options = std::fs::OpenOptions::new();
    options.write(true).create_new(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt as _;
        options.mode(0o600);
    }
    options.open(path)?.write_all(bytes)
}

#[cfg(test)]
mod tests {
    use super::*;
    use agent_client_protocol::{ImageContent, ResourceLink};

    #[test]
    fn words_stay_in_the_message_and_pictures_and_files_are_attached() {
        let png = base64::engine::general_purpose::STANDARD.encode(b"PNG");
        let prompt = split(&[
            ContentBlock::from("look at this"),
            ContentBlock::Image(ImageContent::new(png, "image/png")),
            ContentBlock::ResourceLink(ResourceLink::new(
                "main.rs",
                "file:///work/src/main%20x.rs",
            )),
            ContentBlock::ResourceLink(ResourceLink::new("docs", "https://example.com/docs")),
        ])
        .unwrap();
        assert_eq!(prompt.text, "look at this\n\n@https://example.com/docs");
        assert_eq!(
            prompt.images,
            vec![("image/png".to_string(), b"PNG".to_vec())]
        );
        assert_eq!(prompt.files, vec![PathBuf::from("/work/src/main x.rs")]);
    }

    #[test]
    fn a_picture_that_is_not_base64_is_refused() {
        let broken = ContentBlock::Image(ImageContent::new("not base64!", "image/png"));
        assert!(split(&[broken]).is_err());
    }
}
