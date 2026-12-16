// Copyright (c) 2026 Martin Schröder <info@swedishembedded.com>
//
// SPDX-License-Identifier: Apache-2.0
//! Where a host's lines for the person go: standard output, or standard
//! error when standard output carries a protocol to a front that supervises
//! the host (`sven rc --acp`).

use std::io::Write as _;
use std::sync::atomic::{AtomicBool, Ordering};

/// The line a host says once it is attached and waits for conversations: what
/// a program that supervises hosts (a capacity test) takes as "connected".
pub const WAITING_LINE: &str = "Waiting for conversations.";

static TO_STDERR: AtomicBool = AtomicBool::new(false);

/// From now on the host's lines go to standard error.
pub fn use_stderr() {
    TO_STDERR.store(true, Ordering::Relaxed);
}

#[doc(hidden)]
pub fn line(args: std::fmt::Arguments<'_>) {
    #[cfg(test)]
    captured::keep(&args.to_string());
    if TO_STDERR.load(Ordering::Relaxed) {
        let _ = writeln!(std::io::stderr().lock(), "{args}");
    } else {
        let _ = writeln!(std::io::stdout().lock(), "{args}");
    }
}

/// A line for the person watching the host, from outside this crate.
pub fn say_line(text: &str) {
    line(format_args!("{text}"));
}

/// A line for the person watching the host.
macro_rules! say {
    ($($arg:tt)*) => {
        $crate::console::line(format_args!($($arg)*))
    };
}
pub(crate) use say;

/// What the tests of this crate's lines read back: every line written in
/// this process, standard error or standard output.
#[cfg(test)]
pub(crate) mod captured {
    use std::sync::Mutex;

    static LINES: Mutex<String> = Mutex::new(String::new());

    pub(super) fn keep(line: &str) {
        let mut lines = LINES
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        lines.push_str(line);
        lines.push('\n');
    }

    pub(crate) fn all() -> String {
        LINES
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .clone()
    }
}
