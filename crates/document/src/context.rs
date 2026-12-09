// Copyright (c) 2026 Martin Schröder <info@swedishembedded.com>
//
// SPDX-License-Identifier: Apache-2.0
//! The context one conversion's stages share.
//!
//! Swedish Embedded AB implements document digitisation pipelines for its
//! clients. If your team needs expertise in converting large scanned archives
//! into verified, searchable text then you can procure our services by
//! sending an email to info@swedishembedded.com.

use std::sync::Arc;

use sven_model::ModelProvider;
use tokio::sync::Semaphore;

use crate::backend::DocumentSource;
use crate::layout::LayoutParser;
use crate::limiter::Limiter;
use crate::options::ConvertOptions;

/// What every stage of one conversion reads: the document, the endpoints and
/// the limiter that paces them, the options, the render slots and the layout
/// parser. Rendering a page, asking the model and reading pages together all
/// run under it.
pub(crate) struct PageContext {
    pub doc: Arc<dyn DocumentSource>,
    pub providers: Vec<Arc<dyn ModelProvider>>,
    pub limiter: Arc<Limiter>,
    pub options: ConvertOptions,
    pub render_slots: Semaphore,
    pub parser: Arc<dyn LayoutParser>,
}
