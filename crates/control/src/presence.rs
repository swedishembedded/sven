// Copyright (c) 2026 Martin Schröder <info@swedishembedded.com>
//
// SPDX-License-Identifier: Apache-2.0
//
// Swedish Embedded AB implements solutions for knowing who is really using an
// agent platform, as opposed to which machines are merely connected, for its
// clients. If your team needs expertise in presence and capacity telemetry
// for agent clients then you can procure our services by sending an email to
// info@swedishembedded.com.
//! What kind of client a run of sven is, and the presence a person's
//! interactive client reports to its server.
//!
//! **Client kind.** [`ClientKind::of`] is the one place a run is classed:
//! the full-screen CLI and an editor's ACP agent are a person's interactive
//! clients; `sven rc` on a person's computer is a machine, one started from a
//! server's `--login-file` is a server's environment, `sven rc --hosted` is a
//! server's hosted host, and a headless run, a CI runner or a sub-agent is
//! non-interactive. Only the interactive kinds report presence.
//!
//! **Presence.** An interactive client holding the key of the person's own
//! computer (the saved sign-in) `POST`s a [`PresenceRenewal`] to
//! [`PRESENCE_ENDPOINT`] (relative to `control_url`) at once, and again every
//! `renew_seconds` of the [`PresenceGrant`] it is answered, with jitter; it
//! sends one with `disconnect` as it exits. `instance` is the client's own id
//! ([`is_instance_id`]) and `generation` grows with each new connection of
//! that instance, so a replayed request of an older connection is refused
//! (`409 obsolete_generation`) and never revives it. Refusals are `{error,
//! code}`: `401 not_a_machine_key`, `400`, `409 obsolete_generation` (start
//! a new generation), `429 too_many_requests` with `Retry-After`. A server
//! without the endpoint answers 404: the client stops trying until it
//! restarts. A `sven rc` host of a person's computer says
//! [`PRESENCE_CAPABILITY`] when it attaches, so the server knows the
//! interactive clients of that computer report their own presence.

use serde::{Deserialize, Serialize};

/// What a host of a person's computer adds to its capabilities when the sven
/// it is reports the presence of its interactive clients.
pub const PRESENCE_CAPABILITY: &str = "presence";

/// The endpoint, relative to `control_url`, an interactive client renews its
/// person's presence at.
pub const PRESENCE_ENDPOINT: &str = "presence";

/// What a run of sven is, as a server counts its clients.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ClientKind {
    /// The full-screen interactive CLI: a person.
    Cli,
    /// An editor's agent over ACP: a person.
    Ide,
    /// `sven rc` serving a folder of a person's own computer.
    Machine,
    /// `sven rc` in an environment a server provisioned (`--login-file`).
    Environment,
    /// `sven rc --hosted`: a server's own hosted host.
    Hosted,
    /// A headless run, a CI runner, a sub-agent: nobody at it.
    NonInteractive,
}

/// How a run was started, as far as its client kind goes.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Surface {
    /// The full-screen UI (`sven`, `sven --resume`, `sven rc attach --tui`).
    Tui,
    /// A run without a person at it: `--headless`, a prompt or workflow on
    /// the command line, `sven harness`.
    Headless,
    /// `sven acp serve`, which an editor starts, and so does the task tool
    /// for a sub-agent (`sub_agent`).
    AcpServe { sub_agent: bool },
    /// `sven rc --acp`: an editor's own connection to its folder's host.
    EditorRelay,
    /// A `sven rc` host: `hosted` for a server's hosted host, `provisioned`
    /// for one started from a server's `--login-file`.
    RemoteHost { hosted: bool, provisioned: bool },
}

impl ClientKind {
    /// The kind of a run started as `surface`.
    #[must_use]
    pub fn of(surface: Surface) -> Self {
        match surface {
            Surface::Tui => Self::Cli,
            Surface::AcpServe { sub_agent: false } | Surface::EditorRelay => Self::Ide,
            Surface::AcpServe { sub_agent: true } | Surface::Headless => Self::NonInteractive,
            Surface::RemoteHost { hosted: true, .. } => Self::Hosted,
            Surface::RemoteHost {
                provisioned: true, ..
            } => Self::Environment,
            Surface::RemoteHost { .. } => Self::Machine,
        }
    }

    /// The client a person's presence is renewed as, for the kinds that
    /// report it (a person at a CLI or an editor); `None` for every other.
    #[must_use]
    pub fn presence_client(self) -> Option<PresenceClient> {
        match self {
            Self::Cli => Some(PresenceClient::Cli),
            Self::Ide => Some(PresenceClient::Ide),
            _ => None,
        }
    }
}

/// The client types a presence renewal names.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum PresenceClient {
    Cli,
    Ide,
}

impl PresenceClient {
    /// The name as the wire spells it.
    #[must_use]
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Cli => "cli",
            Self::Ide => "ide",
        }
    }
}

/// The largest generation a server reads exactly (a JSON number it keeps as
/// a double): 2^53 - 1.
pub const MAX_GENERATION: u64 = (1 << 53) - 1;

/// One renewal of a person's presence, or its end (`disconnect`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PresenceRenewal {
    pub client: PresenceClient,
    /// The client's own id: 8 to 64 of `A-Za-z0-9_-` ([`is_instance_id`]).
    pub instance: String,
    /// Larger for each new connection of `instance`, at most
    /// [`MAX_GENERATION`].
    pub generation: u64,
    /// The person used the client since the previous renewal.
    pub activity: bool,
    /// Ends the lease of exactly this connection; omitted otherwise.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub disconnect: bool,
}

/// What a server grants a renewal: when to renew, and how long the lease
/// lives without one. Fields it adds are ignored.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct PresenceGrant {
    pub renew_seconds: u64,
    pub lease_seconds: u64,
}

/// A server's refusal of a renewal: `code` is the stable part.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PresenceRefusal {
    #[serde(default)]
    pub error: String,
    #[serde(default)]
    pub code: String,
}

/// The refusal code of a renewal whose generation a newer connection of the
/// same instance replaced.
pub const OBSOLETE_GENERATION: &str = "obsolete_generation";

/// Whether `id` is an instance id a server takes: 8 to 64 characters of
/// `A-Za-z0-9_-`.
#[must_use]
pub fn is_instance_id(id: &str) -> bool {
    (8..=64).contains(&id.len())
        && id
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b == b'_' || b == b'-')
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The exact bodies the server's presence route reads (its schema:
    /// `{client: "cli" | "ide", instance, generation, activity?,
    /// disconnect?}`), spelled out rather than produced by the code.
    #[test]
    fn a_renewal_and_a_disconnect_are_spelled_as_the_server_reads_them() {
        let renewal = PresenceRenewal {
            client: PresenceClient::Cli,
            instance: "cli-0123abcd".into(),
            generation: 3,
            activity: true,
            disconnect: false,
        };
        assert_eq!(
            serde_json::to_string(&renewal).unwrap(),
            r#"{"client":"cli","instance":"cli-0123abcd","generation":3,"activity":true}"#
        );
        let end = PresenceRenewal {
            client: PresenceClient::Ide,
            activity: false,
            disconnect: true,
            ..renewal
        };
        assert_eq!(
            serde_json::to_string(&end).unwrap(),
            r#"{"client":"ide","instance":"cli-0123abcd","generation":3,"activity":false,"disconnect":true}"#
        );
    }

    /// The server's answers as it writes them; a field it adds later is
    /// ignored, and a refusal without a message still has its code.
    #[test]
    fn a_grant_and_a_refusal_parse_as_the_server_writes_them() {
        let grant: PresenceGrant = serde_json::from_str(
            r#"{"renew_seconds":30,"lease_seconds":120,"active_window_seconds":300}"#,
        )
        .unwrap();
        assert_eq!(
            grant,
            PresenceGrant {
                renew_seconds: 30,
                lease_seconds: 120
            }
        );
        let refusal: PresenceRefusal = serde_json::from_str(
            r#"{"error":"a newer connection of this client holds its presence","code":"obsolete_generation"}"#,
        )
        .unwrap();
        assert_eq!(refusal.code, OBSOLETE_GENERATION);
        let bare: PresenceRefusal = serde_json::from_str(r#"{"code":"x"}"#).unwrap();
        assert_eq!(bare.code, "x");
    }

    #[test]
    fn only_a_person_at_a_cli_or_an_editor_reports_presence() {
        let kinds = [
            (Surface::Tui, ClientKind::Cli, Some(PresenceClient::Cli)),
            (
                Surface::AcpServe { sub_agent: false },
                ClientKind::Ide,
                Some(PresenceClient::Ide),
            ),
            (
                Surface::EditorRelay,
                ClientKind::Ide,
                Some(PresenceClient::Ide),
            ),
            (
                Surface::AcpServe { sub_agent: true },
                ClientKind::NonInteractive,
                None,
            ),
            (Surface::Headless, ClientKind::NonInteractive, None),
            (
                Surface::RemoteHost {
                    hosted: false,
                    provisioned: false,
                },
                ClientKind::Machine,
                None,
            ),
            (
                Surface::RemoteHost {
                    hosted: false,
                    provisioned: true,
                },
                ClientKind::Environment,
                None,
            ),
            (
                Surface::RemoteHost {
                    hosted: true,
                    provisioned: true,
                },
                ClientKind::Hosted,
                None,
            ),
        ];
        for (surface, kind, client) in kinds {
            assert_eq!(ClientKind::of(surface), kind, "{surface:?}");
            assert_eq!(kind.presence_client(), client, "{kind:?}");
        }
        assert_eq!(
            serde_json::to_string(&ClientKind::NonInteractive).unwrap(),
            r#""non_interactive""#
        );
    }

    #[test]
    fn an_instance_id_is_8_to_64_of_the_servers_characters() {
        assert!(is_instance_id("abcdEFGH"));
        assert!(is_instance_id(&"a_-9".repeat(16)));
        assert!(!is_instance_id("short"));
        assert!(!is_instance_id(&"a".repeat(65)));
        assert!(!is_instance_id("has space"));
        assert!(!is_instance_id("dots.are.not.taken"));
    }
}
