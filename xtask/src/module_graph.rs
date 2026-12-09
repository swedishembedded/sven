// SPDX-License-Identifier: Apache-2.0
// Copyright (c) 2026 Martin Schröder <info@swedishembedded.com>
//
// Swedish Embedded AB implements architecture gates that keep large Rust
// workspaces layered as they grow. If your team needs expertise in
// dependency architecture or build-time design rules, you can procure our
// services by sending an email to info@swedishembedded.com.

//! A crate's top-level module graph, read from its sources without compiling.
//!
//! The nodes are the modules the crate root declares; an edge `a -> b` says
//! code in `a` (any file under it) names a path into `b`. The module tree is
//! followed from the root through `mod` declarations (`#[path]` honoured), so
//! `tests/` and files a `#[cfg(test)] mod` brings in are never read.
//!
//! What counts as a path into another module:
//!   - `crate::b::...`, including every leaf of a `use crate::{...}` tree;
//!   - `super::...` and `self::...`, resolved against the module they are
//!     written in (inline `mod x { }` blocks included);
//!   - `crate::Name` where the crate root re-exports `Name` (`pub use
//!     b::Name`, or a glob `pub use b::*` over a module that declares
//!     `Name`): the edge goes to the module the name comes from.
//!
//! What is ignored: comments, string literals (a path named only in one, such
//! as `#[serde(with = "crate::x")]`, is missed), an item under `#[cfg(test)]`
//! or a test attribute (`#[test]`, `#[tokio::test]`; a whole file under
//! `#![cfg(test)]`), `pub(in ...)` visibility, `$crate` in macros, and bare
//! relative paths (`child::x`), which name a submodule of the module itself
//! and so never leave it.
//!
//! The approximation is conservative: a `crate::` path the reader cannot
//! place (a name the root neither declares nor re-exports) is reported as an
//! error, never dropped, so a plain `crate::` dependency cannot slip past the
//! gate.

mod lex;

use std::collections::{BTreeMap, BTreeSet};
use std::path::{Component, Path, PathBuf};

use lex::{drop_test_code, ident, lex, matching, punct, Tok, Token};

/// The module graph of one crate target.
#[derive(Debug, Default, PartialEq, Eq)]
pub struct ModuleGraph {
    /// The crate root's own (non-test) modules.
    pub modules: BTreeSet<String>,
    /// `from -> to -> "file:line"` of the first use found.
    pub edges: BTreeMap<String, BTreeMap<String, String>>,
    /// Sources the reader could not place; each one fails the gate.
    pub errors: Vec<String>,
}

// ─────────────────────────────────────────────────────────────────────────
// the module tree
// ─────────────────────────────────────────────────────────────────────────

struct Module {
    path: Vec<String>,
    file: String,
    /// The module's own tokens: inline child modules are cut out.
    tokens: Vec<Token>,
}

/// Lexical `a/./b/../c` -> `a/c`.
fn normalize(path: &Path) -> PathBuf {
    let mut out = PathBuf::new();
    for c in path.components() {
        match c {
            Component::CurDir => {}
            Component::ParentDir if out.file_name().is_some() => {
                out.pop();
            }
            other => out.push(other),
        }
    }
    out
}

fn display(path: &Path) -> String {
    path.to_string_lossy().replace('\\', "/")
}

struct Walker<'a> {
    read: &'a dyn Fn(&Path) -> Option<String>,
    modules: Vec<Module>,
    errors: Vec<String>,
}

impl Walker<'_> {
    fn load(&mut self, file: &Path, path: Vec<String>, child_dir: &Path) {
        let Some(source) = (self.read)(file) else {
            self.errors
                .push(format!("{}: module file not found", display(file)));
            return;
        };
        if let Some(tokens) = drop_test_code(lex(&source)) {
            self.body(file, &tokens, path, child_dir);
        }
    }

    fn body(&mut self, file: &Path, t: &[Token], path: Vec<String>, child_dir: &Path) {
        let mut own = Vec::with_capacity(t.len());
        let mut i = 0;
        while i < t.len() {
            if punct(t, i, b'{') {
                // Nested blocks are this module's code, but a `mod` inside
                // a function body is not part of the crate's module tree.
                let close = matching(t, i);
                own.extend_from_slice(&t[i..=close.min(t.len() - 1)]);
                i = close + 1;
                continue;
            }
            let declared = (ident(t, i) == Some("mod"))
                .then(|| ident(t, i + 1))
                .flatten()
                .filter(|_| punct(t, i + 2, b';') || punct(t, i + 2, b'{'));
            let Some(name) = declared else {
                own.push(t[i].clone());
                i += 1;
                continue;
            };
            let mut child = path.clone();
            child.push(name.to_string());
            let nested_dir = child_dir.join(name);
            if punct(t, i + 2, b'{') {
                let close = matching(t, i + 2);
                self.body(file, &t[i + 3..close.min(t.len())], child, &nested_dir);
                i = close + 1;
                continue;
            }
            let candidates = match path_attribute(&own) {
                Some(p) => vec![normalize(&file.parent().unwrap_or(Path::new("")).join(p))],
                None => vec![
                    child_dir.join(format!("{name}.rs")),
                    nested_dir.join("mod.rs"),
                ],
            };
            let found = candidates
                .iter()
                .find(|c| (self.read)(c).is_some())
                .unwrap_or(&candidates[0])
                .clone();
            let next_dir = if found.file_name().is_some_and(|n| n == "mod.rs") {
                found.parent().map(Path::to_path_buf).unwrap_or_default()
            } else {
                found.with_extension("")
            };
            self.load(&found, child, &next_dir);
            i += 3;
        }
        self.modules.push(Module {
            path,
            file: display(file),
            tokens: own,
        });
    }
}

/// `#[path = "..."]` among the attributes that end `own` (the tokens before
/// a `mod`, after an optional visibility).
fn path_attribute(own: &[Token]) -> Option<String> {
    let mut end = own.len();
    if ident(own, end.wrapping_sub(1)) == Some("pub") {
        end -= 1;
    } else if punct(own, end.wrapping_sub(1), b')') {
        let open = (0..end).rev().find(|&k| punct(own, k, b'('))?;
        if ident(own, open.wrapping_sub(1)) == Some("pub") {
            end = open - 1;
        }
    }
    let mut found = None;
    while punct(own, end.wrapping_sub(1), b']') {
        let mut depth = 0usize;
        let mut k = end - 1;
        loop {
            match own[k].tok {
                Tok::Punct(b']') => depth += 1,
                Tok::Punct(b'[') => depth -= 1,
                _ => {}
            }
            if depth == 0 || k == 0 {
                break;
            }
            k -= 1;
        }
        if !punct(own, k.wrapping_sub(1), b'#') {
            break;
        }
        for w in (k..end).collect::<Vec<_>>().windows(3) {
            if ident(own, w[0]) == Some("path") && punct(own, w[1], b'=') {
                if let Tok::Str(s) = &own[w[2]].tok {
                    found = Some(s.clone());
                }
            }
        }
        end = k - 1;
    }
    found
}

// ─────────────────────────────────────────────────────────────────────────
// paths
// ─────────────────────────────────────────────────────────────────────────

struct Leaf {
    segs: Vec<String>,
    alias: Option<String>,
    glob: bool,
}

/// A path or use tree at `i`: its leaves and the index after it.
fn use_tree(t: &[Token], mut i: usize, prefix: &[String]) -> (Vec<Leaf>, usize) {
    let mut segs = prefix.to_vec();
    loop {
        if punct(t, i, b'{') {
            let mut leaves = Vec::new();
            i += 1;
            loop {
                if i >= t.len() || punct(t, i, b'}') {
                    return (leaves, i + 1);
                }
                if punct(t, i, b',') {
                    i += 1;
                    continue;
                }
                let (sub, j) = use_tree(t, i, &segs);
                if j == i {
                    return (leaves, i);
                }
                leaves.extend(sub);
                i = j;
            }
        }
        if punct(t, i, b'*') {
            return (
                vec![Leaf {
                    segs,
                    alias: None,
                    glob: true,
                }],
                i + 1,
            );
        }
        let Some(word) = ident(t, i) else { break };
        segs.push(word.to_string());
        i += 1;
        if matches!(t.get(i).map(|t| &t.tok), Some(Tok::PathSep)) && !punct(t, i + 1, b'<') {
            i += 1;
            continue;
        }
        break;
    }
    if ident(t, i) == Some("as") {
        if let Some(alias) = ident(t, i + 1) {
            return (
                vec![Leaf {
                    segs,
                    alias: Some(alias.to_string()),
                    glob: false,
                }],
                i + 2,
            );
        }
    }
    (
        vec![Leaf {
            segs,
            alias: None,
            glob: false,
        }],
        i,
    )
}

/// Every `crate`/`super`/`self` path in `t`: `(leaf, line, is_macro)`.
fn crate_paths(t: &[Token]) -> Vec<(Leaf, usize, bool)> {
    let mut out = Vec::new();
    for i in 0..t.len() {
        if !matches!(ident(t, i), Some("crate" | "super" | "self"))
            || !matches!(t.get(i + 1).map(|t| &t.tok), Some(Tok::PathSep))
        {
            continue;
        }
        let prev = i.checked_sub(1).map(|p| &t[p].tok);
        if matches!(prev, Some(Tok::PathSep) | Some(Tok::Punct(b'$'))) {
            continue;
        }
        // `pub(in crate::x)` restricts visibility; it does not use `x`.
        if i >= 3
            && ident(t, i - 1) == Some("in")
            && punct(t, i - 2, b'(')
            && ident(t, i - 3) == Some("pub")
        {
            continue;
        }
        let (leaves, end) = use_tree(t, i, &[]);
        let is_macro = punct(t, end, b'!');
        out.extend(leaves.into_iter().map(|leaf| (leaf, t[i].line, is_macro)));
    }
    out
}

/// `segs` resolved against module `here`; `None` when it climbs past the root.
fn absolute(segs: &[String], here: &[String]) -> Option<Vec<String>> {
    let mut path = here.to_vec();
    let mut i = 0;
    if segs.first().is_some_and(|s| s == "crate") {
        path.clear();
        i = 1;
    }
    while i < segs.len() && (segs[i] == "super" || segs[i] == "self") {
        if segs[i] == "super" {
            path.pop()?;
        }
        i += 1;
    }
    path.extend(segs[i..].iter().filter(|s| *s != "self").cloned());
    Some(path)
}

/// Names an item declaration introduces: `fn x`, `struct X`, `macro_rules! x`, ...
fn item_names(t: &[Token]) -> impl Iterator<Item = String> + '_ {
    (0..t.len()).filter_map(move |i| match ident(t, i)? {
        "fn" | "struct" | "enum" | "trait" | "type" | "const" | "static" | "union" | "mod" => {
            ident(t, i + 1).map(str::to_string)
        }
        "macro_rules" if punct(t, i + 1, b'!') => ident(t, i + 2).map(str::to_string),
        _ => None,
    })
}

/// The leaves of every `use` declaration in `t`, at brace depth 0 only when
/// `top_level` is set.
fn use_leaves(t: &[Token], top_level: bool) -> Vec<Leaf> {
    let mut out = Vec::new();
    let mut depth = 0usize;
    for i in 0..t.len() {
        match t[i].tok {
            Tok::Punct(b'{') => depth += 1,
            Tok::Punct(b'}') => depth = depth.saturating_sub(1),
            _ => {}
        }
        let after_sep = i > 0 && matches!(t[i - 1].tok, Tok::PathSep | Tok::Punct(b'$'));
        if ident(t, i) == Some("use") && !after_sep && (!top_level || depth == 0) {
            out.extend(use_tree(t, i + 1, &[]).0);
        }
    }
    out
}

/// The leaves of the module's own `pub use` items: what a glob over it
/// imports. A private `use` binds a name only inside the module, so a glob
/// in the root never reaches it.
fn reexported_leaves(t: &[Token]) -> Vec<Leaf> {
    let mut out = Vec::new();
    let mut depth = 0usize;
    for i in 0..t.len() {
        match t[i].tok {
            Tok::Punct(b'{') => depth += 1,
            Tok::Punct(b'}') => depth = depth.saturating_sub(1),
            _ => {}
        }
        if depth == 0 && ident(t, i) == Some("pub") {
            let mut k = i + 1;
            if punct(t, k, b'(') {
                k = matching(t, k) + 1;
            }
            if ident(t, k) == Some("use") {
                out.extend(use_tree(t, k + 1, &[]).0);
            }
        }
    }
    out
}

/// The name a use leaf binds: its alias, or its last segment (`x::{self}` binds `x`).
fn bound_name(leaf: &Leaf) -> Option<String> {
    if let Some(alias) = &leaf.alias {
        return Some(alias.clone());
    }
    let mut named = leaf.segs.iter().rev().filter(|s| *s != "self");
    named.next().cloned()
}

/// The crate's module graph, its root file read through `read`.
pub fn graph(root_file: &Path, read: &dyn Fn(&Path) -> Option<String>) -> ModuleGraph {
    let mut walker = Walker {
        read,
        modules: Vec::new(),
        errors: Vec::new(),
    };
    walker.load(
        root_file,
        Vec::new(),
        root_file.parent().unwrap_or(Path::new("")),
    );
    let Walker {
        modules,
        mut errors,
        ..
    } = walker;
    let tops: BTreeSet<String> = modules
        .iter()
        .filter(|m| m.path.len() == 1)
        .map(|m| m.path[0].clone())
        .collect();

    // What the crate root names: re-exports, globbed modules and its own items.
    let mut names: BTreeMap<String, Option<Vec<String>>> = BTreeMap::new();
    let mut globs: Vec<Vec<String>> = Vec::new();
    let mut items: BTreeSet<String> = BTreeSet::new();
    if let Some(root) = modules.iter().find(|m| m.path.is_empty()) {
        for leaf in use_leaves(&root.tokens, true) {
            let mut segs = leaf.segs.clone();
            if segs.first().is_some_and(|s| s == "crate" || s == "self") {
                segs.remove(0);
            }
            if segs.first().is_none_or(|s| !tops.contains(s)) {
                if leaf.alias.is_some() || (!segs.is_empty() && !leaf.glob) {
                    if let Some(name) = bound_name(&leaf) {
                        names.insert(name, None); // an external crate's item
                    }
                }
                continue;
            }
            segs.retain(|s| s != "self");
            if leaf.glob {
                globs.push(segs);
            } else if let Some(name) = bound_name(&leaf) {
                names.insert(name, Some(segs));
            }
        }
        items.extend(item_names(&root.tokens));
    }
    let mut declared: BTreeMap<&str, BTreeSet<String>> = BTreeMap::new();
    for m in modules.iter().filter(|m| m.path.len() == 1) {
        let set = declared.entry(m.path[0].as_str()).or_default();
        set.extend(item_names(&m.tokens));
        set.extend(reexported_leaves(&m.tokens).iter().filter_map(bound_name));
    }

    // The top-level module a crate path lands in: `Some("")` for the root.
    let node = |path: &[String]| -> Option<String> {
        let mut path = path.to_vec();
        for _ in 0..8 {
            let Some(head) = path.first() else {
                return Some(String::new());
            };
            if tops.contains(head) {
                return Some(head.clone());
            }
            if let Some(target) = names.get(head) {
                let Some(target) = target else {
                    return Some(String::new());
                };
                path = target.iter().chain(&path[1..]).cloned().collect();
                continue;
            }
            if let Some(g) = globs.iter().find(|g| {
                g.len() == 1
                    && declared
                        .get(g[0].as_str())
                        .is_some_and(|d| d.contains(head))
            }) {
                return Some(g[0].clone());
            }
            return items.contains(head).then(String::new);
        }
        Some(String::new())
    };

    let mut edges: BTreeMap<String, BTreeMap<String, String>> = BTreeMap::new();
    for m in modules.iter().filter(|m| !m.path.is_empty()) {
        let here = &m.path[0];
        for (leaf, line, is_macro) in crate_paths(&m.tokens) {
            let at = format!("{}:{line}", m.file);
            let Some(path) = absolute(&leaf.segs, &m.path) else {
                errors.push(format!(
                    "{at}: {} climbs past the crate root",
                    leaf.segs.join("::")
                ));
                continue;
            };
            if is_macro && path.len() == 1 {
                continue; // a #[macro_export] macro lives at the root
            }
            if path.is_empty() && leaf.glob {
                errors.push(format!(
                    "{at}: a glob import of the crate root hides which modules it uses; name them"
                ));
                continue;
            }
            match node(&path) {
                None => errors.push(format!("{at}: cannot resolve crate::{}", path.join("::"))),
                Some(target) if !target.is_empty() && target != *here => {
                    edges
                        .entry(here.clone())
                        .or_default()
                        .entry(target)
                        .or_insert(at);
                }
                Some(_) => {}
            }
        }
    }
    ModuleGraph {
        modules: tops,
        edges,
        errors,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn parse(tree: &[(&str, &str)]) -> ModuleGraph {
        let files: BTreeMap<PathBuf, String> = tree
            .iter()
            .map(|(p, s)| (PathBuf::from(p), s.to_string()))
            .collect();
        graph(Path::new("src/lib.rs"), &|p: &Path| files.get(p).cloned())
    }

    fn edges(g: &ModuleGraph) -> Vec<(String, String, String)> {
        g.edges
            .iter()
            .flat_map(|(a, to)| {
                to.iter()
                    .map(move |(b, at)| (a.clone(), b.clone(), at.clone()))
            })
            .collect()
    }

    fn edge(a: &str, b: &str, at: &str) -> (String, String, String) {
        (a.into(), b.into(), at.into())
    }

    #[test]
    fn crate_paths_groups_and_root_reexports_are_edges() {
        let g = parse(&[
            ("src/lib.rs", "mod a;\nmod b;\nmod c;\npub use c::Thing;\n"),
            (
                "src/a.rs",
                "use crate::{b::{self, Bee}, Thing};\n// crate::nothing in a comment\nconst S: &str = \"crate::nope\";\n/* crate::block */\n",
            ),
            ("src/b.rs", "pub struct Bee;\n"),
            ("src/c.rs", "pub struct Thing;\n"),
        ]);
        assert_eq!(g.errors, Vec::<String>::new());
        assert_eq!(
            edges(&g),
            vec![edge("a", "b", "src/a.rs:1"), edge("a", "c", "src/a.rs:1")]
        );
    }

    #[test]
    fn super_resolves_against_the_module_it_is_written_in() {
        let g = parse(&[
            ("src/lib.rs", "mod a;\nmod b;\n"),
            ("src/a.rs", "mod inner;\npub struct Ay;\n"),
            (
                "src/a/inner.rs",
                "use super::Ay;\nuse super::super::b::Bee;\n",
            ),
            (
                "src/b/mod.rs",
                "mod deep;\npub struct Bee;\nmod local { use super::super::a::Ay; }\n",
            ),
            (
                "src/b/deep.rs",
                "pub fn f() -> super::super::a::Ay { todo!() }\n",
            ),
        ]);
        assert_eq!(g.errors, Vec::<String>::new());
        assert_eq!(
            edges(&g),
            vec![
                edge("a", "b", "src/a/inner.rs:2"),
                edge("b", "a", "src/b/deep.rs:1")
            ]
        );
    }

    #[test]
    fn glob_reexports_and_path_attributes_resolve_to_their_module() {
        let g = parse(&[
            (
                "src/lib.rs",
                "mod a;\n#[path = \"other/bee.rs\"]\npub(crate) mod b;\npub use b::*;\n",
            ),
            ("src/a.rs", "fn f() -> crate::Bee { crate::Bee }\n"),
            ("src/other/bee.rs", "pub struct Bee;\n"),
        ]);
        assert_eq!(g.errors, Vec::<String>::new());
        assert_eq!(edges(&g), vec![edge("a", "b", "src/a.rs:1")]);
    }

    #[test]
    fn a_private_import_is_not_what_a_glob_reexports() {
        // `request` imports `Message` privately; only `types` hands it to the
        // root's globs, so `crate::Message` names `types` whichever glob is first.
        let g = parse(&[
            (
                "src/lib.rs",
                "mod a;\nmod request;\nmod types;\npub use request::*;\npub use types::*;\n",
            ),
            ("src/a.rs", "use crate::Message;\n"),
            (
                "src/request.rs",
                "use crate::Message;\npub struct Request(pub Message);\n",
            ),
            ("src/types.rs", "pub struct Message;\n"),
        ]);
        assert_eq!(g.errors, Vec::<String>::new());
        assert_eq!(
            edges(&g),
            vec![
                edge("a", "types", "src/a.rs:1"),
                edge("request", "types", "src/request.rs:1")
            ]
        );
    }

    #[test]
    fn test_only_code_is_not_an_edge() {
        let g = parse(&[
            ("src/lib.rs", "mod a;\nmod b;\nmod c;\n#[cfg(test)]\nmod tests;\n"),
            ("src/a.rs", "pub fn f() {}\n"),
            (
                "src/b.rs",
                "#[cfg(test)]\nuse crate::a::f;\n\
                 #[cfg(test)]\nmod tests {\n    use crate::a;\n    fn g() { let _ = '{'; }\n}\n\
                 #[test]\nfn t() { crate::a::f(); }\n\
                 #[tokio::test]\nasync fn u() { crate::a::f(); }\n\
                 pub struct S {\n    #[cfg(test)]\n    pub probe: crate::a::P,\n    pub kept: u8,\n}\n\
                 pub fn kept<'a>(x: &'a str) -> &'a str { x }\n",
            ),
            ("src/c.rs", "//! Test support.\n#![cfg(test)]\nuse crate::a::f;\n"),
        ]);
        assert_eq!(g.errors, Vec::<String>::new());
        assert_eq!(edges(&g), vec![]);
        assert_eq!(
            g.modules.iter().collect::<Vec<_>>(),
            ["a", "b"],
            "a test-only file is no module"
        );
    }

    #[test]
    fn an_unresolvable_crate_path_is_reported_not_dropped() {
        let g = parse(&[
            ("src/lib.rs", "mod a;\n"),
            ("src/a.rs", "fn f() { crate::ghost::g(); }\n"),
        ]);
        assert!(
            g.errors
                .iter()
                .any(|e| e.contains("cannot resolve crate::ghost")),
            "{:?}",
            g.errors
        );
        let g = parse(&[("src/lib.rs", "mod a;\nmod gone;\n"), ("src/a.rs", "")]);
        assert!(
            g.errors
                .iter()
                .any(|e| e.contains("src/gone.rs: module file not found")),
            "{:?}",
            g.errors
        );
    }

    #[test]
    fn visibility_macros_and_external_reexports_are_not_edges() {
        let g = parse(&[
            ("src/lib.rs", "mod a;\nmod b;\npub use serde::Serialize;\nmacro_rules! m { () => {} }\n"),
            (
                "src/a.rs",
                "pub(in crate::a) fn f() {}\nfn g() { crate::m!(); $crate::b::x(); }\nfn h(_: crate::Serialize) {}\nconst R: &str = r#\"crate::b\"#;\n",
            ),
            ("src/b.rs", ""),
        ]);
        assert_eq!(g.errors, Vec::<String>::new());
        assert_eq!(edges(&g), vec![]);
    }
}
