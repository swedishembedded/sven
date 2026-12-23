// Copyright (c) 2026 Martin Schröder <info@swedishembedded.com>
//
// SPDX-License-Identifier: Apache-2.0
//! Error vocabulary of the harness language and compiler.

use thiserror::Error;

/// Everything that can go wrong parsing, validating or compiling a harness.
#[derive(Debug, Error)]
pub enum HarnessError {
    /// The YAML itself is unreadable, or does not fit the typed spec.
    #[error("harness parse error: {0}")]
    Parse(String),
    /// The document parsed but is not a valid harness program. The message
    /// names the offending step, reference or contract.
    #[error("invalid harness: {0}")]
    Invalid(String),
    /// The document is not UTF-8.
    #[error("harness document is not UTF-8: {0}")]
    Utf8(#[from] std::str::Utf8Error),
    /// Several independent problems, each naming where it is: a document
    /// with mistakes in more than one task or section is reported whole.
    #[error("{}", several(.0))]
    Several(Vec<HarnessError>),
}

fn several(errors: &[HarnessError]) -> String {
    errors
        .iter()
        .map(ToString::to_string)
        .collect::<Vec<_>>()
        .join("\n")
}

impl HarnessError {
    /// One error for every failure in `results`, or `Ok` when there is none:
    /// a single failure stays itself, several become [`Self::Several`].
    ///
    /// # Errors
    ///
    /// Every failure of `results`.
    pub fn gather<T>(
        results: impl IntoIterator<Item = Result<T, HarnessError>>,
    ) -> Result<Vec<T>, HarnessError> {
        let mut values = Vec::new();
        let mut errors = Vec::new();
        for result in results {
            match result {
                Ok(value) => values.push(value),
                Err(Self::Several(inner)) => errors.extend(inner),
                Err(error) => errors.push(error),
            }
        }
        match errors.len() {
            0 => Ok(values),
            1 => Err(errors.remove(0)),
            _ => Err(Self::Several(errors)),
        }
    }

    /// Each single problem this error holds.
    #[must_use]
    pub fn problems(&self) -> Vec<&HarnessError> {
        match self {
            Self::Several(inner) => inner.iter().flat_map(Self::problems).collect(),
            single => vec![single],
        }
    }
}
