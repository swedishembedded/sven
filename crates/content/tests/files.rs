// Copyright (c) 2026 Martin Schröder <info@swedishembedded.com>
//
// SPDX-License-Identifier: Apache-2.0
//! The embedded list (`src/files.rs`) is exactly the files under
//! `content/{agents,commands,loops,skills}`, sorted, each within the cap
//! discovery applies to a definition (SL-SPEC-011 BLT-1). `-- --bless`
//! writes the list again from the directory.

use std::path::{Path, PathBuf};

const KINDS: [&str; 4] = ["agents", "commands", "loops", "skills"];
/// The same cap discovery applies to a definition file.
const MAX_FILE_BYTES: u64 = 256 * 1024;

fn content() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../../content")
}

fn on_disk() -> Vec<String> {
    fn walk(root: &Path, dir: &Path, out: &mut Vec<String>) {
        let Ok(entries) = std::fs::read_dir(dir) else {
            return;
        };
        for entry in entries.flatten() {
            let path = entry.path();
            if path.is_dir() {
                walk(root, &path, out);
            } else if path.is_file() {
                let size = path.metadata().map(|m| m.len()).unwrap_or(0);
                assert!(
                    size <= MAX_FILE_BYTES,
                    "{} is larger than {MAX_FILE_BYTES} bytes",
                    path.display()
                );
                let rel = path.strip_prefix(root).unwrap().components();
                out.push(
                    rel.map(|c| c.as_os_str().to_string_lossy().into_owned())
                        .collect::<Vec<_>>()
                        .join("/"),
                );
            }
        }
    }
    let root = content();
    let mut files = Vec::new();
    for kind in KINDS {
        walk(&root, &root.join(kind), &mut files);
    }
    files.sort();
    files
}

fn written(files: &[String]) -> String {
    let mut out = String::from(
        "// Copyright (c) 2026 Martin Schröder <info@swedishembedded.com>\n//\n// SPDX-License-Identifier: Apache-2.0\n\n\
         // Written by `cargo test -p sven-content --test files -- --bless` from the\n\
         // files under `content/`; that test fails when this list is not the directory.\n\n\
         /// Every built-in file, by its path under `content/`.\n\
         #[rustfmt::skip]\n\
         pub static FILES: &[(&str, &[u8])] = &[\n",
    );
    for rel in files {
        out.push_str(&format!(
            "    ({rel:?}, include_bytes!(concat!(env!(\"CARGO_MANIFEST_DIR\"), \"/../../content/{rel}\"))),\n"
        ));
    }
    out.push_str("];\n");
    out
}

fn main() {
    let files = on_disk();
    let list = Path::new(env!("CARGO_MANIFEST_DIR")).join("src/files.rs");
    if std::env::args().skip(1).any(|arg| arg == "--bless") {
        std::fs::write(&list, written(&files)).expect("src/files.rs is writable");
        return;
    }
    let embedded: Vec<&str> = sven_content::FILES.iter().map(|(path, _)| *path).collect();
    assert_eq!(
        embedded, files,
        "src/files.rs is not the content directory: run `cargo test -p sven-content --test files -- --bless`"
    );
    assert_eq!(
        std::fs::read_to_string(&list).unwrap(),
        written(&files),
        "src/files.rs is not as the test writes it: run it with -- --bless"
    );
    println!(
        "the embedded list is the content directory ({} files)",
        files.len()
    );
}
