// Copyright (c) 2026 Martin Schröder <info@swedishembedded.com>
//
// SPDX-License-Identifier: Apache-2.0
//! The capabilities a tool call can exercise: the coarse buckets the kernel
//! reasons about, and the naming conventions that place a tool in one when no
//! registry is at hand. What a state may exercise is [`crate::permissions`]'
//! business; this is only the vocabulary it is written in.

use serde::{Deserialize, Serialize};

/// A coarse capability that a tool/effect exercises. Domain crates map their
/// concrete tools onto these buckets; the kernel reasons only about buckets.
#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug, Serialize, Deserialize)]
pub enum ToolCapability {
    /// Read a file from disk.
    ReadFile,
    /// Write/modify a file on disk.
    WriteFile,
    /// Delete a file.
    DeleteFile,
    /// Execute an arbitrary shell command.
    ExecuteShell,
    /// Access the network.
    NetworkAccess,
    /// Perform a version-control operation (commit, branch, ...).
    GitOperation,
    /// Evaluate a declarative `VerifierSpec` (`Effect::Verify`) against the
    /// real world.
    ///
    /// Read-only: v1's declarative shapes are read-only
    /// (`FileExists`, `FileHash`, `JsonPredicate`, path-jailed; `HttpPredicate`
    /// is a `GET`). There is no `Command`/`UnitTests` shape, so no process
    /// spawning and no write surface - see the verifier vocabulary's module
    /// doc (`sven_vocab::verify`). Still its own bucket, allow-listed only for
    /// the verified-task machine's `Verifying` state: nothing else in the
    /// system has any reason to trigger a verification.
    RunVerifier,
    /// Drive an external physical/virtual device (e.g. an Android phone over
    /// ADB) through a narrow, typed operation set: screenshot, tap, type,
    /// launch/stop an app.
    ///
    /// Deliberately its own bucket rather than [`ToolCapability::ExecuteShell`]:
    /// the risk profile is different (no shell metacharacter injection, no
    /// filesystem/process access on the controlling host - only the specific
    /// verbs a device-control tool exposes reach the device), and a machine
    /// that drives a device should be able to allow this without also
    /// granting arbitrary shell execution.
    ControlDevice,
    /// Start a child agent run (`Effect::InstantiateSubmachine`).
    ///
    /// Gated like a tool so a state starts children only where its policy
    /// says so, and so a child - whose policy is its parent's narrowed - may
    /// start children of its own only if every run above it could. Read-only
    /// in itself: what a child may do is bounded by the
    /// [`ChildRunContract`](crate::contract::ChildRunContract) it inherits,
    /// not by this bucket.
    SpawnChild,
}

impl ToolCapability {
    /// Every capability, for code that reasons over the whole set.
    pub const ALL: [ToolCapability; 9] = [
        ToolCapability::ReadFile,
        ToolCapability::WriteFile,
        ToolCapability::DeleteFile,
        ToolCapability::ExecuteShell,
        ToolCapability::NetworkAccess,
        ToolCapability::GitOperation,
        ToolCapability::RunVerifier,
        ToolCapability::ControlDevice,
        ToolCapability::SpawnChild,
    ];

    /// `true` for a capability that changes nothing outside the run:
    /// reading files, evaluating a read-only verifier, starting a child
    /// (which is held to its own contract). Manual approval asks about every
    /// other one.
    ///
    /// `NetworkAccess` is not read-only: the bucket also holds MCP tools,
    /// whose effect the kernel cannot tell from their name.
    #[must_use]
    pub fn is_read_only(self) -> bool {
        matches!(
            self,
            ToolCapability::ReadFile | ToolCapability::RunVerifier | ToolCapability::SpawnChild
        )
    }
}

/// Whether a call of the tool named `name`, cut off before it finished, may
/// be run again on its own: only a tool whose naming convention places it
/// among the capabilities that read and change nothing (files read, a
/// read-only verifier). A child agent (which may have written), anything
/// that writes, runs commands or reaches the network, and a name no
/// convention covers are never repeated without someone checking first.
#[must_use]
pub fn is_retry_safe_tool(name: &str) -> bool {
    matches!(
        known_capability_for_tool_name(name),
        Some(ToolCapability::ReadFile | ToolCapability::RunVerifier)
    )
}

/// Infers a [`ToolCapability`] from a tool name using naming conventions.
///
/// Used by machines that do not have access to a `ToolRegistry` (e.g.
/// legacy machines that receive `LlmProposedToolCall { name }` and must emit
/// `Effect::CallTool` with a capability).  The mapping is best-effort;
/// `ToolRegistry::capability_of` (which calls `Tool::kernel_capability`) is
/// authoritative when a registry is available. A name no convention covers
/// maps to [`ToolCapability::NetworkAccess`].
#[must_use]
pub fn capability_for_tool_name(name: &str) -> ToolCapability {
    known_capability_for_tool_name(name).unwrap_or(ToolCapability::NetworkAccess)
}

/// The capability a tool name's naming convention names, or `None` for a
/// name no convention covers (an MCP tool, say). A caller deciding whether
/// to allow a call treats `None` as "cannot tell", never as harmless.
#[must_use]
pub fn known_capability_for_tool_name(name: &str) -> Option<ToolCapability> {
    let capability = match name {
        n if n.starts_with("delete_") => ToolCapability::DeleteFile,
        n if n.starts_with("write_") || n.starts_with("edit_") => ToolCapability::WriteFile,
        n if n.starts_with("read_")
            || n.starts_with("find_")
            || n.starts_with("search_")
            || n.starts_with("grep")
            || n.starts_with("list_")
            || n.starts_with("buf_")
            || n.starts_with("context_") =>
        {
            ToolCapability::ReadFile
        }
        n if n.starts_with("shell") || n.starts_with("run_terminal") || n.starts_with("gdb") => {
            ToolCapability::ExecuteShell
        }
        n if n.starts_with("web_") || n.starts_with("fetch") => ToolCapability::NetworkAccess,
        n if n.starts_with("git_") => ToolCapability::GitOperation,
        _ => return None,
    };
    Some(capability)
}

#[cfg(test)]
mod retry_tests {
    use super::*;

    #[test]
    fn only_a_tool_that_only_reads_is_safe_to_run_again() {
        for safe in ["read_file", "grep", "search_codebase", "list_dir"] {
            assert!(is_retry_safe_tool(safe), "{safe}");
        }
        for unsafe_ in [
            "shell",
            "write_file",
            "edit_file",
            "delete_file",
            "web_fetch",
            "git_commit",
            "task",
            "github__create_issue",
        ] {
            assert!(!is_retry_safe_tool(unsafe_), "{unsafe_}");
        }
    }
}
