// Copyright (c) 2026 Martin Schröder <info@swedishembedded.com>
//
// SPDX-License-Identifier: Apache-2.0
//! The ACP requests a host front answers. Conversations live at the host's
//! server: the front lists and starts them there, posts the person's
//! messages there (the server orders them with everything else and asks the
//! host to answer), and waits for the turn the server opened to end.

use std::cell::RefCell;
use std::collections::HashMap;
use std::rc::Rc;

use agent_client_protocol::{
    AgentCapabilities, AuthMethod, AuthMethodAgent, AuthenticateRequest, AuthenticateResponse,
    CancelNotification, Error, ExtNotification, ExtRequest, ExtResponse, InitializeRequest,
    InitializeResponse, ListSessionsRequest, ListSessionsResponse, LoadSessionRequest,
    LoadSessionResponse, NewSessionRequest, NewSessionResponse, PromptCapabilities, PromptRequest,
    PromptResponse, Result as AcpResult, SessionCapabilities, SessionInfo, SessionListCapabilities,
    StopReason,
};
use sven_bootstrap::task_tool::{CancelToolParams, CANCEL_TOOL_METHOD};
use sven_control::remote::NewConversation;
use sven_control::ControlCommand;
use sven_remote::HostLink;
use tokio::sync::oneshot;
use uuid::Uuid;

use super::signin::{SignIn, SIGN_IN_METHOD};
use super::watch::{Ending, Watch};
use super::{ToClient, MODELS_METHOD, SET_MODEL_METHOD, SVEN_EVENTS_META_KEY};

const SVEN_VERSION: &str = env!("CARGO_PKG_VERSION");

/// The state the requests share with the task that watches the host.
pub(crate) struct Shared {
    pub(crate) watch: Watch,
    /// Prompts waiting for the turn their message opened, by answer id.
    pub(crate) waiters: HashMap<String, oneshot::Sender<Ending>>,
    /// The turn running in each session, as far as this client started it.
    pub(crate) running: HashMap<Uuid, String>,
    /// The model the person chose for each session, sent with its next
    /// messages ([`SET_MODEL_METHOD`]).
    pub(crate) models: HashMap<Uuid, String>,
    /// The dictation running for the client, if any.
    pub(crate) dictation: super::voice::Dictation,
    /// The environment tools this client lent the host, withdrawn when it
    /// goes ([`super::ENVIRONMENT_TOOLS_METHOD`]).
    pub(crate) lent: Vec<String>,
    /// The client renders sven's own events, in full
    /// ([`SVEN_EVENTS_META_KEY`]).
    pub(crate) full_events: bool,
    /// The task that tells the client what the journals it read gain, once
    /// a host runs.
    pub(crate) follow: Option<tokio::sync::mpsc::UnboundedSender<super::loops::Follow>>,
    /// The signed-in server's attach reads, made on their first use.
    pub(crate) attach: Option<std::sync::Arc<sven_remote::attach_items::AttachClient>>,
}

pub(crate) struct HostFront {
    /// The host, once it runs: from the start when sven is signed in,
    /// otherwise from a successful `authenticate`.
    link: Rc<RefCell<Option<HostLink>>>,
    sign_in: Option<SignIn>,
    shared: Rc<RefCell<Shared>>,
    to_client: tokio::sync::mpsc::UnboundedSender<ToClient>,
}

impl HostFront {
    pub(crate) fn new(
        link: Rc<RefCell<Option<HostLink>>>,
        sign_in: Option<SignIn>,
        shared: Rc<RefCell<Shared>>,
        to_client: tokio::sync::mpsc::UnboundedSender<ToClient>,
    ) -> Self {
        Self {
            link,
            sign_in,
            shared,
            to_client,
        }
    }

    /// The running host; a client that has not signed in is told to.
    fn host(&self) -> AcpResult<HostLink> {
        self.link.borrow().clone().ok_or_else(Error::auth_required)
    }

    fn session(id: &agent_client_protocol::SessionId) -> AcpResult<Uuid> {
        id.0.parse().map_err(|_| Error::invalid_params())
    }

    /// Asks the host for the slash commands its sessions run, which it
    /// announced once when it attached, before this client was there.
    async fn announce_commands(&self) {
        if let Ok(host) = self.host() {
            let _ = host.send(ControlCommand::ListSlashCommands).await;
            let _ = host
                .send(ControlCommand::ListCatalog {
                    request_id: format!("acp-front-{}", uuid::Uuid::new_v4()),
                    query: String::new(),
                    cursor: None,
                })
                .await;
        }
    }

    /// Posts `text` to conversation `session` as the person's message and
    /// answers the turn the server opened for it.
    async fn post(
        &self,
        session: Uuid,
        text: &str,
        attachments: &[String],
    ) -> AcpResult<Option<String>> {
        let host = self.host()?;
        let model = self.shared.borrow().models.get(&session).cloned();
        self.shared.borrow_mut().watch.posting(session);
        let sent = host
            .server()
            .send_with_model(session, text, attachments, Uuid::new_v4(), model.as_deref())
            .await;
        let answer = sent.as_ref().ok().and_then(|a| a.map(|a| a.to_string()));
        let released = self
            .shared
            .borrow_mut()
            .watch
            .posted(session, answer.as_deref());
        for out in released {
            super::relay(&self.shared, &self.to_client, out);
        }
        match sent {
            Ok(_) => Ok(answer),
            Err(e) => Err(super::refusal::error_of(&e)),
        }
    }
}

#[async_trait::async_trait(?Send)]
impl agent_client_protocol::Agent for HostFront {
    async fn initialize(&self, args: InitializeRequest) -> AcpResult<InitializeResponse> {
        let full = args
            .meta
            .as_ref()
            .and_then(|meta| meta.get(SVEN_EVENTS_META_KEY))
            .and_then(serde_json::Value::as_bool)
            .unwrap_or(false);
        self.shared.borrow_mut().full_events = full;
        // A host that attached before this said nothing to a client that had
        // not said what it reads.
        self.announce_commands().await;
        let caps = AgentCapabilities::new()
            .load_session(true)
            .prompt_capabilities(PromptCapabilities::new().embedded_context(true))
            .session_capabilities(SessionCapabilities::new().list(SessionListCapabilities::new()));
        let mut meta = serde_json::Map::new();
        let state = match self.link.borrow().as_ref() {
            Some(link) => super::host_status(Some(link)),
            None => super::pending_status(
                self.sign_in
                    .as_ref()
                    .and_then(|s| s.progress.as_ref())
                    .map(|p| p.borrow().clone())
                    .as_ref(),
            ),
        };
        meta.insert("sven.host".into(), state);
        meta.insert(
            super::EXTENSIONS_META_KEY.into(),
            serde_json::json!(super::ADVERTISED_EXTENSIONS),
        );
        meta.insert(
            super::CAPABILITIES_META_KEY.into(),
            serde_json::json!(super::ADVERTISED_CAPABILITIES),
        );
        let methods = if self.sign_in.is_some() {
            vec![AuthMethod::Agent(
                AuthMethodAgent::new(SIGN_IN_METHOD, "Sign in to sven")
                    .description("Opens sven's sign-in page in the browser".to_string()),
            )]
        } else {
            Vec::new()
        };
        Ok(InitializeResponse::new(args.protocol_version)
            .agent_capabilities(caps)
            .auth_methods(methods)
            .agent_info(
                agent_client_protocol::Implementation::new("sven", SVEN_VERSION)
                    .title("sven".to_string()),
            )
            .meta(meta))
    }

    async fn authenticate(&self, args: AuthenticateRequest) -> AcpResult<AuthenticateResponse> {
        if self.link.borrow().is_some() {
            return Ok(AuthenticateResponse::new());
        }
        let Some(sign_in) = &self.sign_in else {
            return Err(Error::auth_required());
        };
        if &*args.method_id.0 != SIGN_IN_METHOD {
            return Err(Error::invalid_params());
        }
        if let Some(link) = sign_in.running.as_ref().and_then(|running| running()) {
            *self.link.borrow_mut() = Some(link.clone());
            super::watch_host(link, Rc::clone(&self.shared), self.to_client.clone());
            return Ok(AuthenticateResponse::new());
        }
        let link = sign_in
            .run(args.meta.as_ref(), &self.to_client)
            .await
            .map_err(|e| Error::auth_required().data(format!("{e:#}")))?;
        *self.link.borrow_mut() = Some(link.clone());
        super::watch_host(link, Rc::clone(&self.shared), self.to_client.clone());
        Ok(AuthenticateResponse::new())
    }

    async fn new_session(&self, _args: NewSessionRequest) -> AcpResult<NewSessionResponse> {
        let id = Uuid::new_v4();
        let started = self
            .host()?
            .server()
            .create_conversation(&NewConversation {
                id: Some(id),
                ..NewConversation::default()
            })
            .await
            .map_err(|e| super::refusal::error_of(&e))?;
        self.shared.borrow_mut().watch.open(started.id);
        self.host()?
            .send(ControlCommand::NewSession {
                id: started.id,
                working_dir: None,
                history: Vec::new(),
                replace_history: false,
                reply_language: None,
            })
            .await
            .map_err(|e| super::refusal::error_of(&e))?;
        self.announce_commands().await;
        Ok(NewSessionResponse::new(started.id.to_string()))
    }

    async fn list_sessions(&self, args: ListSessionsRequest) -> AcpResult<ListSessionsResponse> {
        // The person's search, as the server's own list searches.
        let query = args
            .meta
            .as_ref()
            .and_then(|meta| meta.get("sven.q"))
            .and_then(serde_json::Value::as_str)
            .map(str::to_string);
        let view = super::archive::view_of(args.meta.as_ref())?;
        let page = self
            .host()?
            .server()
            .search_conversations(args.cursor.as_deref(), query.as_deref(), view)
            .await
            .map_err(|e| super::refusal::error_of(&e))?;
        self.shared
            .borrow_mut()
            .watch
            .know(page.conversations.iter().map(|c| c.id));
        let cwd = self.host()?.identity().working_dir.clone();
        let sessions = page
            .conversations
            .into_iter()
            .map(|c| {
                let mut meta = serde_json::Map::new();
                meta.insert(
                    "sven.conversation".into(),
                    super::archive::conversation_meta(&c),
                );
                SessionInfo::new(c.id.to_string(), cwd.clone())
                    .title(c.title)
                    .updated_at(c.updated_at)
                    .meta(meta)
            })
            .collect();
        Ok(ListSessionsResponse::new(sessions).next_cursor(page.next_cursor))
    }

    async fn load_session(&self, args: LoadSessionRequest) -> AcpResult<LoadSessionResponse> {
        let session = Self::session(&args.session_id)?;
        super::history::replay(&self.host()?, session, &self.to_client)
            .await
            .map_err(|e| super::refusal::error_of(&e))?;
        self.shared.borrow_mut().watch.open(session);
        self.announce_commands().await;
        Ok(LoadSessionResponse::new())
    }

    async fn prompt(&self, args: PromptRequest) -> AcpResult<PromptResponse> {
        let session = Self::session(&args.session_id)?;
        let prompt = super::attachments::split(&args.prompt)
            .map_err(|e| Error::invalid_params().data(format!("{e:#}")))?;
        let attached = super::attachments::upload(self.host()?.server(), session, &prompt)
            .await
            .map_err(|e| super::refusal::error_of(&e))?;
        let Some(answer) = self.post(session, &prompt.text, &attached).await? else {
            // A server that does not say which answer it opened: nothing to
            // wait for; the turn's events still arrive.
            return Ok(PromptResponse::new(StopReason::EndTurn));
        };
        let (done, ended) = oneshot::channel();
        {
            let mut shared = self.shared.borrow_mut();
            shared.running.insert(session, answer.clone());
            match shared.watch.ending(&answer) {
                Some(ending) => {
                    let _ = done.send(ending);
                }
                None => {
                    shared.waiters.insert(answer.clone(), done);
                }
            }
        }
        let ending = ended.await.unwrap_or(Ending::Cancelled);
        self.shared.borrow_mut().running.remove(&session);
        // The turn's events reach the client before its end does.
        let (flushed, written) = oneshot::channel();
        if self.to_client.send(ToClient::Flush(flushed)).is_ok() {
            let _ = written.await;
        }
        Ok(PromptResponse::new(match ending {
            Ending::Complete => StopReason::EndTurn,
            Ending::Cancelled => StopReason::Cancelled,
        }))
    }

    async fn cancel(&self, args: CancelNotification) -> AcpResult<()> {
        let session = Self::session(&args.session_id)?;
        let answer = self.shared.borrow().running.get(&session).cloned();
        self.host()?
            .send(ControlCommand::CancelSession {
                session_id: session,
                answer_id: answer,
            })
            .await
            .map_err(|e| super::refusal::error_of(&e))
    }

    async fn ext_method(&self, args: ExtRequest) -> AcpResult<ExtResponse> {
        let done = || {
            serde_json::value::to_raw_value(&serde_json::json!({}))
                .map(|raw| ExtResponse::new(raw.into()))
                .map_err(|e| Error::internal_error().data(e.to_string()))
        };
        if let Ok(host) = self.host() {
            if let Some(result) =
                super::loops::handle(&args.method, args.params.get(), &host, &self.shared).await
            {
                let value = result?;
                let raw = serde_json::value::to_raw_value(&value)
                    .map_err(|e| Error::internal_error().data(e.to_string()))?;
                return Ok(ExtResponse::new(raw.into()));
            }
            if let Some(result) = super::manage::handle(
                &args.method,
                args.params.get(),
                &host,
                &self.shared,
                &self.to_client,
            )
            .await
            {
                let value = result.map_err(|e| super::refusal::error_of(&e))?;
                let raw = serde_json::value::to_raw_value(&value)
                    .map_err(|e| Error::internal_error().data(e.to_string()))?;
                return Ok(ExtResponse::new(raw.into()));
            }
        }
        if let Some(result) =
            super::attach_items::handle(&args.method, args.params.get(), &self.shared).await
        {
            let raw = serde_json::value::to_raw_value(&result?)
                .map_err(|e| Error::internal_error().data(e.to_string()))?;
            return Ok(ExtResponse::new(raw.into()));
        }
        match &*args.method {
            super::STEER_METHOD => {
                #[derive(serde::Deserialize)]
                #[serde(rename_all = "camelCase")]
                struct Params {
                    session_id: Uuid,
                    text: String,
                    /// The steer's identity, so a retry steers once; made
                    /// here when the client names none.
                    request_id: Option<Uuid>,
                }
                let params: Params = serde_json::from_str(args.params.get())
                    .map_err(|e| Error::invalid_params().data(e.to_string()))?;
                if params.text.trim().is_empty() {
                    return Err(Error::invalid_params().data("a steer needs text"));
                }
                // Any turn of a conversation the client has open, whichever
                // surface started it.
                let runs = {
                    let shared = self.shared.borrow();
                    shared.running.contains_key(&params.session_id)
                        || shared.watch.turn_runs(params.session_id)
                };
                if !runs {
                    return Err(Error::invalid_request().data("no turn runs in this session"));
                }
                let request_id = params.request_id.unwrap_or_else(Uuid::new_v4);
                self.host()?
                    .server()
                    .steer_conversation(params.session_id, &params.text, request_id)
                    .await
                    .map_err(|e| super::refusal::error_of(&e))?;
                let raw = serde_json::value::to_raw_value(
                    &serde_json::json!({ "requestId": request_id }),
                )
                .map_err(|e| Error::internal_error().data(e.to_string()))?;
                return Ok(ExtResponse::new(raw.into()));
            }
            super::VOICE_START_METHOD => {
                let params: super::voice::StartParams =
                    serde_json::from_str(args.params.get()).map_err(|_| Error::invalid_params())?;
                let host = self.host()?;
                self.shared
                    .borrow_mut()
                    .dictation
                    .start(&host, params, self.to_client.clone())
                    .map_err(|e| super::refusal::error_of(&e))?;
                return done();
            }
            super::ENVIRONMENT_TOOLS_METHOD => {
                #[derive(serde::Deserialize)]
                struct Params {
                    name: String,
                    server: Option<sven_mcp_client::McpServerConfig>,
                    #[serde(default)]
                    preload: Vec<String>,
                }
                let params: Params = serde_json::from_str(args.params.get())
                    .map_err(|e| Error::invalid_params().data(e.to_string()))?;
                let valid = !params.name.is_empty()
                    && params
                        .name
                        .chars()
                        .all(|c| c.is_ascii_alphanumeric() || c == '_');
                if !valid {
                    return Err(Error::invalid_params().data("a name of letters, digits and _"));
                }
                let host = self.host()?;
                let lent = params.server.map(|server| sven_remote::EnvironmentTools {
                    server,
                    preload: params.preload,
                });
                {
                    let mut shared = self.shared.borrow_mut();
                    shared.lent.retain(|n| *n != params.name);
                    if lent.is_some() {
                        shared.lent.push(params.name.clone());
                    }
                }
                host.set_environment_tools(&params.name, lent);
                return done();
            }
            super::ANSWER_QUESTION_METHOD => {
                #[derive(serde::Deserialize)]
                #[serde(rename_all = "camelCase")]
                struct Params {
                    session_id: Uuid,
                    id: String,
                    answer: String,
                }
                let params: Params = serde_json::from_str(args.params.get())
                    .map_err(|e| Error::invalid_params().data(e.to_string()))?;
                self.host()?
                    .send(ControlCommand::AnswerQuestion {
                        session_id: params.session_id,
                        id: params.id,
                        answer: params.answer,
                    })
                    .await
                    .map_err(|e| super::refusal::error_of(&e))?;
                return done();
            }
            super::HOST_STOP_METHOD => {
                // The host detaches from its server and ends, for every
                // client that shares it. One that never signed in ends too,
                // so the next start reads a sign-in made since.
                let link = self.link.borrow().clone();
                match (link, self.sign_in.as_ref().and_then(|s| s.stop.as_ref())) {
                    (Some(link), _) => link.stop(),
                    (None, Some(stop)) => stop(),
                    (None, None) => return Err(Error::auth_required()),
                }
                return done();
            }
            super::VOICE_STOP_METHOD => {
                self.shared.borrow_mut().dictation.stop();
                return done();
            }
            super::VOICE_CANCEL_METHOD => {
                self.shared.borrow_mut().dictation.cancel();
                return done();
            }
            _ => {}
        }
        if &*args.method == SET_MODEL_METHOD {
            #[derive(serde::Deserialize)]
            #[serde(rename_all = "camelCase")]
            struct Params {
                session_id: Uuid,
                model: String,
            }
            let params: Params =
                serde_json::from_str(args.params.get()).map_err(|_| Error::invalid_params())?;
            if params.model.is_empty() || params.model.len() > 200 {
                return Err(Error::invalid_params());
            }
            self.shared
                .borrow_mut()
                .models
                .insert(params.session_id, params.model);
            let raw = serde_json::value::to_raw_value(&serde_json::json!({}))
                .map_err(|e| Error::internal_error().data(e.to_string()))?;
            return Ok(ExtResponse::new(raw.into()));
        }
        if &*args.method != MODELS_METHOD {
            return Err(Error::method_not_found());
        }
        let models = self
            .host()?
            .server()
            .models()
            .await
            .map_err(|e| super::refusal::error_of(&e))?;
        let raw = serde_json::value::to_raw_value(&models)
            .map_err(|e| Error::internal_error().data(e.to_string()))?;
        Ok(ExtResponse::new(raw.into()))
    }

    async fn ext_notification(&self, args: ExtNotification) -> AcpResult<()> {
        if &*args.method != CANCEL_TOOL_METHOD {
            return Ok(());
        }
        let Ok(params) = serde_json::from_str::<CancelToolParams>(args.params.get()) else {
            return Ok(());
        };
        let Ok(session) = params.session_id.parse() else {
            return Ok(());
        };
        self.host()?
            .send(ControlCommand::CancelTool {
                session_id: session,
                call_id: params.tool_call_id,
            })
            .await
            .map_err(|e| super::refusal::error_of(&e))
    }
}
