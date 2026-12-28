// Copyright (c) 2026 Martin Schröder <info@swedishembedded.com>
//
// SPDX-License-Identifier: Apache-2.0
//
// Swedish Embedded AB implements solutions for showing what an engineering
// agent does before anyone installs it, for its clients. If your team needs
// expertise in agentic engineering tools then you can procure our services by
// sending an email to info@swedishembedded.com.
//! The demo screenshots of the terminal (`make docs/shots`): real work of a team
//! that builds firmware for a fleet of harbour sensors (a release through
//! named gates, a coverage sweep over every module, what waits across many
//! conversations, unattended nightly runs), drawn with the test backend from
//! invented sessions, written as
//! standalone HTML pages that `scripts/shots.sh` turns into WebP pictures.
//! Nothing comes from the machine that renders them: the project, its files,
//! the board and the model are invented, and no model is called.
//!
//! An ignored test, so that it reaches the terminal's own state as the
//! snapshot tests do; it runs only when asked:
//!
//!   cargo test -p sven-tui --lib demo_shots -- --ignored
//!
//! It writes the pages into `target/shots` of the project; `make docs/shots`
//! turns them into pictures.

use std::fmt::Write as _;
use std::path::{Path, PathBuf};

use ratatui::{
    backend::TestBackend,
    buffer::{Buffer, Cell},
    layout::Rect,
    style::{Color, Modifier},
    Terminal,
};
use sven_machines::AgentEvent;
use sven_vocab::harness::HarnessEvent;
use sven_vocab::ToolCall;

use crate::app::App;
use crate::keys::Action;

/// The sizes of every shot: a roomy terminal and a laptop's half screen.
const SIZES: [(u16, u16); 2] = [(160, 45), (120, 30)];

/// The invented model the demo sessions show.
fn demo_model() -> sven_model_drivers::ModelConfig {
    sven_model_drivers::ModelConfig {
        provider: "brain".into(),
        name: "qwen3-coder-30b".into(),
        ..sven_model_drivers::ModelConfig::default()
    }
}

async fn event(app: &mut App, event: AgentEvent) {
    let sid = app.sessions.active_id.clone();
    app.handle_agent_event(sid, event).await;
}

/// A tool call that ran and finished; `secs`, how long the demo says it took
/// (the events arrive at once, so the drawn time is set, not measured).
async fn tool_for(
    app: &mut App,
    id: &str,
    name: &str,
    args: serde_json::Value,
    output: &str,
    is_error: bool,
    secs: f32,
) {
    event(
        app,
        AgentEvent::ToolCallStarted(ToolCall {
            id: id.into(),
            name: name.into(),
            args,
        }),
    )
    .await;
    event(
        app,
        AgentEvent::ToolCallFinished {
            call_id: id.into(),
            tool_name: name.into(),
            output: output.into(),
            is_error,
            images: Vec::new(),
            artifacts: Vec::new(),
        },
    )
    .await;
    app.chat.tool_durations.insert(id.to_string(), secs);
}

async fn usage(app: &mut App, input: u32, output: u32) {
    event(
        app,
        AgentEvent::TokenUsage {
            input,
            output,
            cache_read: input / 2,
            cache_write: 0,
            cache_read_total: input / 2,
            cache_write_total: 0,
            max_tokens: 131_072,
            max_output_tokens: 16_384,
            cost_usd: None,
            breakdown: None,
        },
    )
    .await;
}

/// A fresh terminal on the invented model.
fn demo_app() -> App {
    let (mut app, _rx) = App::for_testing();
    app.session.apply_model(demo_model());
    app
}

fn harness(run: &str, event: HarnessEvent) -> AgentEvent {
    AgentEvent::Harness {
        run_id: run.into(),
        event,
    }
}

async fn run_events(app: &mut App, run: &str, events: Vec<HarnessEvent>) {
    for e in events {
        event(app, harness(run, e)).await;
    }
}

async fn run_in(
    app: &mut App,
    session: &sven_session_store::SessionId,
    run: &str,
    events: Vec<HarnessEvent>,
) {
    for e in events {
        app.handle_agent_event(session.clone(), harness(run, e))
            .await;
    }
}

fn started() -> HarnessEvent {
    HarnessEvent::Started {
        plan_digest: "sha256:4f2a".into(),
        bundle_digest: None,
        input_digest: "sha256:91c0".into(),
    }
}

fn step(name: &str, primitive: &str) -> HarnessEvent {
    HarnessEvent::StepStarted {
        step: name.into(),
        primitive: primitive.into(),
    }
}

fn done(name: &str, secs: u64) -> HarnessEvent {
    HarnessEvent::StepCompleted {
        step: name.into(),
        call_id: None,
        duration_ms: secs * 1000,
    }
}

/// The release of firmware 4.2.0 through the team's release loop, stopped
/// at the gate the release manager must decide, with its evidence.
fn release_run() -> Vec<HarnessEvent> {
    vec![
        started(),
        step("bootstrap", "command"),
        done("bootstrap", 41),
        step("plan", "agent"),
        done("plan", 212),
        step("implement", "agent"),
        HarnessEvent::TurnRetried { step: "implement".into(), reason: "2 of 118 unit tests failed: test_i2c_recover_after_brownout, test_i2c_timeout".into(), attempt: 2 },
        done("implement", 1_486),
        step("unit-tests", "command"),
        HarnessEvent::GateEvaluated { step: "unit-tests".into(), passed: true, kind: "exit_code".into(), exit_code: Some(0) },
        done("unit-tests", 96),
        step("sbom", "command"),
        HarnessEvent::Published {
            step: "sbom".into(),
            task: "sbom".into(),
            files: vec![sven_vocab::harness::PublishedFile { path: "reports/sbom.cdx.json".into(), digest: "sha256:0b7d".into() }],
        },
        done("sbom", 18),
        step("security-review", "agent"),
        done("security-review", 640),
        step("release-approval", "person"),
        HarnessEvent::PersonAsked {
            step: "release-approval".into(),
            gate: "release-approval".into(),
            instructions: "Check the change of `implement` and the reports. Approve firmware 4.2.0 for the field fleet (312 harbour sensors).".into(),
            evidence: vec!["reports/unit.xml (118 passed)".into(), "reports/sbom.cdx.json".into(), "reports/security-review.md".into()],
            role: Some("release-manager".into()),
            subject: Some(sven_vocab::harness::ReviewSubject { kind: sven_vocab::harness::SubjectKind::Changes, of: "implement".into() }),
        },
    ]
}

/// A release: the loop has planned, implemented (a second attempt, after two
/// tests failed), tested, listed its components and reviewed its security,
/// and waits for the release manager.
async fn release() -> App {
    let mut app = demo_app();
    event(
        &mut app,
        AgentEvent::TitleGenerated("Release firmware 4.2.0".into()),
    )
    .await;
    event(&mut app, AgentEvent::UserMessage("Run the release loop for firmware 4.2.0: the I2C bus recovery fix and the new sample-rate option.".into())).await;
    tool_for(&mut app, "r1", "shell", serde_json::json!({"shell_command": "git log --oneline v4.1.3..HEAD"}), "9c1e2f0 i2c: recover the bus after a brown-out\n41d7a0b config: sample_rate accepts 48_000\n2be9913 ci: pin the toolchain", false, 0.3).await;
    tool_for(&mut app, "r2", "read_file", serde_json::json!({"path": "release/loop.yaml"}), "name: firmware-release\nworkflow: [bootstrap, plan, implement, unit-tests, sbom, security-review, release-approval, sign, publish]", false, 0.1).await;
    run_events(&mut app, "fw-4.2.0", release_run()).await;
    usage(&mut app, 61_200, 9_840).await;
    event(
        &mut app,
        AgentEvent::TextComplete(
            "The release loop is at **release-approval**. So far:\n\n- **implement** needed a second attempt: the first left two I2C recovery tests failing; the second passes all 118.\n- **unit-tests** passed (exit 0), **sbom** published `reports/sbom.cdx.json`, **security-review** found no blocking issue (`reports/security-review.md`).\n\nThe gate waits for the **release-manager** role, with the change of `implement` and the three reports as evidence. `sign` and `publish` run once it is approved."
                .into(),
        ),
    )
    .await;
    event(&mut app, AgentEvent::TurnComplete).await;
    app
}

/// The release's work view, the gate selected: what it asks, of whom, and
/// on what evidence.
async fn release_work() -> App {
    let mut app = release().await;
    app.dispatch_action(Action::OpenWork).await;
    let gate = app
        .active_snapshot()
        .map(sven_interaction::work_tree)
        .unwrap_or_default()
        .iter()
        .position(|row| row.kind == sven_interaction::WorkKind::Gate)
        .unwrap_or(0);
    select_row(&mut app, gate);
    app
}

/// Moves the shown view's cursor to row `index`, as the person does.
fn select_row(app: &mut App, index: usize) {
    for _ in 0..index {
        let id = app.focused_pane();
        app.with_pane(id, |v, cx| v.act(&Action::ModalDown, cx));
    }
}

/// The release's change, file by file, two already reviewed.
async fn release_changes() -> App {
    let mut app = release().await;
    let files = [
        (
            "drivers/i2c.c",
            "@@ -138,8 +138,24 @@ static int i2c_wait_idle(struct i2c_bus *bus)\n static int i2c_wait_idle(struct i2c_bus *bus)\n {\n-    while (bus->regs->STATUS & STATUS_BUSY) {\n-    }\n-    return 0;\n+    const uint32_t start = k_uptime_get_32();\n+\n+    while (bus->regs->STATUS & STATUS_BUSY) {\n+        if (k_uptime_get_32() - start > I2C_IDLE_TIMEOUT_MS) {\n+            /* A sensor holding SDA after a brown-out: clock it free. */\n+            i2c_recover(bus);\n+            return -ETIMEDOUT;\n+        }\n+    }\n+    return 0;\n }\n",
            false,
        ),
        (
            "tests/test_i2c.c",
            "@@ -201,6 +201,22 @@ ZTEST(i2c, test_i2c_read_ok)\n+ZTEST(i2c, test_i2c_recover_after_brownout)\n+{\n+    bus_model_hold_sda(&bus, 3);\n+    zassert_equal(i2c_read(&bus, 0x76, buf, 6), -ETIMEDOUT);\n+    zassert_equal(bus_model_scl_pulses(&bus), 9);\n+    zassert_ok(i2c_read(&bus, 0x76, buf, 6));\n+}\n",
            false,
        ),
        ("config/release.toml", "@@ -1,4 +1,4 @@\n [firmware]\n-version = \"4.1.3\"\n+version = \"4.2.0\"\n channel = \"field\"\n", true),
        ("CHANGELOG.md", "@@ -3,6 +3,9 @@\n ## Unreleased\n \n+- The I2C driver recovers a bus a sensor holds after a brown-out.\n+- `sample_rate` accepts `48_000`.\n+\n ## 4.1.3\n", true),
    ];
    app.open_with(crate::views::changes::ChangesView::showing(
        crate::app::changes::ChangesState {
            files: files
                .iter()
                .map(|(path, diff, reviewed)| {
                    let (hunks, added, removed) = crate::app::changes::parse_diff(diff);
                    crate::app::changes::FileDiff {
                        path: (*path).into(),
                        added,
                        removed,
                        reviewed: *reviewed,
                        hunks,
                        note: None,
                    }
                })
                .collect(),
            ..Default::default()
        },
    ));
    app
}

/// Reviewing the release in three panes: the conversation, the changed
/// files and, under them, the run that changed them with its gate.
pub(super) async fn release_review() -> App {
    let mut app = release_changes().await;
    app.dispatch_action(Action::OpenWork).await;
    let gate = app
        .active_snapshot()
        .map(sven_interaction::work_tree)
        .unwrap_or_default()
        .iter()
        .position(|row| row.kind == sven_interaction::WorkKind::Gate)
        .unwrap_or(0);
    select_row(&mut app, gate);
    app
}

/// The unit tests of the release, their long log in a box of the chat with
/// its count and scrollbar (SL-SPEC-012 TBX-1).
async fn test_log_box() -> App {
    let mut app = release().await;
    let modules = [
        "i2c", "spi", "uart", "adc", "rtc", "flash", "watchdog", "gpio",
    ];
    let log: Vec<String> = (0..118)
        .map(|i| {
            let module = modules[i % modules.len()];
            format!("test drivers::{module}::case_{i:03} ... ok")
        })
        .chain([
            String::new(),
            "test result: ok. 118 passed; 0 failed; finished in 4.12s".to_string(),
        ])
        .collect();
    tool_for(
        &mut app,
        "t1",
        "shell",
        serde_json::json!({"shell_command": "make test/unit"}),
        &log.join("\n"),
        false,
        4.1,
    )
    .await;
    let call = app
        .chat
        .segments()
        .iter()
        .rposition(|s| {
            matches!(s, crate::chat::segment::ChatSegment::Message(m)
                if matches!(&m.content, sven_model::MessageContent::ToolCall { tool_call_id, .. } if tool_call_id == "t1"))
        })
        .expect("the test run");
    app.chat.set_expand_level(call, 1);
    app.chat.focus_segment(call);
    app.ui.focus = crate::ui::FocusPane::Chat;
    app.build_display_from_segments();
    app.scroll_to_bottom();
    app
}

/// Two conversations side by side (SL-SPEC-012 W6): the release beside a
/// question about the I2C driver, each with its own transcript and draft,
/// and a second tab with the work view, named in the tab line (W3).
async fn two_chats() -> App {
    let mut app = release().await;
    let release_id = app.sessions.active_id.clone();
    let model = app.session.model_display.clone();
    app.dispatch_action(Action::OpenWork).await;
    app.dispatch_action(Action::PaneToNewTab).await;
    app.dispatch_action(Action::GoToTab(1)).await;
    app.new_session().await;
    app.session.model_display = model;
    event(
        &mut app,
        AgentEvent::TitleGenerated("I2C recovery timing".into()),
    )
    .await;
    event(&mut app, AgentEvent::UserMessage("How long does the I2C bus recovery take after a brown-out on the harbour sensor board?".into())).await;
    tool_for(
        &mut app,
        "q1",
        "read_file",
        serde_json::json!({"path": "drivers/i2c/recover.c"}),
        "/* nine clock pulses at 100 kHz, then a STOP */",
        false,
        0.1,
    )
    .await;
    event(&mut app, AgentEvent::TextComplete("Recovery clocks nine SCL pulses at 100 kHz and then sends a STOP: about **95 µs** in all, well inside the 2 ms the sample scheduler allows (`drivers/i2c/recover.c`).".into())).await;
    event(&mut app, AgentEvent::TurnComplete).await;
    let question = app.sessions.active_id.clone();
    app.switch_session(release_id).await;
    app.input.buffer = "Approve the release once the soak test is green".into();
    app.input.cursor = app.input.buffer.len();
    app.open_conversation_beside(question).await;
    app.input.buffer = "And at 400 kHz?".into();
    app.input.cursor = app.input.buffer.len();
    app
}

/// The menu of the model's answer: copy it as written, as text, with its
/// tool calls or as ATIF (SL-SPEC-012 MNU-4).
async fn turn_menu() -> App {
    let mut app = release().await;
    let answer = app
        .chat
        .segments()
        .iter()
        .rposition(|s| {
            matches!(s, crate::chat::segment::ChatSegment::Message(m)
                if m.role == sven_model::Role::Assistant
                    && matches!(&m.content, sven_model::MessageContent::Text(_)))
        })
        .expect("the answer");
    app.chat.focus_segment(answer);
    app.ui.focus = crate::ui::FocusPane::Chat;
    app.build_display_from_segments();
    app.screen_text(160, 45);
    app.dispatch_action(Action::OpenMenu).await;
    app
}

/// Hardening: every driver module brought to 90 % line coverage with no new
/// warnings, one module after another, none skipped; four agents work on
/// the modules in parallel.
async fn hardening() -> App {
    let mut app = demo_app();
    event(
        &mut app,
        AgentEvent::TitleGenerated("Harden the driver modules to 90 % coverage".into()),
    )
    .await;
    event(
        &mut app,
        AgentEvent::UserMessage("Bring every driver module to 90 % line coverage with no new compiler warnings. Skip nothing; the check script decides when a module is done.".into()),
    )
    .await;
    let modules = [
        "ringbuf",
        "crc8",
        "sensor_bme",
        "i2c",
        "ota",
        "uart_tx",
        "spi_flash",
        "adc",
        "rtc",
        "pwm",
        "watchdog",
        "ble_adv",
    ];
    let mut events = vec![
        started(),
        step("inventory", "command"),
        done("inventory", 12),
        step("modules", "for_each"),
        HarnessEvent::IterationStarted {
            step: "modules".into(),
            total: modules.len() as u64,
        },
    ];
    for (index, module) in modules.iter().enumerate().take(6) {
        let item = |attempt| HarnessEvent::ItemStarted {
            step: "modules".into(),
            item: (*module).into(),
            index: index as u64,
            attempt,
        };
        events.push(item(1));
        match *module {
            "crc8" | "ota" => {
                events.push(HarnessEvent::ItemFailed {
                    step: "modules".into(),
                    item: (*module).into(),
                    index: index as u64,
                    reason: format!(
                        "coverage {}% < 90%",
                        if *module == "crc8" { 71 } else { 84 }
                    ),
                });
                events.push(item(2));
                events.push(HarnessEvent::ItemCompleted {
                    step: "modules".into(),
                    item: (*module).into(),
                    index: index as u64,
                });
            }
            "uart_tx" => {
                events.push(HarnessEvent::ItemFailed {
                    step: "modules".into(),
                    item: (*module).into(),
                    index: index as u64,
                    reason: "2 new warnings: -Wsign-compare".into(),
                });
                events.push(item(2));
            }
            _ => events.push(HarnessEvent::ItemCompleted {
                step: "modules".into(),
                item: (*module).into(),
                index: index as u64,
            }),
        }
    }
    tool_for(&mut app, "h1", "shell", serde_json::json!({"shell_command": "scripts/coverage-report.sh --by-module"}), "module      lines  covered\nringbuf       212    61%\ncrc8          148    44%\nuart_tx       390    52%", false, 38.2).await;
    tool_for(
        &mut app,
        "h2",
        "read_file",
        serde_json::json!({"path": "harness/harden-drivers.yaml"}),
        "for_each: modules\nuntil: coverage >= 90 and warnings == 0",
        false,
        0.1,
    )
    .await;
    run_events(&mut app, "harden-drivers", events).await;
    for (n, (module, tool_name, command)) in [
        ("uart_tx", "shell", "make coverage MODULE=uart_tx"),
        ("spi_flash", "read_file", "drivers/spi_flash.c"),
        ("adc", "edit_file", "tests/test_adc.c"),
        ("rtc", "shell", "ctest -R rtc --output-on-failure"),
    ]
    .iter()
    .enumerate()
    {
        let call = format!("a{n}");
        event(
            &mut app,
            AgentEvent::SubagentStarted {
                call_id: call.clone(),
                handle_id: format!("h{n}"),
                description: format!("coverage: {module}"),
                prompt: format!("Bring {module} to 90 % line coverage."),
                workdir: None,
            },
        )
        .await;
        let args = if *tool_name == "shell" {
            serde_json::json!({"shell_command": command})
        } else {
            serde_json::json!({"path": command})
        };
        event(
            &mut app,
            AgentEvent::SubagentEvent {
                call_id: call.clone(),
                handle_id: format!("h{n}"),
                update: sven_vocab::SubagentUpdate::ToolCallStarted {
                    id: format!("{call}-t"),
                    name: (*tool_name).into(),
                    args,
                },
            },
        )
        .await;
    }
    usage(&mut app, 48_700, 6_210).await;
    event(
        &mut app,
        AgentEvent::TextDelta("Five of twelve modules are done. `crc8` and `ota` needed a second attempt (coverage 71 % and 84 %); `uart_tx` is on its second attempt after two new sign-compare warnings.".into()),
    )
    .await;
    app
}

async fn hardening_work() -> App {
    let mut app = hardening().await;
    app.dispatch_action(Action::OpenWork).await;
    let row = app
        .active_snapshot()
        .map(sven_interaction::work_tree)
        .unwrap_or_default()
        .iter()
        .position(|row| row.label == "modules [uart_tx]")
        .unwrap_or(0);
    select_row(&mut app, row);
    app
}

/// What waits for you across three open conversations: the release gate,
/// a question of the nightly audit, and a field task whose effect is not
/// known, to resolve.
pub(super) async fn attention() -> App {
    let mut app = release().await;
    let audit = app.sessions.create_session("Nightly dependency audit");
    app.handle_agent_event(
        audit.clone(),
        AgentEvent::Question {
            id: "q1".into(),
            questions: vec!["mbedtls 3.6.2 fixes CVE-2026-1182 but changes the TLS session cache API. Upgrade now and adapt `net/tls.c`, or pin 3.6.1 until the next release?".into()],
            link: None,
        },
    )
    .await;
    let field = app
        .sessions
        .create_session("Field fix: BME bus lock-up, unit 117");
    run_in(
        &mut app,
        &field,
        "field-117",
        vec![
            started(),
            step("build", "command"),
            done("build", 64),
            step("flash", "command"),
            HarnessEvent::Uncertain {
                step: "flash".into(),
                task: "flash-unit-117".into(),
            },
        ],
    )
    .await;
    app.ui.question_modal = None;
    app.dispatch_action(Action::OpenAttention).await;
    // The interrupted task, with the decisions it takes.
    select_row(&mut app, 1);
    app
}

/// Every session, from the terminal and from unattended nightly runs, with
/// its state, directory and labels; one nightly run needs you.
pub(super) async fn library() -> App {
    let mut app = release().await;
    let at = |s: &str| {
        chrono::DateTime::parse_from_rfc3339(s)
            .unwrap()
            .with_timezone(&chrono::Utc)
    };
    let entry =
        |id: &str, title: &str, status, when: &str, dir: &str, origin: &str, labels: &[&str]| {
            sven_session_store::UnifiedSessionEntry {
                session_id: id.into(),
                path: PathBuf::from(format!("/sessions/{id}.json")),
                title: title.into(),
                status,
                parent_session_id: None,
                usage: None,
                updated_at: at(when),
                is_legacy: false,
                working_directory: Some(dir.into()),
                origin: Some(origin.into()),
                labels: labels.iter().map(|l| (*l).to_string()).collect(),
            }
        };
    use sven_session_store::ChatStatus::{Active, Completed};
    let fw = "/work/harbour-sensor";
    let entries = vec![
        entry(
            "s1",
            "Release firmware 4.2.0",
            Active,
            "2026-12-27T14:10:00Z",
            fw,
            "terminal",
            &["release"],
        ),
        entry(
            "s2",
            "Harden the driver modules to 90 % coverage",
            Active,
            "2026-12-27T13:55:00Z",
            fw,
            "terminal",
            &["coverage"],
        ),
        entry(
            "s3",
            "Field fix: BME bus lock-up, unit 117",
            Active,
            "2026-12-27T12:31:00Z",
            fw,
            "terminal",
            &["field"],
        ),
        entry(
            "s4",
            "Nightly dependency audit",
            Active,
            "2026-12-27T03:02:00Z",
            fw,
            "headless",
            &["nightly", "security"],
        ),
        entry(
            "s5",
            "Nightly: static analysis, 3 new findings",
            Completed,
            "2026-12-27T02:40:00Z",
            fw,
            "headless",
            &["nightly"],
        ),
        entry(
            "s6",
            "Nightly: flaky test sweep (0 flaky)",
            Completed,
            "2026-12-27T02:15:00Z",
            fw,
            "headless",
            &["nightly"],
        ),
        entry(
            "s7",
            "Migrate the build to the 2026.12 toolchain",
            Completed,
            "2026-12-26T17:48:00Z",
            fw,
            "terminal",
            &["toolchain"],
        ),
        entry(
            "s8",
            "Why does the OTA image grow by 40 kB?",
            Completed,
            "2026-12-26T10:20:00Z",
            fw,
            "terminal",
            &["size"],
        ),
        entry(
            "s9",
            "Nightly dependency audit",
            Completed,
            "2026-12-26T03:01:00Z",
            fw,
            "headless",
            &["nightly", "security"],
        ),
        entry(
            "s10",
            "Release firmware 4.1.3",
            Completed,
            "2026-12-19T15:12:00Z",
            fw,
            "terminal",
            &["release"],
        ),
        entry(
            "s11",
            "Gateway: retry uploads over LTE",
            Completed,
            "2026-12-18T09:44:00Z",
            "/work/harbour-gateway",
            "terminal",
            &["gateway"],
        ),
        entry(
            "s12",
            "Datasheet check: BME688 timing",
            Completed,
            "2026-12-17T14:05:00Z",
            fw,
            "terminal",
            &["drivers"],
        ),
    ];
    app.open_with(crate::views::library::LibraryView::listing(entries));
    app
}

fn draw(app: &mut App, w: u16, h: u16) -> Buffer {
    let layout = app.layout_for(Rect::new(0, 0, w, h));
    app.cache_layout(&layout);
    app.build_display_from_segments();
    let mut terminal = Terminal::new(TestBackend::new(w, h)).unwrap();
    terminal
        .draw(|f| app.view(f, &Vec::new(), 0, None))
        .unwrap();
    terminal.backend().buffer().clone()
}

/// The dark scheme a terminal shows the demo in: what `Reset` and the named
/// colours are, where the theme leaves them to the terminal.
const BACKGROUND: [u8; 3] = [18, 18, 24];
const FOREGROUND: [u8; 3] = [208, 208, 216];

fn rgb(color: Color, default: [u8; 3]) -> [u8; 3] {
    match color {
        Color::Reset => default,
        Color::Rgb(r, g, b) => [r, g, b],
        Color::Black => [24, 24, 32],
        Color::Red => [220, 80, 80],
        Color::Green => [80, 180, 100],
        Color::Yellow => [220, 180, 60],
        Color::Blue => [100, 140, 220],
        Color::Magenta => [180, 130, 220],
        Color::Cyan => [80, 200, 200],
        Color::Gray => [160, 160, 170],
        Color::DarkGray => [100, 100, 115],
        Color::LightRed => [240, 120, 120],
        Color::LightGreen => [120, 210, 140],
        Color::LightYellow => [240, 210, 110],
        Color::LightBlue => [140, 170, 240],
        Color::LightMagenta => [210, 160, 240],
        Color::LightCyan => [130, 220, 220],
        Color::White => [230, 230, 236],
        Color::Indexed(i) => indexed(i),
    }
}

/// An xterm 256-colour index as the usual cube and grey ramp.
fn indexed(i: u8) -> [u8; 3] {
    match i {
        0..=15 => rgb(
            [
                Color::Black,
                Color::Red,
                Color::Green,
                Color::Yellow,
                Color::Blue,
                Color::Magenta,
                Color::Cyan,
                Color::Gray,
                Color::DarkGray,
                Color::LightRed,
                Color::LightGreen,
                Color::LightYellow,
                Color::LightBlue,
                Color::LightMagenta,
                Color::LightCyan,
                Color::White,
            ][i as usize],
            FOREGROUND,
        ),
        16..=231 => {
            let level = |v: u8| if v == 0 { 0 } else { 55 + v * 40 };
            let n = i - 16;
            [level(n / 36), level((n / 6) % 6), level(n % 6)]
        }
        _ => {
            let v = 8 + (i - 232) * 10;
            [v, v, v]
        }
    }
}

fn css([r, g, b]: [u8; 3]) -> String {
    format!("#{r:02x}{g:02x}{b:02x}")
}

#[derive(PartialEq)]
struct Look {
    fg: [u8; 3],
    bg: [u8; 3],
    bold: bool,
    italic: bool,
    underline: bool,
}

impl Look {
    fn of(cell: &Cell) -> Look {
        let mut fg = rgb(cell.fg, FOREGROUND);
        let mut bg = rgb(cell.bg, BACKGROUND);
        if cell.modifier.contains(Modifier::DIM) {
            fg = [0, 1, 2].map(|i| ((u16::from(fg[i]) + u16::from(bg[i])) / 2) as u8);
        }
        if cell.modifier.contains(Modifier::REVERSED) {
            std::mem::swap(&mut fg, &mut bg);
        }
        Look {
            fg,
            bg,
            bold: cell.modifier.contains(Modifier::BOLD),
            italic: cell.modifier.contains(Modifier::ITALIC),
            underline: cell.modifier.contains(Modifier::UNDERLINED),
        }
    }

    fn write(&self, text: &str, out: &mut String) {
        // The page's own background is not painted again: a cell's box would
        // cover the descender of the row above, and underscores would vanish.
        let background = if self.bg == BACKGROUND {
            String::new()
        } else {
            format!(";background:{}", css(self.bg))
        };
        let _ = write!(
            out,
            "<span style=\"color:{}{}{}{}{}\">",
            css(self.fg),
            background,
            if self.bold { ";font-weight:700" } else { "" },
            if self.italic {
                ";font-style:italic"
            } else {
                ""
            },
            if self.underline {
                ";text-decoration:underline"
            } else {
                ""
            },
        );
        for ch in text.chars() {
            match ch {
                '<' => out.push_str("&lt;"),
                '>' => out.push_str("&gt;"),
                '&' => out.push_str("&amp;"),
                c => out.push(c),
            }
        }
        out.push_str("</span>");
    }
}

/// `buf` as a standalone page in the demo's dark scheme, one span per run of
/// cells that look the same.
fn html(buf: &Buffer, title: &str) -> String {
    let mut body = String::new();
    for y in buf.area.top()..buf.area.bottom() {
        let mut run: Option<(Look, String)> = None;
        let mut x = buf.area.left();
        while x < buf.area.right() {
            let cell = &buf[(x, y)];
            let sym = cell.symbol();
            x += (unicode_width::UnicodeWidthStr::width(sym) as u16).max(1);
            let sym = if sym.is_empty() { " " } else { sym };
            let look = Look::of(cell);
            match &mut run {
                Some((l, text)) if *l == look => text.push_str(sym),
                _ => {
                    if let Some((l, text)) = run.replace((look, sym.to_owned())) {
                        l.write(&text, &mut body);
                    }
                }
            }
        }
        if let Some((l, text)) = run {
            l.write(&text, &mut body);
        }
        body.push('\n');
    }
    format!(
        "<!doctype html><html><head><meta charset=\"utf-8\"><title>{title}</title><style>\
         html,body{{margin:0;background:{bg}}}\
         pre{{margin:0;padding:12px;font-family:'DejaVu Sans Mono',monospace;font-size:14px;line-height:16px;letter-spacing:0;white-space:pre;display:inline-block}}\
         span{{display:inline-block;height:16px;vertical-align:top}}</style></head><body><pre>{body}</pre></body></html>",
        bg = css(BACKGROUND)
    )
}

fn write_shots(dir: &Path, name: &str, app: &mut App) {
    for (w, h) in SIZES {
        let buf = draw(app, w, h);
        std::fs::write(
            dir.join(format!("{name}-{w}x{h}.html")),
            html(&buf, &format!("sven: {name}")),
        )
        .expect("write the shot");
    }
}

/// Writes every demo shot into the project's `target/shots`.
#[tokio::test]
#[ignore = "renders the demo screenshots; run by `make docs/shots`"]
async fn demo_shots() {
    let dir = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../target/shots");
    std::fs::create_dir_all(&dir).expect("the shots directory");
    write_shots(&dir, "01-release-work", &mut release_work().await);
    write_shots(&dir, "02-release-chat", &mut release().await);
    write_shots(&dir, "03-release-changes", &mut release_changes().await);
    write_shots(&dir, "04-hardening-work", &mut hardening_work().await);
    write_shots(&dir, "06-attention", &mut attention().await);
    write_shots(&dir, "07-library", &mut library().await);
    write_shots(&dir, "08-release-review", &mut release_review().await);
    write_shots(&dir, "09-test-log-box", &mut test_log_box().await);
    write_shots(&dir, "10-turn-menu", &mut turn_menu().await);
    write_shots(&dir, "11-two-chats", &mut two_chats().await);
}
