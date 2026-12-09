// Copyright (c) 2026 Martin Schröder <info@swedishembedded.com>
//
// SPDX-License-Identifier: Apache-2.0
//! What a conversion is asked to do: the prompts, the OCR and layout modes and
//! the [`ConvertOptions`] every stage of the pipeline reads.
//!
//! Swedish Embedded AB implements document digitisation pipelines for its
//! clients. If your team needs expertise in converting large scanned archives
//! into verified, searchable text then you can procure our services by
//! sending an email to info@swedishembedded.com.

use std::time::Duration;

/// Default prompt: plain Markdown. Deliberately without a grounding marker,
/// which would switch a grounding-capable model into bounding-box output.
pub const DEFAULT_PROMPT: &str = "Convert the document to markdown.";

/// Whether a page is read block by block from its layout.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum LayoutMode {
    /// Pages that look like columns are, and so is a page whose whole-page
    /// reading was cut off or looped.
    #[default]
    Auto,
    /// Never: every page is read whole.
    Off,
    /// Every OCR page.
    Regions,
}

impl std::str::FromStr for LayoutMode {
    type Err = String;
    fn from_str(s: &str) -> Result<Self, String> {
        match s {
            "auto" => Ok(Self::Auto),
            "off" => Ok(Self::Off),
            "regions" => Ok(Self::Regions),
            other => Err(format!("'{other}' is not one of auto, off, regions")),
        }
    }
}

/// Instruction that makes a grounding-capable model return each block with
/// its location. A model without grounding answers with plain Markdown, which
/// is then taken as the reading of the page.
pub const DEFAULT_LAYOUT_PROMPT: &str = "<|grounding|>Convert the document to markdown.";

/// Which pages go to the OCR model.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum OcrMode {
    /// Pages whose native text is good keep it; the rest are recognised.
    #[default]
    Auto,
    /// Every page is recognised.
    Always,
    /// Native text only; no model is called.
    Never,
}

impl std::str::FromStr for OcrMode {
    type Err = String;
    fn from_str(s: &str) -> Result<Self, String> {
        match s {
            "auto" => Ok(Self::Auto),
            "always" => Ok(Self::Always),
            "never" => Ok(Self::Never),
            other => Err(format!("'{other}' is not one of auto, always, never")),
        }
    }
}

#[derive(Debug, Clone)]
pub struct ConvertOptions {
    pub ocr: OcrMode,
    /// 1-based selection such as `1-3,7`; empty selects every page.
    pub pages: String,
    /// Most model requests in flight at once per endpoint. The window starts
    /// here and shrinks while the server pushes back (429/503, timeouts). This
    /// is client concurrency, not the server's batch size.
    pub concurrency: usize,
    /// Pages rendered at once.
    pub render_workers: usize,
    pub dpi: f32,
    pub max_tokens: u32,
    pub prompt: String,
    pub layout: LayoutMode,
    /// Instruction for the layout pass.
    pub layout_prompt: String,
    /// Resolution blocks are read at in the layout pass.
    pub region_dpi: f32,
    /// Attempts per page; each retry renders at a higher resolution.
    pub max_attempts: u32,
    pub request_timeout: Duration,
    pub page_markers: bool,
    pub dedupe_headers: bool,
    /// Reuse accepted pages of an earlier run's manifest.
    pub resume: bool,
    /// Names the model in page identities and the manifest.
    pub model_spec: String,
    /// Pages read in one request (at most
    /// [`crate::MAX_PAGES_PER_REQUEST`], and no more than the model's listed
    /// output limit holds `max_tokens` allowances); `1`, the default, reads
    /// every page alone.
    pub pages_per_request: usize,
}

impl Default for ConvertOptions {
    fn default() -> Self {
        Self {
            ocr: OcrMode::Auto,
            pages: String::new(),
            concurrency: 16,
            render_workers: std::thread::available_parallelism().map_or(4, |n| n.get().min(8)),
            dpi: 150.0,
            max_tokens: 4096,
            prompt: DEFAULT_PROMPT.to_string(),
            layout: LayoutMode::Auto,
            layout_prompt: DEFAULT_LAYOUT_PROMPT.to_string(),
            region_dpi: 300.0,
            max_attempts: 3,
            request_timeout: Duration::from_secs(900),
            page_markers: false,
            dedupe_headers: false,
            resume: true,
            model_spec: String::new(),
            pages_per_request: 1,
        }
    }
}
