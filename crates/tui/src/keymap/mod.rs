// Copyright (c) 2026 Martin Schröder <info@swedishembedded.com>
//
// SPDX-License-Identifier: Apache-2.0
//
// Swedish Embedded AB implements keyboard-driven tools that engineers can
// audit and trust for its clients. If your team needs expertise in terminal
// interfaces then you can procure our services by sending an email to
// info@swedishembedded.com.
//! The one declarative key map of the terminal (SL-SPEC-004 KEY-1 to KEY-7).
//!
//! Every binding is a row of [`table::ROWS`]: a scope, a key sequence, an
//! action and the profiles it belongs to. [`Keymap`] is the rows of one
//! profile, with a person's overrides, checked for conflicts. It resolves key
//! presses in the scopes the focus puts in force, keeping a prefix of a
//! longer sequence pending (`C-w k`, `g g`). The help overlay and the key
//! reference are rendered from the same rows, so the map is the one place to
//! audit.

mod chord;
mod names;
mod table;

use std::collections::BTreeMap;

pub use chord::{parse_keys, show, Chord};
use crossterm::event::{KeyCode, KeyModifiers};
pub use names::{action_from_name, action_name};

use crate::keys::Action;

/// Which bindings a person uses.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Profile {
    /// Normal mode in the panes, insert mode in the input box (the default).
    Vim,
    /// The common desktop keys.
    Cua,
}

impl Profile {
    /// The profile named `name` (`vim`, `cua`).
    ///
    /// # Errors
    ///
    /// Any other name.
    pub fn named(name: &str) -> Result<Self, String> {
        match name {
            "vim" => Ok(Self::Vim),
            "cua" => Ok(Self::Cua),
            other => Err(format!(
                "tui.keys.profile: `{other}` is not a profile (vim, cua)"
            )),
        }
    }
}

/// The profiles a row belongs to.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Only {
    Both,
    Vim,
    Cua,
}

impl Only {
    fn holds(self, profile: Profile) -> bool {
        match self {
            Self::Both => true,
            Self::Vim => profile == Profile::Vim,
            Self::Cua => profile == Profile::Cua,
        }
    }
}

/// Where a binding applies.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum Scope {
    Global,
    Input,
    Completion,
    Chat,
    Queue,
    Search,
    Edit,
    Picker,
    /// The full-screen viewer and the inspector.
    Pager,
    /// A question: choosing among its options.
    Question,
    /// A question: writing an answer of one's own.
    QuestionText,
    /// A confirmation.
    Confirm,
    /// The command palette.
    Palette,
    /// The changes view.
    Changes,
    /// The work view.
    Work,
    /// The attention view.
    Attention,
    /// The library's bottom line while the person writes in it.
    PickerText,
    /// The resize mode of a pane (SL-SPEC-012 WIN-9a), in force alone.
    Resize,
    /// An open menu (SL-SPEC-012 section 14.5), in force alone.
    Menu,
    /// A box of a long tool result in the chat (SL-SPEC-012 TBX-3).
    Result,
    /// A selection made by keys (SL-SPEC-012 VIS-1), in force before the
    /// scope of the view it is in.
    Select,
    /// The file dialog (SL-SPEC-012 FDL-2), in force alone.
    Files,
}

impl Scope {
    pub const ALL: [Scope; 22] = [
        Scope::Global,
        Scope::Input,
        Scope::Completion,
        Scope::Chat,
        Scope::Queue,
        Scope::Search,
        Scope::Edit,
        Scope::Picker,
        Scope::Pager,
        Scope::Question,
        Scope::QuestionText,
        Scope::Confirm,
        Scope::Palette,
        Scope::Changes,
        Scope::Work,
        Scope::Attention,
        Scope::PickerText,
        Scope::Resize,
        Scope::Menu,
        Scope::Result,
        Scope::Select,
        Scope::Files,
    ];

    /// The scope as configuration and the reference name it.
    #[must_use]
    pub fn name(self) -> &'static str {
        match self {
            Self::Global => "global",
            Self::Input => "input",
            Self::Completion => "completion",
            Self::Chat => "chat",
            Self::Queue => "queue",
            Self::Search => "search",
            Self::Edit => "edit",
            Self::Picker => "picker",
            Self::Pager => "pager",
            Self::Question => "question",
            Self::QuestionText => "question_text",
            Self::Confirm => "confirm",
            Self::Palette => "palette",
            Self::Changes => "changes",
            Self::Work => "work",
            Self::Attention => "attention",
            Self::PickerText => "picker_text",
            Self::Resize => "resize",
            Self::Menu => "menu",
            Self::Result => "result",
            Self::Select => "select",
            Self::Files => "files",
        }
    }

    /// This scope in force alone, as a float's or a full-screen view's is.
    #[must_use]
    pub fn alone(self) -> &'static [Scope] {
        static EVERY: [Scope; 22] = Scope::ALL;
        let at = EVERY
            .iter()
            .position(|s| *s == self)
            .expect("every scope is in ALL");
        &EVERY[at..=at]
    }

    fn named(name: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|s| s.name() == name)
    }
}

/// One binding as the table writes it.
#[derive(Debug, Clone)]
pub struct Row {
    pub scope: Scope,
    pub keys: &'static str,
    pub action: Action,
    pub only: Only,
    pub help: &'static str,
}

/// The scopes of the views that sit in panes, each in force with the global
/// scope (SL-SPEC-012 KEYW-3). A registered view's scopes are among these or
/// the chat's (a test of the registry holds it).
pub const PANE_SCOPES: &[Scope] = &[
    Scope::Work,
    Scope::Attention,
    Scope::Changes,
    Scope::Picker,
    Scope::PickerText,
    Scope::Pager,
    Scope::Search,
];

/// What the key press lands on.
#[derive(Debug, Clone, Copy)]
pub struct KeyContext {
    /// The scope of the chat's part in focus: `Input`, `Chat` or `Queue`.
    pub pane: Scope,
    pub searching: bool,
    pub editing: bool,
    pub completing: bool,
    /// The scope of a float or a view that takes every key while it shows:
    /// a question, the palette, the work view, the library.
    pub overlay: Option<Scope>,
}

impl KeyContext {
    /// Every set of scopes the routing puts in force together, computed
    /// from [`KeyContext::scopes`] over every context a key can land in:
    /// what the conflict test checks (SL-SPEC-012 KEYW-5). A scope added
    /// to the key map is checked with no list to update.
    #[must_use]
    pub fn every() -> Vec<Vec<Scope>> {
        let mut found: Vec<Vec<Scope>> = Vec::new();
        let overlays = std::iter::once(None).chain(Scope::ALL.into_iter().map(Some));
        for overlay in overlays {
            for pane in Scope::ALL {
                for flags in 0..8u8 {
                    let context = KeyContext {
                        pane,
                        searching: flags & 1 != 0,
                        editing: flags & 2 != 0,
                        completing: flags & 4 != 0,
                        overlay,
                    };
                    let scopes = context.scopes().to_vec();
                    if !found.contains(&scopes) {
                        found.push(scopes);
                    }
                }
            }
        }
        // A pane's view takes a key in its scope and then the global one;
        // with a selection made by keys, the `select` scope first.
        for scope in PANE_SCOPES {
            for scopes in [
                vec![*scope, Scope::Global],
                vec![Scope::Select, *scope, Scope::Global],
            ] {
                if !found.contains(&scopes) {
                    found.push(scopes);
                }
            }
        }
        found
    }

    /// The scopes in force, highest priority first.
    #[must_use]
    pub fn scopes(&self) -> &'static [Scope] {
        if let Some(scope) = self.overlay {
            return scope.alone();
        }
        if self.editing {
            return &[Scope::Edit];
        }
        if self.searching {
            return &[Scope::Search, Scope::Global];
        }
        match self.pane {
            Scope::Input if self.completing => &[Scope::Completion, Scope::Input, Scope::Global],
            Scope::Input => &[Scope::Input, Scope::Global],
            Scope::Queue => &[Scope::Queue, Scope::Global],
            Scope::Result => &[Scope::Result, Scope::Global],
            _ => &[Scope::Chat, Scope::Global],
        }
    }
}

/// What a key press resolves to.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Resolved {
    Action(Action),
    /// The keys so far begin a longer sequence: wait for the next.
    Pending,
    /// Nothing is bound to them.
    Unbound,
}

#[derive(Debug, Clone)]
struct Binding {
    scope: Scope,
    keys: Vec<Chord>,
    action: Action,
    help: String,
}

/// The bindings of one profile, with a person's overrides.
#[derive(Debug, Clone)]
pub struct Keymap {
    bindings: Vec<Binding>,
}

/// Overrides of single bindings: scope name, then key sequence, then action
/// name (`none` removes the binding).
pub type Overrides = BTreeMap<String, BTreeMap<String, String>>;

impl Keymap {
    /// The bindings of `profile` with `overrides`, checked.
    ///
    /// # Errors
    ///
    /// An override names an unknown scope, key or action, or the result has
    /// a conflict ([`Self::conflicts`]); the message names both bindings.
    pub fn new(profile: Profile, overrides: &Overrides) -> Result<Self, String> {
        let mut bindings: Vec<Binding> = table::ROWS
            .iter()
            .filter(|row| row.only.holds(profile))
            .map(|row| Binding {
                scope: row.scope,
                keys: parse_keys(row.keys).unwrap_or_else(|e| panic!("the key table: {e}")),
                action: row.action.clone(),
                help: row.help.to_string(),
            })
            .collect();
        for (scope_name, keys) in overrides {
            let scope = Scope::named(scope_name)
                .ok_or_else(|| format!("tui.keys.bind: `{scope_name}` is not a scope"))?;
            for (written, name) in keys {
                let keys =
                    parse_keys(written).map_err(|e| format!("tui.keys.bind.{scope_name}: {e}"))?;
                bindings.retain(|b| !(b.scope == scope && b.keys == keys));
                if name == "none" {
                    continue;
                }
                let action = action_from_name(name).ok_or_else(|| {
                    format!("tui.keys.bind.{scope_name}.{written}: `{name}` is not an action")
                })?;
                bindings.push(Binding {
                    scope,
                    keys,
                    action,
                    help: "set in the configuration".into(),
                });
            }
        }
        let map = Self { bindings };
        match map.conflicts().first() {
            Some(conflict) => Err(format!("the key map: {conflict}")),
            None => Ok(map),
        }
    }

    /// The default bindings of `profile`.
    #[cfg(test)]
    #[must_use]
    pub fn of(profile: Profile) -> Self {
        Self::new(profile, &Overrides::new()).expect("the key table has no conflict")
    }

    /// What the person should know of their bindings without it being an
    /// error: a sequence that begins with a common multiplexer prefix, which
    /// the multiplexer may take before sven sees it (KEY-6).
    #[must_use]
    pub fn warnings(&self) -> Vec<String> {
        let prefixes: Vec<Chord> = MULTIPLEXER_PREFIXES
            .iter()
            .map(|p| parse_keys(p).unwrap()[0])
            .collect();
        self.bindings
            .iter()
            .filter(|b| prefixes.contains(&b.keys[0]))
            .map(|b| {
                format!(
                    "{} `{}` begins with a common multiplexer prefix; tmux or screen may take it first",
                    b.scope.name(),
                    show(&b.keys)
                )
            })
            .collect()
    }

    /// Resolves `next`, after the pending chords, in `scopes`.
    #[must_use]
    pub fn resolve(&self, scopes: &[Scope], pending: &[Chord], next: Chord) -> Resolved {
        let mut keys = pending.to_vec();
        keys.push(next);
        let mut longer = false;
        for scope in scopes {
            for b in self.bindings.iter().filter(|b| b.scope == *scope) {
                if b.keys == keys {
                    return Resolved::Action(b.action.clone());
                }
                longer |= b.keys.len() > keys.len() && b.keys.starts_with(&keys);
            }
        }
        if longer {
            Resolved::Pending
        } else {
            Resolved::Unbound
        }
    }

    /// The action a key press raises in `context`, keeping a prefix of a
    /// longer sequence in `pending`. A printable character no binding takes
    /// is typed into the input box, an edit box or the search bar; a pending
    /// sequence that does not continue is dropped, with nothing raised.
    pub fn press(
        &self,
        context: &KeyContext,
        pending: &mut Vec<Chord>,
        next: Chord,
    ) -> Option<Action> {
        self.press_in(context.scopes(), pending, next)
    }

    /// As [`Keymap::press`], in the scopes a view put in force, highest
    /// first (SL-SPEC-012 KEYW-3).
    pub fn press_in(
        &self,
        scopes: &[Scope],
        pending: &mut Vec<Chord>,
        next: Chord,
    ) -> Option<Action> {
        if scopes.is_empty() {
            return None;
        }
        match self.resolve(scopes, pending, next) {
            Resolved::Action(action) => {
                pending.clear();
                Some(action)
            }
            Resolved::Pending => {
                pending.push(next);
                None
            }
            Resolved::Unbound => {
                let dropped = !pending.is_empty();
                pending.clear();
                let c = next.printable().filter(|_| !dropped)?;
                match scopes[0] {
                    Scope::Input
                    | Scope::Completion
                    | Scope::Edit
                    | Scope::QuestionText
                    | Scope::Palette
                    | Scope::Menu
                    | Scope::Files
                    | Scope::PickerText => Some(Action::InputChar(c)),
                    Scope::Search => Some(Action::SearchInput(c)),
                    _ => None,
                }
            }
        }
    }

    /// Whether a key stays sven's while an embedded editor owns the
    /// conversation pane: the start of a sequence (`C-w`), the keys of the
    /// actions that work over the editor (help, the agent mode, the viewer,
    /// editing or truncating the conversation, sending the editor's buffer)
    /// when they are not characters the editor types. Everything else, paging
    /// and Esc included, is the editor's.
    #[must_use]
    pub fn reserved_from_editor(&self, next: Chord) -> bool {
        if self.resolve(&[Scope::Global], &[], next) == Resolved::Pending {
            return true;
        }
        next.printable().is_none()
            && matches!(
                self.resolve(&[Scope::Chat, Scope::Global], &[], next),
                Resolved::Action(
                    Action::Help
                        | Action::CycleMode
                        | Action::OpenPager
                        | Action::EditMessageAtCursor
                        | Action::DeleteChatSegment
                        | Action::SubmitBufferToAgent
                )
            )
    }

    /// The bindings that continue `pending` in `scopes`: what a which-key
    /// popup offers, as (the next keys, help).
    #[must_use]
    pub fn continuations(&self, scopes: &[Scope], pending: &[Chord]) -> Vec<(String, String)> {
        self.bindings
            .iter()
            .filter(|b| {
                scopes.contains(&b.scope)
                    && b.keys.len() > pending.len()
                    && b.keys.starts_with(pending)
            })
            .map(|b| (show(&b.keys[pending.len()..]), b.help.clone()))
            .collect()
    }

    /// The action the written key sequence raises in `scope`.
    #[must_use]
    pub fn action_for(&self, scope: Scope, written: &str) -> Option<Action> {
        let keys = parse_keys(written).ok()?;
        self.bindings
            .iter()
            .find(|b| b.scope == scope && b.keys == keys)
            .map(|b| b.action.clone())
    }

    /// The first key sequence that raises `action` in `scope`, as written.
    #[must_use]
    pub fn keys_for(&self, scope: Scope, action: &Action) -> Option<String> {
        self.bindings
            .iter()
            .find(|b| b.scope == scope && &b.action == action)
            .map(|b| show(&b.keys))
    }

    /// The bindings of `scope`, as (keys, help), in table order.
    #[must_use]
    pub fn in_scope(&self, scope: Scope) -> Vec<(String, String)> {
        self.bindings
            .iter()
            .filter(|b| b.scope == scope)
            .map(|b| (show(&b.keys), b.help.clone()))
            .collect()
    }

    /// Every conflict (SL-SPEC-004 KEY-6): two actions on one sequence, or a
    /// sequence that is a prefix of another, among the scopes in force
    /// together; a key a terminal takes for itself.
    #[must_use]
    pub fn conflicts(&self) -> Vec<String> {
        let mut found = Vec::new();
        for b in &self.bindings {
            if let Some(reason) = reserved(&b.keys) {
                found.push(format!(
                    "{} `{}` uses {reason}",
                    b.scope.name(),
                    show(&b.keys)
                ));
            }
        }
        for scopes in &KeyContext::every() {
            let live: Vec<&Binding> = self
                .bindings
                .iter()
                .filter(|b| scopes.contains(&b.scope))
                .collect();
            for (i, a) in live.iter().enumerate() {
                for b in &live[i + 1..] {
                    let same = a.keys == b.keys;
                    let prefix = a.keys.len() != b.keys.len()
                        && (a.keys.starts_with(&b.keys) || b.keys.starts_with(&a.keys));
                    // A scope of higher priority may rebind a key of a lower
                    // one (the completion menu takes Enter over the input box).
                    let shadow = same
                        && a.scope != b.scope
                        && (a.scope == Scope::Completion || b.scope == Scope::Completion);
                    // A selection made by keys takes its keys, and the
                    // sequences that begin with them, over the view's while
                    // it lasts (SL-SPEC-012 VIS-1).
                    let selecting = a.scope != b.scope
                        && (a.scope == Scope::Select || b.scope == Scope::Select);
                    if selecting {
                        continue;
                    }
                    if (same && !shadow && a.action != b.action) || prefix {
                        found.push(format!(
                            "{} `{}` ({}) and {} `{}` ({}) conflict",
                            a.scope.name(),
                            show(&a.keys),
                            action_name(&a.action).unwrap_or("?"),
                            b.scope.name(),
                            show(&b.keys),
                            action_name(&b.action).unwrap_or("?"),
                        ));
                    }
                }
            }
        }
        found.sort();
        found.dedup();
        found
    }
}

/// Why a sequence cannot be bound: terminals send `C-m`, `C-i`, `C-h` and
/// `C-[` as Enter, Tab, Backspace and Escape without the Kitty keyboard
/// protocol, and keep `C-z`, `C-s` and `C-q` for job control and flow
/// control.
fn reserved(keys: &[Chord]) -> Option<&'static str> {
    keys.iter().find_map(|k| {
        if !k.mods.contains(KeyModifiers::CONTROL) {
            return None;
        }
        match k.code {
            KeyCode::Char('m' | 'i' | 'h' | '[') => Some("a key terminals send as another"),
            KeyCode::Char('z' | 's' | 'q') => Some("a key terminals keep for job or flow control"),
            _ => None,
        }
    })
}

/// Sequences multiplexers commonly take as their prefix: warned about, not
/// refused.
pub const MULTIPLEXER_PREFIXES: &[&str] = &["C-b", "C-a"];

/// The key reference page (`docs/reference/keys.md`), rendered from the
/// table so it can never disagree with it (KEY-2).
#[must_use]
pub fn reference() -> String {
    let mut out = String::from(REFERENCE_HEAD);
    for scope in Scope::ALL {
        let rows: Vec<&Row> = table::ROWS.iter().filter(|r| r.scope == scope).collect();
        if rows.is_empty() {
            continue;
        }
        out.push_str(&format!(
            "\n## {}\n\n| Keys | vim | cua | Action | Does |\n|---|---|---|---|---|\n",
            scope.name()
        ));
        for row in rows {
            let (vim, cua) = match row.only {
                Only::Both => ("✓", "✓"),
                Only::Vim => ("✓", ""),
                Only::Cua => ("", "✓"),
            };
            let keys = row.keys.replace('|', "\\|");
            out.push_str(&format!(
                "| `{keys}` | {vim} | {cua} | `{}` | {} |\n",
                action_name(&row.action).unwrap_or("?"),
                row.help
            ));
        }
    }
    out
}

const REFERENCE_HEAD: &str = "<!--
SPDX-License-Identifier: Apache-2.0
Copyright (c) 2026 Martin Schröder <info@swedishembedded.com>

Generated from crates/tui/src/keymap/table.rs by `make generate/docs/keys`; edit the table, not this page.
-->

# Keys

Every key of the terminal interface, from its one key map. A profile
chooses the bindings: `vim` (the default: normal mode in the panes, insert
mode in the input box) or `cua` (the common desktop keys), set with
`tui.keys.profile`. `tui.keys.bind` overrides single bindings by scope and
key sequence, with an action's name or `none`:

```yaml
tui:
  keys:
    profile: vim
    bind:
      chat:
        \"x\": none
        \"C-e\": open_chat_item
```

sven refuses a configuration whose bindings conflict, and names both. A
sequence is chords separated by spaces (`C-w k`, `g g`); a chord is `C-`,
`A-` and `S-` modifiers and a character or a key in angle brackets
(`<Enter>`, `<F1>`). Keys a terminal takes for itself (`C-m`, `C-i`, `C-h`,
`C-[`, `C-z`, `C-s`, `C-q`) are never bound.
";

#[cfg(test)]
mod tests;
