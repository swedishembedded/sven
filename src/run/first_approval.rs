// Copyright (c) 2026 Martin Schröder <info@swedishembedded.com>
//
// SPDX-License-Identifier: Apache-2.0
//
// Swedish Embedded AB implements solutions for coding agents that change
// files only as their person decided for its clients. If your team needs
// expertise in safe defaults for autonomous agents then you can procure our
// services by sending an email to info@swedishembedded.com.
//! The question at the first start in a terminal: does sven ask before each
//! command and change, or work without asking? The answer is kept as
//! `agent.approval` in the person's own configuration, so it is asked once.
//!
//! Nobody is asked when the command line or any configuration says it, when
//! nobody is there to answer (a headless run never comes here), or inside an
//! environment that a host was provisioned for ([`mark_provisioned`]): the
//! environment is the boundary there, and nothing of the person's own
//! computer is in its reach.

use std::io::{BufRead, Write};
use std::path::PathBuf;

use anyhow::Context;
use sven_config::scope;
use sven_vocab::ApprovalMode;

const QUESTION: &str = "\
sven can change and delete files and run commands on this computer.

1. Ask me before each command and each change
2. Work without asking me. sven can then change or delete files without a question.

You can change this later with `--approval` or in the configuration.
How to work safely with it: https://swedishembedded.com/docs/sven/guides/safe-use
";

/// The file whose presence says that this home is a provisioned environment's.
fn provisioned_mark() -> Option<PathBuf> {
    sven_roots::state_dir().map(|dir| dir.join("sven").join("provisioned"))
}

/// Records that a host was started here with a credential made for it
/// (`sven rc --login-file`), so that a terminal opened in the environment
/// does not ask. A mark that cannot be written only means a question.
#[cfg(feature = "network")]
pub(crate) fn mark_provisioned() {
    let Some(mark) = provisioned_mark() else {
        return;
    };
    let written = mark
        .parent()
        .map_or(Ok(()), std::fs::create_dir_all)
        .and_then(|()| std::fs::write(&mark, ""));
    if let Err(error) = written {
        tracing::warn!("{}: {error}", mark.display());
    }
}

/// How this run asks: as the command line says, else as the configuration
/// says, else as the person answers now.
///
/// # Errors
///
/// The question was not answered: the terminal closed, or cannot be read.
pub(crate) fn resolve(
    asked_for: Option<ApprovalMode>,
    configured: Option<ApprovalMode>,
) -> anyhow::Result<ApprovalMode> {
    if let Some(mode) = asked_for.or(configured) {
        return Ok(mode);
    }
    if provisioned_mark().is_some_and(|mark| mark.is_file()) {
        return Ok(ApprovalMode::default());
    }
    let mode = ask(&mut std::io::stdin().lock(), &mut std::io::stdout())?;
    match keep(mode) {
        Ok(file) => println!("Kept as agent.approval in {}.", file.display()),
        // The answer holds for this run, and is asked for again at the next.
        Err(error) => eprintln!("The answer was not kept: {error:#}"),
    }
    Ok(mode)
}

/// Puts the question until it is answered with 1 or 2. An empty line is no
/// answer: neither way of working is chosen by haste.
fn ask(input: &mut impl BufRead, output: &mut impl Write) -> anyhow::Result<ApprovalMode> {
    writeln!(output, "{QUESTION}")?;
    loop {
        write!(output, "1 or 2: ")?;
        output.flush()?;
        let mut line = String::new();
        anyhow::ensure!(
            input.read_line(&mut line).context("reading the answer")? > 0,
            "no answer; choose with --approval manual or --approval auto"
        );
        match line.trim() {
            "1" => return Ok(ApprovalMode::Manual),
            "2" => return Ok(ApprovalMode::Auto),
            _ => {}
        }
    }
}

/// Writes the answer to the person's own configuration file.
fn keep(mode: ApprovalMode) -> anyhow::Result<PathBuf> {
    let file = scope::user_file().context("this system names no configuration directory")?;
    let document = scope::with_value_at(
        scope::read_file(&file)?,
        &["agent".into(), "approval".into()],
        mode.to_string().into(),
    )
    .map_err(anyhow::Error::msg)?;
    scope::write_file(&file, &document)?;
    Ok(file)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn answered(text: &str) -> (anyhow::Result<ApprovalMode>, String) {
        let mut shown = Vec::new();
        let answer = ask(&mut text.as_bytes(), &mut shown);
        (answer, String::from_utf8(shown).unwrap())
    }

    #[test]
    fn each_way_of_working_is_chosen_by_its_number_alone() {
        assert_eq!(answered("1\n").0.unwrap(), ApprovalMode::Manual);
        assert_eq!(answered(" 2 \n").0.unwrap(), ApprovalMode::Auto);
        let (answer, shown) = answered("\nyes\n1\n");
        assert_eq!(answer.unwrap(), ApprovalMode::Manual);
        assert_eq!(shown.matches("1 or 2:").count(), 3, "{shown}");
        assert_eq!(shown.matches("Ask me before").count(), 1, "{shown}");
    }

    #[test]
    fn a_closed_terminal_chooses_nothing_and_says_how_to() {
        let error = answered("").0.unwrap_err().to_string();
        assert!(error.contains("--approval manual"), "{error}");
    }

    #[test]
    fn nobody_is_asked_what_the_command_line_or_the_configuration_says() {
        let (manual, auto) = (Some(ApprovalMode::Manual), Some(ApprovalMode::Auto));
        assert_eq!(resolve(auto, manual).unwrap(), ApprovalMode::Auto);
        assert_eq!(resolve(None, manual).unwrap(), ApprovalMode::Manual);
    }
}
