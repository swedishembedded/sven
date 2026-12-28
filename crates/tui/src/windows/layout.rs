// Copyright (c) 2026 Martin Schröder <info@swedishembedded.com>
//
// SPDX-License-Identifier: Apache-2.0
//
// Swedish Embedded AB implements terminal interfaces whose every view works
// in any pane, for its clients. If your team needs expertise in extensible
// terminal user interfaces then you can procure our services by sending an
// email to info@swedishembedded.com.
//! Layouts as data (SL-SPEC-012 section 13.1): the built-in layouts, the
//! check of a layout against the registered views (LAY-3), and the list a
//! person chooses from, the configured ones replacing built-ins of the same
//! name. Applying one to a tab is the tab's (`Tab::apply`).

use sven_frontend::Layout;

use super::registry::ViewRegistry;

fn view(name: &str, share: u16) -> Layout {
    Layout::View {
        view: name.into(),
        share,
    }
}

/// The built-in layouts, in the order `C-w Space` goes through them (LAY-4).
pub(crate) fn builtins() -> Vec<(String, Layout)> {
    vec![
        ("chat".into(), view("chat", 1)),
        (
            "work".into(),
            Layout::Row {
                row: vec![view("chat", 3), view("work", 2)],
                share: 1,
            },
        ),
        (
            "review".into(),
            Layout::Row {
                row: vec![
                    view("chat", 2),
                    Layout::Col {
                        col: vec![view("changes", 3), view("work", 1)],
                        share: 1,
                    },
                ],
                share: 1,
            },
        ),
        (
            "oversee".into(),
            Layout::Row {
                row: vec![
                    view("chat", 3),
                    Layout::Col {
                        col: vec![view("work", 2), view("attention", 1)],
                        share: 1,
                    },
                ],
                share: 1,
            },
        ),
    ]
}

/// Why `layout`, named `name`, cannot be used: an unknown view, an empty
/// split or a share of zero, naming the layout and the node (LAY-3).
pub(crate) fn check(name: &str, layout: &Layout, views: &ViewRegistry) -> Result<(), String> {
    fn walk(name: &str, at: &str, node: &Layout, views: &ViewRegistry) -> Result<(), String> {
        if node.share() == 0 {
            return Err(format!("layout {name}: {at} has a share of 0"));
        }
        match node {
            Layout::View { view, .. } if views.get(view).is_none() => {
                Err(format!("layout {name}: {at} names no view `{view}`"))
            }
            Layout::View { .. } => Ok(()),
            Layout::Row { row: children, .. } | Layout::Col { col: children, .. } => {
                if children.is_empty() {
                    return Err(format!("layout {name}: {at} is an empty split"));
                }
                children
                    .iter()
                    .enumerate()
                    .try_for_each(|(i, c)| walk(name, &format!("{at}.{}", i + 1), c, views))
            }
        }
    }
    walk(name, "the root", layout, views)
}

/// Every layout a person can choose, built-in then configured, a
/// configured one replacing a built-in of its name; and the messages for
/// the configured layouts that were refused (LAY-3, LAY-6).
pub(crate) fn choices(
    configured: &std::collections::BTreeMap<String, Layout>,
    views: &ViewRegistry,
) -> (Vec<(String, Layout)>, Vec<String>) {
    let mut refused = Vec::new();
    let mut good = |name: &str, layout: &Layout| match check(name, layout, views) {
        Ok(()) => true,
        Err(message) => {
            refused.push(message);
            false
        }
    };
    let mut out: Vec<(String, Layout)> = Vec::new();
    for (name, layout) in builtins() {
        match configured.get(&name) {
            Some(own) if good(&name, own) => out.push((name, own.clone())),
            _ => out.push((name, layout)),
        }
    }
    for (name, layout) in configured {
        if out.iter().any(|(n, _)| n == name) {
            continue;
        }
        if good(name, layout) {
            out.push((name.clone(), layout.clone()));
        }
    }
    (out, refused)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// VER-W6: every built-in layout reads and writes to the same text, and
    /// passes the check.
    #[test]
    fn every_built_in_layout_reads_and_writes_to_the_same_text() {
        let views = crate::views::registry();
        for (name, layout) in builtins() {
            let text = serde_yaml::to_string(&layout).expect("written");
            let read: Layout = serde_yaml::from_str(&text).expect("read");
            assert_eq!(read, layout, "{name}:\n{text}");
            assert_eq!(serde_yaml::to_string(&read).unwrap(), text, "{name}");
            check(&name, &layout, &views).expect("a built-in passes");
        }
        let review: Layout = serde_yaml::from_str(
            "row:\n  - { view: chat, share: 2 }\n  - col:\n      - { view: changes, share: 3 }\n      - { view: work }\n",
        )
        .expect("the form of LAY-1");
        assert_eq!(review, builtins()[2].1);
    }

    /// LAY-3, VER-W6: an unknown view, an empty split and a share of zero
    /// are each refused, naming the layout and the node; the others stay
    /// choices, and a good layout of a built-in's name replaces it.
    #[test]
    fn a_faulty_layout_is_refused_by_name_and_node() {
        let views = crate::views::registry();
        let read = |text: &str| -> Layout { serde_yaml::from_str(text).expect("yaml") };
        let configured = [
            ("ghost", read("row: [{ view: chat }, { view: ghost }]")),
            ("hollow", read("col: []")),
            (
                "flat",
                read("row: [{ view: chat, share: 0 }, { view: work }]"),
            ),
            ("work", read("col: [{ view: work }, { view: chat }]")),
            ("mine", read("view: changes")),
        ]
        .into_iter()
        .map(|(n, l)| (n.to_string(), l))
        .collect();
        let (layouts, refused) = choices(&configured, &views);
        assert_eq!(
            refused,
            [
                "layout flat: the root.1 has a share of 0",
                "layout ghost: the root.2 names no view `ghost`",
                "layout hollow: the root is an empty split",
            ]
        );
        let names: Vec<&str> = layouts.iter().map(|(n, _)| n.as_str()).collect();
        assert_eq!(names, ["chat", "work", "review", "oversee", "mine"]);
        assert_eq!(layouts[1].1, configured["work"], "the person's work layout");
    }
}
