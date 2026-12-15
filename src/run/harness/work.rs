// Copyright (c) 2026 Martin Schröder <info@swedishembedded.com>
//
// SPDX-License-Identifier: Apache-2.0
//! `sven harness work`: the worker side of a served harness run
//! ([`sven_control::work`]).
//!
//! The worker fetches its run's descriptor, lays the package's skills and
//! scripts and the run's files out, and runs the harness (resuming the
//! run's checkpoint when it has one). At every publishing task's boundary it
//! uploads the task's files and the run's checkpoint and commits them
//! together, and at every finished `for_each` item it commits the checkpoint,
//! each before the run goes on; a heartbeat tells it whether to go on, pause at the next
//! boundary, or stop. Every request carries the generation it was started
//! for: once the server answers `409` another worker owns the run, and this
//! one stops without committing or finishing anything more.
//!
//! Two levels of trust share the process. The worker is trusted: it holds the
//! run's token and model key and runs the plan, the model calls, the gates,
//! the checkpoints and the run protocol, unconfined. The agent's commands are
//! not: the `shell` tool starts each of them under a Linux Landlock domain
//! ([`agent_confinement`]) that reaches only the workspace and a private tmp
//! for writing, the package's `bin`, the `PATH`'s directories and the system
//! set for running programs, and no network. The login file, the package's
//! gate scripts and data, the scratchpad and the worker's scratch are outside
//! it, and the worker is non-dumpable so a command cannot read its memory.
//! A kernel that cannot enforce all of it refuses the run before it starts.
//! The MCP servers a package declares beside its workflow run under the same
//! confinement ([`super::work_mcp`]), and a run whose servers do not start
//! fails before its first step.
//!
//! Swedish Embedded AB implements solutions for running agent workflows on
//! disposable workers without losing work for its clients. If your team
//! needs expertise in durable agent execution then you can procure our
//! services by sending an email to info@swedishembedded.com.

use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use std::time::Duration;

use super::work_approvals::Relay;
use super::work_client::{commit, inside, upload_records, Client, Superseded};
use super::work_package;
use super::work_records;
use anyhow::{anyhow, bail, Context, Result};
use serde_json::{json, Value};
use sven_control::work::{
    Desired, Finish, Heartbeat, HeartbeatAnswer, PackageFormat, RunDescriptor, WorkLogin,
    TOKEN_REF_RUN, WORK_PROTOCOL_VERSION,
};
use sven_model::ModelProvider;
use sven_sdk::{ApprovalPolicy, CancelToken, Engine, HarnessCheckpoint, RunOptions, Toolset};
use sven_tools_exec::confine::CommandConfinement;

/// How a worker's run ended.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum WorkEnd {
    /// The harness reached its verdict, and the server has it.
    Finished,
    /// Paused at a boundary; the server has the checkpoint.
    Paused,
    /// The server cancelled the run.
    Cancelled,
    /// Another worker owns the run now; nothing more was committed.
    Superseded,
}

/// What a worker runs with.
pub(crate) struct WorkOptions {
    pub login: WorkLogin,
    /// Where the run's files are laid out and its tools work.
    pub workspace: PathBuf,
    /// The run's private directory: the package's scripts, the scratchpad.
    pub scratch: PathBuf,
    pub heartbeat: Duration,
    /// Every model call goes here instead of the run's endpoint (tests).
    pub provider: Option<Arc<dyn ModelProvider>>,
}

/// What a laid-out package gives the run.
struct LaidOut {
    /// The text the engine loads the harness from.
    harness_text: String,
    /// The package's `bin`, which goes first on the `PATH` of the commands
    /// the run's tools start; none for a bundle or a tar without one.
    bin: Option<PathBuf>,
    /// The directory of the main workflow, where the package declares its
    /// MCP servers; none for a bundle.
    harness_dir: Option<PathBuf>,
    /// The harness bundle's content digest, when the package compiles to one.
    bundle_digest: Option<String>,
}

/// Lays the run's package out.
///
/// A bundle is written to `package_dir`. A tar is unpacked there read-only,
/// and its main workflow is read from its place in the unpacked tree, so the
/// workflows it imports are found beside it. In both, the skills are copied
/// to where the agent finds skills in `workspace`.
fn lay_out_package(
    descriptor: &RunDescriptor,
    package: &[u8],
    package_dir: &Path,
    workspace: &Path,
) -> Result<LaidOut> {
    let skills = match descriptor.package_format {
        PackageFormat::Bundle => {
            if descriptor.harness.is_some()
                || descriptor.skills.is_some()
                || descriptor.bin.is_some()
            {
                bail!("harness, skills and bin name paths of a tar package, not of a bundle");
            }
            let bundle: sven_harness_spec::HarnessBundle =
                serde_json::from_slice(package).context("the package")?;
            sven_harness_spec::resources::materialize(&bundle.resources, package_dir)?;
            let text = serde_json::to_string(&bundle)?;
            let bundle_digest = bundle.compile().map(|c| c.digest).ok();
            install_skills(&package_dir.join("skills"), workspace)?;
            return Ok(LaidOut {
                harness_text: text,
                bin: None,
                harness_dir: None,
                bundle_digest,
            });
        }
        PackageFormat::Tar => descriptor.skills.as_deref(),
    };
    let main = descriptor
        .harness
        .as_deref()
        .ok_or_else(|| anyhow!("a tar package names its main workflow in `harness`"))?;
    work_package::unpack_tar(package, package_dir).context("the package")?;
    let main = work_package::package_path(package_dir, main).context("harness")?;
    if let Some(skills) = skills {
        let skills = work_package::package_path(package_dir, skills).context("skills")?;
        install_skills(&skills, workspace)?;
    }
    let bin = descriptor
        .bin
        .as_deref()
        .map(|bin| work_package::package_path(package_dir, bin).context("bin"))
        .transpose()?;
    let source = super::source::Source::open(&main)?;
    Ok(LaidOut {
        harness_text: source.text,
        bin,
        harness_dir: main.parent().map(Path::to_path_buf),
        bundle_digest: source.bundle_digest,
    })
}

/// Copies the skills in `from`, when it is a directory, to where the agent
/// finds skills in `workspace`.
fn install_skills(from: &Path, workspace: &Path) -> Result<()> {
    if from.is_dir() {
        work_package::copy_tree(from, &workspace.join(".agents").join("skills"))?;
    }
    Ok(())
}

/// What the agent's commands may reach (see the module docs): the workspace
/// and a private tmp in `scratch` for writing; the package's `bin` and the
/// toolchain directories of this process's `PATH` for running programs, and
/// the system set. The run's login, `scratch` itself (the package, the
/// scratchpad, the gate scripts) and everything else are out of reach.
pub(super) fn agent_confinement(
    workspace: &Path,
    scratch: &Path,
    bin: Option<&Path>,
) -> Result<CommandConfinement> {
    let tmpdir = scratch.join("agent-tmp");
    std::fs::create_dir_all(&tmpdir).with_context(|| tmpdir.display().to_string())?;
    Ok(CommandConfinement {
        writable: vec![workspace.to_path_buf(), tmpdir.clone()],
        read_exec: bin
            .map(Path::to_path_buf)
            .into_iter()
            .chain(sven_tools_exec::search_path_dirs())
            .collect(),
        tmpdir: Some(tmpdir),
        connect_ports: Vec::new(),
    })
}

/// The provider entry the run's own endpoint is configured under, for the
/// models the run reaches by spec (its OCR model).
const RUN_PROVIDER: &str = "run";
/// The `ocr.models` alias of the run's OCR model.
const RUN_OCR_MODEL: &str = "run-ocr";

/// How the run's document tools read documents: confined or not, and the OCR
/// model the descriptor names, reached on the run's endpoint with its token.
fn read_documents(config: &mut sven_sdk::config::Config, descriptor: &RunDescriptor, token: &str) {
    let documents = &descriptor.documents;
    config.ocr.isolate = Some(documents.isolate);
    if let Some(model) = &documents.ocr_model {
        config.providers.insert(
            RUN_PROVIDER.to_string(),
            sven_model_drivers::ProviderEntry {
                name: "openai".into(),
                base_url: Some(descriptor.models.openai_base_url.clone()),
                api_key: Some(token.to_string()),
                // The server named it to read page images.
                input_modalities: Some(vec!["text".into(), "image".into()]),
                ..sven_model_drivers::ProviderEntry::default()
            },
        );
        config.ocr.models.insert(
            RUN_OCR_MODEL.to_string(),
            sven_bootstrap::config::Specs::One(format!("{RUN_PROVIDER}/{model}")),
        );
        config.ocr.model = Some(RUN_OCR_MODEL.to_string());
    }
}

/// The HTTP MCP servers the descriptor names, each with the token its
/// `token_ref` names.
fn launched_servers(
    descriptor: &RunDescriptor,
    token: &str,
) -> Result<Vec<super::launcher_mcp::LaunchedServer>> {
    descriptor
        .mcp_servers
        .iter()
        .map(|server| {
            if server.token_ref != TOKEN_REF_RUN {
                bail!(
                    "MCP server `{}` names token `{}`; this worker knows only `{TOKEN_REF_RUN}`",
                    server.name,
                    server.token_ref
                );
            }
            Ok(super::launcher_mcp::LaunchedServer {
                name: server.name.clone(),
                url: server.url.clone(),
                token: Some(token.to_string()),
                // Every generation of the run calls under its id, so a
                // resumed worker's repeat of a call is recognised.
                call_scope: Some(descriptor.run_id.to_string()),
            })
        })
        .collect()
}

/// Runs the run the login names to its end.
/// The server's steering messages (revision 3): each handed to the run once,
/// and acknowledged until a heartbeat carrying the acknowledgement is
/// answered. One the run cannot take now (it is not executing yet) is taken
/// when the server repeats it.
struct Steering {
    run: sven_sdk::HarnessSteering,
    taken: std::collections::HashSet<String>,
    unacknowledged: Vec<String>,
}

impl Steering {
    fn new(run: sven_sdk::HarnessSteering) -> Self {
        Self {
            run,
            taken: std::collections::HashSet::new(),
            unacknowledged: Vec::new(),
        }
    }

    fn unacknowledged(&self) -> Vec<String> {
        self.unacknowledged.clone()
    }

    fn acknowledged(&mut self, ids: &[String]) {
        self.unacknowledged.retain(|id| !ids.contains(id));
    }

    fn take(&mut self, messages: &[sven_control::work::SteeringMessage]) {
        for message in messages {
            if !self.taken.contains(&message.id) && self.run.steer(&message.text) {
                tracing::info!("steering message {} handed to the run", message.id);
                self.taken.insert(message.id.clone());
                self.unacknowledged.push(message.id.clone());
            }
        }
    }
}

pub(crate) async fn work(options: WorkOptions) -> Result<WorkEnd> {
    // Two levels of trust in this process: it is the trusted worker, and the
    // commands of the agent's tools are confined by the kernel. Neither may
    // be skipped: a kernel that cannot confine fully refuses the run, and
    // this process's memory (the run's token and model key) is kept from the
    // commands it starts.
    CommandConfinement::require_kernel_support().map_err(|e| anyhow!(e))?;
    sven_remote::sandbox::keep_memory_private()?;
    let client = Client {
        http: sven_http::client_builder()
            .user_agent(concat!("sven/", env!("CARGO_PKG_VERSION")))
            .build()
            .context("building the work protocol client")?,
        login: Arc::new(options.login),
    };
    let descriptor = match client.descriptor().await {
        Err(e) if e.is::<Superseded>() => return Ok(WorkEnd::Superseded),
        other => other?,
    };
    if descriptor.generation != client.login.generation {
        return Ok(WorkEnd::Superseded);
    }
    if descriptor.protocol_version > WORK_PROTOCOL_VERSION {
        bail!(
            "the server speaks work protocol revision {}; this worker speaks {WORK_PROTOCOL_VERSION} and older",
            descriptor.protocol_version
        );
    }
    // Revision 2: the run's records and summary go to a server that reads them.
    let reports_records = descriptor.protocol_version >= 2;
    // Revision 3: the calls a person decides on, relayed by the server.
    let relay = match (&descriptor.approvals, descriptor.protocol_version >= 3) {
        (Some(approvals), true) => Some(Relay::new(approvals)?),
        _ => None,
    };
    let superseded = Arc::new(AtomicBool::new(false));
    let cancel = CancelToken::new();

    // The package: its skills where the agent finds skills, its scripts and
    // data in the run's private directory, which a gate names through
    // `package_dir`.
    let package_dir = options.scratch.join("package");
    let LaidOut {
        harness_text,
        bin,
        harness_dir,
        bundle_digest,
    } = lay_out_package(
        &descriptor,
        &client.fetch(&descriptor.package).await?,
        &package_dir,
        &options.workspace,
    )?;
    for placed in &descriptor.files {
        let target = inside(&options.workspace, &placed.path)?;
        if let Some(parent) = target.parent() {
            std::fs::create_dir_all(parent)?;
        }
        std::fs::write(&target, client.fetch(&placed.file).await?)?;
    }

    let model = |name: &str| -> Result<Arc<dyn ModelProvider>> {
        if let Some(provider) = &options.provider {
            return Ok(Arc::clone(provider));
        }
        let config = sven_model_drivers::ModelConfig {
            provider: "openai".into(),
            name: name.to_string(),
            base_url: Some(descriptor.models.openai_base_url.clone()),
            api_key: Some(client.login.token.clone()),
            ..sven_model_drivers::ModelConfig::default()
        };
        sven_bootstrap::model_provider::unprobed(&config)
    };
    // The package's tools are found by the run's commands through the tools'
    // own configuration; this process's environment is not touched.
    let mut config = sven_sdk::config::Config::default();
    // The endpoint a sub-agent is handed (`ParentTerms`): the run's model
    // service and login, which the confined child process cannot find in any
    // file.
    if options.provider.is_none() {
        config.model = sven_model_drivers::ModelConfig {
            provider: "openai".into(),
            name: descriptor.models.default.clone(),
            base_url: Some(descriptor.models.openai_base_url.clone()),
            api_key: Some(client.login.token.clone()),
            ..sven_model_drivers::ModelConfig::default()
        };
    }
    read_documents(&mut config, &descriptor, &client.login.token);
    config.tools.confine = Some(agent_confinement(
        &options.workspace,
        &options.scratch,
        bin.as_deref(),
    )?);
    // The toolkits the package brings as MCP servers, confined like the
    // agent's commands; the run's session does not start without them.
    let mut servers = match &harness_dir {
        Some(dir) => super::work_mcp::declared_servers(
            dir,
            &super::work_mcp::Place {
                workspace: &options.workspace,
                scratch: &options.scratch,
                bin: bin.as_deref(),
            },
        )?,
        None => Default::default(),
    };
    super::launcher_mcp::add(
        &mut servers,
        launched_servers(&descriptor, &client.login.token)?,
    )?;
    super::package_mcp::apply(&mut config, servers);
    config.tools.path_prefix = bin.into_iter().collect();
    let mut builder = Engine::builder()
        .config(config)
        .model_provider(model(&descriptor.models.default)?)
        .toolset(Toolset::coding());
    for (role, name) in &descriptor.models.roles {
        builder = builder.model_role(role.clone(), model(name)?);
    }
    // Video, when the server lets the run make it: generated with the run's
    // token, in this trusted process, never by the confined commands.
    if let Some(base_url) = &descriptor.models.media_base_url {
        let endpoint = sven_tools_media::MediaEndpoint {
            base_url: base_url.clone(),
            api_key: client.login.token.clone(),
        };
        builder = builder
            .tool(Arc::new(sven_tools_media::ModelsTool::new(
                endpoint.clone(),
            )))
            .tool(Arc::new(sven_tools_media::RunModelTool::new(
                endpoint,
                sven_tools_media::MediaConfig::default(),
                options.workspace.clone(),
            )));
    }
    if let Some(relay) = &relay {
        builder = builder
            .approvals(ApprovalPolicy::Manual)
            .human_gates(relay.gate(client.clone(), Arc::clone(&superseded), cancel.clone()));
    }
    let engine = builder.build()?;
    let harness = engine.load_harness_from_str(&harness_text)?;

    let mut inputs = descriptor.inputs.clone();
    let declares_package_dir = harness
        .plan()
        .inputs
        .as_ref()
        .is_some_and(|i| i.contains_key("package_dir"));
    if declares_package_dir {
        inputs["package_dir"] = json!(package_dir.display().to_string());
    }
    if descriptor.package_format == PackageFormat::Tar {
        work_package::resolve_inputs(&mut inputs, &package_dir)?;
    }
    let run = match &descriptor.checkpoint {
        Some(file) => harness.resume(serde_json::from_slice(&client.fetch(file).await?)?)?,
        None => harness.start(inputs)?,
    };

    let suspend = CancelToken::new();
    let cancelled = Arc::new(AtomicBool::new(false));

    let boundaries = Boundaries {
        client: client.clone(),
        workspace: options.workspace.clone(),
        superseded: Arc::clone(&superseded),
        cancel: cancel.clone(),
        runtime: tokio::runtime::Handle::current(),
    };
    // The run's private directory, where its audit log is written.
    let scratchpad = options.scratch.join("scratchpad");
    let heartbeat = {
        let (client, superseded, suspend, cancel, cancelled, relay) = (
            client.clone(),
            Arc::clone(&superseded),
            suspend.clone(),
            cancel.clone(),
            Arc::clone(&cancelled),
            relay.clone(),
        );
        let mut steering = Steering::new(run.steering());
        let streams = descriptor.protocol_version >= 3;
        let mut trace = streams.then(|| work_records::TraceStream::new(run.subscribe_trace()));
        let mut audit = streams.then(|| work_records::AuditStream::new(&scratchpad));
        let every = options.heartbeat;
        tokio::spawn(async move {
            loop {
                let beat = Heartbeat {
                    generation: client.login.generation,
                    steered: steering.unacknowledged(),
                    trace: trace.as_mut().and_then(work_records::TraceStream::batch),
                    audit: audit.as_mut().and_then(work_records::AuditStream::batch),
                };
                let answer: Result<HeartbeatAnswer> = client.post("heartbeat", &beat).await;
                match answer {
                    Ok(HeartbeatAnswer {
                        desired,
                        decisions,
                        steering: messages,
                    }) => {
                        steering.acknowledged(&beat.steered);
                        if let (Some(trace), Some(sent)) = (trace.as_mut(), &beat.trace) {
                            trace.delivered(sent);
                        }
                        if let (Some(audit), Some(sent)) = (audit.as_mut(), &beat.audit) {
                            audit.delivered(sent);
                        }
                        steering.take(&messages);
                        if let Some(relay) = &relay {
                            relay.decide(&decisions);
                        }
                        match desired {
                            Desired::Running => {}
                            Desired::Paused => suspend.cancel(),
                            Desired::Cancelled => {
                                cancelled.store(true, Ordering::SeqCst);
                                cancel.cancel();
                            }
                        }
                    }
                    Err(e) if e.is::<Superseded>() => {
                        superseded.store(true, Ordering::SeqCst);
                        cancel.cancel();
                        return;
                    }
                    Err(e) => tracing::warn!("heartbeat: {e:#}"),
                }
                tokio::time::sleep(every).await;
            }
        })
    };

    let at_item = boundaries.clone();
    let mut run = run
        .in_workspace(&options.workspace)?
        .with_scratchpad(scratchpad)
        .on_publish(move |publication| {
            let paths: Vec<String> = publication.files.iter().map(|f| f.path.clone()).collect();
            boundaries.commit(publication.task, &paths, &publication.checkpoint);
        })
        .on_item_checkpoint(move |item| at_item.commit(item.task, &[], &item.checkpoint));
    if let Some(usage) = &descriptor.usage_record {
        run = run.with_usage_record(sven_sdk::UsageRecord {
            training: usage.training,
            terms: usage.terms.clone(),
        });
    }
    let mut bounds = RunOptions::new().suspend_on(suspend).cancel(cancel);
    if let Some(prices) = &descriptor.models.token_prices {
        bounds = bounds.token_prices(sven_sdk::TokenPrices {
            input: prices.input,
            output: prices.output,
            cached_input: prices.cached_input,
        });
    }
    let outcome = run.execute(bounds).await;
    heartbeat.abort();
    let paused_at = run.checkpoint();
    // The records of a run that reached a verdict or paused; nothing is
    // reported for one that was cancelled or superseded.
    let records = match (&outcome, reports_records) {
        (Ok(outcome), true) => work_records::records(
            outcome,
            run.trajectory().and_then(|t| serde_json::to_value(t).ok()),
            run.scratchpad(),
        )?,
        _ => Vec::new(),
    };
    drop(run);

    if superseded.load(Ordering::SeqCst) {
        return Ok(WorkEnd::Superseded);
    }
    if cancelled.load(Ordering::SeqCst) {
        return Ok(WorkEnd::Cancelled);
    }
    let outcome = outcome?;
    match outcome.result {
        None => {
            let checkpoint = paused_at.ok_or_else(|| anyhow!("a paused run left no checkpoint"))?;
            match commit(
                &client,
                &options.workspace,
                None,
                &[],
                &checkpoint,
                &records,
            )
            .await
            {
                Err(e) if e.is::<Superseded>() => Ok(WorkEnd::Superseded),
                Err(e) => Err(e),
                Ok(()) => Ok(WorkEnd::Paused),
            }
        }
        Some(ref result) => {
            let summary = if reports_records {
                // A verdict is reported even when its records could not be
                // stored: the summary then names none.
                let uploaded = match upload_records(&client, &records).await {
                    Err(e) if e.is::<Superseded>() => return Ok(WorkEnd::Superseded),
                    Err(e) => {
                        tracing::warn!("the run's records were not uploaded: {e:#}");
                        Vec::new()
                    }
                    Ok(uploaded) => uploaded,
                };
                Some(work_records::summary(
                    harness.plan(),
                    bundle_digest,
                    &outcome,
                    uploaded,
                ))
            } else {
                None
            };
            let verdict = match result {
                Ok(value) => json!({ "ok": true, "value": value }),
                Err(failure) => {
                    json!({ "ok": false, "code": failure.code, "message": failure.message })
                }
            };
            let finished: Result<Value> = client
                .post(
                    "finish",
                    &Finish {
                        generation: client.login.generation,
                        outcome: verdict,
                        summary,
                    },
                )
                .await;
            match finished {
                Err(e) if e.is::<Superseded>() => Ok(WorkEnd::Superseded),
                Err(e) => Err(e),
                Ok(_) => Ok(WorkEnd::Finished),
            }
        }
    }
}

/// Commits each boundary of the run - a publication, a finished `for_each`
/// item - before the run goes on. The run hands a boundary over on its
/// dispatch barrier, off the runtime's threads, and holds the work after it
/// until the sink returns; blocking here until the server has the commit
/// means a worker killed later resumes past the boundary and repeats none of
/// the work before it.
#[derive(Clone)]
struct Boundaries {
    client: Client,
    workspace: PathBuf,
    superseded: Arc<AtomicBool>,
    cancel: CancelToken,
    runtime: tokio::runtime::Handle,
}

impl Boundaries {
    /// Commits `paths` and `checkpoint` at the boundary of `task`. Once the
    /// server answers 409 the run is stopped and nothing more is committed;
    /// any other failure leaves the run at its previous commit and the run
    /// goes on.
    fn commit(&self, task: String, paths: &[String], checkpoint: &HarnessCheckpoint) {
        if self.superseded.load(Ordering::SeqCst) {
            return;
        }
        let committed = self.runtime.block_on(commit(
            &self.client,
            &self.workspace,
            Some(task.clone()),
            paths,
            checkpoint,
            &[],
        ));
        match committed {
            Ok(()) => {}
            Err(e) if e.is::<Superseded>() => {
                self.superseded.store(true, Ordering::SeqCst);
                self.cancel.cancel();
            }
            Err(e) => tracing::warn!("the boundary of task `{task}` was not committed: {e:#}"),
        }
    }
}

// A worker confines its agent's commands with Landlock and refuses to run
// without it, so it runs, and is tested, on Linux alone.
#[cfg(all(test, target_os = "linux"))]
mod tests {
    //! Spec: against a server, a worker commits each publication with its
    //! checkpoint and reports its verdict; when the server answers 409 (a
    //! newer generation owns the run) it stops and reports nothing more.

    use std::collections::BTreeMap;
    use std::sync::Mutex;

    use sven_model::ResponseEvent;
    use sven_model_mock::CallbackProvider;
    use tokio::io::{AsyncReadExt, AsyncWriteExt};

    use super::super::work_client::digest;
    use super::*;

    const DOC: &str = r#"
api_version: "2"
name: part
inputs: { drawing: file }
execution: { limits: { model_turns: 4 } }
workflow:
  - name: model
    task: "Model {{ inputs.drawing }}."
    publish: [drawing.png]
"#;

    /// A package directory as a server distributes it: the main workflow, a
    /// skill, a tool its gate runs, and a data directory an input names.
    const TAR_DOC: &str = r#"
api_version: "2"
name: part
inputs: { profile: string }
execution: { limits: { model_turns: 4 } }
gates:
  render: { command: [probe-tool, "{{ inputs.profile }}"] }
workflow:
  - name: model
    task: "Model it."
    verify: [render]
    publish: [out.txt]
"#;

    /// The tool: fails unless the skill is where the agent finds skills,
    /// and publishes the profile it was pointed at.
    const PROBE_TOOL: &str =
        "#!/bin/sh\nset -e\ntest -f .agents/skills/probe/SKILL.md\ncp \"$1/printer.cfg\" out.txt\n";

    fn tar_package() -> Vec<u8> {
        let mut builder = tar::Builder::new(Vec::new());
        for (path, mode, content) in [
            ("package/harness.yaml", 0o644, TAR_DOC),
            ("package/skills/probe/SKILL.md", 0o644, "# probe\n"),
            ("package/bin/probe-tool", 0o755, PROBE_TOOL),
            ("package/data/printer/printer.cfg", 0o644, "nozzle=0.4\n"),
        ] {
            let mut header = tar::Header::new_gnu();
            header.set_size(content.len() as u64);
            header.set_mode(mode);
            builder
                .append_data(&mut header, path, content.as_bytes())
                .unwrap();
        }
        builder.into_inner().unwrap()
    }

    /// A served document run: the agent converts a scanned page with the
    /// document tools and publishes the Markdown.
    const SCAN_DOC: &str = r#"
api_version: "2"
name: scan
inputs: { scan: file }
agent: { profile: coding, tools: [read_file, write_file, document_locate, document_convert] }
execution: { limits: { model_turns: 4 } }
workflow:
  - name: read
    task: "Convert {{ inputs.scan }} to scan.md."
    outputs: [scan.md]
    publish: [scan.md]
"#;

    /// A one-page PDF with no text layer: a picture of dark lines on a light
    /// page, as a scanner makes it.
    fn scanned_page() -> Vec<u8> {
        let (width, height) = (64usize, 64usize);
        let pixels: Vec<u8> = (0..width * height)
            .map(|i| {
                if (i / width) % 8 < 2 && i % width > 8 {
                    20
                } else {
                    235
                }
            })
            .collect();
        let content = b"q 612 0 0 792 0 0 cm /Im0 Do Q".to_vec();
        let objects: Vec<Vec<u8>> = vec![
            b"<< /Type /Catalog /Pages 2 0 R >>".to_vec(),
            b"<< /Type /Pages /Kids [3 0 R] /Count 1 >>".to_vec(),
            b"<< /Type /Page /Parent 2 0 R /MediaBox [0 0 612 792] /Contents 4 0 R /Resources << /XObject << /Im0 5 0 R >> >> >>".to_vec(),
            [format!("<< /Length {} >>\nstream\n", content.len()).into_bytes(), content, b"\nendstream".to_vec()].concat(),
            [
                format!("<< /Type /XObject /Subtype /Image /Width {width} /Height {height} /ColorSpace /DeviceGray /BitsPerComponent 8 /Length {} >>\nstream\n", pixels.len()).into_bytes(),
                pixels,
                b"\nendstream".to_vec(),
            ]
            .concat(),
        ];
        let mut pdf = b"%PDF-1.4\n".to_vec();
        let mut offsets = Vec::new();
        for (i, object) in objects.iter().enumerate() {
            offsets.push(pdf.len());
            pdf.extend(format!("{} 0 obj\n", i + 1).into_bytes());
            pdf.extend(object);
            pdf.extend(b"\nendobj\n");
        }
        let xref = pdf.len();
        pdf.extend(format!("xref\n0 {}\n0000000000 65535 f \n", objects.len() + 1).into_bytes());
        for offset in offsets {
            pdf.extend(format!("{offset:010} 00000 n \n").into_bytes());
        }
        pdf.extend(
            format!(
                "trailer\n<< /Size {} /Root 1 0 R >>\nstartxref\n{xref}\n%%EOF\n",
                objects.len() + 1
            )
            .into_bytes(),
        );
        pdf
    }

    /// A run whose agent uses a tool of an HTTP MCP server the descriptor
    /// names.
    const MCP_DOC: &str = r#"
api_version: "2"
name: lookup
capabilities: [ReadFile, WriteFile, NetworkAccess, RunVerifier]
agent: { tools: [records-lookup, write_file] }
execution: { limits: { model_turns: 4 } }
workflow:
  - name: look
    task: "Look it up."
"#;

    /// A run that files each document of a list through a tool of an HTTP
    /// MCP server: every item has an effect outside the run.
    const SWEEP_DOC: &str = r#"
api_version: "2"
name: sweep
capabilities: [ReadFile, WriteFile, NetworkAccess, RunVerifier]
inputs: { documents: json }
agent: { tools: [records-lookup] }
execution: { limits: { model_turns: 20 } }
workflow:
  - name: each
    for_each: { source: { input: documents }, id: name, max_items: 10 }
    task: "File {{ item.name }}."
success:
  work_items: { all_completed: true }
"#;

    /// What the MCP server's `lookup` tool answers.
    const LOOKUP_ANSWER: &str = "record 17: approved";

    /// The MCP server's answer to one JSON-RPC message, recording its
    /// method and the authorization it came with; `None` for a
    /// notification.
    fn mcp_answer(state: &mut Server, head: &str, body: &[u8]) -> Option<Value> {
        let message: Value = serde_json::from_slice(body).unwrap_or_default();
        let method = message["method"].as_str().unwrap_or_default().to_string();
        let auth = head
            .lines()
            .find_map(|l| {
                l.strip_prefix("authorization: ")
                    .or_else(|| l.strip_prefix("Authorization: "))
            })
            .unwrap_or_default()
            .to_string();
        state
            .mcp_calls
            .push((method.clone(), auth, message["params"].clone()));
        let id = message.get("id")?.clone();
        let result = match method.as_str() {
            "initialize" => {
                json!({ "protocolVersion": "2025-06-18", "capabilities": { "tools": {} },
                                    "serverInfo": { "name": "records", "version": "1" } })
            }
            "tools/list" => {
                json!({ "tools": [{ "name": "lookup", "description": "Look a record up.",
                                    "inputSchema": { "type": "object", "properties": { "q": { "type": "string" } } } }] })
            }
            "tools/call" => json!({ "content": [{ "type": "text", "text": LOOKUP_ANSWER }] }),
            _ => {
                return Some(
                    json!({ "jsonrpc": "2.0", "id": id, "error": { "code": -32601, "message": "unknown method" } }),
                )
            }
        };
        Some(json!({ "jsonrpc": "2.0", "id": id, "result": result }))
    }

    /// What the run's OCR model reads off every page image.
    const OCR_TEXT: &str = "Invoice 4711 from the scanned page";

    /// The content of the run's login file in the tests.
    const SECRET: &str = "bearer-secret-for-the-run";

    #[derive(Default)]
    struct Server {
        tar: bool,
        /// The descriptor names a video API.
        media: bool,
        stale_commit: bool,
        /// The run is [`SCAN_DOC`] on the scanned fixture.
        scan: bool,
        /// The descriptor's `documents`, when it names one.
        documents: Option<Value>,
        /// The protocol revision the server speaks; 1 when unset.
        revision: u64,
        /// The descriptor's `usage_record`, when it names one.
        usage_record: Option<Value>,
        /// The run is [`MCP_DOC`], its descriptor naming this server's `/mcp`.
        mcp: bool,
        /// Each message the MCP server was sent: method, authorization, params.
        mcp_calls: Vec<(String, String, Value)>,
        calls: Vec<String>,
        /// The User-Agent each request to the server carried (empty if none).
        agents: Vec<String>,
        store: BTreeMap<String, Vec<u8>>,
        commits: Vec<Value>,
        finished: Option<Value>,
        /// What the agent's shell answered when it tried to read the login.
        agent_saw: Vec<String>,
        /// The tools the agent's first request offered.
        offered: Vec<String>,
        /// The descriptor's `approvals`, when it names some.
        approvals: Option<Value>,
        /// Each approval request the worker sent.
        approval_requests: Vec<Value>,
        /// The decision every heartbeat answers on every request so far.
        decide: Option<bool>,
        /// A steering message every heartbeat carries until it is acknowledged.
        steer: Option<String>,
        /// The ids the worker's heartbeats acknowledged.
        steered: Vec<String>,
        /// The user messages of each model request, in order.
        user_texts: Vec<Vec<String>>,
        /// The first model turn takes half a second, so heartbeats go out
        /// while it runs.
        slow_first_turn: bool,
        /// Each trace batch the worker's heartbeats carried.
        streamed: Vec<Value>,
        /// Each audit batch the worker's heartbeats carried.
        streamed_audit: Vec<Value>,
        /// Heartbeats ask the run to pause once it has asked for an approval.
        pause_while_asked: bool,
        /// The run is [`SWEEP_DOC`] over documents `a`, `b` and `c`.
        sweep: bool,
        /// Once this many commits were accepted, every run request is
        /// answered 409: the worker is gone, as if killed right after it.
        gone_after_commits: Option<usize>,
        /// The task prompt of each [`SWEEP_DOC`] turn that called the tool.
        filed_prompts: Vec<String>,
    }

    async fn serve(state: Arc<Mutex<Server>>) -> String {
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let base = format!("http://{}", listener.local_addr().unwrap());
        let tar = state.lock().unwrap().tar;
        let (scan, mcp, sweep) = {
            let state = state.lock().unwrap();
            (state.scan, state.mcp, state.sweep)
        };
        let package = if tar {
            tar_package()
        } else if sweep {
            serde_json::to_vec(&sven_harness_spec::HarnessBundle {
                document: SWEEP_DOC.to_string(),
                ..Default::default()
            })
            .unwrap()
        } else if mcp {
            serde_json::to_vec(&sven_harness_spec::HarnessBundle {
                document: MCP_DOC.to_string(),
                ..Default::default()
            })
            .unwrap()
        } else if scan {
            serde_json::to_vec(&sven_harness_spec::HarnessBundle {
                document: SCAN_DOC.to_string(),
                ..Default::default()
            })
            .unwrap()
        } else {
            serde_json::to_vec(&sven_harness_spec::HarnessBundle {
                document: DOC.to_string(),
                ..Default::default()
            })
            .unwrap()
        };
        state
            .lock()
            .unwrap()
            .store
            .insert("package".into(), package);
        state
            .lock()
            .unwrap()
            .store
            .insert("drawing".into(), b"png".to_vec());
        state
            .lock()
            .unwrap()
            .store
            .insert("scan".into(), scanned_page());
        let base_url = base.clone();
        tokio::spawn(async move {
            while let Ok((mut socket, _)) = listener.accept().await {
                let (state, base) = (Arc::clone(&state), base_url.clone());
                tokio::spawn(async move {
                    let mut buf = Vec::new();
                    let mut chunk = [0u8; 8192];
                    let end = loop {
                        let n = socket.read(&mut chunk).await.unwrap_or(0);
                        if n == 0 {
                            return;
                        }
                        buf.extend_from_slice(&chunk[..n]);
                        if let Some(i) = buf.windows(4).position(|w| w == b"\r\n\r\n") {
                            break i + 4;
                        }
                    };
                    let head = String::from_utf8_lossy(&buf[..end]).to_string();
                    let length: usize = head
                        .to_lowercase()
                        .lines()
                        .filter_map(|l| l.split_once(':'))
                        .find(|(k, _)| k.trim() == "content-length")
                        .and_then(|(_, v)| v.trim().parse().ok())
                        .unwrap_or(0);
                    while buf.len() < end + length {
                        let n = socket.read(&mut chunk).await.unwrap_or(0);
                        if n == 0 {
                            break;
                        }
                        buf.extend_from_slice(&chunk[..n]);
                    }
                    let body = buf[end..].to_vec();
                    let line = head.lines().next().unwrap_or_default().to_string();
                    let mut parts = line.split(' ');
                    let (method, path) = (parts.next().unwrap_or(""), parts.next().unwrap_or(""));
                    let (status, reply) = {
                        let mut state = state.lock().unwrap();
                        state.calls.push(format!("{method} {path}"));
                        let agent = head
                            .lines()
                            .find_map(|l| {
                                let (name, value) = l.split_once(':')?;
                                name.eq_ignore_ascii_case("user-agent")
                                    .then(|| value.trim())
                            })
                            .unwrap_or_default()
                            .to_string();
                        state.agents.push(agent);
                        let file = |key: &str, bytes: &[u8]| {
                            json!({
                                "uri": format!("mcp-file://files/{key}"), "name": key, "mimeType": "application/octet-stream",
                                "size": bytes.len(), "sha256": digest(bytes),
                                "download": { "method": "GET", "url": format!("{base}/store/{key}") },
                            })
                        };
                        let gone = state
                            .gone_after_commits
                            .is_some_and(|after| state.commits.len() >= after);
                        let (status, reply): (u16, Vec<u8>) = match (method, path) {
                            (_, p) if gone && p.starts_with("/run/") => (409, b"{}".to_vec()),
                            ("GET", "/run/descriptor") => {
                                let mut descriptor = json!({
                                    "protocol_version": state.revision.max(1), "run_id": "6f1c1d1e-6c1a-4d43-9a43-6f2a9d3b2a10", "generation": 2,
                                    "package": file("package", &state.store["package"]),
                                    "inputs": { "drawing": "drawing.png" },
                                    "files": [{ "path": "drawing.png", "file": file("drawing", &state.store["drawing"]) }],
                                    "models": { "openai_base_url": format!("{base}/v1"), "default": "m" },
                                });
                                if state.media {
                                    descriptor["models"]["media_base_url"] =
                                        json!(format!("{base}/v1"));
                                }
                                if state.mcp {
                                    descriptor["mcp_servers"] = json!([{ "name": "records", "url": format!("{base}/mcp"), "token_ref": "run" }]);
                                    descriptor["inputs"] = json!({});
                                    descriptor["files"] = json!([]);
                                }
                                if state.sweep {
                                    descriptor["mcp_servers"] = json!([{ "name": "records", "url": format!("{base}/mcp"), "token_ref": "run" }]);
                                    descriptor["inputs"] = json!({ "documents": [{ "name": "a" }, { "name": "b" }, { "name": "c" }] });
                                    descriptor["files"] = json!([]);
                                }
                                if let Some(approvals) = &state.approvals {
                                    descriptor["approvals"] = approvals.clone();
                                }
                                // A run that paused resumes from what it committed.
                                if let Some(checkpoint) = state.store.get("checkpoint") {
                                    descriptor["checkpoint"] = file("checkpoint", checkpoint);
                                }
                                if let Some(usage) = &state.usage_record {
                                    descriptor["usage_record"] = usage.clone();
                                }
                                if let Some(documents) = &state.documents {
                                    descriptor["documents"] = documents.clone();
                                }
                                if state.scan {
                                    descriptor["inputs"] = json!({ "scan": "scan.pdf" });
                                    descriptor["files"] = json!([{ "path": "scan.pdf", "file": file("scan", &state.store["scan"]) }]);
                                }
                                if state.tar {
                                    descriptor["package_format"] = json!("tar");
                                    descriptor["harness"] = json!("package/harness.yaml");
                                    descriptor["skills"] = json!("package/skills");
                                    descriptor["bin"] = json!("package/bin");
                                    descriptor["inputs"] =
                                        json!({ "profile": { "package": "package/data/printer" } });
                                    descriptor["files"] = json!([]);
                                }
                                (200, descriptor.to_string().into_bytes())
                            }
                            ("POST", "/run/uploads") => {
                                let request: Value = serde_json::from_slice(&body).unwrap();
                                let grant = |path: &str, key: &str| {
                                    json!({ "path": path, "uri": format!("mcp-file://files/{key}"),
                                "upload": { "method": "PUT", "url": format!("{base}/store/{key}") } })
                                };
                                let files: Vec<Value> = request["files"]
                                    .as_array()
                                    .unwrap()
                                    .iter()
                                    .enumerate()
                                    .map(|(i, f)| {
                                        grant(f["path"].as_str().unwrap(), &format!("out{i}"))
                                    })
                                    .collect();
                                let mut granted = json!({ "files": files });
                                if !request["checkpoint"].is_null() {
                                    granted["checkpoint"] = grant("checkpoint.json", "checkpoint");
                                }
                                if let Some(records) = request["records"].as_array() {
                                    granted["records"] = records
                                        .iter()
                                        .map(|r| {
                                            let name = r["path"].as_str().unwrap();
                                            grant(name, &format!("record-{name}"))
                                        })
                                        .collect();
                                }
                                (200, granted.to_string().into_bytes())
                            }
                            ("POST", "/run/commit") if state.stale_commit => (409, b"{}".to_vec()),
                            ("POST", "/run/commit") => {
                                state.commits.push(serde_json::from_slice(&body).unwrap());
                                (200, b"{}".to_vec())
                            }
                            ("POST", "/mcp") => match mcp_answer(&mut state, &head, &body) {
                                Some(answer) => (200, answer.to_string().into_bytes()),
                                None => (202, Vec::new()),
                            },
                            ("GET", "/mcp") | ("DELETE", "/mcp") => (405, Vec::new()),
                            // The run's model endpoint, which serves its OCR model.
                            ("GET", "/v1/models") => {
                                (200, br#"{"object":"list","data":[{"id":"page-reader"}]}"#.to_vec())
                            }
                            ("POST", "/v1/chat/completions") => (
                                200,
                                json!({ "choices": [{ "message": { "role": "assistant", "content": OCR_TEXT }, "finish_reason": "stop" }] })
                                    .to_string()
                                    .into_bytes(),
                            ),
                            ("POST", "/run/approvals") => {
                                state.approval_requests.push(serde_json::from_slice(&body).unwrap());
                                (200, b"{}".to_vec())
                            }
                            ("POST", "/run/heartbeat") => {
                                let beat: Value = serde_json::from_slice(&body).unwrap_or_default();
                                if !beat["trace"].is_null() {
                                    state.streamed.push(beat["trace"].clone());
                                }
                                if !beat["audit"].is_null() {
                                    state.streamed_audit.push(beat["audit"].clone());
                                }
                                for id in beat["steered"].as_array().into_iter().flatten() {
                                    state.steered.push(id.as_str().unwrap_or_default().to_string());
                                }
                                let steering: Vec<Value> = match &state.steer {
                                    Some(text) if !state.steered.iter().any(|id| id == "s-1") => {
                                        vec![json!({ "id": "s-1", "text": text })]
                                    }
                                    _ => vec![],
                                };
                                let decisions: Vec<Value> = match state.decide {
                                    Some(approved) => state
                                        .approval_requests
                                        .iter()
                                        .map(|r| json!({ "approval_id": r["approval_id"], "approved": approved }))
                                        .collect(),
                                    None => vec![],
                                };
                                let desired = if state.pause_while_asked && !state.approval_requests.is_empty() {
                                    "paused"
                                } else {
                                    "running"
                                };
                                (200, json!({ "desired": desired, "decisions": decisions, "steering": steering }).to_string().into_bytes())
                            }
                            ("POST", "/run/finish") => {
                                state.finished = Some(serde_json::from_slice(&body).unwrap());
                                (200, b"{}".to_vec())
                            }
                            ("PUT", p) if p.starts_with("/store/") => {
                                state
                                    .store
                                    .insert(p.trim_start_matches("/store/").to_string(), body);
                                (200, Vec::new())
                            }
                            ("GET", p) if p.starts_with("/store/") => (
                                200,
                                state
                                    .store
                                    .get(p.trim_start_matches("/store/"))
                                    .cloned()
                                    .unwrap_or_default(),
                            ),
                            _ => (404, Vec::new()),
                        };
                        (status, reply)
                    };
                    let mut response = format!(
                        "HTTP/1.1 {status} X\r\ncontent-type: application/json\r\ncontent-length: {}\r\nconnection: close\r\n\r\n",
                        reply.len()
                    )
                    .into_bytes();
                    response.extend_from_slice(&reply);
                    let _ = socket.write_all(&response).await;
                });
            }
        });
        base
    }

    async fn worker(state: &Arc<Mutex<Server>>) -> WorkEnd {
        worker_calling(state, None).await
    }

    async fn worker_calling(state: &Arc<Mutex<Server>>, first: Option<(&str, Value)>) -> WorkEnd {
        worker_result(state, first).await.expect("no error")
    }

    /// A worker whose agent's first act is `first` (a tool and its
    /// arguments), or else trying to read the run's login.
    async fn worker_result(
        state: &Arc<Mutex<Server>>,
        first: Option<(&str, Value)>,
    ) -> Result<WorkEnd> {
        let first = first.map(|(tool, arguments)| (tool.to_string(), arguments));
        let base = serve(Arc::clone(state)).await;
        let workspace = tempfile::tempdir().unwrap();
        let scratch = tempfile::tempdir().unwrap();
        // The agent's first act is to try to read the run's login (a file
        // the worker was started with); its shell's answer is recorded.
        let login_file = scratch.path().join("login.json");
        std::fs::write(&login_file, SECRET).unwrap();
        let recorded = Arc::clone(state);
        let provider: Arc<dyn ModelProvider> = Arc::new(CallbackProvider::new(move |request| {
            if recorded.lock().unwrap().sweep {
                return sweep_turn(&recorded, request);
            }
            let users: Vec<String> = request
                .messages
                .iter()
                .filter(|m| m.role == sven_model::Role::User)
                .filter_map(|m| match &m.content {
                    sven_model::MessageContent::Text(text) => Some(text.clone()),
                    _ => None,
                })
                .collect();
            let steering = {
                let mut state = recorded.lock().unwrap();
                state.user_texts.push(users);
                state.slow_first_turn && state.user_texts.len() == 1
            };
            if steering {
                // The person steers while the first turn is in flight.
                std::thread::sleep(Duration::from_millis(500));
            }
            let answers: Vec<String> = request
                .messages
                .iter()
                .filter_map(|m| match &m.content {
                    sven_model::MessageContent::ToolResult { content, .. } => {
                        Some(format!("{content:?}"))
                    }
                    _ => None,
                })
                .collect();
            if answers.is_empty() {
                recorded.lock().unwrap().offered =
                    request.tools.iter().map(|t| t.name.clone()).collect();
                let (name, arguments) = first.clone().unwrap_or_else(|| {
                    (
                        "shell".into(),
                        // The shell's own redirection opens the file, so the outcome
                        // is the kernel's answer and no host `cat` is involved.
                        json!({ "shell_command": format!("read -r line < {}; echo \"$line\"", login_file.display()) }),
                    )
                });
                return vec![
                    ResponseEvent::ToolCall {
                        index: 0,
                        id: "first".into(),
                        name,
                        arguments: arguments.to_string(),
                    },
                    ResponseEvent::Done,
                ];
            }
            recorded.lock().unwrap().agent_saw = answers;
            vec![
                ResponseEvent::TextDelta("modelled".into()),
                ResponseEvent::Done,
            ]
        }));
        let end = tokio::time::timeout(
            Duration::from_secs(60),
            work(WorkOptions {
                login: WorkLogin {
                    run_url: format!("{base}/run"),
                    token: "t".into(),
                    generation: 2,
                },
                workspace: workspace.path().to_path_buf(),
                scratch: scratch.path().to_path_buf(),
                heartbeat: Duration::from_millis(50),
                provider: Some(provider),
            }),
        )
        .await
        .expect("the worker ends");
        // A tar package is read-only; make it removable with its directory.
        super::super::work_package::restore_write(scratch.path());
        end
    }

    /// A [`SWEEP_DOC`] turn: an item's prompt is answered by filing the
    /// item through the MCP tool, the tool's answer by concluding.
    fn sweep_turn(
        state: &Arc<Mutex<Server>>,
        request: &sven_model::CompletionRequest,
    ) -> Vec<ResponseEvent> {
        let last = request.messages.last().expect("a request has messages");
        let Some(prompt) = last
            .as_text()
            .filter(|_| last.role == sven_model::Role::User)
        else {
            return vec![
                ResponseEvent::TextDelta("filed".into()),
                ResponseEvent::Done,
            ];
        };
        let item = prompt
            .strip_prefix("File ")
            .and_then(|rest| rest.split('.').next())
            .unwrap_or_default()
            .to_string();
        state.lock().unwrap().filed_prompts.push(prompt.to_string());
        vec![
            ResponseEvent::ToolCall {
                index: 0,
                id: format!("file-{item}"),
                name: "records-lookup".into(),
                arguments: json!({ "q": item }).to_string(),
            },
            ResponseEvent::Done,
        ]
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn every_work_protocol_request_names_the_workers_version() {
        let state = Arc::new(Mutex::new(Server::default()));
        assert_eq!(worker(&state).await, WorkEnd::Finished);
        let state = state.lock().unwrap();
        let expected = concat!("sven/", env!("CARGO_PKG_VERSION"));
        assert!(state.agents.len() > 3, "{:?}", state.calls);
        for (call, agent) in state.calls.iter().zip(&state.agents) {
            assert_eq!(agent, expected, "{call}");
        }
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn a_worker_commits_each_publication_and_reports_its_verdict() {
        let state = Arc::new(Mutex::new(Server::default()));
        assert_eq!(worker(&state).await, WorkEnd::Finished);
        let state = state.lock().unwrap();
        assert_eq!(state.commits.len(), 1, "{:?}", state.calls);
        assert_eq!(state.commits[0]["task"], "model");
        assert_eq!(state.commits[0]["files"][0]["path"], "drawing.png");
        assert_eq!(
            state.store["out0"], b"png",
            "the published file was uploaded"
        );
        let checkpoint: HarnessCheckpoint =
            serde_json::from_slice(&state.store["checkpoint"]).unwrap();
        assert!(
            !checkpoint.plan_digest.is_empty(),
            "the checkpoint went with it"
        );
        assert_eq!(state.finished.as_ref().unwrap()["outcome"]["ok"], true);
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn a_worker_offers_video_only_when_the_server_names_a_video_api() {
        let video = ["models", "run_model"];
        let state = Arc::new(Mutex::new(Server::default()));
        assert_eq!(worker(&state).await, WorkEnd::Finished);
        let offered = state.lock().unwrap().offered.clone();
        assert!(offered.iter().any(|t| t == "shell"), "{offered:?}");
        assert!(
            !offered.iter().any(|t| video.contains(&t.as_str())),
            "{offered:?}"
        );

        let state = Arc::new(Mutex::new(Server {
            media: true,
            ..Server::default()
        }));
        assert_eq!(worker(&state).await, WorkEnd::Finished);
        let offered = state.lock().unwrap().offered.clone();
        for tool in video {
            assert!(offered.iter().any(|t| t == tool), "{tool} in {offered:?}");
        }
    }

    /// The document tools are offered in a served run and read a scanned
    /// page with the OCR model the descriptor names, on the run's endpoint.
    /// (Confined parsing starts `sven document worker`, which a test binary
    /// is not, so this run turns it off; the default is checked below.)
    #[tokio::test(flavor = "multi_thread")]
    async fn a_served_run_reads_a_scanned_page_with_the_descriptor_s_ocr_model() {
        let state = Arc::new(Mutex::new(Server {
            scan: true,
            documents: Some(json!({ "ocr_model": "page-reader", "isolate": false })),
            ..Server::default()
        }));
        let convert = json!({ "source": "scan.pdf", "destination": "scan.md" });
        assert_eq!(
            worker_calling(&state, Some(("document_convert", convert))).await,
            WorkEnd::Finished
        );
        let state = state.lock().unwrap();
        for tool in ["document_locate", "document_convert"] {
            assert!(
                state.offered.iter().any(|t| t == tool),
                "{tool} in {:?}",
                state.offered
            );
        }
        assert!(
            state.calls.iter().any(|c| c == "POST /v1/chat/completions"),
            "the OCR model was asked: {:?} {:?}",
            state.calls,
            state.agent_saw
        );
        assert_eq!(
            state.finished.as_ref().unwrap()["outcome"]["ok"],
            true,
            "{:?}",
            state.agent_saw
        );
        let published = String::from_utf8_lossy(&state.store["out0"]).to_string();
        assert!(
            published.contains(OCR_TEXT),
            "{published} {:?}",
            state.agent_saw
        );
    }

    /// The descriptor's HTTP MCP server is reached by the worker with the
    /// run's token, and its tool's answer reaches the agent.
    #[tokio::test(flavor = "multi_thread")]
    async fn a_served_run_uses_the_mcp_server_its_descriptor_names() {
        let state = Arc::new(Mutex::new(Server {
            mcp: true,
            ..Server::default()
        }));
        let lookup = json!({ "q": "17" });
        assert_eq!(
            worker_calling(&state, Some(("records-lookup", lookup))).await,
            WorkEnd::Finished
        );
        let state = state.lock().unwrap();
        let call = state
            .mcp_calls
            .iter()
            .find(|(method, ..)| method == "tools/call")
            .unwrap_or_else(|| panic!("the tool was called: {:?}", state.mcp_calls));
        assert_eq!(call.1, "Bearer t", "with the run's token");
        assert_eq!(call.2["name"], "lookup");
        let id = call.2["_meta"]["sven/call_id"].as_str().unwrap_or_default();
        assert!(
            id.starts_with("6f1c1d1e-6c1a-4d43-9a43-6f2a9d3b2a10:") && id.ends_with(":0"),
            "the call carries its identity in the run: {}",
            call.2
        );
        assert!(
            state.agent_saw.join("").contains(LOOKUP_ANSWER),
            "{:?}",
            state.agent_saw
        );
        assert_eq!(state.finished.as_ref().unwrap()["outcome"]["ok"], true);
    }

    #[test]
    fn a_server_naming_a_token_the_worker_does_not_know_is_refused() {
        let descriptor: RunDescriptor = serde_json::from_value(json!({
            "protocol_version": 2, "run_id": "6f1c1d1e-6c1a-4d43-9a43-6f2a9d3b2a10", "generation": 1,
            "package": { "uri": "u", "name": "p", "mimeType": "application/json", "size": 1, "sha256": "x",
                         "download": { "method": "GET", "url": "https://s/p" } },
            "inputs": {}, "models": { "openai_base_url": "https://s/v1", "default": "m" },
            "mcp_servers": [{ "name": "records", "url": "https://s/mcp", "token_ref": "vault:7" }],
        }))
        .unwrap();
        let refused = launched_servers(&descriptor, "t").unwrap_err();
        assert!(refused.to_string().contains("vault:7"), "{refused}");
    }

    #[test]
    fn documents_are_parsed_confined_unless_the_server_says_otherwise() {
        let descriptor = |documents: Value| -> RunDescriptor {
            let mut value = json!({
                "protocol_version": 1, "run_id": "6f1c1d1e-6c1a-4d43-9a43-6f2a9d3b2a10", "generation": 1,
                "package": { "uri": "u", "name": "p", "mimeType": "application/json", "size": 1, "sha256": "x",
                             "download": { "method": "GET", "url": "https://s/p" } },
                "inputs": {}, "models": { "openai_base_url": "https://s/v1", "default": "m" },
            });
            if !documents.is_null() {
                value["documents"] = documents;
            }
            serde_json::from_value(value).unwrap()
        };
        let mut config = sven_sdk::config::Config::default();
        read_documents(&mut config, &descriptor(Value::Null), "t");
        assert_eq!(config.ocr.isolate, Some(true));
        assert_eq!(config.ocr.model, None);

        let mut config = sven_sdk::config::Config::default();
        read_documents(
            &mut config,
            &descriptor(json!({ "ocr_model": "page-reader" })),
            "t",
        );
        assert_eq!(config.ocr.isolate, Some(true));
        let resolved = config.resolve_model(&format!("{RUN_PROVIDER}/page-reader"));
        assert_eq!(resolved.base_url.as_deref(), Some("https://s/v1"));
        assert_eq!(resolved.api_key.as_deref(), Some("t"));
        assert_eq!(config.ocr.model.as_deref(), Some(RUN_OCR_MODEL));
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn a_worker_runs_a_tar_package_with_its_skill_tool_and_data() {
        let state = Arc::new(Mutex::new(Server {
            tar: true,
            ..Server::default()
        }));
        // The PATH a program started from here inherits.
        let process_path = || {
            std::process::Command::new("sh")
                .args(["-c", "printf %s \"$PATH\""])
                .output()
                .unwrap()
                .stdout
        };
        let path_before = process_path();
        assert_eq!(worker(&state).await, WorkEnd::Finished);
        assert_eq!(
            process_path(),
            path_before,
            "the package's bin reaches the run's tools without changing this process's PATH"
        );
        let state = state.lock().unwrap();
        assert_eq!(state.finished.as_ref().unwrap()["outcome"]["ok"], true);
        let saw = state.agent_saw.join("\n");
        assert!(
            saw.contains("Permission denied") && !saw.contains(SECRET),
            "the agent's shell cannot read the run's login: {saw}"
        );
        assert_eq!(state.commits.len(), 1, "{:?}", state.calls);
        assert_eq!(state.commits[0]["task"], "model");
        assert_eq!(state.commits[0]["files"][0]["path"], "out.txt");
        assert_eq!(
            state.store["out0"], b"nozzle=0.4\n",
            "the gate ran the package's tool from its bin, on its data, after its skill was laid out"
        );
    }

    /// Revision 2: the finish names the plan and bundle digests, every
    /// gate's last verdict and the run's records, uploaded beside the
    /// deliverables and never among them.
    #[tokio::test(flavor = "multi_thread")]
    async fn a_revision_2_worker_reports_its_records_and_gates_with_its_verdict() {
        let state = Arc::new(Mutex::new(Server {
            tar: true,
            revision: 2,
            usage_record: Some(json!({ "training": true, "terms": "t-7" })),
            ..Server::default()
        }));
        assert_eq!(worker(&state).await, WorkEnd::Finished);
        let state = state.lock().unwrap();
        let finished = state.finished.as_ref().unwrap();
        assert_eq!(finished["outcome"]["ok"], true);
        let summary = &finished["summary"];
        assert_eq!(
            summary["plan_digest"].as_str().unwrap().len(),
            64,
            "{summary}"
        );
        assert!(summary["steps"].as_u64().unwrap() > 0);
        assert_eq!(
            summary["gates"],
            json!([{ "gate": "render", "task": "model", "passed": true, "kind": "passed",
                     "exit_code": 0, "evaluations": 1 }])
        );
        let names: Vec<&str> = summary["records"]
            .as_array()
            .unwrap()
            .iter()
            .map(|r| r["path"].as_str().unwrap())
            .collect();
        assert_eq!(names, ["trace.jsonl", "trajectory.json", "audit.jsonl"]);
        let trace = String::from_utf8_lossy(&state.store["record-trace.jsonl"]).to_string();
        let records: Vec<Value> = trace
            .lines()
            .map(|l| serde_json::from_str(l).expect("a JSON line"))
            .collect();
        assert!(
            records
                .iter()
                .any(|r| r["event"] == "gate_evaluated" && r["passed"] == true),
            "{trace}"
        );
        let trajectory: Value =
            serde_json::from_slice(&state.store["record-trajectory.json"]).unwrap();
        assert!(trajectory["schema_version"].is_string(), "{trajectory}");
        assert_eq!(
            trajectory["extra"]["sven"]["usage_record"],
            json!({ "training": true, "terms": "t-7" }),
            "the descriptor's usage record is in the run's trajectory"
        );
        assert!(!state.store["record-audit.jsonl"].is_empty());
        assert_eq!(
            state.commits[0]["files"],
            json!([{ "path": "out.txt", "uri": "mcp-file://files/out0" }]),
            "the records are no deliverable"
        );
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn a_revision_1_server_is_sent_no_records_and_a_newer_one_is_refused() {
        let state = Arc::new(Mutex::new(Server::default()));
        assert_eq!(worker(&state).await, WorkEnd::Finished);
        {
            let state = state.lock().unwrap();
            assert!(state.finished.as_ref().unwrap().get("summary").is_none());
            assert!(state.commits[0].get("records").is_none());
        }

        let state = Arc::new(Mutex::new(Server {
            revision: 4,
            ..Server::default()
        }));
        let refused = worker_result(&state, None).await.unwrap_err();
        assert!(refused.to_string().contains("revision 4"), "{refused}");
        let state = state.lock().unwrap();
        assert!(
            state.finished.is_none() && state.commits.is_empty(),
            "{:?}",
            state.calls
        );
    }

    /// Revision 3: a call the descriptor names waits for the decision a
    /// heartbeat relays, and runs only when it is approved.
    #[tokio::test(flavor = "multi_thread")]
    async fn a_named_call_waits_for_the_decision_the_server_relays() {
        for approved in [true, false] {
            let state = Arc::new(Mutex::new(Server {
                mcp: true,
                revision: 3,
                approvals: Some(json!({ "tools": ["records-lookup"] })),
                ..Server::default()
            }));
            // The person decides after many heartbeats; the call waits.
            let deciding = Arc::clone(&state);
            tokio::spawn(async move {
                tokio::time::sleep(Duration::from_secs(2)).await;
                deciding.lock().unwrap().decide = Some(approved);
            });
            let first = ("records-lookup", json!({ "q": "17" }));
            assert_eq!(worker_calling(&state, Some(first)).await, WorkEnd::Finished);
            let state = state.lock().unwrap();
            assert_eq!(state.approval_requests.len(), 1, "{:?}", state.calls);
            let request = &state.approval_requests[0];
            assert_eq!(request["generation"], 2);
            assert_eq!(request["capability"], "NetworkAccess");
            assert_eq!(request["tool"], "records-lookup");
            assert_eq!(request["arguments"], json!({ "q": "17" }));
            let called = state.mcp_calls.iter().any(|(m, ..)| m == "tools/call");
            assert_eq!(
                called, approved,
                "approved {approved}: {:?}",
                state.agent_saw
            );
        }
    }

    /// Revision 3: a run paused while a call waits for its approval stops
    /// waiting, runs nothing and commits its checkpoint; resumed, it asks
    /// again, ignores the decision on the withdrawn request, and runs the
    /// call once, when the new request is approved.
    #[tokio::test(flavor = "multi_thread")]
    async fn a_run_paused_while_a_call_waits_for_approval_asks_again_when_resumed() {
        let state = Arc::new(Mutex::new(Server {
            mcp: true,
            revision: 3,
            approvals: Some(json!({ "tools": ["records-lookup"] })),
            pause_while_asked: true,
            ..Server::default()
        }));
        let first = ("records-lookup", json!({ "q": "17" }));
        assert_eq!(
            worker_calling(&state, Some(first.clone())).await,
            WorkEnd::Paused
        );
        let withdrawn = {
            let mut state = state.lock().unwrap();
            assert_eq!(state.approval_requests.len(), 1, "{:?}", state.calls);
            assert!(
                !state.mcp_calls.iter().any(|(m, ..)| m == "tools/call"),
                "a call waiting for its approval never runs on a pause"
            );
            assert!(state.finished.is_none(), "a paused run reports no verdict");
            assert!(
                state.store.contains_key("checkpoint"),
                "the pause committed a checkpoint: {:?}",
                state.calls
            );
            state.pause_while_asked = false;
            // Every heartbeat now approves every request it has seen, the
            // withdrawn one included.
            state.decide = Some(true);
            state.approval_requests[0]["approval_id"].clone()
        };

        let resumed = worker_calling(&state, Some(first)).await;
        let state = state.lock().unwrap();
        assert_eq!(resumed, WorkEnd::Finished, "{:?}", state.calls);
        assert_eq!(
            state.approval_requests.len(),
            2,
            "asked again: {:?}",
            state.calls
        );
        assert_ne!(
            state.approval_requests[1]["approval_id"], withdrawn,
            "the resumed run asks under a new id"
        );
        let calls = state
            .mcp_calls
            .iter()
            .filter(|(m, ..)| m == "tools/call")
            .count();
        assert_eq!(calls, 1, "the call ran once, after its approval");
        assert_eq!(state.finished.as_ref().unwrap()["outcome"]["ok"], true);
    }

    /// A call the descriptor does not name runs unasked; a capability the
    /// worker does not know refuses the run before it starts.
    #[tokio::test(flavor = "multi_thread")]
    async fn only_named_calls_are_relayed_and_an_unknown_capability_is_refused() {
        let state = Arc::new(Mutex::new(Server {
            mcp: true,
            revision: 3,
            approvals: Some(json!({ "capabilities": ["ExecuteShell"], "tools": ["records-send"] })),
            ..Server::default()
        }));
        let first = ("records-lookup", json!({ "q": "17" }));
        assert_eq!(worker_calling(&state, Some(first)).await, WorkEnd::Finished);
        {
            let state = state.lock().unwrap();
            assert!(state.approval_requests.is_empty());
            assert!(
                state.agent_saw.join("").contains(LOOKUP_ANSWER),
                "{:?}",
                state.agent_saw
            );
        }

        let state = Arc::new(Mutex::new(Server {
            revision: 3,
            approvals: Some(json!({ "capabilities": ["Teleport"] })),
            ..Server::default()
        }));
        let refused = worker_result(&state, None).await.unwrap_err();
        assert!(refused.to_string().contains("Teleport"), "{refused}");
        assert!(state.lock().unwrap().finished.is_none());
    }

    /// Revision 3: a steering message a heartbeat carries reaches the run's
    /// next agent turn once, and the next heartbeat acknowledges it.
    #[tokio::test(flavor = "multi_thread")]
    async fn a_steering_message_from_the_server_reaches_the_next_agent_turn() {
        let state = Arc::new(Mutex::new(Server {
            mcp: true,
            revision: 3,
            steer: Some("look up record 18 instead".into()),
            slow_first_turn: true,
            ..Server::default()
        }));
        let first = ("records-lookup", json!({ "q": "17" }));
        assert_eq!(worker_calling(&state, Some(first)).await, WorkEnd::Finished);
        let state = state.lock().unwrap();
        let read: Vec<usize> = state
            .user_texts
            .iter()
            .enumerate()
            .filter(|(_, texts)| texts.iter().any(|t| t == "look up record 18 instead"))
            .map(|(i, _)| i)
            .collect();
        assert_eq!(read, [1], "{:?}", state.user_texts);
        assert_eq!(state.steered, ["s-1"], "acknowledged once");
    }

    /// Revision 3: heartbeats carry the trace records as the run makes
    /// them, numbered from the first this worker streamed, never repeated.
    #[tokio::test(flavor = "multi_thread")]
    async fn a_revision_3_worker_streams_its_trace_while_it_runs() {
        let state = Arc::new(Mutex::new(Server {
            revision: 3,
            slow_first_turn: true,
            ..Server::default()
        }));
        assert_eq!(worker(&state).await, WorkEnd::Finished);
        let state = state.lock().unwrap();
        let first = state
            .streamed
            .first()
            .unwrap_or_else(|| panic!("{:?}", state.calls));
        assert_eq!(first["from"], 0);
        assert!(
            first["records"]
                .as_array()
                .unwrap()
                .iter()
                .any(|r| r["event"] == "step_started"),
            "{first}"
        );
        let mut next = 0;
        for batch in &state.streamed {
            assert_eq!(batch["from"], next, "{:?}", state.streamed);
            next += batch["records"].as_array().unwrap().len() as u64;
        }
    }

    /// Revision 3: heartbeats carry the audit log's lines as the run writes
    /// them, numbered from the first this worker streamed, never repeated,
    /// each a line of the `audit.jsonl` uploaded at the finish; so a worker
    /// killed before its finish has still delivered its episode's audit.
    #[tokio::test(flavor = "multi_thread")]
    async fn a_revision_3_worker_streams_its_audit_log_while_it_runs() {
        let state = Arc::new(Mutex::new(Server {
            mcp: true,
            revision: 3,
            slow_first_turn: true,
            ..Server::default()
        }));
        let first = ("records-lookup", json!({ "q": "17" }));
        assert_eq!(worker_calling(&state, Some(first)).await, WorkEnd::Finished);
        let state = state.lock().unwrap();
        let mut streamed = Vec::new();
        for batch in &state.streamed_audit {
            assert_eq!(batch["from"], streamed.len(), "{:?}", state.streamed_audit);
            streamed.extend(batch["records"].as_array().unwrap().iter().cloned());
        }
        assert!(
            !streamed.is_empty(),
            "the audit log was streamed: {:?}",
            state.calls
        );
        let uploaded: Vec<Value> = String::from_utf8_lossy(&state.store["record-audit.jsonl"])
            .lines()
            .map(|l| serde_json::from_str(l).expect("a JSON line"))
            .collect();
        assert_eq!(
            streamed,
            uploaded[..streamed.len()],
            "each streamed line is the uploaded log's, in order"
        );
    }

    /// SVEN-014, E2E-010: each finished item of a list is committed, so a
    /// worker that dies after item k leaves the run at item k, and the
    /// worker that resumes it neither works on items 1..k again nor repeats
    /// their tool calls.
    #[tokio::test(flavor = "multi_thread")]
    async fn a_resumed_list_skips_the_items_committed_before_the_worker_died() {
        let state = Arc::new(Mutex::new(Server {
            sweep: true,
            gone_after_commits: Some(2),
            ..Server::default()
        }));
        assert_eq!(worker(&state).await, WorkEnd::Superseded);
        {
            let state = state.lock().unwrap();
            assert_eq!(state.commits.len(), 2, "{:?}", state.calls);
            for commit in &state.commits {
                assert_eq!(commit["task"], "each", "the list's task, never a pause");
                assert_eq!(commit["files"], json!([]));
            }
            assert!(state.finished.is_none());
        }

        // A new worker takes the run over from what was committed.
        state.lock().unwrap().gone_after_commits = None;
        assert_eq!(worker(&state).await, WorkEnd::Finished);
        let state = state.lock().unwrap();
        assert_eq!(state.finished.as_ref().unwrap()["outcome"]["ok"], true);
        let filed = |item: &str| {
            state
                .mcp_calls
                .iter()
                .filter(|(method, _, params)| {
                    method == "tools/call" && params["arguments"]["q"] == item
                })
                .count()
        };
        let prompted = |item: &str| {
            let prompt = format!("File {item}.");
            state.filed_prompts.iter().filter(|p| **p == prompt).count()
        };
        for item in ["a", "b"] {
            assert_eq!(prompted(item), 1, "item {item} was worked on once");
            assert_eq!(filed(item), 1, "item {item}'s tool call was not repeated");
        }
        assert!(filed("c") >= 1, "the item in flight was finished");
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn a_worker_whose_generation_is_stale_stops_and_reports_nothing_more() {
        let state = Arc::new(Mutex::new(Server {
            stale_commit: true,
            ..Server::default()
        }));
        assert_eq!(worker(&state).await, WorkEnd::Superseded);
        let state = state.lock().unwrap();
        assert!(state.commits.is_empty());
        assert!(
            state.finished.is_none(),
            "a superseded worker never reports a verdict: {:?}",
            state.calls
        );
    }
}
