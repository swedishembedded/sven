// SPDX-License-Identifier: Apache-2.0
// Copyright (c) 2026 Martin Schröder <info@swedishembedded.com>
//
// Swedish Embedded AB implements solutions for running agent sessions on a
// person's own machine for a server for its clients. If your team needs
// expertise in remotely driven agents then you can procure our services by
// sending an email to info@swedishembedded.com.

//! What a session's host prints about its work, one line each: enough to
//! tell from the log alone what a turn did and why it ended. A hosted host's
//! lines are relayed into its operator's log, so they never carry what the
//! person or the model said: a call is named by its tool, its id (which
//! finds it in the stored conversation), how long it ran, whether it ended
//! well, and the sizes of what it was given and answered; a turn by how long
//! it ran and how it ended; a message held behind a turn says what that turn
//! is doing. The text itself, and an error's wording (which can echo it),
//! stay in the stored conversation.

use std::collections::HashMap;
use std::time::{Duration, Instant};

use crate::printable::{call_id, printable};

/// The turn of a session and the calls running in it.
#[derive(Debug, Default)]
pub(super) struct Activity {
    turn_started: Option<Instant>,
    calls: HashMap<String, (String, Instant)>,
}

impl Activity {
    /// A turn starts now.
    pub(super) fn turn_started(&mut self, now: Instant) {
        self.turn_started = Some(now);
        self.calls.clear();
    }

    /// The line for a call starting: its tool, its id and the size of its
    /// arguments, never the arguments.
    pub(super) fn call_started(
        &mut self,
        id: &str,
        name: &str,
        args_bytes: usize,
        now: Instant,
    ) -> String {
        self.calls.insert(id.to_string(), (name.to_string(), now));
        format!(
            "{} call {} started, {args_bytes} bytes of arguments",
            printable(name),
            call_id(id)
        )
    }

    /// The line for a call finishing: its tool, its id, whether it ended
    /// `ok` or in `error`, how long it ran and the size of its result,
    /// never the result or the error's wording.
    pub(super) fn call_finished(
        &mut self,
        id: &str,
        name: &str,
        output_bytes: usize,
        is_error: bool,
        now: Instant,
    ) -> String {
        let took = self
            .calls
            .remove(id)
            .map(|(_, at)| format!(" after {}", duration(now.saturating_duration_since(at))))
            .unwrap_or_default();
        let outcome = if is_error { "error" } else { "ok" };
        format!(
            "{} call {} {outcome}{took}, {output_bytes} bytes of result",
            printable(name),
            call_id(id)
        )
    }

    /// The line for the turn ending: how it ended and how long it ran.
    pub(super) fn turn_ended(&mut self, stopped: bool, now: Instant) -> String {
        let ran = self
            .turn_started
            .take()
            .map(|at| duration(now.saturating_duration_since(at)));
        self.calls.clear();
        match (stopped, ran) {
            (false, Some(ran)) => format!("done in {ran}"),
            (true, Some(ran)) => format!("stopped after {ran}"),
            (false, None) => "done".to_string(),
            (true, None) => "stopped".to_string(),
        }
    }

    /// What the running turn is doing: how long it has run, and the calls
    /// it is waiting on.
    pub(super) fn running(&self, now: Instant) -> String {
        let ran = self
            .turn_started
            .map(|at| format!("running {}", duration(now.saturating_duration_since(at))))
            .unwrap_or_else(|| "running".to_string());
        let mut calls: Vec<(&String, &Instant)> =
            self.calls.values().map(|(name, at)| (name, at)).collect();
        calls.sort_by_key(|(_, at)| **at);
        if calls.is_empty() {
            return ran;
        }
        let waiting: Vec<String> = calls
            .iter()
            .map(|(name, at)| {
                format!(
                    "{} for {}",
                    printable(name),
                    duration(now.saturating_duration_since(**at))
                )
            })
            .collect();
        format!("{ran}, in {}", waiting.join(", "))
    }
}

/// A duration as a person reads it in a log: 850ms, 12s, 4m09s, 1h02m.
fn duration(d: Duration) -> String {
    let secs = d.as_secs();
    match secs {
        0 => format!("{}ms", d.as_millis()),
        1..=59 => format!("{secs}s"),
        60..=3599 => format!("{}m{:02}s", secs / 60, secs % 60),
        _ => format!("{}h{:02}m", secs / 3600, (secs % 3600) / 60),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_turn_says_what_each_call_did_and_how_it_ended() {
        let start = Instant::now();
        let mut log = Activity::default();
        log.turn_started(start);
        let line = log.call_started("c1", "run_model", 120, start);
        assert_eq!(line, "run_model call c1 started, 120 bytes of arguments");

        let held = log.running(start + Duration::from_secs(192));
        assert_eq!(held, "running 3m12s, in run_model for 3m12s");

        assert_eq!(
            log.call_finished(
                "c1",
                "run_model",
                71,
                true,
                start + Duration::from_secs(249)
            ),
            "run_model call c1 error after 4m09s, 71 bytes of result"
        );
        log.call_started("c2", "read_file", 20, start);
        assert_eq!(
            log.call_finished(
                "c2",
                "read_file",
                7,
                false,
                start + Duration::from_millis(300)
            ),
            "read_file call c2 ok after 300ms, 7 bytes of result"
        );

        assert_eq!(
            log.turn_ended(false, start + Duration::from_secs(252)),
            "done in 4m12s"
        );
        log.turn_started(start);
        assert_eq!(
            log.turn_ended(true, start + Duration::from_secs(9)),
            "stopped after 9s"
        );
    }

    #[test]
    fn durations_read_as_a_person_reads_them() {
        assert_eq!(duration(Duration::from_millis(850)), "850ms");
        assert_eq!(duration(Duration::from_secs(3720)), "1h02m");
    }
}
