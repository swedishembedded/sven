// Copyright (c) 2026 Martin Schröder <info@swedishembedded.com>
//
// SPDX-License-Identifier: Apache-2.0
//
// Swedish Embedded AB implements solutions for speech input to agent
// interfaces for its clients. If your team needs expertise in audio capture
// across Linux, macOS and Windows then you can procure our services by
// sending an email to info@swedishembedded.com.
//! The microphone through the system's own recorder (Unix): PulseAudio's or
//! PipeWire's `parec`, else ALSA's `arecord`, asked for raw 16 kHz mono
//! signed 16-bit audio on its standard output. It is how a sven with no audio
//! library of its own (the static Linux build) hears, and how any sven hears
//! when its audio library cannot open the microphone: the recorder speaks to
//! the sound server the desktop actually runs, which a statically linked
//! library cannot load the plugins for.

use std::io::Read as _;
use std::process::{Child, Command, Stdio};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use anyhow::anyhow;
use tokio::sync::mpsc;

use crate::session::{Capture, VoiceSource};
use crate::windower::SAMPLE_RATE;

/// Chunks queued before audio is dropped, as for the native capture.
const QUEUE_CHUNKS: usize = 512;
/// Bytes read per chunk: 100 ms of 16 kHz mono signed 16-bit audio.
const CHUNK_BYTES: usize = SAMPLE_RATE * 2 / 10;
/// How long a recorder has to show it is recording before it is trusted.
const FIRST_AUDIO: Duration = Duration::from_secs(2);

/// A recorder program and its arguments for raw 16 kHz mono s16le output.
#[derive(Debug, Clone)]
pub struct Recorder {
    pub program: std::ffi::OsString,
    pub args: Vec<String>,
}

impl Recorder {
    /// The recorders tried, in order: the sound server's, then ALSA's. Each
    /// is found by the system as a command (on the PATH), never by sven
    /// reading the environment.
    #[must_use]
    pub fn known() -> Vec<Recorder> {
        let rate = SAMPLE_RATE.to_string();
        vec![
            Recorder {
                program: "parec".into(),
                args: vec![
                    format!("--rate={rate}"),
                    "--channels=1".into(),
                    "--format=s16le".into(),
                    "--latency-msec=100".into(),
                ],
            },
            Recorder {
                program: "arecord".into(),
                args: ["-q", "-t", "raw", "-c", "1", "-f", "S16_LE", "-r", &rate]
                    .into_iter()
                    .map(String::from)
                    .collect(),
            },
        ]
    }
}

/// Captures through the first of `recorders` that runs and records.
pub struct RecorderMicrophone {
    recorders: Vec<Recorder>,
}

impl RecorderMicrophone {
    #[must_use]
    pub fn new(recorders: Vec<Recorder>) -> Self {
        Self { recorders }
    }
}

impl Default for RecorderMicrophone {
    fn default() -> Self {
        Self::new(Recorder::known())
    }
}

/// Ends the recorder when the capture is dropped.
struct Running(Arc<Mutex<Child>>);

impl Drop for Running {
    fn drop(&mut self) {
        let mut child = self
            .0
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        let _ = child.kill();
        let _ = child.wait();
    }
}

impl VoiceSource for RecorderMicrophone {
    fn start(&mut self) -> anyhow::Result<Capture> {
        let mut tried: Vec<String> = Vec::new();
        for recorder in &self.recorders {
            let name = recorder.program.to_string_lossy().into_owned();
            match record(recorder) {
                Ok(capture) => return Ok(capture),
                Err(Missing) => tried.push(format!("{name}: not installed")),
                Err(Failed(why)) => tried.push(format!("{name}: {why}")),
            }
        }
        Err(anyhow!(
            "no recorder could capture the microphone ({}); install PulseAudio's parec \
             (pulseaudio-utils) or ALSA's arecord (alsa-utils)",
            tried.join("; ")
        ))
    }
}

enum Outcome {
    Missing,
    Failed(String),
}
use Outcome::{Failed, Missing};

/// Starts `recorder` and waits until it records (or plainly cannot).
fn record(recorder: &Recorder) -> Result<Capture, Outcome> {
    let mut child = match Command::new(&recorder.program)
        .args(&recorder.args)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
    {
        Ok(child) => child,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Err(Missing),
        Err(e) => return Err(Failed(e.to_string())),
    };
    let mut stdout = child
        .stdout
        .take()
        .ok_or_else(|| Failed("no output".into()))?;
    let mut stderr = child
        .stderr
        .take()
        .ok_or_else(|| Failed("no error output".into()))?;
    let child = Arc::new(Mutex::new(child));
    let (frames_tx, frames) = mpsc::channel(QUEUE_CHUNKS);
    let (first_tx, first_rx) = std::sync::mpsc::channel::<bool>();
    // Reads the recorder's audio until it ends (it is killed when the
    // capture is dropped); says whether any audio came at all.
    std::thread::Builder::new()
        .name("sven-voice-recorder".into())
        .spawn(move || {
            let mut buffer = vec![0u8; CHUNK_BYTES];
            let mut filled = 0;
            let mut told = false;
            loop {
                match stdout.read(&mut buffer[filled..]) {
                    Ok(0) | Err(_) => break,
                    Ok(n) => filled += n,
                }
                if !told {
                    let _ = first_tx.send(true);
                    told = true;
                }
                if filled == CHUNK_BYTES {
                    // A full queue means the session is far behind; losing
                    // audio beats blocking the recorder.
                    let _ = frames_tx.try_send(samples(&buffer));
                    filled = 0;
                }
            }
            if !told {
                let _ = first_tx.send(false);
            }
        })
        .map_err(|e| Failed(e.to_string()))?;
    match first_rx.recv_timeout(FIRST_AUDIO) {
        // Recording, or still starting but alive: trusted either way.
        Ok(true) | Err(std::sync::mpsc::RecvTimeoutError::Timeout) => {}
        Ok(false) | Err(std::sync::mpsc::RecvTimeoutError::Disconnected) => {
            let mut said = String::new();
            let _ = stderr.read_to_string(&mut said);
            let status = child
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner)
                .wait()
                .map(|s| s.to_string())
                .unwrap_or_default();
            let said = said.trim();
            return Err(Failed(if said.is_empty() {
                format!("ended without recording ({status})")
            } else {
                said.lines().last().unwrap_or(said).to_string()
            }));
        }
    }
    Ok(Capture::new(frames, Box::new(Running(child))))
}

/// Signed 16-bit little-endian samples as f32 in [-1, 1).
fn samples(bytes: &[u8]) -> Vec<f32> {
    bytes
        .as_chunks::<2>()
        .0
        .iter()
        .map(|b| f32::from(i16::from_le_bytes(*b)) / 32768.0)
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A recorder that prints `count` copies of the sample `value` and then
    /// keeps running until it is killed, as a real one does.
    fn fake(dir: &std::path::Path, value: i16, count: usize) -> Recorder {
        let script = dir.join("fake-recorder");
        let [lo, hi] = value.to_le_bytes();
        let one = format!("\\{lo:03o}\\{hi:03o}");
        std::fs::write(
            &script,
            format!(
                "#!/bin/sh\ni=0\nwhile [ $i -lt {count} ]; do printf '{one}'; i=$((i+1)); done\nexec sleep 30\n"
            ),
        )
        .unwrap();
        use std::os::unix::fs::PermissionsExt as _;
        std::fs::set_permissions(&script, std::fs::Permissions::from_mode(0o755)).unwrap();
        Recorder {
            program: script.into_os_string(),
            args: Vec::new(),
        }
    }

    #[tokio::test]
    async fn the_recorders_audio_arrives_as_samples_and_stopping_ends_it() {
        let dir = tempfile::tempdir().unwrap();
        let mut mic = RecorderMicrophone::new(vec![
            Recorder {
                program: "sven-test-no-such-recorder".into(),
                args: Vec::new(),
            },
            fake(dir.path(), 16384, SAMPLE_RATE / 10),
        ]);
        let mut capture = mic.start().unwrap();
        let chunk = tokio::time::timeout(Duration::from_secs(15), capture.next())
            .await
            .unwrap()
            .unwrap();
        assert_eq!(chunk.len(), SAMPLE_RATE / 10, "100 ms of 16 kHz mono");
        assert!(chunk.iter().all(|s| (*s - 0.5).abs() < 1e-6));
        drop(capture);
    }

    #[test]
    fn says_what_to_install_when_no_recorder_runs() {
        let mut mic = RecorderMicrophone::new(vec![Recorder {
            program: "sven-test-no-such-recorder".into(),
            args: Vec::new(),
        }]);
        let error = mic.start().err().unwrap().to_string();
        assert!(error.contains("not installed"), "{error}");
        assert!(
            error.contains("pulseaudio-utils") && error.contains("alsa-utils"),
            "{error}"
        );
    }

    #[test]
    fn a_recorder_that_cannot_record_says_why() {
        let dir = tempfile::tempdir().unwrap();
        let script = dir.path().join("broken-recorder");
        std::fs::write(
            &script,
            "#!/bin/sh\necho 'audio open error: No such device' >&2\nexit 1\n",
        )
        .unwrap();
        use std::os::unix::fs::PermissionsExt as _;
        std::fs::set_permissions(&script, std::fs::Permissions::from_mode(0o755)).unwrap();
        let mut mic = RecorderMicrophone::new(vec![Recorder {
            program: script.into_os_string(),
            args: Vec::new(),
        }]);
        let error = mic.start().err().unwrap().to_string();
        assert!(error.contains("No such device"), "{error}");
    }
}
