// Copyright (c) 2026 Martin Schröder <info@swedishembedded.com>
//
// SPDX-License-Identifier: Apache-2.0
//! Where a host's lines for the person go: standard output, or standard
//! error when standard output carries a protocol to a front that supervises
//! the host (`sven rc --acp`).

use std::io::Write as _;
use std::sync::atomic::{AtomicBool, Ordering};

static TO_STDERR: AtomicBool = AtomicBool::new(false);

/// From now on the host's lines go to standard error.
pub fn use_stderr() {
    TO_STDERR.store(true, Ordering::Relaxed);
}

#[doc(hidden)]
pub fn line(args: std::fmt::Arguments<'_>) {
    if TO_STDERR.load(Ordering::Relaxed) {
        let _ = writeln!(std::io::stderr().lock(), "{args}");
    } else {
        let _ = writeln!(std::io::stdout().lock(), "{args}");
    }
}

/// A line for the person watching the host.
macro_rules! say {
    ($($arg:tt)*) => {
        $crate::console::line(format_args!($($arg)*))
    };
}
pub(crate) use say;
