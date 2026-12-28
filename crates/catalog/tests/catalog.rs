// Copyright (c) 2026 Martin Schröder <info@swedishembedded.com>
//
// SPDX-License-Identifier: Apache-2.0
//! The catalog's contract (SL-SPEC-011 sections 10 to 12): what can run is
//! offered, what cannot is greyed with its reason and move, names follow the
//! narrowest scope, and the gate is the same for every requester.

use sven_catalog::{
    admit, menu, page, resolve, search, Argument, ArgumentKind, Candidate, EntryId, Facts, Kind,
    Move, Needs, Origin, Readiness, References, Refusal, Requester,
};

fn candidate(kind: Kind, origin: Origin, path: &str) -> Candidate {
    Candidate {
        kind,
        origin,
        path: path.to_string(),
        namespace: None,
        name: path.rsplit('/').next().unwrap_or(path).to_string(),
        description: format!("the {path} {}", kind.as_str()),
        outcome: None,
        revision: format!("rev-{path}"),
        needs: Needs::default(),
        references: References::default(),
        arguments: Vec::new(),
        runs_remotely: true,
        depth: 0,
        refusals: Vec::new(),
        relevant: false,
    }
}

fn local_facts() -> Facts {
    Facts {
        effects: ["read_file", "write_file", "execute_shell"]
            .map(String::from)
            .into(),
        tools: ["shell", "read_file"].map(String::from).into(),
        bins: ["west"].map(String::from).into(),
        ..Facts::default()
    }
}

fn hosted_facts() -> Facts {
    Facts {
        effects: ["read_file", "network_access"].map(String::from).into(),
        hosted: true,
        remote: true,
        signed_in: true,
        ..Facts::default()
    }
}

fn build_command() -> Vec<Candidate> {
    let mut skill = candidate(Kind::Skill, Origin::Builtin, "zephyr/build");
    skill.needs.effects = vec!["execute_shell".into()];
    skill.needs.bins = vec!["west".into()];
    let mut command = candidate(Kind::Command, Origin::Builtin, "zephyr/build");
    command.references.skills = vec!["zephyr/build".into()];
    let explain = candidate(Kind::Command, Origin::Builtin, "explain-build-log");
    vec![skill, command, explain]
}

#[test]
fn a_hosted_conversation_greys_a_command_whose_skill_needs_a_shell() {
    let local = resolve(build_command(), &local_facts(), 1);
    let line = local.find(Kind::Command, "zephyr/build").unwrap();
    assert_eq!(line.readiness, Readiness::Ready);

    let hosted = resolve(build_command(), &hosted_facts(), 1);
    let line = hosted.find(Kind::Command, "sven:zephyr/build").unwrap();
    match &line.readiness {
        Readiness::Unavailable { reason, r#move } => {
            assert!(reason.contains("execute_shell"), "{reason}");
            assert_eq!(r#move, &Some(Move::MoveToCloudEnvironment));
        }
        other => panic!("expected unavailable, got {other:?}"),
    }
    // The menu still lists it, after the commands that can run.
    let lines = menu(&hosted, "", &[]);
    let order: Vec<_> = lines.iter().map(|l| l.path.as_str()).collect();
    assert_eq!(order, ["explain-build-log", "zephyr/build"]);
}

#[test]
fn a_missing_program_offers_to_install_it_locally() {
    let mut facts = local_facts();
    facts.bins.clear();
    let g = resolve(build_command(), &facts, 1);
    match &g.find(Kind::Command, "zephyr/build").unwrap().readiness {
        Readiness::Unavailable { r#move, .. } => assert_eq!(
            r#move,
            &Some(Move::Install {
                program: "west".into()
            })
        ),
        other => panic!("{other:?}"),
    }
}

#[test]
fn a_reference_by_description_finds_its_skill_and_a_dangling_one_greys() {
    let mut skill = candidate(Kind::Skill, Origin::Project, "review");
    skill.description = "Procedure for a careful code review".into();
    let mut found = candidate(Kind::Command, Origin::Project, "check");
    found.references.skills = vec!["code review procedure".into()];
    let mut dangling = candidate(Kind::Command, Origin::Project, "audit");
    dangling.references.skills = vec!["no such thing anywhere".into()];
    let g = resolve(vec![skill, found, dangling], &local_facts(), 1);
    assert_eq!(
        g.find(Kind::Command, "check").unwrap().readiness,
        Readiness::Ready
    );
    assert!(!g.find(Kind::Command, "audit").unwrap().readiness.can_run());
    assert_eq!(search(&g, Kind::Skill, "careful review")[0].path, "review");
}

#[test]
fn a_connector_need_is_not_met_when_nothing_can_say() {
    let mut c = candidate(Kind::Command, Origin::Served, "assess");
    c.namespace = Some("cra".into());
    c.needs.connector_tools = vec!["github__list_repos".into()];
    let mut facts = hosted_facts();
    facts.connector_tools = None;
    let g = resolve(vec![c.clone()], &facts, 1);
    assert!(!g
        .find(Kind::Command, "cra:assess")
        .unwrap()
        .readiness
        .can_run());

    facts.connector_tools = Some(["github__list_repos".to_string()].into());
    let g = resolve(vec![c], &facts, 1);
    assert!(g
        .find(Kind::Command, "cra:assess")
        .unwrap()
        .readiness
        .can_run());
}

#[test]
fn the_narrowest_scope_holds_the_bare_name_and_served_keeps_its_namespace() {
    let builtin = candidate(Kind::Command, Origin::Builtin, "review");
    let home = candidate(Kind::Command, Origin::Home, "review");
    let project = candidate(Kind::Command, Origin::Project, "review");
    let mut served = candidate(Kind::Command, Origin::Served, "review");
    served.namespace = Some("acme".into());
    let mut only_served = candidate(Kind::Command, Origin::Served, "assess");
    only_served.namespace = Some("cra".into());
    let g = resolve(
        vec![builtin, home, project, served, only_served],
        &local_facts(),
        1,
    );
    assert_eq!(
        g.find(Kind::Command, "review").unwrap().origin,
        Origin::Project
    );
    assert_eq!(
        g.find(Kind::Command, "sven:review").unwrap().origin,
        Origin::Builtin
    );
    assert_eq!(
        g.find(Kind::Command, "home:review").unwrap().origin,
        Origin::Home
    );
    assert_eq!(
        g.find(Kind::Command, "acme:review").unwrap().origin,
        Origin::Served
    );
    // A served command alone on its path holds the bare name.
    assert!(g.find(Kind::Command, "assess").unwrap().bare);
    // The menu narrows by namespace.
    let lines = menu(&g, "sven:", &[]);
    assert_eq!(lines.len(), 1);
    assert_eq!(lines[0].qualified, "sven:review");
}

#[test]
fn a_deeper_directory_wins_within_one_origin() {
    let mut shallow = candidate(Kind::Command, Origin::Ancestor, "x");
    shallow.depth = 1;
    shallow.namespace = None;
    let mut deep = candidate(Kind::Command, Origin::Ancestor, "x");
    deep.depth = 3;
    deep.revision = "deep".into();
    // One id: the first stays, the repeat is refused.
    let g = resolve(vec![shallow, deep], &local_facts(), 1);
    let repeated = g.entries.iter().filter(|e| !e.readiness.can_run()).count();
    assert_eq!(repeated, 1);
}

#[test]
fn the_gate_refuses_what_is_hidden_stale_unavailable_or_not_for_the_requester() {
    let mut proposed = candidate(Kind::Skill, Origin::Proposed, "draft");
    proposed.description = "draft".into();
    let mut cands = build_command();
    cands.push(proposed);
    let g = resolve(cands, &hosted_facts(), 7);

    assert_eq!(
        admit(&g, Kind::Skill, "draft", None, None, Requester::Agent).unwrap_err(),
        Refusal::NoSuchEntry
    );
    assert!(matches!(
        admit(
            &g,
            Kind::Command,
            "zephyr/build",
            None,
            None,
            Requester::Person
        ),
        Err(Refusal::Unavailable { .. })
    ));
    assert_eq!(
        admit(
            &g,
            Kind::Command,
            "explain-build-log",
            None,
            None,
            Requester::Agent
        )
        .unwrap_err(),
        Refusal::NotForRequester
    );
    assert!(matches!(
        admit(
            &g,
            Kind::Command,
            "explain-build-log",
            Some("old"),
            Some(7),
            Requester::Person
        ),
        Err(Refusal::Stale { .. })
    ));
    assert_eq!(
        admit(
            &g,
            Kind::Command,
            "explain-build-log",
            None,
            Some(3),
            Requester::Person
        )
        .unwrap_err(),
        Refusal::OldGeneration { current: 7 }
    );
    let ok = admit(
        &g,
        Kind::Command,
        "/sven:explain-build-log",
        Some("rev-explain-build-log"),
        Some(3),
        Requester::Person,
    )
    .unwrap();
    assert_eq!(
        ok.id,
        EntryId::new(Kind::Command, Origin::Builtin, "explain-build-log")
    );
}

#[test]
fn a_required_argument_makes_a_command_need_input() {
    let mut c = candidate(Kind::Command, Origin::Builtin, "explain-build-log");
    c.arguments = vec![Argument {
        name: "log".into(),
        kind: ArgumentKind::Attachment,
        required: true,
        description: None,
        choices: Vec::new(),
    }];
    let g = resolve(vec![c], &local_facts(), 1);
    assert_eq!(g.entries[0].readiness, Readiness::NeedsInput);
}

#[test]
fn a_terminal_only_command_greys_for_a_remote_client() {
    let mut c = candidate(Kind::Command, Origin::Builtin, "quit");
    c.runs_remotely = false;
    let mut facts = local_facts();
    facts.remote = true;
    let g = resolve(vec![c], &facts, 1);
    assert!(!g.entries[0].readiness.can_run());
}

#[test]
fn recent_commands_come_first_and_typing_ranks_by_path() {
    let cands = vec![
        candidate(Kind::Command, Origin::Builtin, "plan"),
        candidate(Kind::Command, Origin::Builtin, "review"),
        candidate(Kind::Command, Origin::Builtin, "zephyr/build"),
    ];
    let g = resolve(cands, &local_facts(), 1);
    let recent = [EntryId::new(Kind::Command, Origin::Builtin, "zephyr/build")];
    let lines = menu(&g, "", &recent);
    assert_eq!(lines[0].path, "zephyr/build");
    let lines = menu(&g, "rev", &recent);
    assert_eq!(lines[0].path, "review");
    // A generation round-trips through JSON unchanged except for depth.
    let json = serde_json::to_string(&g).unwrap();
    let back: sven_catalog::Generation = serde_json::from_str(&json).unwrap();
    assert_eq!(back, g);
}

#[test]
fn ranking_lines_a_client_holds_gives_the_menus_order() {
    let cands = vec![
        candidate(Kind::Command, Origin::Builtin, "plan"),
        candidate(Kind::Command, Origin::Builtin, "review"),
        candidate(Kind::Command, Origin::Project, "release/check"),
    ];
    let g = resolve(cands, &local_facts(), 4);
    for query in ["", "re", "project:", "check"] {
        let from_generation = menu(&g, query, &[]);
        let mut pages = menu(&g, "", &[]);
        pages.reverse();
        assert_eq!(
            sven_catalog::rank_menu(pages, query, &[]),
            from_generation,
            "{query}"
        );
    }
}

/// VER-6: menus of 0, 1, 50, 51, 500, 501 and 10,000 commands are paged
/// whole, each command once and in the menu's order; a cursor of another
/// query or generation starts again from the first line.
#[test]
fn every_size_of_catalog_pages_whole_and_a_foreign_cursor_starts_over() {
    for size in [0usize, 1, 50, 51, 500, 501, 10_000] {
        let candidates = (0..size)
            .map(|n| {
                candidate(
                    Kind::Command,
                    Origin::Project,
                    &format!("group-{}/command-{n}", n % 7),
                )
            })
            .collect();
        let g = resolve(candidates, &local_facts(), 4);
        let lines = menu(&g, "", &[]);
        assert_eq!(lines.len(), size);
        let (mut seen, mut cursor, mut pages) = (Vec::new(), None::<String>, 0);
        loop {
            let shown = page(&lines, g.number, "", cursor.as_deref(), 50);
            seen.extend(shown.lines.iter().map(|l| l.id.clone()));
            pages += 1;
            if shown.complete {
                assert!(shown.next_cursor.is_none());
                break;
            }
            cursor = shown.next_cursor;
        }
        assert_eq!(
            seen,
            lines.iter().map(|l| l.id.clone()).collect::<Vec<_>>(),
            "size {size}"
        );
        assert_eq!(pages, size.div_ceil(50).max(1), "size {size}");
    }
    let candidates = (0..120)
        .map(|n| candidate(Kind::Command, Origin::Project, &format!("c{n}")))
        .collect();
    let g = resolve(candidates, &local_facts(), 9);
    let lines = menu(&g, "", &[]);
    let second = page(&lines, g.number, "", None, 50).next_cursor.unwrap();
    assert_eq!(
        page(&lines, g.number, "", Some(&second), 50).lines[0].id,
        lines[50].id
    );
    assert_eq!(
        page(&lines, g.number, "c1", Some(&second), 50).lines[0].id,
        lines[0].id,
        "another query"
    );
    assert_eq!(
        page(&lines, g.number + 1, "", Some(&second), 50).lines[0].id,
        lines[0].id,
        "another generation"
    );
    assert_eq!(
        page(&lines, g.number, "", Some("nonsense"), 50).lines[0].id,
        lines[0].id
    );
}

/// VER-6: names and descriptions in any script are kept and found; one path
/// in two scopes gives the bare name to the narrowest and keeps the other by
/// its namespace.
#[test]
fn unicode_names_are_found_and_a_collision_keeps_both_commands() {
    let mut unicode = candidate(Kind::Command, Origin::Project, "café/översikt");
    unicode.description = "概要を書く: a summary".into();
    let home = candidate(Kind::Command, Origin::Home, "café/översikt");
    let g = resolve(vec![unicode, home], &local_facts(), 1);
    let lines = menu(&g, "café", &[]);
    assert_eq!(lines.len(), 2, "{lines:?}");
    assert!(lines
        .iter()
        .any(|l| l.bare && l.path == "café/översikt" && l.description.starts_with("概要")));
    assert!(lines
        .iter()
        .any(|l| !l.bare && l.qualified == "home:café/översikt"));
    assert_eq!(menu(&g, "översikt", &[]).len(), 2);
}
