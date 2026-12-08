// Copyright (c) 2026 Martin Schröder <info@swedishembedded.com>
//
// SPDX-License-Identifier: Apache-2.0
//
// Swedish Embedded AB implements solutions for multimodal agent pipelines for
// its clients. If your team needs expertise in carrying images and audio
// between agents and models then you can procure our services by sending an
// email to info@swedishembedded.com.
//! The one reading of a `data:` URL (RFC 2397), the form images and audio
//! travel in between tools, sessions and model providers.
//!
//! [`DataUrl::parse`] splits a URL into what precedes the payload and the
//! payload, as written; [`DataUrl::decode`] reads the payload as base64.
//! What a reader then accepts - a media type it knows, the `;base64` marker -
//! is its own policy, decided where it reads.

use base64::{engine::general_purpose::STANDARD, Engine as _};

/// A `data:` URL split into its parts, borrowed from the URL.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct DataUrl<'a> {
    /// What precedes the payload, without the `;base64` marker: the media
    /// type and any parameters, as written (`image/png;name=a`).
    pub media_type: &'a str,
    /// Whether the URL says its payload is base64 (`;base64` ends the media
    /// type). Without it the payload is, by the format, URL-encoded text.
    pub base64: bool,
    /// Everything after the first comma, as written.
    pub payload: &'a str,
}

/// Why a URL could not be read as a data URL, or its payload as base64.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum DataUrlError {
    /// It does not start with `data:`.
    NotDataUrl,
    /// It starts with `data:` but has no comma before a payload.
    Malformed,
    /// The payload is not base64; the decoder's own description.
    Base64(String),
}

impl std::fmt::Display for DataUrlError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::NotDataUrl => f.write_str("not a data URL"),
            Self::Malformed => f.write_str("malformed data URL"),
            Self::Base64(reason) => f.write_str(reason),
        }
    }
}

impl std::error::Error for DataUrlError {}

impl<'a> DataUrl<'a> {
    /// Splits `url` into its parts.
    ///
    /// # Errors
    ///
    /// [`DataUrlError::NotDataUrl`] or [`DataUrlError::Malformed`].
    pub fn parse(url: &'a str) -> Result<Self, DataUrlError> {
        let rest = url.strip_prefix("data:").ok_or(DataUrlError::NotDataUrl)?;
        let (meta, payload) = rest.split_once(',').ok_or(DataUrlError::Malformed)?;
        let (media_type, base64) = match meta.strip_suffix(";base64") {
            Some(media_type) => (media_type, true),
            None => (meta, false),
        };
        Ok(Self {
            media_type,
            base64,
            payload,
        })
    }

    /// The payload's bytes, read as base64 whether or not the URL carries
    /// the marker; whitespace around it is ignored.
    ///
    /// # Errors
    ///
    /// [`DataUrlError::Base64`] when the payload is not base64.
    pub fn decode(&self) -> Result<Vec<u8>, DataUrlError> {
        STANDARD
            .decode(self.payload.trim_ascii())
            .map_err(|e| DataUrlError::Base64(e.to_string()))
    }
}

/// The forms a data URL arrives in, for the tests of every reader
/// (`testing` feature; not part of any shipped build).
#[cfg(any(test, feature = "testing"))]
pub mod testing {
    /// `(name, url)` for each form of a `mime` URL whose payload is `b64`:
    /// with and without the `;base64` marker, padded, with a parameter,
    /// remote, without a payload and with a payload that is not base64.
    #[must_use]
    pub fn forms(mime: &str, b64: &str) -> [(&'static str, String); 7] {
        [
            ("marked", format!("data:{mime};base64,{b64}")),
            ("unmarked", format!("data:{mime},{b64}")),
            ("padded", format!("data:{mime};base64, {b64}\n")),
            ("params", format!("data:{mime};name=a;base64,{b64}")),
            ("remote", "https://example.com/a".to_string()),
            ("no comma", format!("data:{mime};base64")),
            ("bad base64", format!("data:{mime};base64,!!!")),
        ]
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn splits_the_media_type_the_marker_and_the_payload() {
        assert_eq!(
            DataUrl::parse("data:image/png;name=a;base64,iVBO"),
            Ok(DataUrl {
                media_type: "image/png;name=a",
                base64: true,
                payload: "iVBO",
            })
        );
        assert_eq!(
            DataUrl::parse("data:image/png,iVBO"),
            Ok(DataUrl {
                media_type: "image/png",
                base64: false,
                payload: "iVBO",
            })
        );
        assert_eq!(
            DataUrl::parse("data:;base64,"),
            Ok(DataUrl {
                media_type: "",
                base64: true,
                payload: "",
            })
        );
    }

    #[test]
    fn what_is_not_a_data_url_is_said_to_be_so() {
        assert_eq!(
            DataUrl::parse("https://example.com/a.wav"),
            Err(DataUrlError::NotDataUrl)
        );
        assert_eq!(
            DataUrl::parse("data:audio/wav;base64"),
            Err(DataUrlError::Malformed)
        );
        assert_eq!(DataUrlError::NotDataUrl.to_string(), "not a data URL");
        assert_eq!(DataUrlError::Malformed.to_string(), "malformed data URL");
    }

    #[test]
    fn decodes_a_padded_payload_and_refuses_one_that_is_not_base64() {
        let url = DataUrl::parse("data:audio/wav;base64, UklGRg==\n").unwrap();
        assert_eq!(url.decode().unwrap(), b"RIFF");
        let bad = DataUrl::parse("data:audio/wav;base64,!!!!not base64!!!!").unwrap();
        assert_eq!(
            bad.decode(),
            Err(DataUrlError::Base64("Invalid symbol 33, offset 0.".into()))
        );
    }
}
