// SPDX-License-Identifier: Apache-2.0
// Copyright (c) 2026 Martin Schröder <info@swedishembedded.com>
//
// Swedish Embedded AB implements architecture gates that keep large Rust
// workspaces layered as they grow. If your team needs expertise in
// dependency architecture or build-time design rules, you can procure our
// services by sending an email to info@swedishembedded.com.

//! The module-level half of `xtask arch`: inside a crate, its top-level
//! modules form no cycle except one an `[[allow.module_cycle]]` lists by
//! exactly its modules, and where `[module_tiers.<crate>]` is set every
//! module has a tier and uses only modules of its own tier or below.

use std::collections::{BTreeMap, BTreeSet, VecDeque};
use std::path::Path;

use serde::{Deserialize, Serialize};

use crate::metadata::Package;
use crate::module_graph::{self, ModuleGraph};

/// `[[allow.module_cycle]]`: a reviewed cycle between a crate's modules.
#[derive(Deserialize, Serialize, Clone)]
pub struct ModuleCycle {
    #[serde(rename = "crate")]
    pub crate_: String,
    pub modules: Vec<String>,
    #[serde(default)]
    pub why: String,
}

/// `[module_tiers.<crate>]`: the crate's module layers, low -> high.
#[derive(Deserialize, Serialize, Clone)]
pub struct ModuleTiers {
    pub order: Vec<String>,
    #[serde(default)]
    pub modules: BTreeMap<String, String>,
}

/// The module graph of each package's library, or of each binary when it has
/// none, keyed by the package (`package/binary` when it has several).
pub fn workspace_graphs(
    workspace_root: &Path,
    packages: &[Package],
) -> BTreeMap<String, ModuleGraph> {
    let read = |p: &Path| std::fs::read_to_string(workspace_root.join(p)).ok();
    let mut graphs = BTreeMap::new();
    for p in packages {
        let libs: Vec<_> = p.targets.iter().filter(|t| t.is_lib).collect();
        let roots = if libs.is_empty() {
            p.targets.iter().filter(|t| t.is_bin).collect()
        } else {
            libs
        };
        let mut found: Vec<(String, ModuleGraph)> = roots
            .into_iter()
            .map(|t| {
                let rel = t
                    .src_path
                    .strip_prefix(workspace_root)
                    .unwrap_or(&t.src_path);
                (t.name.clone(), module_graph::graph(rel, &read))
            })
            .filter(|(_, g)| !g.modules.is_empty() || !g.errors.is_empty())
            .collect();
        if found.len() == 1 {
            graphs.insert(p.name.clone(), found.remove(0).1);
        } else {
            graphs.extend(
                found
                    .into_iter()
                    .map(|(name, g)| (format!("{}/{name}", p.name), g)),
            );
        }
    }
    graphs
}

/// The graph as text: each module, its cycle if any, and the edges it uses.
pub fn describe(g: &ModuleGraph) -> String {
    let mut out = String::new();
    for c in components(&g.edges) {
        out.push_str(&format!(
            "cycle {}: {}\n",
            names(&c),
            cycle_path(&g.edges, &c)
        ));
    }
    for module in &g.modules {
        out.push_str(&format!("{module}\n"));
        for (to, at) in g.edges.get(module).into_iter().flatten() {
            out.push_str(&format!("  -> {to} ({at})\n"));
        }
    }
    for e in &g.errors {
        out.push_str(&format!("error: {e}\n"));
    }
    out
}

fn names(modules: &BTreeSet<String>) -> String {
    format!(
        "[{}]",
        modules.iter().cloned().collect::<Vec<_>>().join(", ")
    )
}

/// Strongly connected components of more than one module (Tarjan, iterative).
pub fn components(edges: &BTreeMap<String, BTreeMap<String, String>>) -> Vec<BTreeSet<String>> {
    let nodes: BTreeSet<&str> = edges
        .iter()
        .flat_map(|(a, to)| std::iter::once(a.as_str()).chain(to.keys().map(String::as_str)))
        .collect();
    let successors = |n: &str| -> Vec<&str> {
        edges
            .get(n)
            .map(|to| to.keys().map(String::as_str).collect())
            .unwrap_or_default()
    };
    let mut index: BTreeMap<&str, usize> = BTreeMap::new();
    let mut low: BTreeMap<&str, usize> = BTreeMap::new();
    let mut stack: Vec<&str> = Vec::new();
    let mut on_stack: BTreeSet<&str> = BTreeSet::new();
    let mut found = Vec::new();
    for &start in &nodes {
        if index.contains_key(start) {
            continue;
        }
        let mut work: Vec<(&str, Vec<&str>, usize)> = Vec::new();
        index.insert(start, index.len());
        low.insert(start, index[start]);
        stack.push(start);
        on_stack.insert(start);
        work.push((start, successors(start), 0));
        while let Some((node, next, at)) = work.last_mut() {
            let node = *node;
            if let Some(&n) = next.get(*at) {
                *at += 1;
                if !index.contains_key(n) {
                    index.insert(n, index.len());
                    low.insert(n, index[n]);
                    stack.push(n);
                    on_stack.insert(n);
                    work.push((n, successors(n), 0));
                } else if on_stack.contains(n) {
                    low.insert(node, low[node].min(index[n]));
                }
                continue;
            }
            work.pop();
            if let Some((parent, _, _)) = work.last() {
                low.insert(parent, low[parent].min(low[node]));
            }
            if low[node] == index[node] {
                let mut component = BTreeSet::new();
                while let Some(top) = stack.pop() {
                    on_stack.remove(top);
                    component.insert(top.to_string());
                    if top == node {
                        break;
                    }
                }
                if component.len() > 1 {
                    found.push(component);
                }
            }
        }
    }
    found
}

/// One shortest cycle through the component's first module, with evidence.
fn cycle_path(
    edges: &BTreeMap<String, BTreeMap<String, String>>,
    component: &BTreeSet<String>,
) -> String {
    let Some(start) = component.first() else {
        return String::new();
    };
    let mut previous: BTreeMap<&str, Option<&str>> = BTreeMap::from([(start.as_str(), None)]);
    let mut queue = VecDeque::from([start.as_str()]);
    while let Some(node) = queue.pop_front() {
        for next in edges.get(node).into_iter().flat_map(|to| to.keys()) {
            if next == start {
                let mut hops = vec![(node, next.as_str())];
                while let Some(Some(prev)) = previous.get(hops[0].0) {
                    hops.insert(0, (prev, hops[0].0));
                }
                let mut out = start.clone();
                for (a, b) in hops {
                    out.push_str(&format!(" -> {b} ({})", edges[a][b]));
                }
                return out;
            }
            if component.contains(next) && !previous.contains_key(next.as_str()) {
                previous.insert(next, Some(node));
                queue.push_back(next);
            }
        }
    }
    start.clone()
}

/// Parse errors, unlisted or grown cycles, and stale, shrunk or split entries.
pub fn check_module_cycles(
    graphs: &BTreeMap<String, ModuleGraph>,
    entries: &[ModuleCycle],
    members: &BTreeSet<String>,
) -> Vec<String> {
    let mut failures = Vec::new();
    for (krate, g) in graphs {
        failures.extend(g.errors.iter().map(|e| {
            format!("error[ARCH-012]: unreadable module path\n  {krate}: {e}\n  = help: name the module the path goes through, or fix the reader in xtask/src/module_graph.rs")
        }));
        let listed: Vec<&ModuleCycle> = entries.iter().filter(|e| e.crate_ == *krate).collect();
        for component in components(&g.edges) {
            let matches: Vec<BTreeSet<String>> = listed
                .iter()
                .map(|e| e.modules.iter().cloned().collect::<BTreeSet<_>>())
                .filter(|m| !m.is_disjoint(&component))
                .collect();
            let path = cycle_path(&g.edges, &component);
            if matches.is_empty() {
                failures.push(format!(
                    "error[ARCH-013]: module cycle\n  {krate}: module cycle {}: {path}\n  = help: move what one side needs to the module that owns it, or list the cycle in [[allow.module_cycle]] with a why",
                    names(&component)
                ));
            } else if matches.len() > 1 || !component.is_subset(&matches[0]) {
                let listed = matches.iter().map(names).collect::<Vec<_>>().join(" + ");
                failures.push(format!(
                    "error[ARCH-013]: module cycle grew\n  {krate}: module cycle {} grew past its listed {listed}: {path}\n  = help: cut the new edge; a listed cycle may only shrink",
                    names(&component)
                ));
            }
        }
    }
    for e in entries {
        let modules: BTreeSet<String> = e.modules.iter().cloned().collect();
        let label = format!("module_cycle {} {}", e.crate_, names(&modules));
        let mut fail = |what: String| {
            failures.push(format!(
                "error[ARCH-014]: [[allow.module_cycle]] entry\n  {label}: {what}"
            ));
        };
        if e.why.trim().is_empty() {
            fail("an exception needs a why".into());
        }
        if !members.contains(e.crate_.split('/').next().unwrap_or_default()) {
            fail(format!("{} is not a workspace package", e.crate_));
            continue;
        }
        let inside: Vec<BTreeSet<String>> = graphs
            .get(&e.crate_)
            .map(|g| components(&g.edges))
            .unwrap_or_default()
            .into_iter()
            .filter(|c| !c.is_disjoint(&modules))
            .collect();
        match inside.as_slice() {
            [] => fail("the cycle no longer exists; delete the entry".into()),
            [one] if one.is_subset(&modules) && *one != modules => fail(format!(
                "the cycle shrank to {}; tighten the entry",
                names(one)
            )),
            [_] => {}
            many => fail(format!(
                "the cycle split into {}; list each",
                many.iter().map(names).collect::<Vec<_>>().join(" and ")
            )),
        }
    }
    failures
}

/// Every module of a tiered crate has a known tier and uses no higher one.
pub fn check_module_tiers(
    graphs: &BTreeMap<String, ModuleGraph>,
    tiers: &BTreeMap<String, ModuleTiers>,
) -> Vec<String> {
    let mut failures = Vec::new();
    let mut fail = |what: String| failures.push(format!("error[ARCH-015]: module tier\n  {what}"));
    for (krate, rule) in tiers {
        let Some(g) = graphs.get(krate) else {
            fail(format!(
                "module_tiers.{krate}: not a workspace crate with modules"
            ));
            continue;
        };
        let rank: BTreeMap<&str, usize> = rule
            .order
            .iter()
            .enumerate()
            .map(|(i, t)| (t.as_str(), i))
            .collect();
        let table = format!("[module_tiers.{krate}.modules]");
        for module in &g.modules {
            if !rule.modules.contains_key(module) {
                fail(format!("{krate}: module {module} is not listed in {table}"));
            }
        }
        for (module, tier) in &rule.modules {
            if !g.modules.contains(module) {
                fail(format!(
                    "{krate}: module {module} is listed in {table} but does not exist"
                ));
            }
            if !rank.contains_key(tier.as_str()) {
                fail(format!(
                    "{krate}: module {module} has unknown tier '{tier}'"
                ));
            }
        }
        for (a, targets) in &g.edges {
            for (b, at) in targets {
                let (Some(ta), Some(tb)) = (rule.modules.get(a), rule.modules.get(b)) else {
                    continue;
                };
                if let (Some(ra), Some(rb)) = (rank.get(ta.as_str()), rank.get(tb.as_str())) {
                    if rb > ra {
                        fail(format!("{krate}: {a} -> {b} ({at}): module {a} ({ta}) uses a higher tier ({tb})"));
                    }
                }
            }
        }
    }
    failures
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A crate's module graph from adjacency, each edge evidenced at `src/<from>.rs:1`.
    fn graph(edges: &[(&str, &[&str])], extra: &[&str]) -> ModuleGraph {
        let mut g = ModuleGraph::default();
        for (a, bs) in edges {
            g.modules.insert(a.to_string());
            for b in *bs {
                g.modules.insert(b.to_string());
                g.edges
                    .entry(a.to_string())
                    .or_default()
                    .insert(b.to_string(), format!("src/{a}.rs:1"));
            }
        }
        g.modules.extend(extra.iter().map(|m| m.to_string()));
        g
    }

    fn cycle(modules: &[&str], why: &str) -> ModuleCycle {
        ModuleCycle {
            crate_: "eval".into(),
            modules: modules.iter().map(|m| m.to_string()).collect(),
            why: why.into(),
        }
    }

    fn cycles(entries: &[ModuleCycle], g: ModuleGraph) -> String {
        let graphs = BTreeMap::from([("eval".to_string(), g)]);
        check_module_cycles(&graphs, entries, &BTreeSet::from(["eval".to_string()])).join("\n")
    }

    fn tiers(order: &[&str], modules: &[(&str, &str)], g: ModuleGraph) -> String {
        let rule = ModuleTiers {
            order: order.iter().map(|t| t.to_string()).collect(),
            modules: modules
                .iter()
                .map(|(m, t)| (m.to_string(), t.to_string()))
                .collect(),
        };
        let graphs = BTreeMap::from([("eval".to_string(), g)]);
        check_module_tiers(&graphs, &BTreeMap::from([("eval".to_string(), rule)])).join("\n")
    }

    #[test]
    fn a_module_cycle_fails_unless_listed() {
        let cyclic = || graph(&[("a", &["b"]), ("b", &["a"]), ("c", &["a"])], &[]);
        let out = cycles(&[], cyclic());
        assert!(out.contains("eval: module cycle [a, b]"), "{out}");
        assert!(
            out.contains("a -> b (src/a.rs:1) -> a (src/b.rs:1)"),
            "{out}"
        );
        assert_eq!(cycles(&[cycle(&["a", "b"], "x")], cyclic()), "");
    }

    #[test]
    fn a_listed_cycle_needs_a_why() {
        let out = cycles(
            &[cycle(&["a", "b"], " ")],
            graph(&[("a", &["b"]), ("b", &["a"])], &[]),
        );
        assert!(out.contains("needs a why"), "{out}");
    }

    #[test]
    fn a_stale_shrunk_or_split_cycle_listing_fails() {
        let listed = [cycle(&["a", "b", "c"], "x")];
        let out = cycles(&listed, graph(&[("a", &["b"]), ("b", &["c"])], &[]));
        assert!(out.contains("no longer exists; delete the entry"), "{out}");
        let out = cycles(
            &listed,
            graph(&[("a", &["b"]), ("b", &["a"]), ("c", &["a"])], &[]),
        );
        assert!(out.contains("shrank to [a, b]; tighten the entry"), "{out}");
        let listed = [cycle(&["a", "b", "c", "d"], "x")];
        let out = cycles(
            &listed,
            graph(
                &[("a", &["b"]), ("b", &["a"]), ("c", &["d"]), ("d", &["c"])],
                &[],
            ),
        );
        assert!(
            out.contains("split into [a, b] and [c, d]; list each"),
            "{out}"
        );
    }

    #[test]
    fn a_cycle_that_grows_past_its_listing_fails() {
        let out = cycles(
            &[cycle(&["a", "b"], "x")],
            graph(&[("a", &["b"]), ("b", &["c"]), ("c", &["a"])], &[]),
        );
        assert!(
            out.contains("eval: module cycle [a, b, c] grew past its listed [a, b]"),
            "{out}"
        );
    }

    #[test]
    fn module_tiers_point_down() {
        let layers = [("a", "base"), ("b", "base"), ("c", "top")];
        assert_eq!(
            tiers(
                &["base", "top"],
                &layers,
                graph(&[("c", &["a"]), ("a", &["b"])], &[])
            ),
            ""
        );
        let out = tiers(&["base", "top"], &layers, graph(&[("a", &["c"])], &["b"]));
        assert!(
            out.contains("eval: a -> c (src/a.rs:1): module a (base) uses a higher tier (top)"),
            "{out}"
        );
    }

    #[test]
    fn every_module_of_a_tiered_crate_is_listed() {
        let out = tiers(
            &["base"],
            &[("a", "base"), ("gone", "base"), ("b", "attic")],
            graph(&[], &["a", "b", "new"]),
        );
        assert!(
            out.contains("eval: module new is not listed in [module_tiers.eval.modules]"),
            "{out}"
        );
        assert!(
            out.contains(
                "eval: module gone is listed in [module_tiers.eval.modules] but does not exist"
            ),
            "{out}"
        );
        assert!(
            out.contains("eval: module b has unknown tier 'attic'"),
            "{out}"
        );
    }

    #[test]
    fn parse_errors_fail_the_gate() {
        let mut g = graph(&[("a", &[])], &[]);
        g.errors
            .push("src/a.rs:3: cannot resolve crate::ghost".into());
        assert!(cycles(&[], g).contains("eval: src/a.rs:3: cannot resolve crate::ghost"));
    }
}
