// Copyright (c) 2026 Martin Schröder <info@swedishembedded.com>
//
// SPDX-License-Identifier: Apache-2.0
//! What the document tools and `attach_file` reach beyond the session's
//! paths: the conversation's files of the sven service by handle, published
//! files of the conversation, and documents parsed in confined workers.
//!
//! Swedish Embedded AB implements solutions for agents that read the
//! documents people send them, safely, for its clients. If your team needs
//! expertise in document processing for agents then you can procure our
//! services by sending an email to info@swedishembedded.com.

use std::sync::Arc;

use sven_tool_api::{events::ToolEvent, PathScope};
use sven_tool_registry::ToolRegistry;
use sven_tools_fs::ShareFileTool;
use sven_turn::AgentRuntimeContext;
use tokio::sync::mpsc;

use crate::Config;

/// How often a long document conversion or share says how far it is: well
/// inside the silence after which a server ends an answer nothing writes to.
const PROGRESS_EVERY: std::time::Duration = std::time::Duration::from_secs(30);

/// Registers the document tools (PDF to Markdown, finding its pages) and
/// `share_file`, which makes any file a download of the conversation.
pub(super) fn register_document_tools(
    reg: &mut ToolRegistry,
    cfg: &Config,
    runtime: &AgentRuntimeContext,
    paths: &PathScope,
    tool_event_tx: &mpsc::Sender<ToolEvent>,
) {
    // Page text goes from the OCR model to the file; the model gets a record.
    // document_locate finds the pages (outline, text search) to convert.
    // Both read and write only through the scope (race-free where commands
    // are confined), so a confined embedding is offered them too.
    #[cfg(feature = "document")]
    if let Some(scope) = super::tool_scope(cfg, paths) {
        match document_access(cfg, runtime, scope) {
            Ok(access) => {
                reg.register_with_display(sven_tools_document::DocumentLocateTool::new(
                    access.clone(),
                ));
                let mut ocr_models = crate::ConfigOcrModels::new(cfg.clone());
                if let Some(preferred) = &runtime.preferred_ocr_model {
                    ocr_models = ocr_models.preferring(preferred.clone());
                }
                let mut convert = sven_tools_document::DocumentConvertTool::new(
                    access,
                    Arc::new(ocr_models),
                    crate::convert_options(&cfg.ocr),
                );
                if !cfg.tools.offers("shell") {
                    convert = convert.without_commands();
                }
                // How far it is, now and then: a long conversion is seen
                // working, and a server keeps its answer open.
                convert = convert.with_progress(tool_event_tx.clone(), PROGRESS_EVERY);
                if let Some(pages) = cfg.ocr.confirm_above_pages {
                    convert = convert.asking_above(pages);
                }
                // A host's budget, shared by its sessions (`sven rc`).
                if let Some(budget) = &runtime.document_budget {
                    convert = convert.with_budget(Arc::clone(budget));
                }
                reg.register_with_display(convert);
            }
            // Documents that must be read confined are not read at all
            // where they cannot be.
            Err(why) => tracing::warn!("document tools are not offered: {why}"),
        }
    }
    // A session of the sven service shares any result as a file of its
    // conversation, downloadable there; which files may go is the host's to
    // decide (its publisher). Without a service there is no one to share with.
    if let Some(files) = &runtime.conversation_files {
        let mut share = ShareFileTool::new(Arc::clone(&files.0), paths.clone())
            .with_progress(tool_event_tx.clone(), PROGRESS_EVERY);
        if !cfg.tools.offers("shell") {
            share = share.without_commands();
        }
        reg.register(share);
    }
}

/// The sven service's files of the session's conversation, fetched by handle
/// into the working directory.
#[cfg(feature = "media")]
pub(super) struct ServiceFiles {
    pub(super) endpoint: sven_tools_media::MediaEndpoint,
    pub(super) config: sven_tools_media::MediaConfig,
    pub(super) workdir: std::path::PathBuf,
}

#[cfg(feature = "media")]
#[async_trait::async_trait]
impl sven_tools_fs::HandleFetcher for ServiceFiles {
    async fn fetch(&self, handle: &str) -> Result<String, String> {
        sven_tools_media::fetch_to(&self.endpoint, &self.config, &self.workdir, handle).await
    }
}

/// What the document tools reach: the session's paths, the conversation's
/// files by handle and as published files where a service keeps them, and
/// documents parsed in confined workers when `ocr.isolate` asks for it.
/// `scope` is the session's scope, race-free where commands are confined.
///
/// # Errors
///
/// `ocr.isolate` is on and no confined worker can be started here.
#[cfg(feature = "document")]
pub(super) fn document_access(
    cfg: &Config,
    runtime: &AgentRuntimeContext,
    scope: sven_tool_api::PathScope,
) -> Result<sven_tools_document::DocumentAccess, String> {
    let mut access = sven_tools_document::DocumentAccess::local(scope.clone());
    if cfg.ocr.isolate == Some(true) {
        let mut workers = crate::document_worker::ProcessWorkers::of_this_program(
            crate::document_worker::WORKER_MEMORY_MB,
            crate::document_worker::WORKER_CPU_SECONDS,
        )?;
        // The server's worker memory, when it sets one, lowers the host's.
        if let Some(budget) = &runtime.document_budget {
            workers = workers.with_budget(Arc::clone(budget));
        }
        access = access.with_backend(Arc::new(sven_document::IsolatedBackend::new(
            Arc::new(workers),
            sven_document::WorkerLimits::default(),
        )));
    }
    #[cfg(feature = "media")]
    if let (Some((endpoint, config)), Some(files)) =
        (cfg.media_endpoint(), runtime.conversation_files.as_ref())
    {
        let fetcher = Arc::new(ServiceFiles {
            endpoint,
            config,
            workdir: scope.root().map_or_else(
                || std::path::PathBuf::from("."),
                std::path::Path::to_path_buf,
            ),
        });
        access = access.with_service(fetcher, Arc::clone(&files.0));
    }
    Ok(access)
}
