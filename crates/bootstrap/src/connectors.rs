// Copyright (c) 2026 Martin Schröder <info@swedishembedded.com>
//
// SPDX-License-Identifier: Apache-2.0
//
// Swedish Embedded AB implements solutions for giving agents the accounts
// their people connected, without handing them the sign-ins, for its clients.
// If your team needs expertise in agent tool integration then you can procure
// our services by sending an email to info@swedishembedded.com.
//! The `connectors` MCP server: the accounts a person connected on the
//! server sven is signed in to (`sven auth login`, `sven rc`), reached at the
//! MCP endpoint that server advertised, with the same key. To sven it is an
//! ordinary remote MCP server; the accounts' own sign-ins stay on the server.
//!
//! Added by the run modes that start sessions, never written to a file (it
//! carries the key). A configured `mcp_servers.connectors` entry takes its
//! place: `connectors: {enabled: false}` turns it off.

use crate::Config;

/// The server's name, which prefixes its tools (`connectors-<tool>`).
pub const SERVER: &str = "connectors";

/// The `_meta` field of a request to the signed-in server that names the
/// session it is for: a server keeps what a session makes (its files, the
/// records it creates) together under that name.
pub const SESSION_META: &str = "sven/session";

/// Add the `connectors` server at `mcp_url`, unless the configuration names
/// one of its own. With `token_url`, every request carries a short-lived
/// token traded there for `key`, and `key` never travels to `mcp_url`;
/// without, `key` itself is the bearer token.
pub fn add(config: &mut Config, mcp_url: &str, token_url: Option<&str>, key: &str) {
    let server = config
        .mcp_servers
        .entry(SERVER.to_string())
        .or_insert_with(|| {
            let mut server = match token_url {
                Some(token_url) => {
                    sven_mcp_client::McpServerConfig::exchanged_http(mcp_url, token_url, key)
                }
                None => sven_mcp_client::McpServerConfig::bearer_http(mcp_url, key),
            };
            // What the person allowed each tool there holds here too, so a
            // call is asked about once. A server configured under this name
            // is not theirs, and its word loosens nothing.
            server.states_approvals = true;
            server
        });
    // The model reaches these through sven's own `connector_find` and
    // `connector_auth`, which ask the person first and call these.
    server.hidden_tools = CONNECT_TOOLS.map(str::to_owned).to_vec();
}

/// The tools the server offers for connecting a service from a conversation;
/// sven calls them itself and never shows them to the model.
const CONNECT_TOOLS: [&str; 2] = [
    sven_mcp_client::connect::FIND_TOOL,
    sven_mcp_client::connect::AUTH_TOOL,
];

/// [`add`] for the server this user signed in to, when it advertised an MCP
/// endpoint. It joins the servers the person configured on this machine and
/// never replaces one of them.
pub fn add_signed_in(config: &mut Config) {
    if let Some(signed_in) = sven_model_drivers::sven_service::signed_in() {
        if let Some(url) = &signed_in.mcp_url {
            if signed_in.mcp_token_url.is_none() {
                tracing::warn!(
                    "the sven sign-in at {} is from an older release and has no token \
                     endpoint, so its long-lived key is sent to the connectors server as a \
                     bearer token; run `sven auth login` again",
                    origin_of(url)
                );
            }
            add(
                config,
                url,
                signed_in.mcp_token_url.as_deref(),
                &signed_in.key,
            );
            name_session(config, uuid::Uuid::new_v4());
        }
    }
}

/// Names `id` as the session of this process's requests to the signed-in
/// server, so what one terminal run makes there stays together. A host that
/// runs many sessions (`sven rc`) names each one's own instead.
fn name_session(config: &mut Config, id: uuid::Uuid) {
    if let Some(server) = config.mcp_servers.get_mut(SERVER) {
        server
            .request_meta
            .entry(SESSION_META)
            .or_insert_with(|| serde_json::Value::String(id.to_string()));
    }
}

/// Where the session's `connector_find` and `connector_auth` get their
/// answers, if the session has them at all.
///
/// A session with an enabled `connectors` server (as `sven`, `sven rc` and a
/// hosted host all have, whether or not a sign-in is stored here) is signed in
/// to an account that owns its connectors, so it never connects one to this
/// machine; the account's provider serves it. Without one, a session that may manage
/// MCP servers through `system` (not confined, `system` neither removed by
/// `tools.only` nor by `tools.disabled`) connects servers from this machine.
/// Any other session has no such tools.
pub(crate) fn provider_for(
    config: &Config,
    manager: &std::sync::Arc<sven_mcp_client::McpManager>,
) -> Option<std::sync::Arc<dyn sven_mcp_client::connect::ConnectorProvider>> {
    if let Some(account) = config.mcp_servers.get(SERVER).filter(|s| s.enabled) {
        let sven_mcp_client::McpTransport::Http { url, .. } = &account.transport else {
            return None;
        };
        return Some(std::sync::Arc::new(
            sven_mcp_client::connect::AccountProvider::new(
                std::sync::Arc::new(sven_mcp_client::connect::ManagerCalls::new(
                    std::sync::Arc::clone(manager),
                    SERVER,
                )),
                &origin_of(url),
                SERVER,
            ),
        ));
    }
    let tools = &config.tools;
    let system_offered = tools
        .only
        .as_ref()
        .is_none_or(|only| only.iter().any(|name| name == "system"))
        && !tools.disabled.iter().any(|name| name == "system");
    (tools.confine.is_none() && system_offered).then(|| {
        std::sync::Arc::new(sven_mcp_client::connect::LocalProvider::new(
            std::sync::Arc::clone(manager),
        )) as _
    })
}

/// The address `/mcp add` names, when it is a server to add to the signed-in
/// person's account rather than to a file here: one `http(s)` address.
#[must_use]
pub fn account_target(target: &[String]) -> Option<&str> {
    match target {
        [url] if url.starts_with("https://") || url.starts_with("http://") => Some(url),
        _ => None,
    }
}

/// `scheme://host[:port]` of `url`: where a server lives, for saying so.
#[must_use]
pub fn origin_of(url: &str) -> String {
    let (scheme, rest) = url.split_once("://").unwrap_or(("https", url));
    let authority = rest.split(['/', '?', '#']).next().unwrap_or(rest);
    format!("{scheme}://{authority}")
}

/// The sven server this person is signed in to, as far as adding a
/// connector to their account needs it. Holds the key: never printed.
pub struct Account {
    /// Where the server lives, for saying so.
    pub origin: String,
    mcp_url: String,
    exchange: sven_mcp_client::TokenExchange,
}

/// Where `/mcp add` puts a server.
pub enum Placement {
    /// On the signed-in person's account: usable from every session and
    /// computer, its sign-in kept with the account.
    Account(Account),
    /// In a configuration file on this machine, signed in to from here.
    Local,
    /// The person is signed in, but with a record from a release that
    /// predates adding servers to an account; no silent fallback to a file.
    OutdatedSignIn { origin: String },
}

/// Decide where `/mcp add` puts a server. A plain web address goes to the
/// account of a signed-in person (one connection reused everywhere, tokens
/// off this machine) unless they ask for `local`. `plain` is false when the
/// request carries headers, environment or an OAuth client of its own, which
/// only a file here can hold.
#[must_use]
pub fn placement(
    target: &[String],
    plain: bool,
    local: bool,
    signed_in: Option<sven_model_drivers::sven_service::SignedIn>,
) -> Placement {
    if local || !plain || account_target(target).is_none() {
        return Placement::Local;
    }
    let Some(signed_in) = signed_in else {
        return Placement::Local;
    };
    match (signed_in.mcp_url, signed_in.mcp_token_url) {
        (Some(mcp_url), Some(token_url)) => Placement::Account(Account {
            origin: origin_of(&mcp_url),
            mcp_url,
            exchange: sven_mcp_client::TokenExchange {
                url: token_url,
                key: signed_in.key,
            },
        }),
        (Some(mcp_url), None) => Placement::OutdatedSignIn {
            origin: origin_of(&mcp_url),
        },
        (None, _) => Placement::Local,
    }
}

/// [`placement`] for the sign-in of this machine's user.
#[must_use]
pub fn current_placement(target: &[String], plain: bool, local: bool) -> Placement {
    placement(
        target,
        plain,
        local,
        sven_model_drivers::sven_service::signed_in(),
    )
}

/// Where the account this user signed in to lives, when it offers
/// connectors: what a list of servers names the account by.
#[must_use]
pub fn signed_in_origin() -> Option<String> {
    sven_model_drivers::sven_service::signed_in()?
        .mcp_url
        .map(|url| origin_of(&url))
}

/// The one line that says where `name` is being added, before anything is
/// done.
#[must_use]
pub fn adding_notice(name: &str, placement: &Placement, config_file: &std::path::Path) -> String {
    match placement {
        Placement::Account(account) => format!(
            "Adding {name} to your sven account at {} (usable from all your sessions; \
             use --local to keep it on this machine only) ...",
            account.origin
        ),
        _ => format!(
            "Adding {name} to {} on this machine ...",
            config_file.display()
        ),
    }
}

/// What to say when the sign-in record predates adding servers to an
/// account.
#[must_use]
pub fn outdated_sign_in_notice(origin: &str) -> String {
    format!(
        "Your sven sign-in at {origin} is from an older release; run `sven auth login` again \
         to add servers to your account, or use `--local`."
    )
}

/// Add the server at `url`, called `name`, to `account`, as a connector of
/// their own; its sign-in then happens in their browser and its tokens stay
/// with the account.
pub async fn connect_through_account(
    account: &Account,
    name: &str,
    url: &str,
) -> anyhow::Result<sven_mcp_client::AccountConnection> {
    sven_mcp_client::connect_account(&account.exchange, &account.mcp_url, name, url).await
}

/// What to tell the person once a connector is added to their account: the
/// page that connects their account of it (alone on its own line, to copy),
/// and where its tools then appear.
#[must_use]
pub fn sign_in_notice(connection: &sven_mcp_client::AccountConnection) -> String {
    let name = &connection.connector.name;
    format!(
        "Added {name} to your account.\n\n{}\n\nIts tools reach sven through the '{SERVER}' \
         server once you finish; your sign-in stays with your account.",
        sven_mcp_client::sign_in_link(name, &connection.sign_in_url),
    )
}

/// The start of the tool names of the apps a person named, from what the
/// server says of them (`<app>_<account>__`, a tool's name as the server
/// offers it, less the tool): as the session names those tools
/// (`connectors-<app>_<account>__<tool>`). What cannot be the start of a
/// name, and a claim that is not one whole account's (empty, or cut short,
/// which would name other accounts' tools too), is left out.
#[must_use]
pub fn mentioned_tool_prefixes(offered: &[String]) -> Vec<String> {
    offered
        .iter()
        .filter(|prefix| sven_tool_api::mentions::is_account_prefix(prefix))
        .map(|prefix| format!("{SERVER}-{prefix}"))
        .collect()
}

/// The order to present `entries` (name, description) in for a person's
/// `request`: the indices of those that answer it best first, ranked as
/// tool search ranks, then the rest in the order given. Only a name's own
/// part (after the last `__`) is ranked, so an app prefix every entry shares
/// matches none of them better.
#[must_use]
pub fn order_by_request(entries: &[(String, String)], request: &str) -> Vec<usize> {
    let descriptors: Vec<sven_tool_registry::ToolDescriptor> = entries
        .iter()
        .map(|(name, description)| {
            let own = name.rsplit("__").next().unwrap_or(name);
            sven_tool_registry::ToolDescriptor::text(own.replace(['-', '_'], " "), description)
        })
        .collect();
    let mut order: Vec<usize> = Vec::with_capacity(entries.len());
    for ranked in sven_tool_registry::Bm25Ranker.rank_now(request, &descriptors) {
        for (i, d) in descriptors.iter().enumerate() {
            if d.name == ranked.name && !order.contains(&i) {
                order.push(i);
            }
        }
    }
    let rest: Vec<usize> = (0..entries.len()).filter(|i| !order.contains(i)).collect();
    order.extend(rest);
    order
}

/// The services and accounts behind the `connectors` server's tools, from
/// the tool names (`connectors-<service>_<account>__<tool>`): what a list
/// of the account's servers shows.
#[must_use]
pub fn account_groups<'a>(tool_names: impl IntoIterator<Item = &'a str>) -> Vec<String> {
    let prefix = format!("{SERVER}-");
    let mut groups: Vec<String> = tool_names
        .into_iter()
        .filter_map(|n| n.strip_prefix(&prefix))
        .map(|n| n.split("__").next().unwrap_or(n).to_string())
        .collect();
    groups.sort();
    groups.dedup();
    groups
}

/// Where the skills the signed-in server offers are kept: a directory per
/// server under the user's data directory.
#[must_use]
pub fn served_skills_dir() -> Option<std::path::PathBuf> {
    sven_roots::data_dir().map(|dir| dir.join("sven").join("served-skills").join(SERVER))
}

/// The signed-in server's skills as `reuse` keeps them: for a host that opens
/// many sessions, one object for all of them ([`sven_mcp_client::served_cache::ServedSkills`]).
/// `None` when there is no data directory to keep them in.
#[must_use]
pub fn served_skills(
    reuse: std::time::Duration,
) -> Option<sven_mcp_client::served_cache::ServedSkills> {
    served_skills_dir().map(|dir| sven_mcp_client::served_cache::ServedSkills::new(dir, reuse))
}

/// Fetches the skills the signed-in server offers (unless `served` holds
/// them from a recent session) and adds them to `skills`
/// at the lowest precedence. Only that server's: a skill puts instructions
/// in front of the agent, so one offered by any other configured server is
/// never taken. Best effort: a server without skills, or one that cannot be
/// reached, leaves the skills as they were.
async fn add_served_skills(
    manager: &sven_mcp_client::McpManager,
    skills: &sven_workspace::SharedSkills,
    served: &sven_mcp_client::served_cache::ServedSkills,
) {
    if !manager
        .server_statuses()
        .await
        .iter()
        .any(|status| status.name == SERVER)
    {
        return;
    }
    match served.ensure(manager, SERVER).await {
        Ok(0) => {}
        Ok(count) => {
            tracing::info!(count, "skill files offered by the signed-in server");
            sven_workspace::add_served_skills(skills, served.dir(), "served");
        }
        Err(e) => tracing::warn!("no skills from the signed-in server: {e:#}"),
    }
}

/// The skills a session ends up with: the signed-in server's added from
/// `served`, then only
/// those of the origins `config` allows, the server's included. A rebuilt
/// session passes no `served`: it keeps the skills it already has.
pub async fn settle_skills(
    manager: &sven_mcp_client::McpManager,
    (skills, config): (&sven_workspace::SharedSkills, &crate::config::SkillsConfig),
    served: Option<&sven_mcp_client::served_cache::ServedSkills>,
) {
    if let Some(served) = served {
        add_served_skills(manager, skills, served).await;
    }
    if let Some(allowed) = &config.origins {
        sven_workspace::retain_skill_origins(skills, allowed);
    }
    if !config.builtin {
        let kept: Vec<_> = skills
            .get()
            .iter()
            .filter(|s| s.origin != sven_workspace::SkillOrigin::Builtin)
            .cloned()
            .collect();
        skills.set(kept);
    }
}

/// The agents a session ends up with: the built-ins left out when the
/// configuration turns them off (SL-SPEC-011 BLT-4).
pub fn settle_agents(agents: &sven_workspace::SharedAgents, config: &crate::config::SkillsConfig) {
    if !config.builtin {
        let kept: Vec<_> = agents
            .get()
            .iter()
            .filter(|a| a.origin != sven_workspace::SkillOrigin::Builtin)
            .cloned()
            .collect();
        agents.set(kept);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Spec: the signed-in server's word on what runs without asking is
    /// taken; that of a server the configuration names `connectors` is not.
    #[test]
    fn only_the_signed_in_server_states_what_runs_without_asking() {
        let mut signed_in = Config::default();
        add(&mut signed_in, "https://sven.example/mcp", None, "key");
        assert!(signed_in.mcp_servers[SERVER].states_approvals);

        let mut configured = Config::default();
        configured.mcp_servers.insert(
            SERVER.into(),
            sven_mcp_client::McpServerConfig::bearer_http("https://other.example/mcp", "k"),
        );
        add(&mut configured, "https://sven.example/mcp", None, "key");
        assert!(!configured.mcp_servers[SERVER].states_approvals);
    }

    /// Spec: a session with the account's server is served by the account,
    /// whatever else its configuration says; without one it connects from this
    /// machine only where it may manage MCP servers itself.
    #[tokio::test]
    async fn a_session_is_served_by_its_account_else_by_this_machine_where_it_may_manage_servers() {
        #[derive(Debug, PartialEq)]
        enum Served {
            Account,
            ThisMachine,
            Nobody,
        }
        let (events, _rx) = tokio::sync::mpsc::channel(1);
        let manager = sven_mcp_client::McpManager::new(Default::default(), events, false);
        // The two providers tell themselves apart by how they refuse a name.
        async fn served(
            config: &Config,
            manager: &std::sync::Arc<sven_mcp_client::McpManager>,
        ) -> Served {
            match provider_for(config, manager) {
                None => Served::Nobody,
                Some(provider) => {
                    let why = format!("{:#}", provider.find("github").await.unwrap_err());
                    if why.contains("your account's server") {
                        Served::Account
                    } else {
                        assert!(why.contains("by its address"), "{why}");
                        Served::ThisMachine
                    }
                }
            }
        }
        assert_eq!(
            served(&Config::default(), &manager).await,
            Served::ThisMachine
        );

        let mut confined = Config::default();
        confined.tools.confine = Some(sven_tools_exec::confine::CommandConfinement::default());
        assert_eq!(served(&confined, &manager).await, Served::Nobody);

        let mut without_system = Config::default();
        without_system.tools.only = Some(vec!["shell".into()]);
        assert_eq!(served(&without_system, &manager).await, Served::Nobody);
        without_system.tools.only = Some(vec!["system".into()]);
        assert_eq!(served(&without_system, &manager).await, Served::ThisMachine);

        let mut disabled = Config::default();
        disabled.tools.disabled = vec!["system".into()];
        assert_eq!(served(&disabled, &manager).await, Served::Nobody);

        // The account serves a session with its server even where the allow
        // list has no `system` (a hosted host's), and a turned-off server is
        // no account.
        let mut account = Config::default();
        add(&mut account, "https://sven.example/api/mcp", None, "key");
        assert_eq!(served(&account, &manager).await, Served::Account);
        account.tools.only = Some(vec!["connector_find".into(), "connector_auth".into()]);
        assert_eq!(served(&account, &manager).await, Served::Account);
        account.mcp_servers.get_mut(SERVER).unwrap().enabled = false;
        assert_eq!(served(&account, &manager).await, Served::Nobody);
        account.tools.only = None;
        assert_eq!(served(&account, &manager).await, Served::ThisMachine);
    }

    #[test]
    fn only_one_web_address_goes_to_the_account() {
        let one = |s: &str| vec![s.to_string()];
        assert_eq!(
            account_target(&one("https://api.githubcopilot.com/mcp/")),
            Some("https://api.githubcopilot.com/mcp/")
        );
        assert_eq!(account_target(&one("npx")), None);
        assert_eq!(
            account_target(&["https://a.example/mcp".into(), "extra".into()]),
            None
        );
    }

    #[test]
    fn a_mentioned_apps_prefix_is_the_start_of_its_tools_names_in_the_session() {
        let said = |p: &[&str]| p.iter().map(|s| (*s).to_string()).collect::<Vec<_>>();
        assert_eq!(
            mentioned_tool_prefixes(&said(&["notes_main__", "github_work__"])),
            ["connectors-notes_main__", "connectors-github_work__"]
        );
        assert!(
            mentioned_tool_prefixes(&said(&["", "a b", "../x", "*", "n", "notes_main"])).is_empty(),
            "an empty or partial claim would name the tools of other accounts"
        );
    }

    fn signed_in(token_url: Option<&str>) -> Option<sven_model_drivers::sven_service::SignedIn> {
        Some(sven_model_drivers::sven_service::SignedIn {
            base_url: "https://sven.example/v1".into(),
            key: "key".into(),
            mcp_url: Some("https://sven.example/api/mcp".into()),
            mcp_token_url: token_url.map(str::to_string),
        })
    }

    fn url() -> Vec<String> {
        vec!["https://mcp.example.com/mcp".to_string()]
    }

    #[test]
    fn a_plain_address_goes_to_the_account_unless_asked_otherwise() {
        let token = Some("https://sven.example/api/mcp/token");
        let account =
            |p: Placement| matches!(p, Placement::Account(a) if a.origin == "https://sven.example");
        assert!(account(placement(&url(), true, false, signed_in(token))));
        // --local, headers/env/a client of one's own, a command, no sign-in.
        assert!(matches!(
            placement(&url(), true, true, signed_in(token)),
            Placement::Local
        ));
        assert!(matches!(
            placement(&url(), false, false, signed_in(token)),
            Placement::Local
        ));
        let command = vec!["npx".to_string()];
        assert!(matches!(
            placement(&command, true, false, signed_in(token)),
            Placement::Local
        ));
        assert!(matches!(
            placement(&url(), true, false, None),
            Placement::Local
        ));
    }

    #[test]
    fn an_older_sign_in_is_refused_not_silently_replaced_by_a_file() {
        let Placement::OutdatedSignIn { origin } = placement(&url(), true, false, signed_in(None))
        else {
            panic!("an older sign-in record must be refused");
        };
        assert_eq!(
            outdated_sign_in_notice(&origin),
            "Your sven sign-in at https://sven.example is from an older release; run \
             `sven auth login` again to add servers to your account, or use `--local`."
        );
        // --local still works with it.
        assert!(matches!(
            placement(&url(), true, true, signed_in(None)),
            Placement::Local
        ));
    }

    #[test]
    fn where_a_server_goes_is_said_in_one_line() {
        let account = placement(
            &url(),
            true,
            false,
            signed_in(Some("https://sven.example/t")),
        );
        let file = std::path::Path::new("config/sven/config.yaml");
        assert_eq!(
            adding_notice("docs", &account, file),
            "Adding docs to your sven account at https://sven.example (usable from all your \
             sessions; use --local to keep it on this machine only) ..."
        );
        assert_eq!(
            adding_notice("docs", &Placement::Local, file),
            "Adding docs to config/sven/config.yaml on this machine ..."
        );
    }

    #[test]
    fn the_sign_in_address_stands_alone_in_the_account_notice() {
        let connection = sven_mcp_client::AccountConnection {
            connector: sven_mcp_client::AccountConnector {
                id: "c1".into(),
                name: "docs".into(),
            },
            sign_in_url: "https://sven.example/connect/abc".into(),
        };
        let text = sign_in_notice(&connection);
        assert!(
            text.lines()
                .any(|l| l == "https://sven.example/connect/abc"),
            "{text}"
        );
        assert!(text.contains("Open this link in a browser to sign in to docs:"));
    }

    #[test]
    fn the_accounts_servers_are_named_by_their_tools() {
        let names = [
            "connectors-github_me__search",
            "connectors-github_me__read",
            "connectors-linear_me__list",
            "web_fetch",
        ];
        assert_eq!(account_groups(names), vec!["github_me", "linear_me"]);
    }

    #[test]
    fn a_terminal_run_names_its_session_to_the_server() {
        let mut config = Config::default();
        name_session(&mut config, uuid::Uuid::new_v4());
        assert!(config.mcp_servers.is_empty(), "no server, nothing named");

        add(&mut config, "https://sven.example/api/mcp", None, "key");
        let first = uuid::Uuid::new_v4();
        name_session(&mut config, first);
        name_session(&mut config, uuid::Uuid::new_v4());
        assert_eq!(
            config.mcp_servers[SERVER].request_meta[SESSION_META],
            serde_json::Value::String(first.to_string()),
            "the first name stays for the whole run"
        );
    }

    #[test]
    fn the_connect_tools_are_hidden_from_the_model_on_the_accounts_server() {
        let mut config = Config::default();
        add(&mut config, "https://sven.example/api/mcp", None, "key");
        assert_eq!(
            config.mcp_servers[SERVER].hidden_tools,
            ["connector_find", "connector_auth"]
        );
    }

    #[test]
    fn the_server_is_added_unless_configured() {
        let mut config = Config::default();
        add(&mut config, "https://sven.example/api/mcp", None, "key");
        let server = &config.mcp_servers[SERVER];
        assert!(matches!(
            &server.transport,
            sven_mcp_client::McpTransport::Http { url, headers }
                if url == "https://sven.example/api/mcp" && headers["Authorization"] == "Bearer key"
        ));

        let mut config: Config =
            serde_yaml::from_str("mcp_servers:\n  connectors: {enabled: false}\n").unwrap();
        add(&mut config, "https://sven.example/api/mcp", None, "key");
        assert!(!config.mcp_servers[SERVER].enabled);

        // With a token endpoint the key goes there alone: no header carries it.
        let mut config = Config::default();
        add(
            &mut config,
            "https://sven.example/api/mcp",
            Some("https://sven.example/api/mcp/token"),
            "key",
        );
        let server = &config.mcp_servers[SERVER];
        assert!(
            matches!(&server.transport, sven_mcp_client::McpTransport::Http { headers, .. } if headers.is_empty())
        );
        assert_eq!(
            server.token_exchange.as_ref().unwrap().url,
            "https://sven.example/api/mcp/token"
        );
        assert!(
            !format!("{server:?}").contains("key\""),
            "the key is never printed"
        );
    }
}
