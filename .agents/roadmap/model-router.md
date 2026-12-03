<!-- SPDX-License-Identifier: CC-BY-4.0 -->
<!-- Copyright (c) 2026 Martin Schröder <info@swedishembedded.com> -->

# model-router

Scope: Routing a request to models beyond the session language model (image, speech, video and other brain-served models).

## Status

Goal: a model brain gains tomorrow is reachable from sven today, whatever
the transport, without growing the per-request tool payload. Built (see
`docs/internals/media-artifacts.md`, `docs/reference/tools.md`):
`sven_model_drivers::invoke` and `::video`; the `models`, `model_schema` and
`run_model` tools over chat, image, speech, transcription, audio and video
(video as a durable job named by the digest of its request, so a restart
pays nothing twice); outputs named by handle (`ArtifactRef`), kept across
turns and restarts; `task` taking `inputs` and returning a child's artifacts;
`attach_file`; hosted sub-agents held to their allow list. Harnesses make
multi-shot films (`samples/harnesses/short-film`, `tests/harness_media.rs`).
TUI dictation ships separately (`crates/tui/src/voice/`).

## Not started (outside this release)

- **Voice through the router**: push-to-talk transcription routed to an ASR
  model, the transcript landing editable in the input box; speech synthesis
  round-tripped through a configured role (needs a TTS checkpoint pulled).
- **Tool bundles**: bundles named in persona frontmatter and by
  `task(bundles=...)`, replacing the dead `ToolSetProfile`; an asynchronous
  `shell` so an agent can start long work and return to it. The bats suite in
  `tests/e2e/basic/` pins headless output as a contract and must survive.
- **Films**: shot continuity from the previous shot's last frame, a judged
  shot check by a vision model, shots rendered concurrently, joining clips
  encoded differently, transitions and a sound track.
- Visual grounding, when it returns, as an action call rather than a CLI
  shell-out. Brain's generic HTTP substrate (verbs as projections, modality
  metadata on `/models`) is brain's work; whether it takes one key or a key
  per dialect is undecided.
