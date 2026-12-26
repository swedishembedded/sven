// Copyright (c) 2026 Martin Schröder <info@swedishembedded.com>
//
// SPDX-License-Identifier: Apache-2.0
//! The errors a host's requests to its server end in that its caller tells
//! apart: each says what the person can do about it.

use uuid::Uuid;

/// The server no longer accepts the host's token: revoked, or never valid.
/// Retrying cannot help; the person signs in again.
#[derive(Debug, Default)]
pub struct TokenRefused {
    /// The server's own sentence, when it sent one.
    pub server_said: Option<String>,
}

impl std::fmt::Display for TokenRefused {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("the server does not accept this host's token")?;
        if let Some(said) = &self.server_said {
            write!(f, " ({})", said.trim_end_matches('.'))?;
        }
        f.write_str("; sign in again with `sven auth login`")
    }
}

impl std::error::Error for TokenRefused {}

/// The server refused a request and said why: its own sentence for the
/// person, and the stable `code` it may have sent with it. Shown as it is;
/// the client never rewords or guesses a server's reason.
#[derive(Debug)]
pub struct ServerRefused {
    pub status: u16,
    pub code: Option<String>,
    pub message: String,
}

impl std::fmt::Display for ServerRefused {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.message)
    }
}

impl std::error::Error for ServerRefused {}

/// The server has no routes for this computer's own conversations at all: it
/// answered a bare 404 with no `code`, as a server older than those routes
/// does. (A server that has them says why it refuses, as [`ServerRefused`].)
#[derive(Debug)]
pub struct ConversationsUnavailable;

impl std::fmt::Display for ConversationsUnavailable {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(
            "this server is older than sven's connected-computer conversations; update the server",
        )
    }
}

impl std::error::Error for ConversationsUnavailable {}

/// Another live `sven rc` holds the environment of this directory, or took
/// it over from this one, which must stop; the reason is the server's.
#[derive(Debug)]
pub struct EnvironmentTaken(pub String);

impl std::fmt::Display for EnvironmentTaken {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.0)
    }
}

impl std::error::Error for EnvironmentTaken {}

/// The server knows no conversation by this id that runs on this host.
#[derive(Debug)]
pub struct ConversationNotFound(pub Uuid);

impl std::fmt::Display for ConversationNotFound {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "no conversation {} runs on this machine", self.0)
    }
}

impl std::error::Error for ConversationNotFound {}

/// The server did not take the message now (an answer is being written);
/// the reason is the server's.
#[derive(Debug)]
pub struct Busy(pub String);

impl std::fmt::Display for Busy {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.0)
    }
}

impl std::error::Error for Busy {}

/// The machine the conversation runs on is not connected, so the server
/// stored nothing; the reason says where to run `sven rc` to reconnect it.
#[derive(Debug)]
pub struct Disconnected(pub String);

impl std::fmt::Display for Disconnected {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.0)
    }
}

impl std::error::Error for Disconnected {}

/// A command the server sent that this host cannot read (one of a newer
/// protocol, or malformed). Reconnecting resends it from the same place, so
/// a host that stops at it never moves on: it skips it by its `seq`.
#[derive(Debug)]
pub struct UnreadableCommand {
    /// The command's position in the stream, when the payload still says.
    pub seq: Option<u64>,
    pub(super) reason: String,
}

impl std::fmt::Display for UnreadableCommand {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "an unreadable command ({})", self.reason)
    }
}

impl std::error::Error for UnreadableCommand {}

/// A server's answer that it will not admit this host (`409`, `429` or a
/// `403` with a reason), as a program that supervises hosts reads it from the
/// error that ended one.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AdmissionRefusal {
    pub status: u16,
    /// The server's own sentence.
    pub reason: String,
}

/// The admission answer in `error`'s chain, if it ended with one: another
/// live host holds the environment (409), or the server refused with
/// `403`/`409`/`429` and said why. A revoked token is not one.
#[must_use]
pub fn admission_refusal(error: &anyhow::Error) -> Option<AdmissionRefusal> {
    if let Some(taken) = error.downcast_ref::<EnvironmentTaken>() {
        return Some(AdmissionRefusal {
            status: 409,
            reason: taken.to_string(),
        });
    }
    let refused = error.downcast_ref::<ServerRefused>()?;
    matches!(refused.status, 403 | 409 | 429).then(|| AdmissionRefusal {
        status: refused.status,
        reason: refused.message.clone(),
    })
}

/// What the request a refused response answers was about, which decides what
/// a 404 and a 409 mean.
#[derive(Clone, Copy)]
pub(super) enum Subject {
    /// This host's environment and its own routes (attach, events, commands).
    Environment,
    /// The collection of the host's conversations: list, start, models.
    Conversations,
    /// One conversation of this host.
    Conversation(Uuid),
}

/// What a non-success response said: the server's `{error, code}` refusal.
struct Refusal {
    status: u16,
    code: Option<String>,
    error: Option<String>,
}

impl Refusal {
    async fn read(response: reqwest::Response) -> Self {
        let status = response.status().as_u16();
        let body = response.json::<serde_json::Value>().await.ok();
        let field = |name: &str| {
            body.as_ref()
                .and_then(|body| body.get(name)?.as_str().map(str::to_string))
        };
        Self {
            status,
            code: field("code"),
            error: field("error"),
        }
    }

    fn is(&self, code: &str) -> bool {
        self.code.as_deref() == Some(code)
    }

    fn taken(self) -> EnvironmentTaken {
        EnvironmentTaken(
            self.error
                .unwrap_or_else(|| "another sven rc holds this environment".into()),
        )
    }
}

/// The typed error for a non-success `response`, read once: what the caller
/// tells apart ([`TokenRefused`], [`ConversationNotFound`], [`Busy`],
/// [`Disconnected`], [`EnvironmentTaken`], [`ConversationsUnavailable`]) with
/// the server's sentence where it sent one, and [`ServerRefused`] for every
/// other refusal. `doing` names the call for the sentence of a refusal that
/// came with no body of its own.
///
/// A 403 that carries a `code` is a refusal with a reason (a feature that is
/// off), not a revoked token; only a bare 403 is read as the token's.
pub(super) async fn refusal_error(
    response: reqwest::Response,
    subject: Subject,
    doing: &str,
) -> anyhow::Error {
    let refusal = Refusal::read(response).await;
    match (refusal.status, subject) {
        (401, _) => token_refused(refusal),
        (403, _) if refusal.code.is_none() => token_refused(refusal),
        (409, _) if refusal.is("environment_superseded") => refusal.taken().into(),
        (409, Subject::Environment) if !refusal.is("journal_not_advertised") => {
            refusal.taken().into()
        }
        (409, Subject::Conversations) if !refusal.is("id_unavailable") => refusal.taken().into(),
        (409, Subject::Conversation(_)) if refusal.is("environment_disconnected") => Disconnected(
            refusal
                .error
                .unwrap_or_else(|| "the machine is not connected".into()),
        )
        .into(),
        (409, Subject::Conversation(_)) => Busy(
            refusal
                .error
                .unwrap_or_else(|| "the conversation is busy".into()),
        )
        .into(),
        (404, Subject::Conversation(id))
            if refusal.code.is_none() || refusal.is("conversation_not_found") =>
        {
            ConversationNotFound(id).into()
        }
        (404, Subject::Conversations) if refusal.code.is_none() => ConversationsUnavailable.into(),
        _ => ServerRefused {
            message: refusal
                .error
                .unwrap_or_else(|| format!("{doing} answered {}", refusal.status)),
            status: refusal.status,
            code: refusal.code,
        }
        .into(),
    }
}

fn token_refused(refusal: Refusal) -> anyhow::Error {
    TokenRefused {
        server_said: refusal.error,
    }
    .into()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_an_admission_answer_is_an_admission_refusal() {
        let refused = |status| -> anyhow::Error {
            ServerRefused {
                status,
                code: None,
                message: "no room".into(),
            }
            .into()
        };
        for status in [403, 409, 429] {
            assert_eq!(
                admission_refusal(&refused(status)),
                Some(AdmissionRefusal {
                    status,
                    reason: "no room".into()
                })
            );
        }
        assert_eq!(admission_refusal(&refused(400)), None);
        assert_eq!(admission_refusal(&refused(404)), None);
        let taken: anyhow::Error = EnvironmentTaken("held elsewhere".into()).into();
        assert_eq!(admission_refusal(&taken).map(|a| a.status), Some(409));
        let revoked: anyhow::Error = TokenRefused::default().into();
        assert_eq!(admission_refusal(&revoked), None);
    }
}
