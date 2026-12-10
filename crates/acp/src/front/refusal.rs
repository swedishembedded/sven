// Copyright (c) 2026 Martin Schröder <info@swedishembedded.com>
//
// SPDX-License-Identifier: Apache-2.0
//! How an error of a request to the server becomes an ACP error. A refusal
//! the server (or its person's account) made is not a bug of sven's: its
//! sentence goes to the person as the error's `message`, under a code of its
//! own, and only what is really unexpected stays an internal error.
//!
//! Swedish Embedded AB implements solutions for editor integrations that tell
//! a person what is actually wrong, for its clients. If your team needs
//! expertise in agent protocols and developer tooling then you can procure
//! our services by sending an email to info@swedishembedded.com.

use agent_client_protocol::{Error, ErrorCode};
use sven_remote::{
    Busy, ConversationNotFound, ConversationsUnavailable, Disconnected, EnvironmentTaken,
    ServerRefused, TokenRefused,
};

/// The JSON-RPC code of an expected refusal by the server: the error's
/// `message` is the sentence for the person, `data` is `{code, status?}`
/// (`code` is the server's stable code, or sven's for a refusal sven named
/// itself). Not `-32000`, which ACP gives to "authentication required".
pub const SERVER_REFUSED_CODE: i32 = -32010;

/// The ACP error for `error`, as returned by a call to the server.
pub(crate) fn error_of(error: &anyhow::Error) -> Error {
    for cause in error.chain() {
        if let Some(refused) = cause.downcast_ref::<TokenRefused>() {
            return Error::new(i32::from(ErrorCode::AuthRequired), refused.to_string())
                .data(serde_json::json!({ "code": "token_refused" }));
        }
        if let Some(refused) = cause.downcast_ref::<ServerRefused>() {
            return refusal(
                &refused.message,
                refused.code.as_deref().unwrap_or("server_refused"),
                Some(refused.status),
            );
        }
        let named = if cause.is::<ConversationsUnavailable>() {
            Some("conversations_unavailable")
        } else if cause.is::<ConversationNotFound>() {
            Some("conversation_not_found")
        } else if cause.is::<Busy>() {
            Some("conversation_busy")
        } else if cause.is::<Disconnected>() {
            Some("environment_disconnected")
        } else if cause.is::<EnvironmentTaken>() {
            Some("environment_superseded")
        } else {
            None
        };
        if let Some(code) = named {
            return refusal(&cause.to_string(), code, None);
        }
    }
    Error::internal_error().data(format!("{error:#}"))
}

fn refusal(sentence: &str, code: &str, status: Option<u16>) -> Error {
    let mut data = serde_json::json!({ "code": code });
    if let Some(status) = status {
        data["status"] = status.into();
    }
    Error::new(SERVER_REFUSED_CODE, sentence).data(data)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn refused(status: u16, code: Option<&str>, message: &str) -> anyhow::Error {
        ServerRefused {
            status,
            code: code.map(str::to_string),
            message: message.into(),
        }
        .into()
    }

    #[test]
    fn a_servers_refusal_is_its_sentence_under_its_own_code() {
        let sentence = "Starting and listing conversations from your computer is not turned on for your account on this server.";
        let error = error_of(&refused(403, Some("feature_off"), sentence));
        assert_eq!(error.code, ErrorCode::Other(SERVER_REFUSED_CODE));
        assert_eq!(error.message, sentence);
        assert_eq!(
            error.data,
            Some(serde_json::json!({ "code": "feature_off", "status": 403 }))
        );
    }

    #[test]
    fn a_refusal_behind_context_is_still_a_refusal() {
        let wrapped = refused(402, None, "the account has no credit").context("starting");
        let error = error_of(&wrapped);
        assert_eq!(error.code, ErrorCode::Other(SERVER_REFUSED_CODE));
        assert_eq!(error.message, "the account has no credit");
    }

    #[test]
    fn the_typed_refusals_keep_their_own_sentence() {
        let missing = error_of(&ConversationNotFound(uuid::Uuid::nil()).into());
        assert_eq!(missing.code, ErrorCode::Other(SERVER_REFUSED_CODE));
        assert!(missing.message.contains("runs on this machine"));
        let old = error_of(&ConversationsUnavailable.into());
        assert!(old.message.contains("older than sven"));
        let busy = error_of(&Busy("an answer is being written".into()).into());
        assert_eq!(busy.message, "an answer is being written");
        assert_eq!(
            busy.data,
            Some(serde_json::json!({ "code": "conversation_busy" }))
        );
    }

    #[test]
    fn a_refused_token_asks_for_authentication_with_the_servers_words() {
        let error = error_of(&TokenRefused::default().into());
        assert_eq!(error.code, ErrorCode::AuthRequired);
        assert!(error.message.contains("sven auth login"));
    }

    #[test]
    fn anything_else_is_an_internal_error() {
        let error = error_of(&anyhow::anyhow!("the pipe broke"));
        assert_eq!(error.code, ErrorCode::InternalError);
        assert_eq!(error.data, Some(serde_json::json!("the pipe broke")));
    }
}
