<!-- SPDX-License-Identifier: CC-BY-4.0 -->
<!-- Copyright (c) 2026 Martin Schröder <info@swedishembedded.com> -->

# Protocol compatibility

Swedish Embedded AB implements agent runtimes that keep working while their
parts are released on their own schedules. If your team needs expertise in
evolving protocols between independently released components without lockstep
upgrades then you can procure our services by sending an email to
info@swedishembedded.com.

Two repositories, or two releases of this one, are never upgraded together. So
every protocol change that crosses that line is **additive** or **negotiated**,
never a lockstep release; and the producer proves it in its own repository.

## The rule

A change to anything another repository or another release reads or writes is
one of:

- **Additive.** Existing messages, fields, keys, endpoints and files keep their
  meaning and stay accepted. New fields are optional on read
  (`#[serde(default)]`, `skip_serializing_if`) and are omitted on the wire when
  unset; unknown fields and `_meta` keys are ignored, never refused. A field
  an older peer still sends is parsed and ignored, not rejected, when its
  feature is retired. Retiring a method or capability is a deprecation first
  (served for at least one major, announced in CHANGELOG), then removal, and
  the removal names what the old peer sees (`MethodNotFound`, an ignored
  field) in its test.
- **Negotiated.** Behaviour the other side may lack is switched on only when
  the other side says it has it, and its absence is a supported path, not an
  error: an `x-sven-capabilities` token the host advertises and the server
  reads; a `protocol_version` of which each side speaks the lower; an endpoint
  whose 404/405 ends the feature for the run. A producer never sends a new
  message to a peer that did not offer it.

A fail-closed refusal is allowed where continuing would widen authority (a
sub-agent that does not confirm its mode ends the run), and is recorded below
as a gap, not hidden.

## N-1 tests

Each protocol this repository **produces** has a test in this repository that
replays what the previous release's consumers send and read against the
current producer; where the producer is also a consumer of the same protocol
(the task tool and `sven acp serve`, the host and its server client), it also
shows the current consumer coping with the previous release of the other side.
A test names the release it stands for (`v8.0.0`) and uses literal recorded
JSON or files, never values built by the code under test. Add the test in the
commit that changes the protocol; a protocol without one is a row below marked
as a gap, with what would close it.

## Protocols this repository produces

| Protocol | Consumer | N-1 test | Gap |
|----------|----------|----------|-----|
| ACP agent (`sven acp serve`, `session/new`, `session/update`) | editors | `crates/acp/src/agent.rs`: `a_session_offers_no_modes`, `setting_the_agent_mode_succeeds_for_an_editor_of_the_previous_release`, `setting_a_restricting_or_unknown_mode_is_refused`, `a_parent_names_its_sub_agents_mode_when_it_opens_the_session`, `an_editor_that_sends_meta_keys_sven_does_not_know_still_gets_an_agent_session`; `crates/acp/src/agent_trace_tests.rs`: `a_prompt_without_a_usable_context_is_served_as_before_under_a_new_trace` (`_meta.traceparent`/`tracestate` on `session/prompt` only added) | `session/set_mode` is served for one major (`agent` is a no-op, `plan`/`research`/unknown refused, fail closed); drop it in v10; no recorded v8 editor session is replayed end to end |
| ACP sub-agents (task tool to `sven acp serve`) | the same binary | `crates/bootstrap/src/task_tool/session.rs`: `a_child_that_refuses_its_mode_is_never_prompted`; `crates/bootstrap/src/task_tool/updates.rs`: `a_child_of_v9_1_1_still_finishes_its_calls_with_their_output` (the additive `sven.result_shown` update) | A parent only ever spawns its own release, so no N-1 pairing exists; a configured older external child is refused fail-closed by design |
| Remote catalog (`ListCatalog`, `Catalog`, `CatalogChanged`, `SendInput.invoke`, `Invoked`; capabilities `catalog`, `invoke`) | servers (remote-control hosts' server), the ACP front | `crates/control/src/lib.rs`: `the_catalog_on_the_wire_is_only_added` (an input of v11.0.0 without `invoke` parses as before) | The host answers `ListCatalog` only when asked; a server sends it and `invoke` only to a host that announced the capability. No recorded server session replayed whole |
| Remote inbox (`ListInbox`, `RejectInstinct`, `Inbox`; capability `inbox`) | servers (remote-control hosts' server) | `crates/control/src/lib.rs`: `the_inbox_on_the_wire` | Only added; a server sends them only to a host that announced `inbox`. An older host never sees them |
| Remote host capabilities (`x-sven-capabilities`) | servers (remote-control hosts' server) | `crates/control/src/lib.rs`: `a_host_still_offers_every_capability_v8_offered_but_the_retired_ones` | The server's reading of the header is tested in the server's repository |
| Remote command stream, events, `/api/workspace/*` | servers (remote-control hosts' server) | `crates/control/src/lib.rs`: `a_mode_an_older_client_names_is_ignored`; `crates/control/src/remote.rs`: `a_server_command_stream_parses` (a pre-`history` session still parses), `discovery_ignores_fields_it_does_not_know`, `an_upload_of_v9_parses_and_status_is_only_added` (activity events and `status` only added); `trace_context_is_only_added_to_inputs_and_uploaded_events` (`traceparent`/`tracestate` on `send_input` and on uploaded events only added); `crates/control/src/activity_tests.rs`: `activity_and_status_are_spelled_as_a_server_reads_them`, `a_later_releases_activity_still_parses` | No recorded v8 server session replayed whole |
| Usage report (`environment/usage`) | servers (remote-control hosts' server) | `crates/remote/src/usage.rs`: `a_server_with_no_such_endpoint_ends_the_reporting_for_the_run` (new host, older server) | none |
| Presence (`{control_url}/presence`, capability `presence`) | servers (remote-control hosts' server) | `crates/control/src/presence.rs`: `a_renewal_and_a_disconnect_are_spelled_as_the_server_reads_them`, `a_grant_and_a_refusal_parse_as_the_server_writes_them`; `crates/remote/src/presence/tests.rs`: `an_older_server_or_a_refused_key_ends_it_without_a_goodbye` (new client, older server) | The server's reading is tested in the server's repository |
| Trajectories (ATIF), session store, goal records | the next sven, analysis tools | `crates/atif/tests/it/spec_roundtrip.rs`, `sven_records.rs` (round trips of the current writer); `served_prompt_strict.rs`: `a_trajectory_of_the_previous_release_stays_valid_and_only_the_strict_check_refuses_it` (a v9.1.1 rewrite step) | No trajectory or session recorded by a released sven is stored as a fixture; add one from the next release's output and load it from then on |
| Conversation journal (`sven-journal`: `journal.jsonl` lines, entry kinds, the `answer_id` envelope field) and its upload (`{control_url}/journal`, `journal_append`, capability `journal`) | the next sven, a server that stores journals, analysis tools | `crates/journal/tests/journal.rs`: `a_kind_of_a_later_release_is_skipped_and_this_releases_entries_read_as_recorded`; `crates/journal/tests/request_context.rs`: `the_entry_is_spelled_as_documented` (the kind `request_context`, only added); `crates/journal/tests/loop_entries.rs`: `an_accepted_revision_of_before_reads_and_one_of_now_carries_who_and_what`, `a_message_written_before_origins_existed_reads_with_none`, `an_origin_of_a_later_release_reads_as_unknown_not_as_an_error` (the kinds `loop_revision_accepted`, `loop_filled`, `loop_verdict`, the message `origin` and the `source_digest` and `result` fields, only added); `crates/journal/tests/journal.rs`: `a_thread_opened_entry_reads_back_and_an_older_reader_skips_it` (the kind `thread_opened`, only added); `crates/journal/tests/versions.rs`: `the_kinds_are_read_back_and_a_later_kind_beside_them_is_still_skipped` (the kinds `version_started` and `entries_withdrawn`, only added, capability `journal-versions`); `crates/journal/tests/facts.rs`: `a_message_of_before_reads_with_none_of_the_facts_of_a_server`, `the_facts_of_a_server_are_spelled_as_documented`, `a_move_by_a_later_kind_of_asker_reads_as_unknown` (the message fields `by`, `files`, `mentions`, the `turn_ended` field `context` and the kinds `approval_details` and `conversation_moved`, only added, capability `journal-facts`); `crates/journal/tests/upload.rs`: `every_entry_names_the_answer_it_belongs_to_through_steering_to_the_turns_end` (a line without `answer_id` reads as naming none); `crates/control/src/remote.rs`: `a_journal_batch_has_the_shape_a_server_reads_and_skips_kinds_it_does_not_know`, `a_journal_append_parses_as_a_server_sends_it`, `a_servers_journal_page_and_receipt_parse` (an unknown refusal reason reads as `unknown`); `crates/remote/src/host/tests/journal_upload.rs`: `a_server_without_journals_ends_the_upload_for_the_run` (new host, older server). A loop run's records go to `{control_url}/journal/payloads/{digest}` and `run_ended` adds `trajectory` and `audit` (`crates/control/src/remote.rs`: `a_runs_records_go_to_the_payload_endpoint_and_its_end_names_them`: an end without them reads and writes as before; one the server cannot take is still named and sent later, `crates/remote/src/host/tests/loop_commands/records.rs`). Every stored content goes there, over 16 MiB in parts (`.../parts/{offset}`): `crates/remote/src/host/tests/stored_content.rs`: `a_server_without_parts_gets_what_fits_and_the_rest_waits_whole` (new host, older server) | From the next release on, load a journal this release wrote as a fixture |
| Export of a person's conversations (`{control_url}/export/conversations...`) | servers that keep journals | `crates/control/src/export.rs`: `the_answers_parse_as_a_server_writes_them`; `crates/remote/src/export_tests.rs`: `an_older_server_is_said_to_have_no_export` (new client, older server) | First release: no previous client to replay |
| Loop commands (`loop_command`, capability `loops`) and the `state` of `command_accepted`/`command_refused` | servers that keep loops | `crates/control/src/loops.rs`: `loop_commands_parse_as_a_server_sends_them`, `gate_answers_and_goal_controls_parse_as_a_server_sends_them`, `an_action_of_a_later_release_reads_as_unknown` (refused and recorded, not dropped); a server sends them only to a host that says `loops`. The actions of a conversation's own loop (`open`, `start` with no revision, `fill`, `rerun`, `keep_stale`, `stop_step`, `close`, `save`, `library`) are sent only to a host that says `conversation-loops`; a host without it never sees them, and one that does not know an action refuses and records it (`crates/control/src/loops.rs`: `the_conversation_loop_actions_parse_and_name_what_they_are_made_against`, `save_and_library_parse_and_need_the_conversation_loops_capability`, `keep_stale_names_a_step_against_the_plan_and_needs_the_capability`, `stop_step_names_a_step_against_the_run_and_needs_the_capability`; `crates/remote/src/host/tests/loop_commands/wire.rs`: `an_action_this_host_does_not_know_is_refused_and_recorded`). A loop step's `tool_needs_approval` adds `run` (`crates/control/src/lib.rs`: `a_shared_turn_asks_every_tool_and_requests_name_their_answer`; a turn's request still names no run, and a server that predates it reads the request as a turn's) | First release: no previous host or server to replay; record this release's commands as fixtures in the next |
| Loop commands and the journal over the host front (`_sven/loop/command`, `_sven/loop/plan_view`, `_sven/journal/read`, `_sven/journal/entry`, notification `_sven/journal/appended`) | editors | `crates/acp/tests/host_loops.rs`: `an_editor_runs_a_loop_and_every_front_is_told_its_journal`, `an_editor_answers_the_gate_a_run_waits_at_and_the_run_goes_on`, `malformed_loop_and_journal_requests_are_refused` (literal requests as an editor writes them); a client uses them only when `sven.extensions` lists them | First release: no previous editor to replay; record this release's requests and answers as fixtures in the next |
| Plan view (`sven-plan-view/1`, `compile --format plan-view`) and edit operations (`harness_edit::EditOp`, its answers) | graphical clients, servers that keep loops | `crates/harness-spec/tests/plan_view_schema.rs` pins the schema to the types; `tests/it/edit.rs` reads operations from literal JSON and pins the stale rule (two edits from one revision) | First release: no previous release to replay; record this release's view and operations as fixtures in the next |
| The loop package (`packages/loop`, `@swedishembedded/sven-loop`: its functions and components) | graphical clients | `packages/loop/test/*.test.js` (`make test/loop`) pin the current API | First release: no previous package to replay; versioned with sven, so a client pins the sven version it was written against |
| Configuration files | users, the next sven | `make generate` config goldens pin the current schema | No previous-release config is loaded as a fixture |

**Retired: the served-run protocol.** `sven harness work` and
`sven_control::work` (a worker that fetched a run's descriptor and reported
heartbeats, commits and a finish) are removed without a deprecation period:
the one server that used them moves in the same release train. From this
release a server runs a loop only with the loop commands of a host that says
`loops` (`start`, `pause`, `resume`, `cancel`, `edit`, `steer`, `answer_gate`,
`goal`, `resolve`; `sven rc --hosted` for a disposable machine). The old
command now fails as an unknown subcommand; there is no shim.
