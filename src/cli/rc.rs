// Copyright (c) 2026 Martin Schröder <info@swedishembedded.com>
//
// SPDX-License-Identifier: Apache-2.0
//! The arguments of `sven rc`.
use std::path::PathBuf;

use clap::{Args, Subcommand};
use uuid::Uuid;

/// `sven rc`: where the remote sessions work, or a conversation to read.
#[derive(Args, Debug)]
#[command(args_conflicts_with_subcommands = true)]
pub struct RcArgs {
    /// Where the sessions work; the current directory by default.
    #[arg(long)]
    pub working_dir: Option<PathBuf>,

    /// Run as a server's hosted host, in --sandbox DIR or in a --container.
    /// The sign-in is read from standard input (written there by the server
    /// that starts it).
    #[arg(long)]
    pub hosted: bool,

    /// A hosted host's own directory, and the only one it can reach: its
    /// kept sessions (`sessions/`) and where its sessions work (`work/`).
    /// One per hosted host; never shared. Sessions get only tools that never
    /// touch this machine (web search, web fetch, finding skills), and the
    /// kernel confines the whole process to this directory.
    #[arg(long, requires = "hosted", conflicts_with_all = ["working_dir", "container"])]
    pub sandbox: Option<PathBuf>,

    /// A hosted host inside a sandbox container the server started for one
    /// conversation: sessions work in /workspace with a shell and file
    /// tools, /artifacts holds the account's shared files, and --state what
    /// the host keeps. The container is the boundary.
    #[arg(long, requires = "hosted", conflicts_with = "working_dir")]
    pub container: bool,

    /// Inside --container: where the host keeps what it must between runs
    /// (its sessions), on the conversation's own disk.
    #[arg(long, requires = "container")]
    pub state: Option<PathBuf>,

    /// Inside --container: the server's egress socket, the only way out.
    /// Every HTTP client in the container is pointed at it as its proxy.
    #[arg(long, requires = "container")]
    pub egress_socket: Option<PathBuf>,

    /// Let the server's sessions reach beyond the public internet. By
    /// default `web_fetch` reaches only the public internet and gdb runs no
    /// host program the model spells out, because the server chooses the
    /// tool calls and relays the approvals. Restrict tools with `tools.only`
    /// or `tools.disabled` in the configuration instead.
    #[arg(long, conflicts_with = "hosted")]
    pub wide_access: bool,

    /// Run without the kernel confinement. By default the whole host, and
    /// everything it starts, reaches only the working directory, the paths
    /// named with --allow-path and --allow-read, and the declared system,
    /// toolchain and cache paths (Linux Landlock, Linux 6.12 or newer; it
    /// does not start where the kernel cannot confine it). With this flag
    /// the server's sessions reach everything you can; the host says so
    /// when it starts.
    #[arg(long, conflicts_with_all = ["hosted", "allow_path", "allow_read"])]
    pub unconfined: bool,

    /// A further directory the confined host may read, write and run in,
    /// like the working directory. Repeatable. Only on the command line:
    /// a configuration file in the working directory cannot widen it.
    #[arg(long, value_name = "DIR", conflicts_with = "hosted")]
    pub allow_path: Vec<PathBuf>,

    /// A further directory the confined host may only read and run from.
    /// Repeatable.
    #[arg(long, value_name = "DIR", conflicts_with = "hosted")]
    pub allow_read: Vec<PathBuf>,

    /// Do not let the server open a shell in this folder from the web. By
    /// default it may: anyone who can use your sven account in the browser
    /// then gets a shell in this folder with your rights, held to the same
    /// confinement as the host (at most 4 at once; one with no input for 30
    /// minutes is closed). A hosted host never offers terminals.
    #[arg(long, conflicts_with = "hosted")]
    pub no_terminal: bool,

    /// Accepted for command lines written when terminals were off by
    /// default; terminals are offered without it.
    #[arg(long, hide = true, conflicts_with_all = ["hosted", "no_terminal"])]
    pub terminal: bool,

    /// Let the server reach web servers on this machine's loopback, e.g.
    /// your dev server, from a preview page in the browser. While this is
    /// on, anyone who can use your sven account in the browser can make
    /// HTTP requests to any port on 127.0.0.1 here (at most 16 at once, 1
    /// MiB up, 4 MiB down). Off by default; a hosted host never offers it.
    #[arg(long, conflicts_with = "hosted")]
    pub preview: bool,

    /// Sign in from a start credential instead of a saved sign-in: a YAML
    /// file (at most 64 KiB) holding `server:` and `start_credential:`. The
    /// credential is traded once for this host's token, which is kept in
    /// memory only; nothing is written to disk and the file is left as it
    /// is (it may be on a read-only volume).
    #[arg(
        long,
        value_name = "PATH",
        conflicts_with_all = ["hosted", "sandbox", "container", "state", "egress_socket"]
    )]
    pub login_file: Option<PathBuf>,

    /// Serve the Agent Client Protocol on standard input and output for the
    /// program that started this host (an editor), which then supervises it
    /// and takes part in its conversations; the host's own lines go to
    /// standard error. The host stops when that program closes the
    /// connection.
    #[arg(long, conflicts_with_all = ["hosted", "sandbox", "container", "state", "egress_socket"])]
    pub acp: bool,

    /// The host of a folder: it serves the Agent Client Protocol to every
    /// client on a local socket only this user can reach, and keeps running
    /// while they come and go. `--acp` starts one for its session when none
    /// runs; an editor starts it itself, as a session of its own, so it
    /// outlives the editor's processes. Not for direct use.
    #[arg(long, hide = true, conflicts_with_all = ["acp", "hosted", "sandbox", "container", "state", "egress_socket"])]
    pub serve_local: bool,

    /// Print the path of the local socket the folder's host listens on, and
    /// exit: for an editor that starts that host itself and waits until it
    /// listens before connecting with `--acp`. Not for direct use.
    #[arg(long, hide = true, conflicts_with_all = ["acp", "serve_local", "hosted", "sandbox", "container", "state", "egress_socket"])]
    pub endpoint: bool,

    #[command(subcommand)]
    pub action: Option<RcAction>,
}

impl RcArgs {
    /// Whether the host offers terminals to the server: unless `--no-terminal`.
    pub fn offers_terminals(&self) -> bool {
        !self.no_terminal
    }
}

#[derive(Subcommand, Debug)]
pub enum RcAction {
    /// Print a conversation that runs on this machine, as the server keeps
    /// it; with --follow, keep printing what is added from anywhere until
    /// Ctrl-C.
    ///   sven rc show 6f1c...e2 --follow
    Show {
        /// The conversation's id (the session id `sven rc` logs).
        conversation: Uuid,
        #[arg(long)]
        follow: bool,
    },
    /// Attach this terminal to a conversation that runs on this machine:
    /// print it as it changes, and send each line typed as the next
    /// message, as if typed in the server's interface. Ctrl-C or end of
    /// input detaches; the conversation goes on. --tui shows it in the
    /// full-screen UI.
    ///   sven rc attach 6f1c...e2 [--tui]
    Attach {
        /// The conversation's id (the session id `sven rc` logs).
        conversation: Uuid,
        /// In the full-screen UI, as if the conversation ran here.
        #[arg(long)]
        tui: bool,
    },
    /// Save your own conversations, wherever they ran, as ATIF trajectories a
    /// model can learn from; the export allows training your own models on
    /// them. Without a conversation or --all it lists what there is. Run it
    /// again to go on after an interruption or to take in what is new. Exits
    /// 3 when something that happened is missing from the server's record.
    ///   sven rc export --all --out ~/sven-export
    Export {
        /// The conversations to export.
        conversations: Vec<Uuid>,
        /// Every conversation you have in the account you signed in to.
        #[arg(long, conflicts_with = "conversations")]
        all: bool,
        /// The directory to write to, one person's only.
        #[arg(long, value_name = "DIR")]
        out: Option<PathBuf>,
    },
}
