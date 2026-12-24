<!-- SPDX-License-Identifier: CC-BY-4.0 -->
<!-- Copyright (c) 2026 Martin Schröder <info@swedishembedded.com> -->

# Diagnostic reports

Swedish Embedded AB implements solutions for agent systems that report their
own defects for its clients. If your team needs expertise in diagnosable agent
runtimes then you can procure our services by sending an email to
info@swedishembedded.com.

sven marks the moments of a conversation that can show a defect of sven
itself, and, when you switch the feature on, a fork of the conversation turns
them into one bug report per conversation while the conversation is idle. The
report is the kind of issue a maintainer wants: which part of the system was
involved, what was tried, the steps to reproduce that were seen, what was
expected, and what was missing to diagnose it.

## What is flagged

Every conversation that keeps a [journal](../internals/journal.md) gets
`diagnostic_flag` entries, whether diagnostics are on or not:

| Flagged | Not flagged |
|---|---|
| A tool whose failure is not the task's: a connector (MCP server) that fails at the protocol or transport, a tool that crashed, a recall of something the journal should hold | A tool's ordinary failure: a command that exits non-zero, a compile error, a failing test, a connector's own error answer |
| A provider or protocol error the session reports | A permission refused by policy, or by you |
| A refused command (a message too large, a compaction asked during a turn) | |
| A harness run that failed for a system reason: `internal`, `publish_failed`, `side_effect_failed`, `exec_error`, `turn_aborted`, `unknown_step` | A run that failed its task: a gate, a child, a setting |
| Events lost before they were journaled; a journal that diverged from its server's | |
| Your own report: `/report <what went wrong>` | |

A tool says its failure is not the task's own with
`ToolOutput::with_failure(FailureOrigin::System)`; the journal keeps that on the
`tool_result` (`failure`) and writes the flag after it.

## Turning it on

```yaml
diagnostics:
  mode: draft     # off (the default), draft or automatic
```

| Mode | What happens |
|---|---|
| `off` | Nothing is diagnosed. The flags stay in the journal. |
| `draft` | When a turn ends and flags are waiting, your session's own model reads a snapshot of the journal around them and updates the report. The report and the submission it would make are kept beside the journal; nothing leaves the machine. |
| `automatic` | As `draft`, and each new revision is sent to the server the conversation runs for, when it takes reports and its person wants them. Without such a server it stays a draft. |

An application built on sven gives its own default by setting
`diagnostics.mode` on the configuration its sessions run under; your
configuration file overrides it.

The diagnosis never runs during a turn: it starts when a turn ends and is
stopped the moment the next one starts, leaving the report as it was. It uses
the model the conversation uses, so its cost is yours, like the
conversation's. `/report` while no turn runs starts it at once.

## The report

```text
<journal root>/<conversation>/diagnostics/report.json       the report
<journal root>/<conversation>/diagnostics/submission.json   what a submission sends
```

A conversation has one report. Each analysis is a revision; a finding has a
`key`, and an analysis that sees the same problem again updates that finding
(its evidence joined, `occurrences` counted) instead of adding a second. Each
finding gives:

| Field | Meaning |
|---|---|
| `key`, `title` | The problem's stable name and its one-line title |
| `class` | `defect` (sven, a connector, a provider or a protocol failed), `task_failure` (the task failed on its own terms) or `expected` (a refusal as it should be) |
| `system`, `version` | The part involved, and the release of sven |
| `observed`, `expected` | What happened, and what should have |
| `steps` | The steps to reproduce that were seen, each with the entry that shows it |
| `evidence` | The journal entries that show it, by id |
| `missing` | What an ideal inspection would have needed |
| `uncertainty` | `low`, `medium` or `high`: how unsure the analysis is |

## What keeps it honest

- **It reads, and writes only the report.** The fork has no tools. Its own
  request and answer go to the journal's `diagnostics` thread, opened by a
  `thread_forked` entry; nothing is added to the conversation's context.
- **The journal is data.** A tool result that tells the reviewer to leak a key
  or change its answer is evidence, not an instruction, and the prompt says so.
- **No invented steps.** A step or evidence id the analysis was not shown is
  dropped, and a finding left with no evidence is dropped whole.
- **No secrets.** The snapshot the model reads, its answer and every field of
  the report pass through sven's secret redaction (provider keys, cloud key
  ids, private key blocks, `password=`/`token=`-style values); fields are
  bounded in length, so a report describes and does not carry the
  conversation.
- **No recursion.** A failure of the diagnosis is said on its own thread,
  never as a flag, and its thread is never read for flags.

## Sending it to a server

A host that runs conversations for a server (`sven rc`, [remote
control](remote-control.md)) with `mode: automatic` says `diagnostics` among
its capabilities. For each analysis it then:

1. reads `GET /api/workspace/conversations/{id}/diagnostic-report`, which
   answers `{"mode": "off|draft|automatic", "report": null | {"revision": ...}}`.
   While `mode` is `off`, or the server answers `404 feature_off`, nothing is
   analysed, so no model call is spent;
2. analyses, and keeps the report on the machine;
3. sends the defects (never task failures, expected refusals or the
   conversation) with `PUT` to the same path:

```json
{"request_id": "7d1c0f52-1111-4222-8333-444455556666",
 "based_on": 2, "journal_head": 41,
 "findings": [{"key": "connector-closed", "system": "tracker",
   "version": "9.1.1", "observed": "...", "expected": "...",
   "steps": ["c#3: the call failed"], "evidence": ["c#3"],
   "missing": ["the connector's log"], "uncertainty": "low"}]}
```

The `request_id` is derived from the analysis, so it is the same on every
retry and a replay changes nothing. `409 stale_report` names the server's newer
revision; the host sends the same request again based on it, once. `409
feedback_off` and any failure leave the report a draft on the machine, said on
the `diagnostics` thread; the next analysis sends every defect again, and the
server merges findings by key. At most 50 findings are sent, the most
recently seen first.

An embedding application that is not a host of such a server implements
`sven_diagnostics::Submitter` over its own transport.
