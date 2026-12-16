<!--
Copyright (c) 2026 Martin Schröder <info@swedishembedded.com>

SPDX-License-Identifier: Apache-2.0
-->

# Presence and telemetry

What sven tells the server it is signed in to about who is using it and
what its sessions are doing, so the server can count its users and its load.
sven only reports; the server decides. Nothing here opens a port on the
person's machine: every report rides a request the client already makes, with
the key it already holds. No report carries a prompt, an answer, a tool's
name or arguments, a command, a path or an error's wording.

## Client kinds

One function (`ClientKind::of`, `sven-control`'s `presence` module) classes a
run of sven:

| kind | run | a person? |
|---|---|---|
| `cli` | the full-screen UI (`sven`, `sven --resume`, `sven rc attach --tui`) | yes |
| `ide` | `sven acp serve` started by an editor, or `sven rc --acp` | yes |
| `machine` | `sven rc` on a person's own computer | no |
| `environment` | `sven rc --login-file` in an environment a server provisioned | no |
| `hosted` | `sven rc --hosted` | no |
| `non_interactive` | `--headless`, a prompt or workflow on the command line, `sven harness`, a sub-agent | no |

## Presence

The full-screen UI and an editor's agent report the presence of the person at
them, with the key of their computer: the saved sign-in of `sven auth login`.
A run with no saved sign-in (a model provider's own key only) holds no such
key and reports nothing; neither does a sub-agent, nor any non-interactive run.

The client `POST`s to `{control_url}/presence` with that key at once:

```json
{"client": "cli", "instance": "cli-6f1c...", "generation": 4, "activity": true}
```

and again every `renew_seconds` of the answer `{"renew_seconds": 30,
"lease_seconds": 120}`, each wait scattered by up to a fifth either way (held
between 5 s and 10 min whatever the server says). `activity` says the person
used the client since the previous renewal: a key, a paste or a mouse action
in the full-screen UI, anything an editor sent its agent. Renewals, model calls
and other background traffic are never activity. On exit the client sends the
same body with `"disconnect": true` and waits at most 3 s for it to be heard.

| answer | what the client does |
|---|---|
| 200 | renews after `renew_seconds` |
| 409 `obsolete_generation` | starts a new generation and renews at once (three times in a row at most, then stops for the run) |
| 429 `too_many_requests` | waits its `Retry-After` |
| 404, 405 (an older server) | stops until it restarts |
| 401 `not_a_machine_key`, 400 | stops until it restarts |
| a 5xx, or no answer | tries again after the usual interval |

`instance` and `generation` come from a slot the client claims under sven's
state directory (`sven/presence/<client>-<n>.json`, locked while the process
lives): two clients running at once never share an instance, and the next
client in a freed slot, after a crash for example, renews the same instance
with a larger generation, which replaces the dead process's lease at once
rather than leaving it to expire. Without the directory the client renews as a
fresh instance of its own.

A `sven rc` host of a person's own computer says `presence` among its
capabilities when it attaches (`x-sven-capabilities`): the server then knows
the interactive clients of that computer report their own presence. A host of
an environment or a hosted host never says it.

## Compatibility

Every field and capability here is additive. An older server ignores the
capability, answers the presence route with 404 (the client stops for the
run) and ignores event types and batch fields it does not know. An older sven
never calls the route and never says the capability; the server counts its
computer as a client whose people it cannot see.
