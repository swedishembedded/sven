// Copyright (c) 2026 Martin Schröder <info@swedishembedded.com>
//
// SPDX-License-Identifier: Apache-2.0
//
// Spec (SL-SPEC-011 D-24, T-07): the browser and the editor rank a host's
// commands exactly as the terminal does, and check a skill file with sven's
// own parser.

import assert from "node:assert/strict";
import { readFileSync } from "node:fs";
import { test } from "node:test";

import { loadModule } from "./fixtures.js";

const loop = await loadModule();

const candidate = (path, origin = "builtin", needs = {}) => ({
  kind: "command",
  origin,
  path,
  name: path,
  description: `the ${path} command`,
  revision: `rev-${path}`,
  needs,
});

test("a page of lines is ranked as the generation's own menu", () => {
  const generation = loop.resolveCatalog(
    [candidate("plan"), candidate("review"), candidate("release/check", "project"), candidate("build", "builtin", { effects: ["execute_shell"] })],
    { effects: ["read_file"], hosted: true },
    3,
  );
  for (const query of ["", "re", "project:", "check"]) {
    const menu = loop.catalogMenu(generation, query);
    const pages = [...loop.catalogMenu(generation, "")].reverse();
    assert.deepEqual(loop.rankCommands(pages, query), menu, query);
  }
  const build = loop.catalogMenu(generation, "").find((line) => line.path === "build");
  assert.equal(build.readiness.state, "unavailable");
  assert.equal(build.readiness.move.kind, "move_to_cloud_environment");
});

// VER-1: the WebAssembly build gives the native build's golden answer.
const GOLDEN = JSON.parse(readFileSync(new URL("../../../crates/catalog/tests/golden/catalog.json", import.meta.url), "utf8"));

test("the catalog gives the native build's golden menus", () => {
  assert.notEqual(GOLDEN.expected, null, "bless the native fixture first");
  const generation = loop.resolveCatalog(GOLDEN.candidates, GOLDEN.facts, GOLDEN.number);
  for (const query of GOLDEN.queries) {
    const lines = loop.catalogMenu(generation, query).map(({ id, qualified, bare, readiness }) => ({ id, qualified, bare, readiness }));
    assert.deepEqual(lines, GOLDEN.expected.menus[query], query);
    const ranked = loop.rankCommands([...loop.catalogMenu(generation, "")].reverse(), query).map((line) => line.id);
    assert.deepEqual(ranked, lines.map((line) => line.id), `ranked ${query}`);
  }
});

test("a skill file is checked by sven's parser", () => {
  assert.equal(loop.parseSkill("---\ndescription: Review a change\n---\nBody").ok, true);
  const refused = loop.parseSkill("---\nname: x\n---\nno description");
  assert.equal(refused.ok, false);
  assert.match(refused.error, /description/);
});
