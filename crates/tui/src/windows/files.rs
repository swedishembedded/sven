// Copyright (c) 2026 Martin Schröder <info@swedishembedded.com>
//
// SPDX-License-Identifier: Apache-2.0
//
// Swedish Embedded AB implements terminal interfaces whose every view works
// in any pane, for its clients. If your team needs expertise in extensible
// terminal user interfaces then you can procure our services by sending an
// email to info@swedishembedded.com.
//! The file dialog (SL-SPEC-012 section 14.8, FDL-1 to FDL-4): a float with
//! the entries of one folder and a name line. It knows the folder only as
//! its listing, which a worker reads and hands to it (FDL-4): it never reads
//! a file itself. The name line filters the list and completes a path; a
//! save dialog asks before it replaces a file.

use std::path::{Path, PathBuf};

use ratatui::{
    buffer::Buffer,
    layout::Rect,
    style::{Modifier, Style},
    widgets::{Block, Borders, Clear, Widget},
};

use crate::width_utils::{cut_end, display_width};

/// One entry of a folder as the dialog lists it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct FolderEntry {
    pub name: String,
    pub is_dir: bool,
    pub size: u64,
    /// Seconds since the Unix epoch, when the system gives it.
    pub modified: Option<i64>,
}

/// What the dialog knows of its folder.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum Listing {
    /// A worker reads it (FDL-4).
    Loading,
    Read(Vec<FolderEntry>),
    /// Why it cannot be read.
    Failed(String),
}

/// What a key or a click in the dialog asks for.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum Chosen {
    /// Nothing to do outside the dialog.
    Nothing,
    /// Read this folder and show it.
    Open(PathBuf),
    /// The file the dialog was for.
    File(PathBuf),
    /// A save onto a file that exists: ask first (FDL-3).
    Replace(PathBuf),
}

/// An open file dialog.
#[derive(Debug, Clone, PartialEq)]
pub(crate) struct FileDialog {
    pub title: String,
    /// It saves: the name line names a new file.
    pub save: bool,
    pub dir: PathBuf,
    pub listing: Listing,
    /// The name line.
    pub name: String,
    pub selected: usize,
    /// Hidden entries show (`Alt+.`).
    pub hidden: bool,
    /// The generation of the listing it waits for: an older one is dropped.
    pub waiting: u64,
    /// A save waits for `y` to replace this file (FDL-3).
    pub replacing: Option<PathBuf>,
    /// Why the last choice did not work, said in the dialog.
    pub notice: Option<String>,
}

/// One row of the list: `..` or an entry.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum Row<'a> {
    Up,
    Entry(&'a FolderEntry),
}

impl FileDialog {
    /// A dialog titled `title` in `dir`, saving to `name` when `save`.
    pub(crate) fn new(title: impl Into<String>, save: bool, dir: PathBuf, name: String) -> Self {
        Self {
            title: title.into(),
            save,
            dir,
            listing: Listing::Loading,
            name,
            selected: 0,
            hidden: false,
            waiting: 0,
            replacing: None,
            notice: None,
        }
    }

    /// The rows the list shows: `..`, then folders, then files, each by
    /// name; hidden ones only when asked or when the name line starts with
    /// `.`; filtered by the name line in an open dialog (FDL-1, FDL-2).
    pub(crate) fn rows(&self) -> Vec<Row<'_>> {
        let mut rows = Vec::new();
        if self.dir.parent().is_some() {
            rows.push(Row::Up);
        }
        let Listing::Read(entries) = &self.listing else {
            return rows;
        };
        let typed = self.name.to_lowercase();
        let hidden = self.hidden || typed.starts_with('.');
        let mut shown: Vec<&FolderEntry> = entries
            .iter()
            .filter(|e| hidden || !e.name.starts_with('.'))
            .filter(|e| self.save || typed.is_empty() || e.name.to_lowercase().contains(&typed))
            .collect();
        shown.sort_by(|a, b| b.is_dir.cmp(&a.is_dir).then_with(|| a.name.cmp(&b.name)));
        rows.extend(shown.into_iter().map(Row::Entry));
        rows
    }

    /// Moves the highlight one row down, or up, within the rows.
    pub(crate) fn step(&mut self, down: bool) {
        let last = self.rows().len().saturating_sub(1);
        self.selected = if down {
            (self.selected + 1).min(last)
        } else {
            self.selected.saturating_sub(1)
        };
    }

    /// The highlighted row chosen (`Enter`, a double click): a folder opens;
    /// a file is the choice of an open dialog, and names the file of a save.
    /// A save with a name on its line saves to it, asking first when it
    /// exists.
    pub(crate) fn choose(&mut self) -> Chosen {
        self.notice = None;
        // What the highlighted row is, owned: the choice changes the dialog.
        let row = self.rows().get(self.selected).map(|r| match r {
            Row::Up => (None, true),
            Row::Entry(e) => (Some(e.name.clone()), e.is_dir),
        });
        if self.save && !self.name.trim().is_empty() {
            let target = self.target();
            if matches!(&row, Some((Some(name), true)) if name == self.name.trim()) {
                return Chosen::Open(target);
            }
            return if self.exists(&target) {
                self.replacing = Some(target.clone());
                Chosen::Replace(target)
            } else {
                Chosen::File(target)
            };
        }
        match row {
            Some((None, _)) => self.up(),
            Some((Some(name), true)) => Chosen::Open(self.dir.join(name)),
            Some((Some(name), false)) if self.save => {
                self.name = name;
                Chosen::Nothing
            }
            Some((Some(name), false)) => Chosen::File(self.dir.join(name)),
            None => Chosen::Nothing,
        }
    }

    /// The folder above, when there is one.
    pub(crate) fn up(&mut self) -> Chosen {
        match self.dir.parent() {
            Some(parent) => Chosen::Open(parent.to_path_buf()),
            None => Chosen::Nothing,
        }
    }

    /// `Backspace`: a character of the name line, or on an empty line the
    /// folder above (FDL-2).
    pub(crate) fn back(&mut self) -> Chosen {
        if self.name.pop().is_none() {
            return self.up();
        }
        self.selected = 0;
        Chosen::Nothing
    }

    /// A character typed on the name line. `~` as its first character goes
    /// to `home`.
    pub(crate) fn typed(&mut self, c: char, home: Option<&Path>) -> Chosen {
        if c == '~' && self.name.is_empty() {
            if let Some(home) = home {
                return Chosen::Open(home.to_path_buf());
            }
        }
        self.name.push(c);
        self.selected = 0;
        Chosen::Nothing
    }

    /// `Tab`: completes the name line to the longest start that every
    /// matching entry shares, and opens a folder it names whole (FDL-2).
    pub(crate) fn complete(&mut self) -> Chosen {
        let Listing::Read(entries) = &self.listing else {
            return Chosen::Nothing;
        };
        let matching: Vec<&FolderEntry> = entries
            .iter()
            .filter(|e| e.name.starts_with(&self.name))
            .collect();
        let Some(first) = matching.first() else {
            return Chosen::Nothing;
        };
        let mut common = first.name.clone();
        for e in &matching[1..] {
            while !e.name.starts_with(&common) {
                common.pop();
            }
        }
        if matching.len() == 1 && first.is_dir {
            let dir = self.dir.join(&first.name);
            self.name.clear();
            return Chosen::Open(dir);
        }
        self.name = common;
        Chosen::Nothing
    }

    /// The listing of `dir` came for the request `generation`; an older one
    /// is dropped (RSP-3).
    pub(crate) fn listed(&mut self, generation: u64, dir: &Path, listing: Listing) {
        if generation != self.waiting || dir != self.dir {
            return;
        }
        self.listing = listing;
        self.selected = 0;
    }

    /// Shows `dir`, whose listing a worker reads for request `generation`.
    pub(crate) fn opening(&mut self, dir: PathBuf, generation: u64) {
        self.dir = dir;
        self.listing = Listing::Loading;
        self.waiting = generation;
        self.selected = 0;
        if !self.save {
            self.name.clear();
        }
        self.notice = None;
    }

    /// The file the name line names: a path of its own, or one in the
    /// folder.
    pub(crate) fn target(&self) -> PathBuf {
        let name = Path::new(self.name.trim());
        if name.is_absolute() {
            name.to_path_buf()
        } else {
            self.dir.join(name)
        }
    }

    /// Whether the listing shows a file at `path`.
    fn exists(&self, path: &Path) -> bool {
        let Listing::Read(entries) = &self.listing else {
            return false;
        };
        path.parent() == Some(self.dir.as_path())
            && path
                .file_name()
                .is_some_and(|n| entries.iter().any(|e| !e.is_dir && *e.name == *n))
    }

    /// The row under the cell (`x`, `y`) of the dialog drawn in `rect`.
    pub(crate) fn row_at(&self, rect: Rect, x: u16, y: u16) -> Option<usize> {
        let list = list_area(rect);
        (list.contains(ratatui::layout::Position::new(x, y)))
            .then(|| usize::from(y - list.y) + self.first_row(list.height))
            .filter(|i| *i < self.rows().len())
    }

    fn first_row(&self, height: u16) -> usize {
        self.selected
            .saturating_sub(usize::from(height.saturating_sub(1)))
    }

    /// Draws the dialog in `rect`: the folder in its title, the rows with
    /// size and time, the name line, and a notice.
    pub(crate) fn draw(&self, rect: Rect, buf: &mut Buffer, ascii: bool) {
        Clear.render(rect, buf);
        let block = Block::default().borders(Borders::ALL).title(format!(
            " {} · {} ",
            self.title,
            cut_end(
                &self.dir.display().to_string(),
                usize::from(rect.width.saturating_sub(8)),
                ascii
            )
        ));
        let inner = block.inner(rect);
        block.render(rect, buf);
        if inner.height < 3 {
            return;
        }
        let list = list_area(rect);
        match &self.listing {
            Listing::Loading => {
                buf.set_string(list.x, list.y, "loading…", Style::default());
            }
            Listing::Failed(why) => {
                buf.set_stringn(
                    list.x,
                    list.y,
                    why,
                    usize::from(list.width),
                    Style::default(),
                );
            }
            Listing::Read(_) => {}
        }
        let first = self.first_row(list.height);
        for (i, row) in self.rows().iter().enumerate().skip(first) {
            let y = list.y + u16::try_from(i - first).unwrap_or(u16::MAX);
            if y >= list.bottom() {
                break;
            }
            let (name, detail) = match row {
                Row::Up => ("../".to_string(), String::new()),
                Row::Entry(e) if e.is_dir => (format!("{}/", e.name), String::new()),
                Row::Entry(e) => (e.name.clone(), size_words(e.size)),
            };
            let style = if i == self.selected {
                Style::default().add_modifier(Modifier::REVERSED)
            } else {
                Style::default()
            };
            buf.set_style(Rect::new(list.x, y, list.width, 1), style);
            let room = usize::from(list.width).saturating_sub(display_width(&detail) + 2);
            buf.set_stringn(list.x, y, cut_end(&name, room, ascii), room, style);
            if !detail.is_empty() {
                let x = list
                    .right()
                    .saturating_sub(u16::try_from(display_width(&detail)).unwrap_or(0));
                buf.set_string(x, y, &detail, style.add_modifier(Modifier::DIM));
            }
        }
        let line_y = inner.bottom() - 1;
        let label = match (&self.replacing, &self.notice) {
            (Some(path), _) => format!(
                "replace {}? y or n",
                path.file_name()
                    .map_or(String::new(), |n| n.to_string_lossy().into_owned())
            ),
            (None, Some(notice)) => notice.clone(),
            (None, None) => format!(
                "{}{}▏",
                if self.save { "name: " } else { "filter: " },
                self.name
            ),
        };
        buf.set_stringn(
            inner.x + 1,
            line_y,
            label,
            usize::from(inner.width.saturating_sub(2)),
            Style::default().add_modifier(Modifier::BOLD),
        );
    }
}

/// The rectangle of the list in a dialog drawn in `rect`: inside its border,
/// above its name line.
fn list_area(rect: Rect) -> Rect {
    let inner = rect.inner(ratatui::layout::Margin::new(1, 1));
    Rect {
        x: inner.x + 1,
        width: inner.width.saturating_sub(2),
        height: inner.height.saturating_sub(2),
        ..inner
    }
}

/// A file's size in a few characters: `812 B`, `14 kB`, `2.1 MB`.
fn size_words(bytes: u64) -> String {
    match bytes {
        b if b < 1_000 => format!("{b} B"),
        b if b < 1_000_000 => format!("{} kB", b / 1_000),
        b => format!("{:.1} MB", b as f64 / 1_000_000.0),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn entry(name: &str, is_dir: bool) -> FolderEntry {
        FolderEntry {
            name: name.into(),
            is_dir,
            size: 10,
            modified: None,
        }
    }

    fn dialog(save: bool) -> FileDialog {
        let mut d = FileDialog::new("Export", save, PathBuf::from("/work/repo"), String::new());
        d.opening(PathBuf::from("/work/repo"), 1);
        d.listed(
            1,
            Path::new("/work/repo"),
            Listing::Read(vec![
                entry("b.txt", false),
                entry("src", true),
                entry(".git", true),
                entry("a.txt", false),
                entry("docs", true),
            ]),
        );
        d
    }

    fn names(d: &FileDialog) -> Vec<String> {
        d.rows()
            .iter()
            .map(|r| match r {
                Row::Up => "..".to_string(),
                Row::Entry(e) => e.name.clone(),
            })
            .collect()
    }

    /// FDL-1, FDL-2: `..`, folders then files by name, hidden ones only
    /// when asked; the name line filters an open dialog.
    #[test]
    fn the_list_is_folders_then_files_and_the_name_filters_it() {
        let mut d = dialog(false);
        assert_eq!(names(&d), ["..", "docs", "src", "a.txt", "b.txt"]);
        d.hidden = true;
        assert_eq!(names(&d)[1], ".git");
        d.hidden = false;
        d.typed('b', None);
        assert_eq!(names(&d), ["..", "b.txt"]);
        assert_eq!(d.back(), Chosen::Nothing);
        assert_eq!(
            d.back(),
            Chosen::Open(PathBuf::from("/work")),
            "an empty line goes up"
        );
    }

    /// FDL-2: Enter opens a folder and chooses a file; Tab completes and
    /// opens a folder named whole; `~` goes home.
    #[test]
    fn enter_opens_and_chooses_and_tab_completes() {
        let mut d = dialog(false);
        d.selected = 1;
        assert_eq!(d.choose(), Chosen::Open(PathBuf::from("/work/repo/docs")));
        d.selected = 3;
        assert_eq!(d.choose(), Chosen::File(PathBuf::from("/work/repo/a.txt")));
        d.name = "s".into();
        assert_eq!(d.complete(), Chosen::Open(PathBuf::from("/work/repo/src")));
        let mut d = dialog(false);
        assert_eq!(
            d.typed('~', Some(Path::new("/people/me"))),
            Chosen::Open(PathBuf::from("/people/me"))
        );
    }

    /// FDL-3: a save names its file on the name line, asks before it
    /// replaces one that exists, and an old listing is dropped.
    #[test]
    fn a_save_asks_before_it_replaces_a_file() {
        let mut d = dialog(true);
        d.name = "new.json".into();
        assert_eq!(
            d.choose(),
            Chosen::File(PathBuf::from("/work/repo/new.json"))
        );
        d.name = "a.txt".into();
        assert_eq!(
            d.choose(),
            Chosen::Replace(PathBuf::from("/work/repo/a.txt"))
        );
        assert!(d.replacing.is_some());

        d.opening(PathBuf::from("/work/repo/src"), 2);
        d.listed(1, Path::new("/work/repo"), Listing::Read(vec![]));
        assert_eq!(d.listing, Listing::Loading, "an older listing is dropped");
    }
}
