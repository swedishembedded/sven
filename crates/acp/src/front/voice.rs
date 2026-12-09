// Copyright (c) 2026 Martin Schröder <info@swedishembedded.com>
//
// SPDX-License-Identifier: Apache-2.0
//! Dictation through the host front: sven listens on the microphone of the
//! machine it runs on, as the terminal UI does (`sven-voice`), transcribes
//! at the host's server with the host's key, and tells the client the text
//! as it comes. The client puts it into the person's draft; nothing is sent
//! on its own.
//!
//! * `sven/voice/start` `{model?, language?, livePreview?}` opens the
//!   microphone; one dictation at a time.
//! * `sven/voice/stop`: stop listening; phrases already heard are still
//!   transcribed, then `stopped` follows.
//! * `sven/voice/cancel`: stop at once and drop what is not transcribed.
//! * Notifications `sven/voice/event` `{kind, ...}`: `level` `{level}`,
//!   `partial` `{seq, text}`, `final` `{seq, text}`, `error` `{message}`,
//!   `stopped` `{reason}`.

use serde_json::{json, Value};
use sven_voice::{StopReason, VoiceEvent};

/// Request: start dictating.
pub const VOICE_START_METHOD: &str = "sven/voice/start";
/// Request: stop listening, finish what was heard.
pub const VOICE_STOP_METHOD: &str = "sven/voice/stop";
/// Request: stop at once.
pub const VOICE_CANCEL_METHOD: &str = "sven/voice/cancel";
/// Notification: what the dictation heard.
pub const VOICE_EVENT_METHOD: &str = "sven/voice/event";

/// The notification's params for `event`.
#[cfg_attr(not(feature = "voice"), allow(dead_code))]
pub(crate) fn event_params(event: &VoiceEvent) -> Value {
    match event {
        VoiceEvent::Level(level) => json!({"kind": "level", "level": level}),
        VoiceEvent::Partial { seq, text } => json!({"kind": "partial", "seq": seq, "text": text}),
        VoiceEvent::Final { seq, text } => json!({"kind": "final", "seq": seq, "text": text}),
        VoiceEvent::Error(message) => json!({"kind": "error", "message": message}),
        VoiceEvent::Stopped(reason) => json!({
            "kind": "stopped",
            "reason": match reason {
                StopReason::User => "user",
                StopReason::Silence => "silence",
                StopReason::Limit => "limit",
            }
        }),
    }
}

/// How the client asked to dictate.
#[cfg_attr(not(feature = "voice"), allow(dead_code))]
#[derive(Debug, Default, serde::Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct StartParams {
    pub(crate) model: Option<String>,
    pub(crate) language: Option<String>,
    pub(crate) live_preview: Option<bool>,
}

#[cfg(feature = "voice")]
mod device {
    use super::{event_params, StartParams, VOICE_EVENT_METHOD};
    use crate::front::{ext, ToClient};
    use sven_remote::HostLink;
    use sven_voice::{capture::DefaultMicrophone, session};
    use tokio::sync::mpsc;

    /// Starts a dictation that tells `to_client` what it hears.
    pub(crate) fn start(
        link: &HostLink,
        params: StartParams,
        to_client: mpsc::UnboundedSender<ToClient>,
    ) -> session::VoiceHandle {
        let (base_url, api_key) = link.model_endpoint();
        let settings = session::Settings {
            base_url: base_url.to_string(),
            api_key: api_key.to_string(),
            model: params
                .model
                .unwrap_or_else(|| sven_voice::DEFAULT_MODEL.to_string()),
            language: params.language,
            live_preview: params.live_preview.unwrap_or(true),
        };
        let (events, mut heard) = mpsc::channel(64);
        let handle = session::spawn(Box::new(DefaultMicrophone), settings, events);
        tokio::spawn(async move {
            while let Some(event) = heard.recv().await {
                let _ = to_client.send(ToClient::Ext(ext(
                    VOICE_EVENT_METHOD,
                    &event_params(&event),
                )));
            }
        });
        handle
    }
}

#[cfg(feature = "voice")]
pub(crate) use device::start;

/// A dictation running for the client, or none.
#[derive(Default)]
pub(crate) struct Dictation {
    #[cfg(feature = "voice")]
    handle: Option<sven_voice::session::VoiceHandle>,
}

impl Dictation {
    /// Starts dictating.
    ///
    /// # Errors
    ///
    /// One already runs, or this sven was built without voice input.
    #[cfg_attr(not(feature = "voice"), allow(unused_variables, clippy::unused_self))]
    pub(crate) fn start(
        &mut self,
        link: &sven_remote::HostLink,
        params: StartParams,
        to_client: tokio::sync::mpsc::UnboundedSender<super::ToClient>,
    ) -> anyhow::Result<()> {
        #[cfg(feature = "voice")]
        {
            anyhow::ensure!(self.handle.is_none(), "a dictation is already running");
            self.handle = Some(start(link, params, to_client));
            Ok(())
        }
        #[cfg(not(feature = "voice"))]
        anyhow::bail!("this sven was built without voice input")
    }

    /// Stops listening; what was heard is still transcribed.
    pub(crate) fn stop(&mut self) {
        #[cfg(feature = "voice")]
        if let Some(handle) = self.handle.take() {
            handle.stop();
        }
    }

    /// Stops at once; what was not transcribed is dropped.
    pub(crate) fn cancel(&mut self) {
        #[cfg(feature = "voice")]
        {
            self.handle = None;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn what_the_dictation_hears_is_told_by_kind() {
        assert_eq!(
            event_params(&VoiceEvent::Partial {
                seq: 2,
                text: "hel".into()
            }),
            json!({"kind": "partial", "seq": 2, "text": "hel"})
        );
        assert_eq!(
            event_params(&VoiceEvent::Final {
                seq: 2,
                text: "hello".into()
            }),
            json!({"kind": "final", "seq": 2, "text": "hello"})
        );
        assert_eq!(
            event_params(&VoiceEvent::Stopped(StopReason::Silence)),
            json!({"kind": "stopped", "reason": "silence"})
        );
        assert_eq!(
            event_params(&VoiceEvent::Error("no microphone".into())),
            json!({"kind": "error", "message": "no microphone"})
        );
    }
}
