// Copyright (c) 2026 Martin Schröder <info@swedishembedded.com>
//
// SPDX-License-Identifier: Apache-2.0
//
// Swedish Embedded AB implements terminal interfaces that come back as the
// person left them, for its clients. If your team needs expertise in
// extensible terminal user interfaces then you can procure our services by
// sending an email to info@swedishembedded.com.
//! The window state (SL-SPEC-012 section 13.2): where the terminal's tabs,
//! their trees, the conversation and pin of each pane, the shown tab and the
//! pane in focus are kept between runs, and how they are read and written.
//!
//! The state is found from the folder sven started in: the nearest folder
//! at or above it, below the home directory, with a `.sven` or `.agents`
//! directory is the project, and the state is its `.sven/state/` or
//! `.agents/sven-state/`, a subdirectory sven makes with a `.gitignore` of
//! `*` in it. sven never makes `.sven` or `.agents` and touches no other
//! file of the project. With no project, or one whose state cannot be
//! written, the state is in sven's own state directory, under a digest of
//! the folder's real path. It holds no content of a conversation, no draft,
//! no path and no secret: only view names, shares, conversation ids and
//! which pane and tab had focus. Named layouts are never written here
//! (LAY-10).

use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};
use sven_frontend::Layout;

/// The version of the state file this sven reads and writes (RST-8).
pub const VERSION: u32 = 1;

/// The name of the state file in the state directory.
const FILE: &str = "windows.json";

/// The terminal's windows as they were left.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct WindowState {
    pub version: u32,
    /// The tab that showed, from 0.
    pub shown: usize,
    pub tabs: Vec<TabState>,
}

/// One tab: its tree in the form of a layout, and beside it each pane's
/// conversation and pin, in the tree's reading order (T-10, RST-1).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct TabState {
    pub layout: Layout,
    pub panes: Vec<PaneState>,
    /// The pane in focus, by its place in reading order.
    pub focus: usize,
}

/// What a pane held besides its view.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct PaneState {
    /// The conversation it showed, by its id, when it showed one.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub conversation: Option<String>,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub pinned: bool,
}

impl WindowState {
    /// The conversation of the pane in focus of the shown tab, or of its
    /// first chat pane: the one start brings back (RST-10, RST-13).
    #[must_use]
    pub fn conversation(&self) -> Option<&str> {
        let tab = self.tabs.get(self.shown)?;
        tab.panes
            .get(tab.focus)
            .and_then(|p| p.conversation.as_deref())
            .or_else(|| tab.panes.iter().find_map(|p| p.conversation.as_deref()))
    }
}

/// Where the state of the folder sven started in is kept, and where it goes
/// when that place cannot be written.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct WindowStore {
    /// The project's state directory, or the fallback when there is no
    /// project.
    dir: PathBuf,
    /// The fallback in sven's own state directory, when `dir` is a
    /// project's.
    fallback: Option<PathBuf>,
}

/// The state directory of a project folder: `.sven/state/` when it has a
/// `.sven` directory, else `.agents/sven-state/` when it has `.agents`.
fn project_state(dir: &Path) -> Option<PathBuf> {
    if dir.join(".sven").is_dir() {
        Some(dir.join(".sven").join("state"))
    } else if dir.join(".agents").is_dir() {
        Some(dir.join(".agents").join("sven-state"))
    } else {
        None
    }
}

/// The subdirectory of sven's state directory `root` for the folder
/// `start`: named by a digest of its real path, so two folders never share
/// one (RST-5, RST-6).
fn fallback_for(start: &Path, root: &Path) -> PathBuf {
    use sha2::Digest;
    let real = std::fs::canonicalize(start).unwrap_or_else(|_| start.to_path_buf());
    let digest = sha2::Sha256::digest(real.to_string_lossy().as_bytes());
    let name: String = digest.iter().take(16).map(|b| format!("{b:02x}")).collect();
    root.join("windows").join(name)
}

impl WindowStore {
    /// The store for sven started in `start` (RST-2, RST-5, RST-6): the
    /// nearest project at or above it, not at or above `home`; else the
    /// subdirectory of `state_root` for this folder. None when there is
    /// neither.
    #[must_use]
    pub fn locate(start: &Path, home: Option<&Path>, state_root: Option<&Path>) -> Option<Self> {
        let fallback = state_root.map(|root| fallback_for(start, root));
        let below_home = |dir: &Path| home.is_none_or(|h| !h.starts_with(dir));
        let project = start
            .ancestors()
            .take_while(|dir| below_home(dir))
            .find_map(project_state);
        match project {
            Some(dir) => Some(Self { dir, fallback }),
            None => fallback.map(|dir| Self {
                dir,
                fallback: None,
            }),
        }
    }

    /// Where the state is read from and first written to.
    #[must_use]
    pub fn dir(&self) -> &Path {
        &self.dir
    }

    /// The state as it was left: none when there is none; the words of the
    /// notice when the file cannot be read, is of an unknown version, or is
    /// not whole (RST-7, RST-8). The file is never deleted here.
    ///
    /// # Errors
    ///
    /// The notice, when there is a file and it cannot be used.
    pub fn read(&self) -> Result<Option<WindowState>, String> {
        let path = self.dir.join(FILE);
        let text = match std::fs::read_to_string(&path) {
            Ok(text) => text,
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(None),
            Err(e) => return Err(format!("the last layout could not be read ({e})")),
        };
        let state: WindowState = serde_json::from_str(&text)
            .map_err(|_| "the last layout is not whole; starting with the chat".to_string())?;
        if state.version != VERSION {
            return Err(format!(
                "the last layout was written by another version of sven (format {}); starting with the chat",
                state.version
            ));
        }
        Ok(Some(state))
    }

    /// Writes `state` whole (RST-7): to a new file that then replaces the
    /// old one, after the owned subdirectory and its `.gitignore` are in
    /// place (RST-3, RST-4). When the project's state cannot be written it
    /// goes to the fallback.
    ///
    /// # Errors
    ///
    /// Neither place could be written.
    pub fn write(&self, state: &WindowState) -> Result<(), String> {
        let text = serde_json::to_string_pretty(state).map_err(|e| e.to_string())?;
        match write_in(&self.dir, &text, self.fallback.is_some()) {
            Ok(()) => Ok(()),
            Err(first) => match &self.fallback {
                Some(fallback) => {
                    write_in(fallback, &text, false).map_err(|second| format!("{first}; {second}"))
                }
                None => Err(first),
            },
        }
    }
}

/// Writes `text` as the state file of `dir`. In a project (`in_project`)
/// only `dir` itself is made, inside a `.sven` or `.agents` that exists.
fn write_in(dir: &Path, text: &str, in_project: bool) -> Result<(), String> {
    let made = if in_project {
        std::fs::create_dir(dir).or_else(|e| match e.kind() {
            std::io::ErrorKind::AlreadyExists => Ok(()),
            _ => Err(e),
        })
    } else {
        std::fs::create_dir_all(dir)
    };
    made.map_err(|e| format!("{}: {e}", dir.display()))?;
    let ignore = dir.join(".gitignore");
    if !ignore.exists() {
        std::fs::write(&ignore, "*\n").map_err(|e| format!("{}: {e}", ignore.display()))?;
    }
    // A file of this process's own, then one rename: a write cut off leaves
    // the old state, and two processes never write one file at once.
    let new = dir.join(format!(".{FILE}.{}", std::process::id()));
    std::fs::write(&new, text).map_err(|e| format!("{}: {e}", new.display()))?;
    std::fs::rename(&new, dir.join(FILE)).map_err(|e| {
        let _ = std::fs::remove_file(&new);
        format!("{}: {e}", dir.display())
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn state() -> WindowState {
        WindowState {
            version: VERSION,
            shown: 0,
            tabs: vec![TabState {
                layout: crate::windows::layout::builtins()[1].1.clone(),
                panes: vec![
                    PaneState {
                        conversation: Some("c-1".into()),
                        pinned: false,
                    },
                    PaneState {
                        conversation: Some("c-1".into()),
                        pinned: true,
                    },
                ],
                focus: 0,
            }],
        }
    }

    struct Tree {
        root: tempfile::TempDir,
    }

    impl Tree {
        fn new() -> Self {
            Self {
                root: tempfile::tempdir().expect("a temporary directory"),
            }
        }
        fn path(&self, rel: &str) -> PathBuf {
            self.root.path().join(rel)
        }
        fn dir(&self, rel: &str) -> PathBuf {
            let p = self.path(rel);
            std::fs::create_dir_all(&p).unwrap();
            p
        }
        fn home(&self) -> PathBuf {
            self.dir("home")
        }
        fn state_root(&self) -> PathBuf {
            self.path("home/.local/state/sven")
        }
        fn locate(&self, start: &Path) -> WindowStore {
            WindowStore::locate(start, Some(&self.home()), Some(&self.state_root()))
                .expect("a store")
        }
    }

    /// RST-2, RST-3, RST-4, VER-W10: `.sven`, `.agents`, both, from a
    /// subfolder; the owned subdirectory has its `.gitignore`, put back
    /// when it goes; neither `.sven` nor `.agents` is made, and the
    /// project's own `.gitignore` is the same byte for byte.
    #[test]
    fn the_state_is_in_the_nearest_project_and_ignored_by_git() {
        let t = Tree::new();
        let sven = t.dir("home/work/a");
        t.dir("home/work/a/.sven");
        let agents = t.dir("home/work/b");
        t.dir("home/work/b/.agents");
        let both = t.dir("home/work/c");
        t.dir("home/work/c/.sven");
        t.dir("home/work/c/.agents");
        let sub = t.dir("home/work/a/src/drivers");

        assert_eq!(t.locate(&sven).dir(), sven.join(".sven/state"));
        assert_eq!(t.locate(&agents).dir(), agents.join(".agents/sven-state"));
        assert_eq!(t.locate(&both).dir(), both.join(".sven/state"));
        assert_eq!(
            t.locate(&sub).dir(),
            sven.join(".sven/state"),
            "from a subfolder"
        );

        std::fs::write(sven.join(".gitignore"), "target/\n").unwrap();
        let store = t.locate(&sub);
        store.write(&state()).unwrap();
        let ignore = sven.join(".sven/state/.gitignore");
        assert_eq!(std::fs::read_to_string(&ignore).unwrap(), "*\n");
        std::fs::remove_file(&ignore).unwrap();
        store.write(&state()).unwrap();
        assert_eq!(std::fs::read_to_string(&ignore).unwrap(), "*\n", "put back");
        assert_eq!(
            std::fs::read_to_string(sven.join(".gitignore")).unwrap(),
            "target/\n"
        );
        assert!(!sub.join(".sven").exists() && !sub.join(".agents").exists());
        assert_eq!(store.read().unwrap(), Some(state()), "read back as written");
    }

    /// RST-5, RST-6, VER-W10: a project inside a project uses its own state;
    /// a folder with no project, and a `.sven` in the home directory, use
    /// the state directory under the folder's digest; two such folders do
    /// not share one; a project whose state cannot be written falls back.
    #[test]
    fn nested_projects_no_project_and_an_unwritable_one() {
        let t = Tree::new();
        let outer = t.dir("home/work/outer");
        t.dir("home/work/outer/.agents");
        let inner = t.dir("home/work/outer/inner");
        t.dir("home/work/outer/inner/.sven");
        assert_eq!(t.locate(&inner).dir(), inner.join(".sven/state"));
        assert_eq!(t.locate(&outer).dir(), outer.join(".agents/sven-state"));

        t.dir("home/.sven");
        let loose = t.dir("home/notes");
        let other = t.dir("home/papers");
        let store = t.locate(&loose);
        assert!(store.dir().starts_with(t.state_root()), "{store:?}");
        assert_ne!(store.dir(), t.locate(&other).dir(), "never shared");
        store.write(&state()).unwrap();
        assert!(!loose.join(".sven").exists());

        // A project whose `.sven` is a file the state cannot go in.
        let blocked = t.dir("home/work/blocked");
        t.dir("home/work/blocked/.sven");
        std::fs::write(blocked.join(".sven/state"), "not a directory").unwrap();
        let store = t.locate(&blocked);
        store.write(&state()).unwrap();
        let fallback = WindowStore::locate(&blocked, Some(&t.home()), Some(&t.state_root()))
            .and_then(|s| s.fallback)
            .unwrap();
        assert!(fallback.join(FILE).is_file(), "written to the fallback");
    }

    /// RST-7, RST-8: a cut-off file and a file of another version are not
    /// used, each with a notice, and stay until a new state is written.
    #[test]
    fn a_cut_off_or_foreign_file_is_not_used_and_not_deleted() {
        let t = Tree::new();
        let project = t.dir("home/work/p");
        t.dir("home/work/p/.sven/state");
        let store = t.locate(&project);
        let file = project.join(".sven/state").join(FILE);
        let whole = serde_json::to_string(&state()).unwrap();
        std::fs::write(&file, &whole[..whole.len() / 2]).unwrap();
        assert!(store.read().unwrap_err().contains("not whole"));
        assert!(file.exists(), "not deleted");
        std::fs::write(&file, whole.replace("\"version\":1", "\"version\":99")).unwrap();
        assert!(store.read().unwrap_err().contains("format 99"));
        store.write(&state()).unwrap();
        assert_eq!(store.read().unwrap(), Some(state()));
    }

    /// RST-4, VER-W10: in a git repository, writing the state leaves
    /// `git status` as it was.
    #[test]
    fn git_sees_nothing_new_after_a_write() {
        let t = Tree::new();
        let repo = t.dir("home/work/repo");
        t.dir("home/work/repo/.agents");
        std::fs::write(repo.join(".agents/README.md"), "skills\n").unwrap();
        let git = |args: &[&str]| {
            std::process::Command::new("git")
                .args(args)
                .current_dir(&repo)
                .env("GIT_CONFIG_GLOBAL", "/dev/null")
                .env("GIT_CONFIG_NOSYSTEM", "1")
                .output()
                .expect("git runs")
        };
        git(&["init", "-q"]);
        git(&["add", "."]);
        git(&[
            "-c",
            "user.name=t",
            "-c",
            "user.email=t@t",
            "commit",
            "-q",
            "-m",
            "init",
        ]);
        t.locate(&repo).write(&state()).unwrap();
        let status = git(&["status", "--porcelain", "--untracked-files=all"]);
        assert_eq!(String::from_utf8_lossy(&status.stdout), "", "nothing new");
    }
}
