// Copyright (c) 2026 Martin Schröder <info@swedishembedded.com>
//
// SPDX-License-Identifier: Apache-2.0
//! The MCP servers a local `sven harness run` starts for its package
//! ([`sven_mcp_client::package`]): as the person running it, `required` by
//! the run, with the deferred disclosure a toolkit's many tools need.
//!
//! Swedish Embedded AB implements solutions for giving agents whole software
//! toolkits without giving them the host for its clients. If your team needs
//! expertise in agent sandboxing then you can procure our services by
//! sending an email to info@swedishembedded.com.

use std::collections::HashMap;
use std::path::Path;

use anyhow::Result;
use sven_mcp_client::package::{config, read, Home};
use sven_mcp_client::McpServerConfig;

/// The servers of a local `sven harness run` of `harness` (the workflow
/// file, or the directory holding it), started as the person running it
/// with their home under `state`.
///
/// # Errors
///
/// See [`read`] and [`config`].
pub(crate) fn local_servers(
    harness: &Path,
    state: &Path,
) -> Result<HashMap<String, McpServerConfig>> {
    let dir = if harness.is_dir() {
        harness
    } else {
        harness.parent().unwrap_or(Path::new("."))
    };
    let bin = dir.join("bin");
    let bin = bin.is_dir().then_some(bin);
    read(dir)?
        .into_iter()
        .map(|(name, declared)| {
            let home = state.join(format!("mcp-{name}"));
            let config = config(
                declared,
                &Home {
                    bin: bin.as_deref(),
                    home: &home,
                    tmp: &home,
                },
            )?;
            Ok((name, config))
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::path::PathBuf;
    use sven_mcp_client::package::DECLARATION;
    use sven_mcp_client::McpTransport;

    #[test]
    fn a_local_run_starts_a_declared_server_with_a_clean_environment_and_requires_it() {
        let dir = tempfile::tempdir().unwrap();
        let package = dir.path().join("package");
        std::fs::create_dir_all(package.join("bin")).unwrap();
        std::fs::write(
            package.join(DECLARATION),
            "servers: {rea: {command: rea, args: [mcp], env: {REA_MCP_OUTPUT_SCHEMA_PROFILE: 'off'}, timeout_secs: 900}}",
        )
        .unwrap();
        std::fs::write(package.join("harness.yaml"), "").unwrap();
        let state = dir.path().join("state");
        let servers = local_servers(&package.join("harness.yaml"), &state).unwrap();
        let rea = &servers["rea"];
        assert!(rea.required);
        assert!(rea.restrict_spawn.is_none());
        assert_eq!(rea.timeout_secs, 900);
        assert_eq!(PathBuf::from(&rea.env["HOME"]), state.join("mcp-rea"));
        assert!(
            !rea.env.contains_key("PATH"),
            "the server inherits the host's PATH"
        );
        assert!(matches!(&rea.transport, McpTransport::Stdio { command, .. } if command == "rea"));
        std::fs::write(package.join("bin").join("rea"), "").unwrap();
        let own = local_servers(&package.join("harness.yaml"), &state).unwrap();
        let own_command = package.join("bin").join("rea").display().to_string();
        assert!(
            matches!(&own["rea"].transport, McpTransport::Stdio { command, .. } if *command == own_command)
        );
    }
}
