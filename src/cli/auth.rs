// Copyright (c) 2026 Martin Schröder <info@swedishembedded.com>
//
// SPDX-License-Identifier: Apache-2.0
//! `sven auth`: the keys stored for hosted providers.

use clap::Subcommand;

/// The server `sven auth login` signs in to when told no other.
#[cfg(feature = "network")]
pub const DEFAULT_SERVER: &str = "https://sven.swedishembedded.com";

#[derive(Subcommand, Debug)]
pub enum AuthCommands {
    /// Store the key of a hosted provider. It then serves every model of that
    /// provider (`<provider>/<model>`) and every `providers:` entry whose
    /// driver it is. The key is read from stdin (typed without echo on a
    /// terminal), or from `--key-file`, never from the command line.
    ///
    ///   sven auth set openrouter
    ///   sven auth set anthropic --key-file ~/keys/anthropic
    Set {
        /// The provider's driver id (`sven list-providers`).
        provider: String,
        /// Read the key from this file instead of stdin.
        #[arg(long)]
        key_file: Option<std::path::PathBuf>,
    },
    /// List the providers with a stored key (the keys are not shown).
    List,
    /// Forget a provider's stored key.
    Remove {
        /// The provider's driver id.
        provider: String,
    },
    /// Sign this machine in to a remote-control server, so `sven rc` can run
    /// sessions for it. Opens your browser to sign in and approve this
    /// machine (the link is printed too); sven takes the one-time code back
    /// by itself. Over SSH, or with `--no-browser`, open the printed link on
    /// any machine and paste the code it shows. A server that predates this
    /// shows a short code to type into its page instead.
    ///
    ///   sven auth login
    ///   sven auth login --no-browser
    ///   sven auth login --server localhost:3000
    ///   sven auth login --server example.com --name build-box
    #[cfg(feature = "network")]
    Login {
        /// The server's address; the hosted sven service by default. Without
        /// a scheme, `http://` is assumed for this machine and `https://` for
        /// any other.
        #[arg(long, default_value = DEFAULT_SERVER)]
        server: String,
        /// What the server calls this machine; its host name by default.
        #[arg(long)]
        name: Option<String>,
        /// Do not open a browser here: print the link and read the code the
        /// page shows from the terminal. The default over SSH.
        #[arg(long)]
        no_browser: bool,
        /// Speak JSON lines on standard output, for a program that signs sven
        /// in for the person (an editor): it opens the links it is given and
        /// writes the code the person pasted to standard input. With
        /// --no-browser the page shows a code to paste.
        #[arg(long)]
        json: bool,
    },
    /// Forget the remote-control sign-in. The server keeps the connection
    /// until it is removed there.
    #[cfg(feature = "network")]
    Logout,
}
