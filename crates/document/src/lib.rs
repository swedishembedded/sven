// Copyright (c) 2026 Martin Schröder <info@swedishembedded.com>
//
// SPDX-License-Identifier: Apache-2.0
//! Document (PDF or picture of a page) to Markdown conversion that never
//! routes page text through a chat model.
//!
//! One implementation serves the `sven document convert` command and the
//! `document_convert` agent tool. Pages are rendered with a pure-Rust
//! rasteriser, classified by the quality of their native text, recognised by
//! any image-capable [`sven_model::ModelProvider`], validated, retried and
//! assembled in page order. A manifest beside the output makes reruns
//! resume.

mod assemble;
mod backend;
mod batch;
mod checkpoint;
mod columns;
mod context;
mod convert;
mod error;
mod layout;
mod limiter;
mod locate;
mod manifest;
mod names;
mod options;
mod page;
mod pages;
mod picture;
mod quality;
mod query;
mod request;
mod score;
mod standard;
mod validate;
mod worker;

#[cfg(any(test, feature = "test-support"))]
pub mod testing;

pub use backend::{DocumentBackend, DocumentSource, HayroBackend, RenderedPage};
pub use batch::{batch_separator, MAX_PAGES_PER_REQUEST};
pub use convert::{Converter, PageCounts, Progress, Report};
pub use error::DocumentError;
pub use layout::{
    column_count, merge_runs, reading_order, DeepseekGrounding, LayoutParser, Region,
};
pub use locate::{find as find_text, outline, outline_matches, OutlineEntry, PageHit};
pub use manifest::{manifest_path, LayoutInfo, Manifest, Method, PageRecord, Status};
pub use names::{match_model, Candidate, MatchError};
pub use options::{ConvertOptions, LayoutMode, OcrMode, DEFAULT_LAYOUT_PROMPT, DEFAULT_PROMPT};
pub use pages::parse_selection;
pub use picture::{PictureBackend, PICTURE_DPI, PICTURE_FORMATS};
pub use quality::{assess as assess_native_text, TextQuality};
pub use query::{normalize as normalize_whitespace, Hit, Query, Syntax};
pub use score::character_error_rate;
pub use standard::StandardBackend;
pub use validate::Problem;
pub use worker::{
    serve as serve_worker, IsolatedBackend, WorkerLimits, WorkerProcess, WorkerSpawner,
    MAX_PAYLOAD_BYTES,
};
