// Copyright (c) 2026 Martin Schröder <info@swedishembedded.com>
//
// SPDX-License-Identifier: Apache-2.0
//! A threshold a metric is compared against: one of `eq`, `ne`, `gt`, `gte`,
//! `lt`, `lte` and a number.
//!
//! Swedish Embedded AB implements verifiable, declarative agent workflows for
//! its clients. If your team needs expertise in turning measurements into
//! trusted checks then you can procure our services by sending an email to
//! info@swedishembedded.com.

use serde::Deserialize;

/// A comparison against a number.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Cmp {
    /// Equal.
    Eq,
    /// Not equal.
    Ne,
    /// Greater than.
    Gt,
    /// Greater than or equal.
    Gte,
    /// Less than.
    Lt,
    /// Less than or equal.
    Lte,
}

impl Cmp {
    /// The key it is written under, and the operator name the verifier
    /// vocabulary uses for it.
    #[must_use]
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Eq => "eq",
            Self::Ne => "ne",
            Self::Gt => "gt",
            Self::Gte => "gte",
            Self::Lt => "lt",
            Self::Lte => "lte",
        }
    }
}

/// A threshold: one comparison and the number it compares against.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Threshold {
    /// The comparison.
    pub cmp: Cmp,
    /// The number.
    pub value: f64,
}

/// The six comparison keys, as written; exactly one may be set.
#[derive(Debug, Clone, PartialEq, Default, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ThresholdKeys {
    eq: Option<f64>,
    ne: Option<f64>,
    gt: Option<f64>,
    gte: Option<f64>,
    lt: Option<f64>,
    lte: Option<f64>,
}

impl ThresholdKeys {
    /// The single comparison written, or an error saying what is wrong.
    ///
    /// # Errors
    ///
    /// No comparison, several, or a number that is not finite.
    pub fn threshold(&self) -> Result<Threshold, String> {
        let all = [
            (Cmp::Eq, self.eq),
            (Cmp::Ne, self.ne),
            (Cmp::Gt, self.gt),
            (Cmp::Gte, self.gte),
            (Cmp::Lt, self.lt),
            (Cmp::Lte, self.lte),
        ];
        let mut set = all.iter().filter_map(|(cmp, v)| v.map(|v| (*cmp, v)));
        let (Some((cmp, value)), None) = (set.next(), set.next()) else {
            return Err("write exactly one of eq, ne, gt, gte, lt, lte".to_string());
        };
        if !value.is_finite() {
            return Err("the number must be finite".to_string());
        }
        Ok(Threshold { cmp, value })
    }
}
