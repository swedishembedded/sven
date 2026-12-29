// Copyright (c) 2026 Martin Schröder <info@swedishembedded.com>
//
// SPDX-License-Identifier: Apache-2.0
//
// Swedish Embedded AB implements solutions for operating coding agents from
// anywhere -- a browser, a phone, a second terminal -- while they work on the
// machine that has the code, for its clients. If your team needs expertise in
// remote agent control then you can procure our services by sending an email
// to info@swedishembedded.com.
//! The HTTP binding of the control protocol, for a **remote-control server**.
//!
//! A host (`sven rc`) runs agent sessions on the user's machine and is
//! controlled through a server it connects OUT to, so the machine never
//! accepts a connection. Everything is plain HTTPS with a bearer token:
//!
//! 1. **Discovery.** `GET {server}/.well-known/sven-remote` answers a
//!    [`RemoteDiscovery`]: where a person types the code that approves a new
//!    host (`authorize_url`), the two endpoints of the device authorization
//!    grant (`device_authorization_url`, `device_token_url`), where the host
//!    talks to the server (`control_url`), and the OpenAI-compatible endpoint
//!    its sessions call models through.
//!    **Signing in** with `authorization_endpoint` and `token_endpoint` is the
//!    authorization code grant with PKCE (RFC 7636) over a loopback redirect
//!    (RFC 8252): the host opens `authorization_endpoint?response_type=code&
//!    client_id=sven&redirect_uri&state&code_challenge&code_challenge_method=
//!    S256&name`, the browser returns to `http://127.0.0.1:<port>/callback`
//!    with `code` and `state`, and the host `POST`s `{"grant_type":
//!    "authorization_code","code","code_verifier","redirect_uri","client_id"}`
//!    to `token_endpoint`, which answers `{"token","account"}` once or `400`
//!    `{"error","error_description"?}`. Without a reachable loopback port the
//!    redirect is `code_display_uri`, which shows the code to paste into the
//!    terminal. A server that offers neither endpoint is signed in to with
//!    the older device grant, **RFC 8628**: the host `POST`s `{"name"}` to
//!    `device_authorization_url` and gets `{device_code, user_code,
//!    verification_uri, expires_in, interval}`; the person types `user_code`
//!    at `verification_uri` and approves; meanwhile the host `POST`s
//!    `{"device_code"}` to `device_token_url` every `interval` seconds. A
//!    `400` answers `authorization_pending` (go on), `slow_down` (add 5 s to
//!    the interval), `access_denied` (optional `error_description`) or
//!    `expired_token` (also an unknown or redeemed code); `200` answers
//!    `{"token", "account"}` exactly once. The request endpoint answers `429`
//!    with `Retry-After` when called too often. The device code never leaves
//!    the host's process; the token never appears in a browser.
//! 2. **Identity.** `GET {control_url}/whoami` with the token answers a
//!    [`WhoAmI`]; `401` means the token is not (or no longer) valid.
//! 3. **Environment.** `POST {control_url}/environment` with
//!    `{"path", "run"}` attaches the host to the environment of the directory
//!    it works in (`path`, canonical; `hosted` for a server's hosted host)
//!    and answers `{"environment_id"}`. Starting again in the same directory
//!    attaches to the same environment, so its conversations are connected
//!    again; `409` while another live host (another `run`) holds it. Every
//!    command and event request below names both as `?environment=ID&run=RUN`
//!    and is refused with `409` once the run is no longer the environment's
//!    (another host took over, or this one let it go): that host stops. A
//!    stopping host lets it go:
//!    `DELETE {control_url}/environment?environment=ID&run=RUN`.
//!    ([`AttachRequest`], [`Attached`])
//! 4. **Commands.** `GET {control_url}/commands?after=N` is a server-sent
//!    event stream. Each `data:` line is one [`CommandEnvelope`] with a
//!    `seq` above `N`, in order; comment lines are keep-alives. A command
//!    the host has not acknowledged is sent again on the next connection, so
//!    delivery is at least once and the host drops a `seq` it already took.
//!    Besides the input commands, a server tells a session something with
//!    `notify` (`session_id`, `event: {kind, text}`, `start_turn`): the host
//!    files it as the host's word and shows it as a `Notice` session event,
//!    and the session answers it only when `start_turn` is true
//!    ([`ControlCommand::Notify`]). With `origin: "peer"` it is a message
//!    another agent session of the same person sent: the host files it as a
//!    peer's (its own first line says so) and the turn it starts is not the
//!    person's. A host that does this says `peer-notice` among its
//!    capabilities; a server tells no other host such a notice. To a host
//!    that says `limits` the server sends `set_limits` with the host's limits
//!    after it attaches and whenever they change ([`crate::limits`]).
//! 5. **Events.** `POST {control_url}/events` with an [`EventBatch`]: the
//!    host's events in order, numbered from 1 within the host's `run` (a
//!    fresh id each time the host starts), plus the highest command `seq` it
//!    has taken. The server drops an event whose `(run, seq)` it already
//!    stored, so a batch sent twice is stored once and a restarted host is
//!    never mistaken for one replaying old events. Numbers stay small enough
//!    to be exact in any JSON reader. A host uploads at least every 15 s,
//!    even with nothing to say, and at once when it takes a command: that is
//!    how the server knows it is alive (a host silent for 45 s counts as
//!    gone), and `working` names the sessions mid-turn, whose answers are
//!    still coming.
//! 6. **Conversations.** What a conversation says is read from its journal:
//!    `GET {control_url}/person/conversations/{id}/journal?after=N`, its
//!    stored payloads, and the stream of its entries and live frames
//!    (`.../journal/stream`), for the person's own client
//!    ([`person_journal_endpoint`]).
//! 7. **Attached terminals.** `POST {control_url}/conversations/{id}/messages`
//!    with `{"text": ...}` adds a message to a conversation that runs on
//!    this host, exactly as one sent from the server's own interface: the
//!    server stores it, then asks this host to answer it. `409` while an
//!    answer is being written ([`conversation_messages_endpoint`]). Files go
//!    with it as `"attachments": [<file id>]`, each uploaded first:
//!    `POST {control_url}/conversations/{id}/files` with `{"name",
//!    "mimeType", "size", "sha256"}` answers `201` with the file (`uri` ends
//!    in its id) and where to `PUT` its bytes (`upload`: `url`, `headers`,
//!    a store that is sent no key), then
//!    `POST {control_url}/conversations/{id}/files/{file id}/complete`
//!    ([`conversation_files_endpoint`],
//!    [`conversation_file_complete_endpoint`]).
//!    `POST {control_url}/conversations/{id}/approvals` with
//!    `{"callId": ..., "approve": bool}` allows or refuses a tool call that
//!    waits there, as the server's own interface does; `404` when nothing
//!    waits for it ([`conversation_approvals_endpoint`]).
//!    A message may carry `"request_id": <uuid>`, chosen by the sender: the
//!    same id posted again starts no second answer. `202` answers
//!    `{"message_id": <uuid>}`, the answer the server opened for it, which
//!    the host's `send_input` and every event of that turn name as
//!    `answer_id` ([`SentMessage`]).
//! 8. **Conversations of this host.** `POST {control_url}/conversations?
//!    environment=E&run=R` with [`NewConversation`] starts a conversation on
//!    the host's own environment, as one started in the server's interface
//!    and bound there would be; with an `id` the server already has for this
//!    host it answers that one again, so a retry creates nothing twice.
//!    `GET` of the same endpoint answers [`ConversationPage`]: the host's
//!    conversations, latest activity first, `cursor` for the next page
//!    ([`CONVERSATIONS_ENDPOINT`]).
//! 9. **Journals.** A host that says `journal` among its capabilities
//!    numbers its conversations' journals (`sven-journal`) and keeps them
//!    with the server ([`JOURNAL_ENDPOINT`]). Before it numbers a
//!    conversation it reads `GET {control_url}/journal?conversation=ID&
//!    after=N` ([`JournalPage`]) and goes on from the server's entries. It
//!    `POST`s [`JournalBatch`]es, numbered from 1 within its `run`; the server
//!    stores each entry once by `(conversation, seq)`, only at the next
//!    number, and answers a [`JournalReceipt`] that names the first entry it
//!    refused (`conflict`, `gap`, `not_decided`). The server's own facts (a
//!    person's message, an approval decided at the server) reach the host as
//!    [`ControlCommand::JournalAppend`]: the host appends them as written and
//!    uploads them back with its own. A turn's entries are uploaded before
//!    the event that ends the turn. What an entry names by digest (a long
//!    text, an image, a loop run's trajectory and audit log) is `PUT` to
//!    `{control_url}/journal/payloads/{digest}?environment=E&run=R&
//!    conversation=ID` ([`journal_payload_endpoint`]), a long one in parts
//!    ([`journal_payload_part_endpoint`]). It can arrive after the entry:
//!    the host keeps it until the server has it.
//!
//! The server is trusted with the conversation and nothing else: it can ask
//! a session to do work, and the session's own permission policy still
//! decides what runs on the machine.

use serde::{Deserialize, Serialize};
use uuid::Uuid;

use crate::{ControlCommand, ControlEvent};

/// The protocol revision this build speaks. A server that answers a higher
/// one is refused rather than half-understood.
pub const REMOTE_PROTOCOL_VERSION: u32 = 1;

/// Where a server publishes its [`RemoteDiscovery`], relative to its origin.
pub const DISCOVERY_PATH: &str = "/.well-known/sven-remote";

/// What a server says about itself. Unknown fields are ignored, so a server
/// may add some without breaking an older host.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct RemoteDiscovery {
    pub protocol_version: u32,
    /// The page where a person types the code a host shows, to let that host
    /// act for them (the grant's `verification_uri`).
    pub authorize_url: String,
    /// Where a host asks for a device code. Absent on a server that predates
    /// the device grant, which `sven auth login` then refuses.
    #[serde(default)]
    pub device_authorization_url: Option<String>,
    /// Where a host polls for the token once the person approved.
    #[serde(default)]
    pub device_token_url: Option<String>,
    /// Where a person approves a host in the browser: the authorization
    /// endpoint of the authorization code grant with PKCE (RFC 7636). Present
    /// together with [`Self::token_endpoint`] on a server that offers it;
    /// `sven auth login` then prefers it to the device grant.
    #[serde(default)]
    pub authorization_endpoint: Option<String>,
    /// Where a host redeems the one-time code, with its PKCE verifier, for
    /// the token.
    #[serde(default)]
    pub token_endpoint: Option<String>,
    /// The page that shows the one-time code for the person to paste into a
    /// terminal, used as the redirect when the browser cannot reach the
    /// host's loopback port (a remote or headless machine).
    #[serde(default)]
    pub code_display_uri: Option<String>,
    /// The token endpoint takes `machine`, which machine this is, so the
    /// same machine signing in again is the same computer at the server.
    #[serde(default)]
    pub machine_identity: bool,
    /// The base of `whoami`, `commands` and `events`.
    pub control_url: String,
    /// The OpenAI-compatible API (ending in `/v1`) the host's sessions call
    /// models through, with the same token.
    pub openai_base_url: String,
    /// The MCP endpoint of the person's connected accounts, reached with the
    /// same token. Absent on a server that offers none.
    #[serde(default)]
    pub mcp_url: Option<String>,
    /// Where the host trades its token for a short-lived one of the MCP
    /// endpoint. Absent on a server whose MCP endpoint takes the host's own.
    #[serde(default)]
    pub mcp_token_url: Option<String>,
    /// The base of `choices` and `content`: what a person can attach to a
    /// message from the server, and the content of a chosen item, reached
    /// with the same token. Absent on a server that offers none.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub attach_url: Option<String>,
    /// The oldest sven the server accepts (SL-SPEC-011 UPD-1). A host
    /// older than it refuses to connect and says how to update.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub min_sven: Option<String>,
    /// The sven the server's platform release was tested with: the version
    /// a host is asked to update to, never a newer one (D-35).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub platform_sven: Option<String>,
}

/// Whether version `have` (`11.2.0`, a leading `v` allowed) is at least
/// `need`. A part that is not a number counts as 0; a pre-release suffix is
/// ignored.
#[must_use]
pub fn version_at_least(have: &str, need: &str) -> bool {
    fn parts(v: &str) -> [u64; 3] {
        let core = v.trim().trim_start_matches('v');
        let core = core.split(['-', '+']).next().unwrap_or(core);
        let mut out = [0u64; 3];
        for (slot, part) in out.iter_mut().zip(core.split('.')) {
            *slot = part.parse().unwrap_or(0);
        }
        out
    }
    parts(have) >= parts(need)
}

/// Why a host of version `have` may not connect to the server `found`
/// describes, or `None` when it may.
#[must_use]
pub fn version_refusal(found: &RemoteDiscovery, have: &str) -> Option<String> {
    let need = found.min_sven.as_deref()?;
    if version_at_least(have, need) {
        return None;
    }
    let target = found
        .platform_sven
        .as_deref()
        .filter(|p| version_at_least(p, need))
        .unwrap_or(need);
    Some(format!(
        "this server needs sven {need} or newer, and this is sven {have}: install sven {target} \
         (the release page, or your package manager) and connect again"
    ))
}

/// Who a token belongs to.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct WhoAmI {
    /// The server's id for this host.
    pub workspace_id: Uuid,
    /// The name the host registered with.
    pub workspace_name: String,
    /// The account the host acts for, as the server shows it to a person.
    pub account: String,
}

/// One command on the command stream.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct CommandEnvelope {
    /// Strictly increasing per host; the acknowledgement cursor.
    pub seq: u64,
    pub command: ControlCommand,
}

/// One event the host uploads.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct EventEnvelope {
    /// Strictly increasing within the batch's `run`, from 1. With `run`, the
    /// deduplication key.
    pub seq: u64,
    pub event: ControlEvent,
    /// The W3C trace context (`traceparent`) of the turn the event belongs
    /// to, when that turn is traced: the turn's own span, so the receiver
    /// joins the trace by its id and parents what it records under the turn.
    /// Never together with content; the id correlates records only. Absent
    /// from an older host and for events outside a traced turn.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub traceparent: Option<String>,
    /// The `tracestate` that goes with `traceparent`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub tracestate: Option<String>,
}

/// One upload: events in the order they happened, and how far the host has
/// taken the command stream.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct EventBatch {
    /// This run of the host: a fresh id each time it starts.
    pub run: Uuid,
    #[serde(default)]
    pub events: Vec<EventEnvelope>,
    /// The highest command `seq` the host has taken, when it took any since
    /// the last upload.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub acked_through: Option<u64>,
    /// The sessions mid-turn as this batch is sent: the server keeps their
    /// answers alive, and ends any other answer it waits on from this host
    /// once it has been silent too long.
    #[serde(default)]
    pub working: Vec<Uuid>,
    /// The host as it is when the batch is sent: what is active, its last
    /// meaningful activity, what its own processes use
    /// ([`crate::activity::HostStatus`]). Absent from an older host; a
    /// server that predates it drops it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub status: Option<crate::activity::HostStatus>,
}

/// The endpoint, relative to `control_url`, a host that says
/// [`JOURNAL_CAPABILITY`](crate::JOURNAL_CAPABILITY) posts its
/// [`JournalBatch`]es to, with the `environment` and `run` query of its other
/// requests.
pub const JOURNAL_ENDPOINT: &str = "journal";

/// The endpoint (relative to `control_url`) a host `PUT`s a stored payload
/// of a journal to, by its digest (the lowercase hex SHA-256 of its bytes),
/// with the `environment` and `run` query of its other requests and the
/// `conversation` it belongs to; a request carries at most
/// [`PAYLOAD_LIMIT`] bytes.
#[must_use]
pub fn journal_payload_endpoint(digest: &str) -> String {
    format!("{JOURNAL_ENDPOINT}/payloads/{digest}")
}

/// The endpoint (relative to `control_url`) a host `PUT`s the part of the
/// payload `digest` that starts at byte `offset` to, with the query of
/// [`journal_payload_endpoint`] and the payload's `total` bytes. The server
/// answers [`PayloadReceived`]; it checks `digest` against the whole once
/// every byte arrived. A server older than parts answers a bare 404.
#[must_use]
pub fn journal_payload_part_endpoint(digest: &str, offset: u64) -> String {
    format!("{}/parts/{offset}", journal_payload_endpoint(digest))
}

/// The most bytes one request carries of a journal payload. A payload has no
/// limit: a longer one goes in parts
/// ([`journal_payload_part_endpoint`]).
pub const PAYLOAD_LIMIT: usize = 16 * 1024 * 1024;

/// How much of a payload the server holds, answered to each part: the
/// next part starts there, whether or not the last one was taken.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct PayloadReceived {
    pub received: u64,
}

/// One upload of journal entries, as an [`EventBatch`] is of events: batches
/// are numbered from 1 within the host's `run`, and the entries of each
/// conversation go in their `seq` order. The server stores each entry once by
/// `(conversation, seq)`: a batch sent again changes nothing, and an entry
/// whose number the server already holds from another writer (a superseded
/// host, an old placement) is refused, not stored.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct JournalBatch {
    /// This run of the host.
    pub run: Uuid,
    /// Strictly increasing within `run`, from 1.
    pub batch: u64,
    /// Each body as it was written ([`sven_journal::RawEntry`]): an entry
    /// of a kind this release does not know (the server's own, adopted)
    /// goes back unchanged.
    #[serde(default)]
    pub entries: Vec<sven_journal::RawEntry>,
}

/// What `GET {control_url}/journal?conversation=ID&after=N` answers: the
/// entries the server holds after `N` (at most a page; read on while the last
/// is below `head`), and the highest number it holds.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct JournalPage {
    pub head: u64,
    #[serde(default)]
    pub entries: Vec<sven_journal::RawEntry>,
}

/// What the server did with one upload, for each conversation in it that
/// runs on this host. A conversation the upload named and the receipt does
/// not runs elsewhere.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct JournalReceipt {
    #[serde(default)]
    pub conversations: Vec<ConversationReceipt>,
}

/// One conversation's part of a [`JournalReceipt`].
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ConversationReceipt {
    pub conversation: String,
    /// The highest number the server now holds.
    pub head: u64,
    /// How many of the upload's entries it stored now.
    #[serde(default)]
    pub accepted: u64,
    /// The first entry it refused; every entry after it was refused too.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub refused: Option<JournalRefusal>,
}

/// An entry the server refused, and why.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct JournalRefusal {
    pub seq: u64,
    pub reason: RefusalReason,
}

/// Why the server refused an entry.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum RefusalReason {
    /// The server holds a different entry at that number.
    Conflict,
    /// The number is past the server's head plus one.
    Gap,
    /// A server's entry that is not the next fact the server sent.
    NotDecided,
    /// A reason a later server gives.
    #[serde(other)]
    Unknown,
}

/// `control_url` joined with one of its endpoints, without a doubled slash.
#[must_use]
pub fn control_endpoint(control_url: &str, endpoint: &str) -> String {
    format!(
        "{}/{}",
        control_url.trim_end_matches('/'),
        endpoint.trim_start_matches('/')
    )
}

/// What a host sends to attach to its environment.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct AttachRequest {
    /// The directory the host works in, canonical; `hosted` for a server's
    /// hosted host.
    pub path: String,
    /// This run of the host.
    pub run: Uuid,
    /// A terminal's session: the terminal attaches an environment of its own
    /// for it, keyed by computer, directory and session, where its
    /// conversation is. Absent for `sven rc` in a folder; a server that
    /// predates it attaches the folder.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub session: Option<Uuid>,
}

/// The environment a host attached to.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct Attached {
    pub environment_id: Uuid,
}

/// The endpoint, relative to `control_url`, a host on a person's own computer
/// posts its [`UsageReport`] to, with the `environment` and `run` query of
/// its other environment requests.
pub const USAGE_ENDPOINT: &str = "environment/usage";

/// The load of the machine a host runs on, as it posts it every 30 seconds
/// while it serves (capability `usage-report`). A host on Linux only; one
/// elsewhere reports nothing.
#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
pub struct UsageReport {
    /// CPU in use machine-wide, in thousandths of a core (1000: one core
    /// busy), averaged since the previous report; the first, since the host
    /// attached.
    pub cpu_millicores: u64,
    /// Online cores times 1000.
    pub cpu_capacity_millicores: u64,
    /// Memory in use: `MemTotal` less `MemAvailable`.
    pub memory_bytes: u64,
    /// `MemTotal`.
    pub memory_capacity_bytes: u64,
    /// Storage in use on the filesystem of the host's working directory.
    pub disk_used_bytes: u64,
    /// The size of that filesystem.
    pub disk_capacity_bytes: u64,
}

/// The endpoint, relative to `control_url`, that lists every conversation of
/// the person whose own client asks (the unconfined key of a computer they
/// signed in from), wherever it ran, page by page ([`PersonConversationPage`]).
pub const PERSON_CONVERSATIONS_ENDPOINT: &str = "person/conversations";

/// The endpoint, relative to `control_url`, of one of the person's
/// conversations' journal: `?after=&limit=` answers a [`JournalPage`].
#[must_use]
pub fn person_journal_endpoint(conversation: Uuid) -> String {
    format!("{PERSON_CONVERSATIONS_ENDPOINT}/{conversation}/journal")
}

/// The endpoint, relative to `control_url`, of the stored payload `digest`
/// of one of the person's conversations: its bytes.
#[must_use]
pub fn person_payload_endpoint(conversation: Uuid, digest: &str) -> String {
    format!(
        "{}/payloads/{digest}",
        person_journal_endpoint(conversation)
    )
}

/// One conversation of the person, as the server lists it to the person's
/// own client.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PersonConversation {
    pub id: Uuid,
    pub title: String,
    /// Where it was started (`terminal`, `headless`, `editor`, `browser`,
    /// `schedule`, `loop`, `imported`); absent when not recorded.
    #[serde(default)]
    pub origin: Option<String>,
    #[serde(default)]
    pub labels: Vec<String>,
    /// `active` or `archived`.
    pub state: String,
    pub created_at: String,
    pub updated_at: String,
    /// The highest journal number the server holds; 0 for none.
    #[serde(default)]
    pub head: u64,
}

/// A page of [`PersonConversation`]s and the cursor of the next (none after
/// the last).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PersonConversationPage {
    #[serde(default)]
    pub conversations: Vec<PersonConversation>,
    #[serde(default)]
    pub next_cursor: Option<String>,
}

/// The endpoint, relative to `control_url`, that lists the places the person's
/// own client can start a conversation in ([`PersonPlaces`]): their
/// environments and the directories of their computers. `POST` of a
/// [`NewPersonConversation`] to [`PERSON_CONVERSATIONS_ENDPOINT`] starts one
/// there, with nothing said yet, and answers a [`ConversationSummary`]; a
/// server without these answers `404`.
pub const PERSON_ENVIRONMENTS_ENDPOINT: &str = "person/environments";

/// One place a conversation can run in, as the server lists it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PersonPlace {
    pub id: Uuid,
    /// How the person reads it.
    pub name: String,
    /// `environment` (cloud) or `machine` (a directory on a computer); other
    /// values are shown as they are.
    pub kind: String,
    /// Its host is connected now.
    #[serde(default)]
    pub online: bool,
    /// A cloud environment's state (`running`, `suspended`, ...).
    #[serde(default)]
    pub status: Option<String>,
}

/// The places of the person, connected ones first.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct PersonPlaces {
    #[serde(default)]
    pub places: Vec<PersonPlace>,
}

/// A conversation the person's client starts in one of their places.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct NewPersonConversation {
    /// The place ([`PersonPlace::id`]).
    pub environment_id: Uuid,
    #[serde(flatten)]
    pub new: NewConversation,
}

/// The endpoint, relative to `control_url`, that lists and starts the
/// conversations of the host's own environment.
pub const CONVERSATIONS_ENDPOINT: &str = "conversations";

/// A conversation a host starts on its own environment.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct NewConversation {
    /// The id the host chose, so a retry names the same conversation.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub id: Option<Uuid>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub title: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub model: Option<String>,
    /// Where the person started it: `terminal`, `headless` or `editor`. A
    /// server that predates it, or does not know the value, records none.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub origin: Option<String>,
    /// The person's labels for it (`--label`); a server that predates them
    /// ignores them.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub labels: Vec<String>,
}

/// One conversation of a host's environment, as the server lists it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ConversationSummary {
    pub id: Uuid,
    #[serde(default)]
    pub title: Option<String>,
    #[serde(default)]
    pub model: Option<String>,
    /// When anything last happened in it (RFC 3339).
    #[serde(default)]
    pub updated_at: Option<String>,
    /// An answer is being written.
    #[serde(default)]
    pub running: bool,
    /// A tool call waits for a person's decision.
    #[serde(default)]
    pub waiting_for_approval: bool,
    /// Its calls run without asking (when the server says).
    #[serde(default)]
    pub auto_approve: Option<bool>,
    /// `active` or `archived`, when the server says (SL-SPEC-014 ARC-1).
    #[serde(default)]
    pub state: Option<String>,
}

impl ConversationSummary {
    /// Whether the person took it out of the default list. A server that
    /// does not say has no archive: not archived.
    #[must_use]
    pub fn archived(&self) -> bool {
        self.state.as_deref() == Some("archived")
    }
}

/// Which of a person's conversations a list holds (SL-SPEC-014 ARC-14).
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum ArchiveView {
    /// The default list: what is not archived.
    #[default]
    Active,
    /// Only the archived ones.
    Archived,
    /// Both.
    All,
}

impl ArchiveView {
    /// The word a list is asked for with.
    #[must_use]
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Active => "active",
            Self::Archived => "archived",
            Self::All => "all",
        }
    }

    /// The view that `word` names.
    #[must_use]
    pub fn parse(word: &str) -> Option<Self> {
        [Self::Active, Self::Archived, Self::All]
            .into_iter()
            .find(|view| view.as_str() == word)
    }
}

/// A page of a host's conversations.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct ConversationPage {
    pub conversations: Vec<ConversationSummary>,
    /// Where the next page starts; none on the last.
    #[serde(default)]
    pub next_cursor: Option<String>,
}

/// What the server answers a message added to a conversation.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SentMessage {
    /// The answer opened for the message: the `answer_id` of its turn.
    pub message_id: Uuid,
}

/// The path a hosted host attaches with.
pub const HOSTED_ENVIRONMENT: &str = "hosted";

/// The endpoint, relative to `control_url`, that decides a tool call
/// waiting in conversation `id`.
#[must_use]
pub fn conversation_approvals_endpoint(id: Uuid) -> String {
    format!("conversations/{id}/approvals")
}

/// The endpoint, relative to `control_url`, that adds a message to
/// conversation `id`.
#[must_use]
pub fn conversation_messages_endpoint(id: Uuid) -> String {
    format!("conversations/{id}/messages")
}

/// The endpoint, relative to `control_url`, that declares a file about to be
/// sent to conversation `id` and answers where to upload it.
#[must_use]
pub fn conversation_files_endpoint(id: Uuid) -> String {
    format!("conversations/{id}/files")
}

/// The endpoint, relative to `control_url`, of file `file_id` of
/// conversation `id`: `DELETE` takes back a file declared and not completed
/// (its upload failed or was given up), so it holds no room meanwhile.
#[must_use]
pub fn conversation_file_endpoint(id: Uuid, file_id: &str) -> String {
    format!("conversations/{id}/files/{file_id}")
}

/// The endpoint, relative to `control_url`, that marks file `file_id` of
/// conversation `id` uploaded.
#[must_use]
pub fn conversation_file_complete_endpoint(id: Uuid, file_id: &str) -> String {
    format!("conversations/{id}/files/{file_id}/complete")
}

/// The endpoint, relative to `control_url`, of artifact version `version` of
/// conversation `id` (capability `artifact-versions`): `GET` answers
/// `{"version": ..., "download": {"method", "url", "expiresAt"}}`, or `404`
/// with `"code": "version_not_found"` for a version the host's key does not
/// reach. A server that has no such endpoint answers a `404` without a code.
#[must_use]
pub fn conversation_artifact_endpoint(id: Uuid, version: &str) -> String {
    format!("conversations/{id}/artifacts/{version}")
}

/// The conversation `id`'s diagnostic report on the server (capability
/// `diagnostics`): `GET` says what the person wants done with reports and
/// what the server holds, `PUT` takes the findings of one analysis.
#[must_use]
pub fn conversation_diagnostic_report_endpoint(id: Uuid) -> String {
    format!("conversations/{id}/diagnostic-report")
}

#[cfg(test)]
mod tests {

    /// LOC-3: an older server may still send `record_terminal_sessions`;
    /// the answer parses and nothing in sven reads it.
    #[test]
    fn a_servers_recording_required_answer_is_ignored() {
        let who: WhoAmI = serde_json::from_value(serde_json::json!({
            "workspace_id": "6f1b7a52-0a56-4a7e-9a39-7c1c7a2f9d10",
            "workspace_name": "box",
            "account": "Acme AB",
            "record_terminal_sessions": "required",
        }))
        .expect("an older server's answer still parses");
        assert_eq!(who.account, "Acme AB");
    }

    #[test]
    fn a_host_older_than_the_servers_minimum_is_told_which_sven_to_install() {
        assert!(version_at_least("11.2.0", "11.0.0"));
        assert!(version_at_least("v12.0.0-rc.1", "12.0.0"));
        assert!(!version_at_least("10.9.9", "11.0.0"));
        let found = |min: Option<&str>, platform: Option<&str>| {
            let mut d: RemoteDiscovery = serde_json::from_value(serde_json::json!({
                "protocol_version": 1,
                "authorize_url": "https://s/a",
                "control_url": "https://s/c",
                "openai_base_url": "https://s/v1",
            }))
            .expect("an older server's document still parses");
            d.min_sven = min.map(String::from);
            d.platform_sven = platform.map(String::from);
            d
        };
        assert_eq!(version_refusal(&found(None, None), "1.0.0"), None);
        assert_eq!(
            version_refusal(&found(Some("11.0.0"), None), "11.0.0"),
            None
        );
        let refusal = version_refusal(&found(Some("11.0.0"), Some("11.4.0")), "10.2.0").unwrap();
        assert!(refusal.contains("install sven 11.4.0"), "{refusal}");
        // A sven newer than the platform's connects: it is never asked to move down.
        assert_eq!(
            version_refusal(&found(Some("11.0.0"), Some("11.4.0")), "13.0.0"),
            None
        );
    }
    use super::*;
    use crate::{HistoryEntry, HistoryRole, SlashCommandInfo};
    use sven_vocab::{SessionEvent, ToolCall};

    const SESSION: &str = "6f1c1d1e-6c1a-4d43-9a43-6f2a9d3b2a10";

    /// The exact JSON a server sends on the command stream. A server written
    /// in another language is held to these literals, so they are spelled out
    /// rather than produced by serializing.
    /// The literals a server answers about a host's conversations.
    #[test]
    fn a_servers_conversation_list_and_sent_message_parse() {
        let page: ConversationPage = serde_json::from_str(&format!(
            r#"{{"conversations":[{{"id":"{SESSION}","title":"Fix CI","model":"m",
            "updated_at":"2026-12-09T10:00:00Z","running":true,
            "waiting_for_approval":false,"state":"ACTIVE"}}],"next_cursor":"c2"}}"#
        ))
        .unwrap();
        assert_eq!(page.conversations.len(), 1);
        let first = &page.conversations[0];
        assert_eq!(first.id.to_string(), SESSION);
        assert_eq!(first.title.as_deref(), Some("Fix CI"));
        assert!(first.running);
        assert_eq!(page.next_cursor.as_deref(), Some("c2"));
        // A field the server leaves out is not an error.
        let bare: ConversationPage =
            serde_json::from_str(&format!(r#"{{"conversations":[{{"id":"{SESSION}"}}]}}"#))
                .unwrap();
        assert!(!bare.conversations[0].running);
        assert_eq!(bare.next_cursor, None);

        let sent: SentMessage =
            serde_json::from_str(&format!(r#"{{"message_id":"{SESSION}"}}"#)).unwrap();
        assert_eq!(sent.message_id.to_string(), SESSION);

        // A new conversation names only what the host chose.
        assert_eq!(
            serde_json::to_string(&NewConversation::default()).unwrap(),
            "{}"
        );
    }

    #[test]
    fn a_server_command_stream_parses() {
        let open: CommandEnvelope = serde_json::from_str(&format!(
            r#"{{"seq":7,"command":{{"type":"new_session","id":"{SESSION}",
                "working_dir":null,"history":[{{"role":"user","text":"hi"}},{{"role":"assistant","text":"hello"}}]}}}}"#
        ))
        .unwrap();
        assert_eq!(open.seq, 7);
        match open.command {
            ControlCommand::NewSession { history, .. } => {
                assert_eq!(
                    history,
                    vec![
                        HistoryEntry {
                            role: HistoryRole::User,
                            text: "hi".into(),
                            attachments: Vec::new(),
                        },
                        HistoryEntry {
                            role: HistoryRole::Assistant,
                            text: "hello".into(),
                            attachments: Vec::new(),
                        },
                    ]
                );
            }
            other => panic!("expected NewSession, got {other:?}"),
        }
        // A session opened before `history` existed still parses.
        let bare: CommandEnvelope = serde_json::from_str(&format!(
            r#"{{"seq":8,"command":{{"type":"new_session","id":"{SESSION}","working_dir":null}}}}"#
        ))
        .unwrap();
        assert!(
            matches!(bare.command, ControlCommand::NewSession { history, .. } if history.is_empty())
        );

        for (json, check) in [
            (
                format!(
                    r#"{{"seq":9,"command":{{"type":"set_model","session_id":"{SESSION}","model":"deepseek/flash"}}}}"#
                ),
                "set_model",
            ),
            (
                format!(
                    r#"{{"seq":10,"command":{{"type":"send_input","session_id":"{SESSION}","text":"list files"}}}}"#
                ),
                "send_input",
            ),
            (
                format!(
                    r#"{{"seq":11,"command":{{"type":"cancel_session","session_id":"{SESSION}"}}}}"#
                ),
                "cancel_session",
            ),
        ] {
            let parsed: CommandEnvelope = serde_json::from_str(&json).unwrap();
            let kind = serde_json::to_value(&parsed.command).unwrap()["type"].clone();
            assert_eq!(kind, check);
        }
    }

    /// The exact JSON a host uploads, as a server will parse it.
    #[test]
    fn slash_commands_are_asked_for_and_listed_in_the_shape_a_server_uses() {
        let asked: CommandEnvelope =
            serde_json::from_str(r#"{"seq":3,"command":{"type":"list_slash_commands"}}"#).unwrap();
        assert!(matches!(asked.command, ControlCommand::ListSlashCommands));

        let listed = ControlEvent::SlashCommands {
            commands: vec![SlashCommandInfo {
                name: "review-pr".into(),
                description: "Review a pull request".into(),
            }],
        };
        assert_eq!(
            serde_json::to_value(&listed).unwrap(),
            serde_json::json!({
                "type": "slash_commands",
                "commands": [{"name": "review-pr", "description": "Review a pull request"}],
            })
        );
    }

    #[test]
    fn a_tool_call_is_described_in_the_shape_a_server_reads() {
        let session = Uuid::parse_str(SESSION).unwrap();
        let started = ControlEvent::ToolCallDescribed {
            session_id: session,
            call_id: "c1".into(),
            action: "Shell".into(),
            title: "ls -la".into(),
            category: "shell".into(),
            intent: None,
            duration_ms: None,
        };
        assert_eq!(
            serde_json::to_value(&started).unwrap(),
            serde_json::json!({"type": "tool_call_described", "session_id": SESSION,
                "call_id": "c1", "action": "Shell", "title": "ls -la", "category": "shell"})
        );
        let finished = ControlEvent::ToolCallDescribed {
            session_id: session,
            call_id: "c1".into(),
            action: "Shell".into(),
            title: "ls -la".into(),
            category: "shell".into(),
            intent: Some("List the files".into()),
            duration_ms: Some(1_250),
        };
        let finished = serde_json::to_value(&finished).unwrap();
        assert_eq!(finished["duration_ms"], 1_250);
        // The model's few words for the call, when it gave them.
        assert_eq!(finished["intent"], "List the files");
    }

    #[test]
    fn a_runs_records_go_to_the_payload_endpoint_and_its_end_names_them() {
        assert_eq!(journal_payload_endpoint("ab12"), "journal/payloads/ab12");
        assert_eq!(
            journal_payload_part_endpoint("ab12", 16_777_216),
            "journal/payloads/ab12/parts/16777216"
        );
        let received: PayloadReceived = serde_json::from_str(r#"{"received":7}"#).unwrap();
        assert_eq!(received.received, 7);
        let end = r#"{"kind":"run_ended","run":"r1","conclusion":"completed","trajectory":{"digest":"aa","bytes":3},"audit":{"digest":"bb","bytes":2,"cut":{"total_bytes":9,"kept_bytes":2}}}"#;
        let body: sven_journal::Body = serde_json::from_str(end).unwrap();
        let sven_journal::Body::RunEnded {
            trajectory, audit, ..
        } = &body
        else {
            panic!("{body:?}");
        };
        assert_eq!(trajectory.as_ref().map(|t| t.bytes), Some(3));
        assert_eq!(
            audit.as_ref().and_then(|a| a.cut).map(|c| c.total_bytes),
            Some(9)
        );
        // A release that names no records writes none, and reads as before.
        let older = r#"{"kind":"run_ended","run":"r1","conclusion":"completed"}"#;
        let body: sven_journal::Body = serde_json::from_str(older).unwrap();
        assert_eq!(serde_json::to_string(&body).unwrap(), older);
    }

    #[test]
    fn a_journal_batch_has_the_shape_a_server_reads_and_skips_kinds_it_does_not_know() {
        let json = r#"{"run":"0b5f3c2e-1d4a-4e8b-9f10-2a3b4c5d6e7f","batch":4,"entries":[{"conversation":"c1","thread":"main","seq":7,"writer":{"kind":"host","id":"0b5f3c2e-1d4a-4e8b-9f10-2a3b4c5d6e7f"},"at_ms":5,"body":{"kind":"message","role":"user","content":{"form":"inline","text":"hi"}}}]}"#;
        let batch: JournalBatch = serde_json::from_str(json).unwrap();
        assert_eq!(batch.batch, 4);
        assert_eq!(batch.entries[0].seq, 7);
        let as_sent = |text: &str| serde_json::from_str::<serde_json::Value>(text).unwrap();
        assert_eq!(serde_json::to_value(&batch).unwrap(), as_sent(json));
        // A kind this release does not know reads as unknown, and goes back
        // to the server as it was written.
        let later = json.replace(r#""kind":"message","role""#, r#""kind":"later","role""#);
        let batch: JournalBatch = serde_json::from_str(&later).unwrap();
        assert_eq!(batch.entries[0].typed_body(), sven_journal::Body::Unknown);
        assert_eq!(serde_json::to_value(&batch).unwrap(), as_sent(&later));
        // The answer an entry belongs to is only added.
        let named = json.replace(r#""at_ms":5,"#, r#""at_ms":5,"answer_id":"a1","#);
        let batch: JournalBatch = serde_json::from_str(&named).unwrap();
        assert_eq!(batch.entries[0].answer_id.as_deref(), Some("a1"));
    }

    /// The server's facts as it sends them on the command stream.
    #[test]
    fn a_journal_append_parses_as_a_server_sends_it() {
        let envelope: CommandEnvelope = serde_json::from_str(&format!(
            r#"{{"seq":9,"command":{{"type":"journal_append","session_id":"{SESSION}","entries":[
            {{"thread":"main","at_ms":1766000000000,"writer":{{"kind":"server","id":"s"}},
              "body":{{"kind":"message","role":"user","content":{{"form":"inline","text":"hi"}}}}}}]}}}}"#
        ))
        .unwrap();
        let ControlCommand::JournalAppend { entries, .. } = envelope.command else {
            panic!("expected journal_append");
        };
        assert_eq!(entries[0].writer, sven_journal::Writer::server("s"));
        assert_eq!(entries[0].body["content"]["text"], "hi");
    }

    /// The literals a server answers a journal read and upload with.
    #[test]
    fn a_servers_journal_page_and_receipt_parse() {
        let page: JournalPage = serde_json::from_str(
            r#"{"head":2,"entries":[{"conversation":"c1","thread":"main","seq":2,"writer":{"kind":"server","id":"s"},"at_ms":9,"body":{"kind":"shown_part","role":"user","part":{"type":"file"}}}]}"#,
        )
        .unwrap();
        assert_eq!(page.head, 2);
        assert_eq!(page.entries[0].body["part"]["type"], "file");
        let receipt: JournalReceipt = serde_json::from_str(
            r#"{"conversations":[{"conversation":"c1","head":7,"accepted":3},
            {"conversation":"c2","head":4,"accepted":0,"refused":{"seq":5,"reason":"conflict"}},
            {"conversation":"c3","head":1,"accepted":0,"refused":{"seq":3,"reason":"gap"}},
            {"conversation":"c4","head":1,"accepted":1,"refused":{"seq":3,"reason":"not_decided"}},
            {"conversation":"c5","head":1,"accepted":0,"refused":{"seq":2,"reason":"from_the_future"}}]}"#,
        )
        .unwrap();
        let reasons: Vec<Option<RefusalReason>> = receipt
            .conversations
            .iter()
            .map(|c| c.refused.as_ref().map(|r| r.reason))
            .collect();
        assert_eq!(
            reasons,
            [
                None,
                Some(RefusalReason::Conflict),
                Some(RefusalReason::Gap),
                Some(RefusalReason::NotDecided),
                Some(RefusalReason::Unknown)
            ]
        );
        assert_eq!(receipt.conversations[0].head, 7);
    }

    #[test]
    fn an_event_batch_has_the_shape_a_server_reads() {
        let session = Uuid::parse_str(SESSION).unwrap();
        let run = Uuid::parse_str("0b5f3c2e-1d4a-4e8b-9f10-2a3b4c5d6e7f").unwrap();
        let batch = EventBatch {
            run,
            events: vec![
                EventEnvelope {
                    seq: 1,
                    event: ControlEvent::Session {
                        session_id: session,
                        event: SessionEvent::TextDelta("Hel".into()),
                        answer_id: None,
                        part: None,
                        offset: None,
                    },
                    traceparent: None,
                    tracestate: None,
                },
                EventEnvelope {
                    seq: 2,
                    event: ControlEvent::Session {
                        session_id: session,
                        event: SessionEvent::ToolCallStarted(ToolCall {
                            id: "call_1".into(),
                            name: "list_dir".into(),
                            args: serde_json::json!({"path": "."}),
                        }),
                        answer_id: None,
                        part: None,
                        offset: None,
                    },
                    traceparent: None,
                    tracestate: None,
                },
                EventEnvelope {
                    seq: 3,
                    event: ControlEvent::Session {
                        session_id: session,
                        event: SessionEvent::ToolCallFinished {
                            call_id: "call_1".into(),
                            tool_name: "list_dir".into(),
                            output: "Cargo.toml".into(),
                            is_error: false,
                            images: Vec::new(),
                            artifacts: Vec::new(),
                        },
                        answer_id: None,
                        part: None,
                        offset: None,
                    },
                    traceparent: None,
                    tracestate: None,
                },
                EventEnvelope {
                    seq: 4,
                    event: ControlEvent::Session {
                        session_id: session,
                        event: SessionEvent::TurnComplete,
                        answer_id: None,
                        part: None,
                        offset: None,
                    },
                    traceparent: None,
                    tracestate: None,
                },
                EventEnvelope {
                    seq: 5,
                    event: ControlEvent::SessionState {
                        session_id: session,
                        state: crate::SessionState::Idle,
                    },
                    traceparent: None,
                    tracestate: None,
                },
            ],
            acked_through: Some(11),
            working: vec![session],
            status: None,
        };
        assert_eq!(
            serde_json::to_value(&batch).unwrap(),
            serde_json::json!({
                "run": "0b5f3c2e-1d4a-4e8b-9f10-2a3b4c5d6e7f",
                "events": [
                    {"seq": 1, "event": {"type": "session", "session_id": SESSION, "event": {"TextDelta": "Hel"}}},
                    {"seq": 2, "event": {"type": "session", "session_id": SESSION,
                        "event": {"ToolCallStarted": {"id": "call_1", "name": "list_dir", "args": {"path": "."}}}}},
                    {"seq": 3, "event": {"type": "session", "session_id": SESSION,
                        "event": {"ToolCallFinished": {"call_id": "call_1", "tool_name": "list_dir",
                            "output": "Cargo.toml", "is_error": false}}}},
                    {"seq": 4, "event": {"type": "session", "session_id": SESSION, "event": "TurnComplete"}},
                    {"seq": 5, "event": {"type": "session_state", "session_id": SESSION, "state": "idle"}}
                ],
                "acked_through": 11,
                "working": [SESSION]
            })
        );
    }

    /// N-1: an upload as v9.0.0 hosts send it (no status, no activity
    /// events) still parses, and this release's status rides along without
    /// changing anything else a server reads.
    #[test]
    fn an_upload_of_v9_parses_and_status_is_only_added() {
        let v9_0_0 = format!(
            r#"{{"run":"0b5f3c2e-1d4a-4e8b-9f10-2a3b4c5d6e7f","events":[{{"seq":1,"event":{{"type":"session_state","session_id":"{SESSION}","state":"running"}}}}],"working":["{SESSION}"]}}"#
        );
        let mut batch: EventBatch = serde_json::from_str(&v9_0_0).unwrap();
        assert!(batch.status.is_none());
        assert_eq!(serde_json::to_string(&batch).unwrap(), v9_0_0);
        batch.status = Some(crate::activity::ActivityTracker::new().status(
            crate::presence::ClientKind::Hosted,
            "9.1.0",
            1,
            None,
        ));
        let mut with_status = serde_json::to_value(&batch).unwrap();
        assert_eq!(with_status["status"]["client"], "hosted");
        with_status.as_object_mut().unwrap().remove("status");
        assert_eq!(
            with_status,
            serde_json::from_str::<serde_json::Value>(&v9_0_0).unwrap()
        );
    }

    /// Trace context only ever adds: a v9.1.0 host's upload and a v9.1.0
    /// server's input parse as before and are written back byte for byte;
    /// with a context, the two fields are the W3C header names.
    #[test]
    fn trace_context_is_only_added_to_inputs_and_uploaded_events() {
        const PARENT: &str = "00-0af7651916cd43dd8448eb211c80319c-b7ad6b7169203331-01";
        let event = format!(
            r#"{{"seq":1,"event":{{"type":"session_state","session_id":"{SESSION}","state":"running"}}}}"#
        );
        let mut envelope: EventEnvelope = serde_json::from_str(&event).unwrap();
        assert_eq!(envelope.traceparent, None);
        assert_eq!(serde_json::to_string(&envelope).unwrap(), event);
        envelope.traceparent = Some(PARENT.into());
        envelope.tracestate = Some("vendor=1".into());
        let traced = serde_json::to_value(&envelope).unwrap();
        assert_eq!(traced["traceparent"], PARENT);
        assert_eq!(traced["tracestate"], "vendor=1");

        let input = format!(
            r#"{{"type":"send_input","session_id":"{SESSION}","text":"hello","answer_id":"a1"}}"#
        );
        let parsed: crate::ControlCommand = serde_json::from_str(&input).unwrap();
        let crate::ControlCommand::SendInput {
            traceparent,
            tracestate,
            ..
        } = &parsed
        else {
            panic!("{parsed:?}");
        };
        assert_eq!((traceparent, tracestate), (&None, &None));
        assert_eq!(
            serde_json::from_str::<serde_json::Value>(&serde_json::to_string(&parsed).unwrap())
                .unwrap(),
            serde_json::from_str::<serde_json::Value>(&input).unwrap()
        );
        let traced: crate::ControlCommand = serde_json::from_value(serde_json::json!({
            "type": "send_input", "session_id": SESSION, "text": "hello",
            "traceparent": PARENT, "tracestate": "vendor=1",
        }))
        .unwrap();
        let crate::ControlCommand::SendInput { traceparent, .. } = traced else {
            panic!("not an input");
        };
        assert_eq!(traceparent.as_deref(), Some(PARENT));
    }

    #[test]
    fn a_finished_call_carries_its_images_on_the_wire_only_when_it_has_any() {
        let finished = |images| SessionEvent::ToolCallFinished {
            call_id: "call_1".into(),
            tool_name: "read_file".into(),
            output: "Image file: a.png".into(),
            is_error: false,
            images,
            artifacts: Vec::new(),
        };
        assert_eq!(
            serde_json::to_value(finished(vec![sven_vocab::ToolImage {
                media_type: "image/png".into(),
                data: "iVBORw0KGgo=".into(),
            }]))
            .unwrap(),
            serde_json::json!({"ToolCallFinished": {"call_id": "call_1", "tool_name": "read_file",
                "output": "Image file: a.png", "is_error": false,
                "images": [{"media_type": "image/png", "data": "iVBORw0KGgo="}]}})
        );
        let plain = serde_json::to_value(finished(Vec::new())).unwrap();
        assert!(plain["ToolCallFinished"].get("images").is_none());
        // A host from before the field sends no `images`.
        let old: SessionEvent = serde_json::from_value(plain).unwrap();
        assert_eq!(old, finished(Vec::new()));
    }

    #[test]
    fn a_finished_call_carries_its_artifacts_on_the_wire_only_when_it_has_any() {
        let finished = |artifacts| SessionEvent::ToolCallFinished {
            call_id: "call_1".into(),
            tool_name: "run_model".into(),
            output: "made one image".into(),
            is_error: false,
            images: Vec::new(),
            artifacts,
        };
        let sunset = sven_vocab::ArtifactRef {
            uri: "mcp-file://files/f1".into(),
            name: "sunset.png".into(),
            mime_type: "image/png".into(),
            size: 1234,
        };
        let json = serde_json::to_value(finished(vec![sunset.clone()])).unwrap();
        assert_eq!(
            json,
            serde_json::json!({"ToolCallFinished": {"call_id": "call_1", "tool_name": "run_model",
                "output": "made one image", "is_error": false,
                "artifacts": [{"uri": "mcp-file://files/f1", "name": "sunset.png",
                    "mimeType": "image/png", "size": 1234}]}})
        );
        assert_eq!(
            serde_json::from_value::<SessionEvent>(json).unwrap(),
            finished(vec![sunset])
        );
        // Without artifacts the field is absent, and a host from before the
        // field sends none: both parse to an empty list.
        let plain = serde_json::to_value(finished(Vec::new())).unwrap();
        assert!(plain["ToolCallFinished"].get("artifacts").is_none());
        let old: SessionEvent = serde_json::from_value(plain).unwrap();
        assert_eq!(old, finished(Vec::new()));
    }

    #[test]
    fn a_history_entry_keeps_its_attachments_only_when_it_has_any() {
        let file = sven_vocab::ArtifactRef {
            uri: "mcp-file://files/f1".into(),
            name: "sunset.png".into(),
            mime_type: "image/png".into(),
            size: 1234,
        };
        let with = HistoryEntry {
            role: HistoryRole::User,
            text: "look".into(),
            attachments: vec![file],
        };
        let json = serde_json::to_value(&with).unwrap();
        assert_eq!(json["attachments"][0]["mimeType"], "image/png");
        assert_eq!(serde_json::from_value::<HistoryEntry>(json).unwrap(), with);
        // An older server sends no field; our own empty list sends none.
        let old: HistoryEntry = serde_json::from_str(r#"{"role":"user","text":"look"}"#).unwrap();
        assert!(old.attachments.is_empty());
        assert!(serde_json::to_value(&old)
            .unwrap()
            .get("attachments")
            .is_none());
    }

    #[test]
    fn discovery_device_fields_are_optional() {
        let with: RemoteDiscovery = serde_json::from_str(
            r#"{"protocol_version":1,"authorize_url":"https://s/connect/sven",
                "device_authorization_url":"https://s/api/w/device",
                "device_token_url":"https://s/api/w/device/token",
                "control_url":"https://s/api/w","openai_base_url":"https://s/v1"}"#,
        )
        .unwrap();
        assert_eq!(
            with.device_authorization_url.as_deref(),
            Some("https://s/api/w/device")
        );
        assert_eq!(
            with.device_token_url.as_deref(),
            Some("https://s/api/w/device/token")
        );
        let without: RemoteDiscovery = serde_json::from_str(
            r#"{"protocol_version":1,"authorize_url":"https://s/connect/sven",
                "control_url":"https://s/api/w","openai_base_url":"https://s/v1"}"#,
        )
        .unwrap();
        assert!(without.device_authorization_url.is_none() && without.device_token_url.is_none());
    }

    #[test]
    fn discovery_code_grant_fields_are_optional() {
        let with: RemoteDiscovery = serde_json::from_str(
            r#"{"protocol_version":1,"authorize_url":"https://s/connect/sven",
                "authorization_endpoint":"https://s/connect/sven/authorize",
                "token_endpoint":"https://s/api/workspace/token",
                "code_display_uri":"https://s/connect/sven/code",
                "control_url":"https://s/api/w","openai_base_url":"https://s/v1"}"#,
        )
        .unwrap();
        assert_eq!(
            with.authorization_endpoint.as_deref(),
            Some("https://s/connect/sven/authorize")
        );
        assert_eq!(
            with.token_endpoint.as_deref(),
            Some("https://s/api/workspace/token")
        );
        assert_eq!(
            with.code_display_uri.as_deref(),
            Some("https://s/connect/sven/code")
        );
    }

    #[test]
    fn discovery_ignores_fields_it_does_not_know() {
        let found: RemoteDiscovery = serde_json::from_str(
            r#"{"protocol_version":1,"authorize_url":"https://s/connect/sven","control_url":"https://s/api/sven",
                "openai_base_url":"https://s/v1","added_later":true}"#,
        )
        .unwrap();
        assert_eq!(found.protocol_version, REMOTE_PROTOCOL_VERSION);
        assert_eq!(
            control_endpoint(&found.control_url, "commands"),
            "https://s/api/sven/commands"
        );
        assert_eq!(
            control_endpoint("https://s/api/sven/", "/events"),
            "https://s/api/sven/events"
        );
    }
}
