// Copyright (c) 2026 Martin Schröder <info@swedishembedded.com>
//
// SPDX-License-Identifier: Apache-2.0
//
// Swedish Embedded AB implements solutions for telling which project an agent
// session worked in for its clients. If your team needs expertise in agent
// trajectories as evaluation and training data then you can procure our
// services by sending an email to info@swedishembedded.com.
//! Recording the directory a session worked in.
//!
//! An application that learns from many sessions keeps one project on one
//! side of its evaluation, so it must tell which project each session belongs
//! to: `extra.sven.working_directory` is the directory the session's tools
//! were rooted in, as an absolute path. A session the terminal or the headless
//! runner saves records it in its [`crate::SvenSessionMeta`]; an SDK
//! trajectory, which carries no such metadata, with
//! [`record_working_directory`]. A session saved before the field existed has
//! none.

use std::path::Path;

use atif::Trajectory;
use serde_json::{Map, Value};

/// The key the directory is filed under inside the trajectory's `extra.sven`.
const KEY: &str = "working_directory";

/// The process's working directory, as an absolute path, when it can be read.
#[must_use]
pub fn current() -> Option<String> {
    std::env::current_dir()
        .ok()
        .map(|dir| dir.to_string_lossy().into_owned())
}

/// Records `directory` as the trajectory's `extra.sven.working_directory`,
/// leaving everything else in `extra` as it was. A relative `directory` is
/// recorded as given.
pub fn record_working_directory(trajectory: &mut Trajectory, directory: &Path) {
    let extra = trajectory
        .extra
        .get_or_insert_with(|| Value::Object(Map::new()));
    if !extra.is_object() {
        *extra = Value::Object(Map::new());
    }
    let sven = extra
        .as_object_mut()
        .expect("just ensured object")
        .entry("sven")
        .or_insert_with(|| Value::Object(Map::new()));
    if !sven.is_object() {
        *sven = Value::Object(Map::new());
    }
    sven.as_object_mut().expect("just ensured object").insert(
        KEY.to_string(),
        Value::String(directory.to_string_lossy().into_owned()),
    );
}

/// The directory the trajectory records it worked in, if it records one.
#[must_use]
pub fn working_directory(trajectory: &Trajectory) -> Option<&str> {
    trajectory.extra.as_ref()?.get("sven")?.get(KEY)?.as_str()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::trace_session::{default_agent_profile, SvenSessionMeta, ATIF_SCHEMA_VERSION};

    #[test]
    fn the_directory_is_recorded_beside_the_session_metadata_and_read_back() {
        let mut trajectory = Trajectory::new(ATIF_SCHEMA_VERSION, default_agent_profile());
        assert_eq!(working_directory(&trajectory), None, "none recorded yet");
        let meta = SvenSessionMeta::new("t");
        assert_eq!(
            meta.working_directory,
            current(),
            "a new session works here"
        );
        meta.apply_to_trajectory(&mut trajectory);
        record_working_directory(&mut trajectory, Path::new("/work/project"));
        let text = serde_json::to_string(&trajectory).expect("serializes");
        let read: Trajectory = serde_json::from_str(&text).expect("reads");
        assert_eq!(working_directory(&read), Some("/work/project"));
        let older = r#"{"title": "t", "created_at": "2026-01-01T00:00:00Z", "updated_at": "2026-01-01T00:00:00Z"}"#;
        let meta: SvenSessionMeta = serde_json::from_str(older).expect("an older session reads");
        assert_eq!(meta.working_directory, None);
        assert_eq!(
            SvenSessionMeta::from_trajectory(&read).map(|m| m.title),
            Some("t".to_string()),
            "the metadata is untouched"
        );
    }
}
