// Copyright (c) 2026 Martin Schröder <info@swedishembedded.com>
//
// SPDX-License-Identifier: Apache-2.0
//
// Shared inputs of the package's tests: a loop with a check, a for_each
// with a body, and the built module, initialized from its bytes as a
// consumer without fetch does.

import { readFileSync } from "node:fs";
import { fileURLToPath } from "node:url";

export const DIST = fileURLToPath(new URL("../dist/", import.meta.url));

export const DOCUMENT = `api_version: "2"
name: shared
execution:
  limits: { model_turns: 20 }
gates:
  test: { command: [sh, test.sh], timeout: 30 }
workflow:
  - name: plan
    task: "Plan the change, then list the files."
  - name: implement
    task: "Implement {{ tasks.plan.output }}."
    verify: [test]
  - name: sweep
    for_each: { source: { json: { file: files.json, pointer: /items } }, id: path }
    do:
      - name: tidy
        task: "Tidy {{ item.path }}."
      - name: lint
        task: "Lint {{ item.path }} after {{ tasks.plan.output }}."
`;

export const bundle = (document = DOCUMENT) => ({ document });

export async function loadModule() {
  const loop = await import(new URL("index.js", `file://${DIST}`).href);
  await loop.init(readFileSync(`${DIST}sven_loop_wasm_bg.wasm`));
  return loop;
}

/** A journal line as a host writes it. */
export const entry = (seq, body) => ({
  conversation: "c1",
  thread: "main",
  seq,
  writer: { kind: "host", id: "h1" },
  at_ms: 1766000000000,
  body,
});
