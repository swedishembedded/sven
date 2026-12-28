// Copyright (c) 2026 Martin Schröder <info@swedishembedded.com>
//
// SPDX-License-Identifier: Apache-2.0
//
// Swedish Embedded AB implements agent platforms that show what each
// computer can run and why, for its clients. If your team needs expertise in
// agent runtimes and their packaging then you can procure our services by
// sending an email to info@swedishembedded.com.
//! `sven commands`, `sven skills` and `sven catalog` (SL-SPEC-011 TRM-3,
//! D-26): what is active, and everything with the reason for each entry that
//! cannot run.

use clap::{Subcommand, ValueEnum};

/// Where the listed session would run.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, ValueEnum)]
pub enum CatalogTarget {
    /// This computer, with every effect, its programs and variables.
    #[default]
    Local,
    /// A hosted conversation: no shell and no files of its own.
    Hosted,
}

/// `sven commands` subcommands.
#[derive(Subcommand, Debug)]
pub enum CommandsCommands {
    /// List the commands this project offers that can run here, each with
    /// its namespace (`sven:review`, `project:release/check`).
    ///
    ///   sven commands list
    ///   sven commands list --target hosted --json
    List {
        #[arg(long)]
        json: bool,
        #[arg(long, value_enum, default_value_t)]
        target: CatalogTarget,
    },
}

/// `sven skills` subcommands.
#[derive(Subcommand, Debug)]
pub enum SkillsCommands {
    /// List the skills agents can load here, each with its origin.
    ///
    ///   sven skills list
    List {
        #[arg(long)]
        json: bool,
        #[arg(long, value_enum, default_value_t)]
        target: CatalogTarget,
    },
    /// Copy a skill the signed-in service serves into your home
    /// (`~/.agents/skills/<path>`), where your copy wins on this computer.
    /// Change it there, then `sven skills publish` it (SL-SPEC-011 ENV-1a).
    ///
    ///   sven skills pull document-ocr
    Pull {
        /// The skill's path, as `sven catalog list` or the service names it.
        path: String,
        /// Replace a copy already in your home.
        #[arg(long)]
        force: bool,
    },
    /// Publish a skill of your home or project as your own skill on the
    /// signed-in service: it then reaches every place you are signed in
    /// (SL-SPEC-011 ENV-1).
    ///
    ///   sven skills publish document-ocr
    Publish {
        /// The skill's path in your home or project skills.
        path: String,
    },
}

/// `sven catalog` subcommands.
#[derive(Subcommand, Debug)]
pub enum CatalogCommands {
    /// List every command, skill, agent and loop, with the reason and the
    /// move for each that cannot run here.
    ///
    ///   sven catalog list
    ///   sven catalog list --kind command --target hosted
    List {
        #[arg(long)]
        json: bool,
        #[arg(long, value_enum, default_value_t)]
        target: CatalogTarget,
        /// Only entries of this kind: command, skill, agent or loop.
        #[arg(long)]
        kind: Option<String>,
    },
    /// Show one entry: its id, origin, revision, needs, references,
    /// arguments and readiness. Exits non-zero when nothing has that name.
    ///
    ///   sven catalog inspect sven:review
    Inspect {
        /// An entry id, a qualified name, a path or a unique name.
        name: String,
        #[arg(long)]
        json: bool,
        #[arg(long, value_enum, default_value_t)]
        target: CatalogTarget,
    },
    /// Print the command menu as the clients draw it: each command with its
    /// namespace, readiness, reason and move. `--builtin-only` leaves out
    /// every directory and the home: the commands a fresh installation
    /// offers, which a service shows before its host has run (SL-SPEC-011
    /// PRO-4).
    ///
    ///   sven catalog menu --target hosted --builtin-only --json
    Menu {
        #[arg(long)]
        json: bool,
        #[arg(long, value_enum, default_value_t)]
        target: CatalogTarget,
        #[arg(long)]
        builtin_only: bool,
    },
    /// The inbox of what an agent proposed to learn: the instincts of your
    /// memory, each a candidate until verified evidence shows it helped.
    /// `--reject ID` removes one (SL-SPEC-011 LRN-5). `--share ID` keeps one
    /// in your knowledge on the signed-in service, and with `--organisation`
    /// proposes it to your organisation; `--revoke ID` takes a shared one
    /// back, so no search and no future run finds it (LRN-4).
    ///
    ///   sven catalog inbox
    ///   sven catalog inbox --reject i-0123456789abcdef
    ///   sven catalog inbox --share i-0123456789abcdef --organisation
    ///   sven catalog inbox --revoke i-0123456789abcdef
    Inbox {
        #[arg(long)]
        json: bool,
        #[arg(long, value_name = "ID", conflicts_with_all = ["share", "revoke"])]
        reject: Option<String>,
        #[arg(long, value_name = "ID", conflicts_with = "revoke")]
        share: Option<String>,
        #[arg(long, requires = "share")]
        organisation: bool,
        #[arg(long, value_name = "ID")]
        revoke: Option<String>,
    },
    /// Show what discovery refused and what cannot run here, with reasons.
    ///
    ///   sven catalog doctor
    Doctor {
        #[arg(long)]
        json: bool,
        #[arg(long, value_enum, default_value_t)]
        target: CatalogTarget,
    },
}
