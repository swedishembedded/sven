<!-- SPDX-License-Identifier: CC-BY-4.0 -->
<!-- Copyright (c) 2026 Martin Schröder <info@swedishembedded.com> -->

# android-ui-test

Scope: Android UI-test workflows: the `android` tool (`sven-tools-android`), the `ui-test` mode and `sven agent-dispatch`.

## Status

Built: device control (`sven-tools-android`), the `UiTestMachine`
(`crates/machines/src/machines/ui_test/`) that compiles a natural-language
test into steps and drives them through the `android` tool's accessibility
tree, and `sven agent-dispatch` (`crates/bootstrap/src/ui_test_dispatch.rs`),
which a dispatching host drives through a full flow including a pause for a
human action and a resume from another process. Fixed from real use: a host's
device id is not an ADB serial (the serial resolves through device selection
with a single-device fallback), an app-name hint is not a package name, and a
host may declare the apps a device runs (`UiTestDevice::apps`), which a hint
resolves against first. `current_app` works on Android 15. Sven names no
particular dispatching host.

## Needs a GPU run or hardware

- A real-device and real-checkpoint pass through `sven agent-dispatch`
  (`crates/bootstrap/tests/it/live_ui_test_dispatch.rs` skips without one).

## Not started (outside this release)

- A step is verified by its tool call's own success, not by an independent
  re-screenshot after the action.
- `swipe` takes only the four cardinal directions; no cancellation handling
  (`Event::UserCancelled`).
- Visual grounding (`sven-tools-ground` was removed unwired) returns with its
  first caller, as a provider.
