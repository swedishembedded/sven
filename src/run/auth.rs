// Copyright (c) 2026 Martin Schröder <info@swedishembedded.com>
//
// SPDX-License-Identifier: Apache-2.0
//! `sven auth`: store, list and forget hosted providers' keys
//! (`sven_model_drivers::credentials`), and sign in to a remote-control
//! server (`sven_remote::login`).

#[cfg(feature = "network")]
use std::rc::Rc;

use crate::cli::AuthCommands;
use crate::run::secret::read_secret;

/// `sven auth login --json` (see [`crate::run::auth_json`]): every outcome,
/// a failure too, is an event; a failure also ends the process unsuccessfully.
#[cfg(feature = "network")]
async fn login_json(server: &str, name: &str, paste: bool) -> anyhow::Result<()> {
    use crate::run::auth_json::{stdout, JsonTerminal};
    let emit = stdout();
    let say = Rc::clone(&emit);
    let mut terminal = JsonTerminal::new(
        paste,
        Rc::clone(&emit),
        tokio::io::BufReader::new(tokio::io::stdin()),
    );
    let cancel = async {
        if tokio::signal::ctrl_c().await.is_err() {
            std::future::pending::<()>().await;
        }
    };
    let signed_in = sven_remote::login::sign_in_with(
        server,
        name,
        move |line| say(serde_json::json!({ "event": "message", "text": line })),
        &mut terminal,
        sven_remote::login::SignInOptions::sven(),
        cancel,
        |login| sven_remote::login::save(login).map(drop),
    )
    .await;
    match signed_in {
        Ok(login) => {
            emit(serde_json::json!({
                "event": "signed_in",
                "server": login.server,
                "name": login.workspace_name,
                "account": login.account,
            }));
            Ok(())
        }
        Err(e) => {
            emit(serde_json::json!({ "event": "error", "message": format!("{e:#}") }));
            Err(e)
        }
    }
}

pub(crate) async fn run_auth_command(command: &AuthCommands) -> anyhow::Result<()> {
    use sven_model_drivers::credentials;
    match command {
        AuthCommands::Set { provider, key_file } => {
            let Some(meta) = sven_model::get_driver(provider) else {
                anyhow::bail!("unknown provider {provider:?}; `sven list-providers` lists them");
            };
            anyhow::ensure!(
                provider != "brain",
                "brain needs no stored key: sven reads it from the connection record a running `brain serve` publishes"
            );
            anyhow::ensure!(
                meta.default_base_url.is_some(),
                "{provider} has no endpoint of its own (its base_url is configured), so its key is configured with it: \
                 give `api_key_file` beside the `base_url`"
            );
            if !meta.requires_api_key {
                eprintln!("note: {provider} does not require a key; storing it anyway");
            }
            let key = match key_file {
                Some(file) => std::fs::read_to_string(file)
                    .map_err(|e| anyhow::anyhow!("{}: {e}", file.display()))?,
                None => read_secret(&format!("{} key: ", meta.name))?,
            };
            let file = credentials::set(provider, &key)?;
            println!(
                "stored the {provider} key in {}; `{provider}/<model>` now uses it",
                file.display()
            );
        }
        AuthCommands::List => {
            let stored = credentials::providers();
            if stored.is_empty() {
                println!("no stored keys; `sven auth set <provider>` stores one");
            }
            for provider in stored {
                println!("{provider}");
            }
            #[cfg(feature = "network")]
            if let Some(login) = sven_remote::login::load()? {
                println!(
                    "remote control: {} as \"{}\" for {}",
                    login.server, login.workspace_name, login.account
                );
            }
        }
        AuthCommands::Remove { provider } => {
            if credentials::remove(provider)? {
                println!("forgot the {provider} key");
            } else {
                println!("no key was stored for {provider}");
            }
        }
        #[cfg(feature = "network")]
        AuthCommands::Login {
            server,
            name,
            no_browser,
            json: true,
        } => {
            let name = name
                .clone()
                .unwrap_or_else(sven_remote::login::machine_name);
            login_json(server, &name, *no_browser).await?;
        }
        #[cfg(feature = "network")]
        AuthCommands::Login {
            server,
            name,
            no_browser,
            json: false,
        } => {
            let name = name
                .clone()
                .unwrap_or_else(sven_remote::login::machine_name);
            let login =
                sven_remote::login::sign_in(server, &name, *no_browser, |line| println!("{line}"))
                    .await?;
            println!(
                "Authentication successful. Signed in to {} as \"{}\" for {}. \
                 Run `sven rc` to take sessions.",
                login.server, login.workspace_name, login.account
            );
            println!(
                "Its models are yours here too: `sven` starts with your account's default model, \
                 `sven list-models` shows the others, `--model sven/<model>` uses one, and web \
                 search runs through it."
            );
        }
        #[cfg(feature = "network")]
        AuthCommands::Logout => {
            // Earlier versions also stored the sign-in's key as the sven
            // provider's; that copy goes with it.
            if let Some(login) = sven_remote::login::load()? {
                let provider = sven_model_drivers::sven_service::PROVIDER;
                if credentials::get(provider).as_deref() == Some(login.token.as_str()) {
                    credentials::remove(provider)?;
                }
            }
            if sven_remote::login::forget()? {
                println!("signed out of remote control");
            } else {
                println!("not signed in to remote control");
            }
        }
    }
    Ok(())
}
