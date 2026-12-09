// Copyright (c) 2026 Martin Schröder <info@swedishembedded.com>
//
// SPDX-License-Identifier: Apache-2.0
//! The backend the converter uses unless told otherwise: it opens a PDF or a
//! picture of a page, whichever the bytes are.

use std::sync::Arc;

use crate::backend::{DocumentBackend, DocumentSource, HayroBackend};
use crate::error::DocumentError;
use crate::picture::PictureBackend;

/// PDFs through [`HayroBackend`], pictures through [`PictureBackend`],
/// told apart by their content, never by a file name.
#[derive(Debug, Default, Clone, Copy)]
pub struct StandardBackend;

impl DocumentBackend for StandardBackend {
    fn open(&self, data: Arc<Vec<u8>>) -> Result<Arc<dyn DocumentSource>, DocumentError> {
        if is_pdf(&data) {
            HayroBackend.open(data)
        } else {
            PictureBackend.open(data)
        }
    }
}

/// A PDF starts with `%PDF-`, which readers accept within the first kilobyte.
fn is_pdf(data: &[u8]) -> bool {
    data.windows(5).take(1024).any(|w| w == b"%PDF-")
}
