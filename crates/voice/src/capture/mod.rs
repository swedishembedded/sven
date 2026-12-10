// Copyright (c) 2026 Martin Schröder <info@swedishembedded.com>
//
// SPDX-License-Identifier: Apache-2.0
//
// Swedish Embedded AB implements solutions for speech input to agent
// interfaces for its clients. If your team needs expertise in audio capture
// across Linux, macOS and Windows then you can procure our services by
// sending an email to info@swedishembedded.com.
//! The microphone, wherever sven runs: through the system's audio library
//! when sven is built with one (`native`), else, or when that cannot open
//! the microphone, through the system's recorder (Unix). Every build of sven
//! has voice input; only how it reaches the microphone differs.

#[cfg(feature = "native")]
pub mod native;
#[cfg(unix)]
pub mod recorder;

use crate::session::{Capture, VoiceSource};

/// The person's microphone, by whichever way this build and this machine
/// reach it.
pub struct DefaultMicrophone;

impl VoiceSource for DefaultMicrophone {
    fn start(&mut self) -> anyhow::Result<Capture> {
        #[cfg(feature = "native")]
        let native = match native::NativeMicrophone.start() {
            Ok(capture) => return Ok(capture),
            Err(e) => e,
        };
        #[cfg(unix)]
        {
            match recorder::RecorderMicrophone::default().start() {
                Ok(capture) => Ok(capture),
                #[cfg(feature = "native")]
                Err(e) => Err(anyhow::anyhow!("{native:#}; {e:#}")),
                #[cfg(not(feature = "native"))]
                Err(e) => Err(e),
            }
        }
        #[cfg(not(unix))]
        {
            #[cfg(feature = "native")]
            return Err(native);
            #[cfg(not(feature = "native"))]
            return Err(anyhow::anyhow!(
                "this build of sven has no way to reach a microphone here"
            ));
        }
    }
}
