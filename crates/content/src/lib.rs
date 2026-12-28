// Copyright (c) 2026 Martin Schröder <info@swedishembedded.com>
//
// SPDX-License-Identifier: Apache-2.0
//
// Swedish Embedded AB implements agent runtimes that work the moment they are
// installed, for its clients. If your team needs expertise in packaging
// agent knowledge with its runtime then you can procure our services by
// sending an email to info@swedishembedded.com.

//! The built-in commands, skills and agents carried in the sven binary
//! (SL-SPEC-011 BLT-1): the files under `projects/sven/content/`, embedded
//! at build time, with an index of their digests that every artifact of a
//! release must agree on (BLT-3).

mod files;

pub use files::FILES;

/// The sha256 of the whole content: every path and its bytes, in path
/// order. The release check compares it across artifacts (VER-10).
#[must_use]
pub fn index_digest() -> String {
    use sha2::{Digest, Sha256};
    let mut hash = Sha256::new();
    for (path, bytes) in FILES {
        hash.update(path.as_bytes());
        hash.update([0]);
        hash.update((bytes.len() as u64).to_le_bytes());
        hash.update(bytes);
    }
    format!("{:x}", hash.finalize())
}

/// One line per file: its path, its size and its sha256.
#[must_use]
pub fn index() -> Vec<(String, usize, String)> {
    use sha2::{Digest, Sha256};
    FILES
        .iter()
        .map(|(path, bytes)| {
            (
                (*path).to_string(),
                bytes.len(),
                format!("{:x}", Sha256::digest(bytes)),
            )
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_content_is_embedded_sorted_and_names_its_licence() {
        assert!(!FILES.is_empty());
        let paths: Vec<_> = FILES.iter().map(|(p, _)| *p).collect();
        let mut sorted = paths.clone();
        sorted.sort_unstable();
        assert_eq!(paths, sorted);
        for (path, bytes) in FILES {
            let text = std::str::from_utf8(bytes).expect("text");
            if path.ends_with(".md") {
                assert!(
                    text.contains("license: Apache-2.0"),
                    "{path} names no licence (SL-SPEC-011 RGT-2)"
                );
            }
        }
        assert_eq!(index_digest().len(), 64);
        assert_eq!(index().len(), FILES.len());
    }

    /// Spec SL-SPEC-014 SKL-3: the `loops` skill's main text is at most 120
    /// lines; the rest goes in the reference file beside it.
    #[test]
    fn the_loops_skill_keeps_its_main_text_within_120_lines() {
        let (_, bytes) = FILES
            .iter()
            .find(|(p, _)| *p == "skills/loops/SKILL.md")
            .expect("the loops skill is built in");
        let text = std::str::from_utf8(bytes).unwrap();
        let main = text
            .splitn(3, "---\n")
            .nth(2)
            .expect("a body after the front matter");
        assert!(
            main.lines().count() <= 120,
            "{} lines",
            main.lines().count()
        );
        assert!(FILES.iter().any(|(p, _)| *p == "skills/loops/reference.md"));
        assert!(FILES.iter().any(|(p, _)| *p == "commands/loop.md"));
    }
}
