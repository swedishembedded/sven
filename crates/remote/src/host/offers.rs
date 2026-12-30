// Copyright (c) 2026 Martin Schröder <info@swedishembedded.com>
//
// SPDX-License-Identifier: Apache-2.0
//! What a host tells its server and its console as it attaches: the
//! capabilities it offers, and the line that says it is connected.

use sven_control::presence::ClientKind;

use super::HostOptions;

/// The console line a host writes once it is connected. A hosted host's
/// console is relayed into its operator's archived log, so it never names the
/// account (an email address); a host on its owner's own machine does.
pub(super) fn connected_line(
    hosted: bool,
    server: &str,
    workspace_name: &str,
    account: &str,
    working_dir: &std::path::Path,
) -> String {
    let for_account = if hosted {
        String::new()
    } else {
        format!(" for {account}")
    };
    format!(
        "Connected to {server} as \"{workspace_name}\"{for_account}. Sessions work in {}. Ctrl-C stops.",
        working_dir.display()
    )
}

/// What this host says it offers: only what its owner asked for. A hosted
/// host's owner asks for neither, so its sessions get no shell and no
/// loopback relay.
pub(super) fn host_offers(options: &HostOptions) -> sven_control::HostOffers {
    sven_control::HostOffers {
        terminal: options.terminal,
        preview: options.preview,
        // Only Linux can say what the machine's load is.
        usage: options.report_usage && cfg!(target_os = "linux"),
        // The interactive clients of a person's own computer report their
        // presence with its sign-in; no other host has any.
        presence: options.client == ClientKind::Machine,
        // Only a host whose person lets reports go out (`automatic`).
        diagnostics: options.config.diagnostics.mode
            == sven_diagnostics::DiagnosticsMode::Automatic,
        // A hosted host's sessions run no programs, and a loop can always
        // run commands: it runs no loops.
        without_loops: options.hosted,
    }
}
