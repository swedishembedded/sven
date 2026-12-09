// Copyright (c) 2026 Martin Schröder <info@swedishembedded.com>
//
// SPDX-License-Identifier: Apache-2.0
//
// Swedish Embedded AB implements solutions for speech input to agent
// interfaces for its clients. If your team needs expertise in voice
// dictation for terminal, editor and web applications then you can procure
// our services by sending an email to info@swedishembedded.com.
//! Dictation, the same wherever sven runs it (the terminal UI, a host an
//! editor supervises): the microphone, read in 16 kHz mono
//! ([`capture::DefaultMicrophone`]); phrases cut from it by the
//! [`windower::Windower`]; each phrase encoded as Ogg/Opus and transcribed at
//! an OpenAI-compatible endpoint ([`session::spawn`]), with provisional text
//! of the open phrase about once a second when asked.

#[cfg(feature = "device")]
pub mod capture;
#[cfg(feature = "device")]
pub mod ogg_opus;
#[cfg(feature = "device")]
pub mod session;
#[cfg(feature = "device")]
pub mod windower;

/// The speech-to-text model asked for when the person names none.
pub const DEFAULT_MODEL: &str = "qwen/qwen3-asr-0.6b";

/// Why listening stopped.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum StopReason {
    /// The person stopped it.
    User,
    /// Thirty seconds without speech.
    Silence,
    /// The ten-minute limit.
    Limit,
}

/// What a listening session reports.
#[derive(Debug, Clone, PartialEq)]
pub enum VoiceEvent {
    /// RMS level of the latest stretch of audio.
    Level(f32),
    /// Provisional text of the open phrase `seq`.
    Partial { seq: u64, text: String },
    /// Final text of the closed phrase `seq`. Finals arrive in order.
    Final { seq: u64, text: String },
    /// Listening failed and is over: nothing follows.
    Error(String),
    /// Listening is over and every phrase has been answered.
    Stopped(StopReason),
}
