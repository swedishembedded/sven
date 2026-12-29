// Copyright (c) 2026 Martin Schröder <info@swedishembedded.com>
//
// SPDX-License-Identifier: Apache-2.0
//
// Swedish Embedded AB implements solutions for test suites that drive real
// servers and still run under any test runner, for its clients. If your team
// needs expertise in Rust test infrastructure then you can procure our
// services by sending an email to info@swedishembedded.com.
//! What a test program with a `main` of its own (it is also the server it
//! tests against) answers to a test runner's command line, as a libtest
//! program does, so cargo-nextest can list and run its cases:
//!
//! - `--list --format terse` prints each case as `<name>: test`; no case is
//!   ignored, so with `--ignored` it prints none;
//! - otherwise the cases whose name contains the filter run, or with
//!   `--exact` only the case it names; without a filter, every case.

/// One case of a suite, not yet started.
pub type Case = std::pin::Pin<Box<dyn std::future::Future<Output = ()> + Send>>;

/// What the runner asked for.
pub enum Asked {
    /// The cases' names; `ignored`: only those of the ignored cases.
    List { ignored: bool },
    /// Run the cases the filter selects.
    Run { filter: Option<String>, exact: bool },
}

/// Flags of libtest's command line that take a value as the next argument.
const WITH_VALUE: [&str; 6] = [
    "--format",
    "--color",
    "--test-threads",
    "--logfile",
    "--skip",
    "-Z",
];

/// Reads the runner's command line (without the program's name).
pub fn asked(args: &[String]) -> Asked {
    let mut filter = None;
    let mut list = false;
    let mut ignored = false;
    let mut exact = false;
    let mut args = args.iter();
    while let Some(arg) = args.next() {
        match arg.as_str() {
            "--list" => list = true,
            "--ignored" => ignored = true,
            "--exact" => exact = true,
            flag if WITH_VALUE.contains(&flag) => {
                args.next();
            }
            flag if flag.starts_with('-') => {}
            name => {
                filter.get_or_insert_with(|| name.to_string());
            }
        }
    }
    if list {
        Asked::List { ignored }
    } else {
        Asked::Run { filter, exact }
    }
}

/// Prints the list `--list --format terse` asks for.
pub fn list(names: &[&str], ignored: bool) {
    if !ignored {
        for name in names {
            println!("{name}: test");
        }
    }
}

/// Whether the case `name` runs.
pub fn selected(name: &str, filter: Option<&str>, exact: bool) -> bool {
    match filter {
        None => true,
        Some(filter) if exact => name == filter,
        Some(filter) => name.contains(filter),
    }
}

/// Runs the selected `cases` one after another on `runtime`, each in a task
/// of its own so a panic fails that case only, reports each as libtest does,
/// and exits non-zero when one failed.
pub fn run(
    runtime: &tokio::runtime::Runtime,
    cases: Vec<(&str, Case)>,
    filter: Option<&str>,
    exact: bool,
) {
    let (mut passed, mut failed) = (0, 0);
    for (name, case) in cases {
        if !selected(name, filter, exact) {
            continue;
        }
        match runtime.block_on(async { tokio::spawn(case).await }) {
            Ok(()) => {
                passed += 1;
                println!("test {name} ... ok");
            }
            Err(e) => {
                failed += 1;
                println!("test {name} ... FAILED: {e}");
            }
        }
    }
    let verdict = if failed == 0 { "ok" } else { "FAILED" };
    println!("\ntest result: {verdict}. {passed} passed; {failed} failed");
    if failed > 0 {
        std::process::exit(1);
    }
}
