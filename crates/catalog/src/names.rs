// Copyright (c) 2026 Martin Schröder <info@swedishembedded.com>
//
// SPDX-License-Identifier: Apache-2.0
//! Namespaces and qualified names: `namespace:path`, where `:` ends the
//! namespace and `/` separates the parts of the path (`sven:zephyr/build`).

use crate::types::Origin;

/// The namespace of a definition: fixed for local origins, the served
/// namespace (a connector handle or an app id) for served ones.
#[must_use]
pub fn namespace_of(origin: Origin, served: Option<&str>) -> String {
    match origin {
        Origin::Served => served
            .filter(|s| !s.is_empty())
            .unwrap_or("served")
            .to_string(),
        Origin::Builtin => "sven".to_string(),
        Origin::System => "system".to_string(),
        Origin::Home => "home".to_string(),
        Origin::Ancestor => "workspace".to_string(),
        Origin::Project => "project".to_string(),
        Origin::Package => "loop".to_string(),
        Origin::Session => "session".to_string(),
        Origin::Proposed => "proposed".to_string(),
    }
}

/// `namespace:path`.
#[must_use]
pub fn qualified_name(namespace: &str, path: &str) -> String {
    format!("{namespace}:{path}")
}

/// Split what a person typed into its namespace (if any) and its path. A
/// leading `/` is ignored.
#[must_use]
pub fn split_qualified(typed: &str) -> (Option<&str>, &str) {
    let typed = typed.trim().trim_start_matches('/');
    match typed.split_once(':') {
        Some((ns, path)) if !ns.is_empty() && !ns.contains('/') => (Some(ns), path),
        _ => (None, typed),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn splits_namespace_from_path() {
        assert_eq!(
            split_qualified("/sven:zephyr/build"),
            (Some("sven"), "zephyr/build")
        );
        assert_eq!(split_qualified("review"), (None, "review"));
        assert_eq!(split_qualified("a/b:c"), (None, "a/b:c"));
    }

    #[test]
    fn local_origins_have_fixed_namespaces() {
        assert_eq!(namespace_of(Origin::Builtin, None), "sven");
        assert_eq!(namespace_of(Origin::Project, Some("x")), "project");
        assert_eq!(namespace_of(Origin::Served, Some("cra")), "cra");
    }
}
