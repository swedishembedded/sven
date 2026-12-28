// Copyright (c) 2026 Martin Schröder <info@swedishembedded.com>
//
// SPDX-License-Identifier: Apache-2.0
//
// Swedish Embedded AB implements agent workflows that run exactly the
// instructions they were packaged with, for its clients. If your team needs
// expertise in reproducible agent workflows then you can procure our
// services by sending an email to info@swedishembedded.com.
//! A loop package's own skills, held in memory for the run that executes it
//! (SL-SPEC-011 section 13.4): built from the bundle's `skills/` resources,
//! never written to a skill root, and inside the run before a shared skill
//! of the same command (LSK-1, LSK-4).

use std::collections::BTreeMap;
use std::sync::Arc;

use sven_harness_spec::HarnessBundle;
use sven_workspace::{SharedSkills, SkillOrigin};

/// Adds the package skills of `bundle` to `skills`, the run's own set: each
/// replaces a shared skill of the same command. `allowed`, the origins the
/// host allows, is applied once after (LSK-3).
pub(super) fn add(skills: &SharedSkills, bundle: &HarnessBundle, allowed: Option<&[SkillOrigin]>) {
    let files: BTreeMap<String, Arc<[u8]>> = bundle
        .resources
        .iter()
        .filter_map(|(path, resource)| {
            let rel = path.strip_prefix("skills/")?;
            Some((rel.to_string(), Arc::from(resource.content.as_slice())))
        })
        .collect();
    if !files.is_empty() {
        let root = std::path::PathBuf::from(format!("loop:{}", &bundle.digest()[..12]));
        let (package, refused) = sven_workspace::held_skills(&files, SkillOrigin::Package, &root);
        for r in &refused {
            tracing::warn!(skill = %r.path, reason = %r.reason, "a package skill is refused");
        }
        let mut merged: Vec<_> = skills
            .get()
            .iter()
            .filter(|shared| package.iter().all(|p| p.command != shared.command))
            .cloned()
            .collect();
        merged.extend(package);
        skills.set(merged);
    }
    if let Some(allowed) = allowed {
        sven_workspace::retain_skill_origins(skills, allowed);
    }
}
