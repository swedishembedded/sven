// Copyright (c) 2026 Martin Schröder <info@swedishembedded.com>
//
// SPDX-License-Identifier: Apache-2.0
//! SL-SPEC-004 KEY-1 to KEY-7: the key map, its profiles, overrides and
//! conflicts.

use super::*;

fn keys(written: &str) -> Vec<Chord> {
    parse_keys(written).unwrap()
}

fn press(map: &Keymap, scopes: &[Scope], written: &str) -> Resolved {
    let chords = keys(written);
    let (last, pending) = chords.split_last().unwrap();
    for i in 0..pending.len() {
        assert_eq!(
            map.resolve(scopes, &pending[..i], pending[i]),
            Resolved::Pending,
            "{written}"
        );
    }
    map.resolve(scopes, pending, *last)
}

const INPUT: &[Scope] = &[Scope::Input, Scope::Global];
const CHAT: &[Scope] = &[Scope::Chat, Scope::Global];

#[test]
fn neither_profile_has_a_conflict() {
    for profile in [Profile::Vim, Profile::Cua] {
        let map = Keymap::new(profile, &Overrides::new()).unwrap();
        assert_eq!(map.conflicts(), Vec::<String>::new(), "{profile:?}");
    }
}

#[test]
fn every_action_is_reachable_in_both_profiles() {
    // Insert and normal mode are the vim profile's own; the desktop profile
    // clears the input box with Esc instead.
    let own = [Action::LeaveInsert, Action::InputEscape];
    for action in names::ALL.iter().filter(|a| !own.contains(a)) {
        for profile in [Profile::Vim, Profile::Cua] {
            assert!(
                table::ROWS
                    .iter()
                    .any(|r| &r.action == action && r.only.holds(profile)),
                "{} has no key in the {profile:?} profile",
                action_name(action).unwrap()
            );
        }
    }
}

#[test]
fn an_override_on_a_multiplexer_prefix_is_warned_about_not_refused() {
    let map = Keymap::new(Profile::Vim, &overrides("chat", "C-b x", "help")).unwrap();
    let warned = map.warnings();
    assert_eq!(warned.len(), 1, "{warned:?}");
    assert!(warned[0].contains("C-b x"), "{warned:?}");
    assert!(Keymap::of(Profile::Vim).warnings().is_empty());
}

#[test]
fn no_default_binding_takes_a_multiplexer_prefix() {
    for row in table::ROWS {
        let first = row.keys.split(' ').next().unwrap();
        assert!(
            !MULTIPLEXER_PREFIXES.contains(&first),
            "{} `{}`",
            row.scope.name(),
            row.keys
        );
    }
}

#[test]
fn a_chord_prefix_waits_for_its_second_key() {
    let map = Keymap::of(Profile::Vim);
    assert_eq!(press(&map, CHAT, "C-w k"), Resolved::Action(Action::NavUp));
    assert_eq!(
        press(&map, CHAT, "g g"),
        Resolved::Action(Action::ScrollTop)
    );
    assert_eq!(press(&map, CHAT, "C-w y"), Resolved::Unbound);
    assert_eq!(
        press(&map, INPUT, "C-c"),
        Resolved::Action(Action::InterruptAgent)
    );
}

#[test]
fn the_profiles_give_esc_in_the_input_box_its_own_meaning() {
    let vim = Keymap::of(Profile::Vim);
    let cua = Keymap::of(Profile::Cua);
    assert_eq!(
        press(&vim, INPUT, "<Esc>"),
        Resolved::Action(Action::LeaveInsert)
    );
    assert_eq!(
        press(&cua, INPUT, "<Esc>"),
        Resolved::Action(Action::InputEscape)
    );
    assert_eq!(
        press(&vim, CHAT, "j"),
        Resolved::Action(Action::ChatHighlightDown)
    );
    assert_eq!(press(&cua, CHAT, "j"), Resolved::Unbound);
}

#[test]
fn the_completion_menu_takes_enter_over_the_input_box() {
    let map = Keymap::of(Profile::Vim);
    let completing = [Scope::Completion, Scope::Input, Scope::Global];
    assert_eq!(
        press(&map, &completing, "<Enter>"),
        Resolved::Action(Action::CompletionSelect)
    );
    assert_eq!(
        press(&map, INPUT, "<Enter>"),
        Resolved::Action(Action::Submit)
    );
}

fn overrides(scope: &str, keys: &str, action: &str) -> Overrides {
    let mut map = Overrides::new();
    map.entry(scope.into())
        .or_default()
        .insert(keys.into(), action.into());
    map
}

#[test]
fn a_person_overrides_or_removes_one_binding() {
    let map = Keymap::new(Profile::Vim, &overrides("chat", "C-e", "open_chat_item")).unwrap();
    assert_eq!(
        press(&map, CHAT, "C-e"),
        Resolved::Action(Action::OpenChatItem)
    );
    let map = Keymap::new(Profile::Vim, &overrides("chat", "x", "none")).unwrap();
    assert_eq!(press(&map, CHAT, "x"), Resolved::Unbound);
}

#[test]
fn a_conflicting_or_unknown_override_is_refused_naming_it() {
    let prefix = Keymap::new(Profile::Vim, &overrides("chat", "g", "scroll_top")).unwrap_err();
    assert!(
        // It names the key and a sequence the key would cut short.
        prefix.contains("chat `g`") && prefix.contains("chat `g "),
        "{prefix}"
    );
    let global = Keymap::new(Profile::Vim, &overrides("chat", "C-w", "help")).unwrap_err();
    assert!(
        global.contains("`C-w`") && global.contains("conflict"),
        "{global}"
    );
    let reserved = Keymap::new(Profile::Vim, &overrides("chat", "C-s", "help")).unwrap_err();
    assert!(reserved.contains("C-s"), "{reserved}");
    assert!(Keymap::new(Profile::Vim, &overrides("nowhere", "x", "help")).is_err());
    assert!(Keymap::new(Profile::Vim, &overrides("chat", "x", "fly")).is_err());
    assert!(Profile::named("emacs").is_err());
}

#[test]
fn the_reference_lists_every_binding() {
    let page = reference();
    for row in table::ROWS {
        assert!(
            page.contains(&format!("`{}`", row.keys.replace('|', "\\|"))),
            "{}",
            row.keys
        );
    }
}

fn context(pane: Scope) -> KeyContext {
    KeyContext {
        pane,
        searching: false,
        editing: false,
        completing: false,
        overlay: None,
    }
}

fn typed(map: &Keymap, context: &KeyContext, written: &str) -> Option<Action> {
    let mut pending = Vec::new();
    let mut last = None;
    for chord in keys(written) {
        last = map.press(context, &mut pending, chord);
    }
    last
}

#[test]
fn a_character_no_binding_takes_is_typed_where_text_is_written() {
    let map = Keymap::of(Profile::Vim);
    let input = context(Scope::Input);
    assert_eq!(typed(&map, &input, "w"), Some(Action::InputChar('w')));
    assert_eq!(typed(&map, &input, "<Space>"), Some(Action::InputChar(' ')));
    assert_eq!(
        typed(&map, &input, "C-w"),
        None,
        "Ctrl+W starts a chord, it types nothing"
    );
    assert_eq!(typed(&map, &input, "C-w k"), Some(Action::NavUp));
    assert_eq!(
        typed(&map, &input, "C-w y"),
        None,
        "a chord that does not continue is dropped"
    );
    assert_eq!(typed(&map, &input, "S-<Enter>"), Some(Action::InputNewline));
    let search = KeyContext {
        searching: true,
        ..context(Scope::Chat)
    };
    assert_eq!(
        typed(&map, &search, "n"),
        Some(Action::SearchInput('n')),
        "the search bar types n"
    );
    let editing = KeyContext {
        editing: true,
        ..context(Scope::Chat)
    };
    assert_eq!(typed(&map, &editing, "x"), Some(Action::InputChar('x')));
    assert_eq!(
        typed(&map, &editing, "<PgUp>"),
        Some(Action::InputPageUp),
        "an edit box pages itself"
    );
    assert_eq!(typed(&map, &context(Scope::Chat), "w"), None);
}

#[test]
fn page_keys_scroll_the_conversation_from_every_pane_but_an_edit_box() {
    let map = Keymap::of(Profile::Vim);
    for focus in [Scope::Input, Scope::Chat, Scope::Queue] {
        assert_eq!(
            typed(&map, &context(focus), "<PgUp>"),
            Some(Action::ScrollFullPageUp),
            "{focus:?}"
        );
    }
    let search = KeyContext {
        searching: true,
        ..context(Scope::Chat)
    };
    assert_eq!(
        typed(&map, &search, "<PgDn>"),
        Some(Action::ScrollFullPageDown)
    );
    assert_eq!(
        typed(&map, &context(Scope::Input), "A-<PgUp>"),
        Some(Action::InputPageUp)
    );
}

#[test]
fn an_embedded_editor_gets_every_key_but_sven_s_own() {
    let map = Keymap::of(Profile::Vim);
    let chord = |w: &str| keys(w)[0];
    for own in ["C-w", "C-t", "<F1>", "<F4>", "<F2>", "<F8>", "C-<Enter>"] {
        assert!(map.reserved_from_editor(chord(own)), "{own}");
    }
    let editor = [
        "h", "j", "k", "l", "i", "o", "v", "G", "g", "z", "Z", "c", "d", "y", "p", "/", "C-u",
        "C-c", "C-r", "<Esc>", "<Up>", "<Down>", "<Left>", "<Right>", "<PgUp>", "<PgDn>", "<Home>",
        "<End>",
    ];
    for key in editor {
        assert!(
            !map.reserved_from_editor(chord(key)),
            "{key} is the editor's"
        );
    }
}

#[test]
fn an_overlay_takes_every_key_through_the_map() {
    let map = Keymap::of(Profile::Vim);
    let over = |scope| KeyContext {
        overlay: Some(scope),
        ..context(Scope::Chat)
    };
    assert_eq!(
        typed(&map, &over(Scope::Pager), "g g"),
        Some(Action::PagerTop)
    );
    assert_eq!(
        typed(&map, &over(Scope::Pager), "C-w"),
        None,
        "the panes' keys do nothing under an overlay"
    );
    assert_eq!(
        typed(&map, &over(Scope::Question), "3"),
        Some(Action::ChooseOption(3))
    );
    assert_eq!(typed(&map, &over(Scope::Question), "x"), None);
    assert_eq!(
        typed(&map, &over(Scope::QuestionText), "x"),
        Some(Action::InputChar('x'))
    );
    assert_eq!(
        typed(&map, &over(Scope::QuestionText), "3"),
        Some(Action::InputChar('3'))
    );
    assert_eq!(
        typed(&map, &over(Scope::Confirm), "<Tab>"),
        Some(Action::ModalToggle)
    );
    let cua = Keymap::of(Profile::Cua);
    assert_eq!(
        typed(&cua, &over(Scope::Pager), "C-f"),
        Some(Action::PagerSearch)
    );
    assert_eq!(
        action_from_name("choose_option_4"),
        Some(Action::ChooseOption(4))
    );
    assert_eq!(
        action_name(&Action::ChooseOption(4)),
        Some("choose_option_4")
    );
    assert_eq!(action_from_name("choose_option_0"), None);
}
