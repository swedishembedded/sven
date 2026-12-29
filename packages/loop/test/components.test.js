// Copyright (c) 2026 Martin Schröder <info@swedishembedded.com>
//
// SPDX-License-Identifier: Apache-2.0
//
// Spec (UI-3, UI-4, UI-5): the rendering components are presentational
// (data in, callbacks out) and serve React and Preact alike. A loop with
// many items is one node until it is opened; execution and data edges are
// told apart; the message input says where a message goes.

import assert from "node:assert/strict";
import { readFileSync } from "node:fs";
import { test } from "node:test";

import * as esbuild from "esbuild";
import { Window } from "happy-dom";
import { createElement } from "react";
import { renderToString } from "react-dom/server";

import { DIST, bundle, entry, loadModule } from "./fixtures.js";

const loop = await loadModule();
const components = await import(new URL("components.js", `file://${DIST}`).href);
const { view } = loop.planView(bundle());
const step = (id) => view.nodes.find((n) => n.id === id).steps[0];
const runState = loop.projectRun(view, [
  entry(1, { kind: "run_started", run: "r1", plan_digest: view.plan_digest, input_digest: "i" }),
  entry(2, { kind: "step_started", run: "r1", step: step("plan"), primitive: "agent" }),
  entry(3, { kind: "attempt_ended", run: "r1", step: step("plan"), outcome: "failed", reason: "boom" }),
]);

test("the layout keeps a loop one node until it is opened", () => {
  const closed = components.layoutPlan(view, { expanded: [] });
  const ids = closed.nodes.map((n) => n.id);
  assert.ok(ids.includes("sweep"));
  assert.ok(!ids.includes("tidy"), "the body of a closed loop is not drawn");
  assert.equal(closed.nodes.find((n) => n.id === "sweep").collapsed, true);
  assert.ok(closed.edges.every((e) => ids.includes(e.from) && ids.includes(e.to)));

  const open = components.layoutPlan(view, { expanded: ["sweep"] });
  const sweep = open.nodes.find((n) => n.id === "sweep");
  const tidy = open.nodes.find((n) => n.id === "tidy");
  assert.equal(sweep.collapsed, false);
  assert.ok(tidy.y > sweep.y && tidy.y + tidy.height <= sweep.y + sweep.height, "the body is inside its loop");
  assert.ok(open.edges.some((e) => e.kind === "data" && e.from === "plan" && e.to === "lint"));
  assert.ok(open.edges.some((e) => e.kind === "execution"));
});

test("a step that runs a command is drawn in its place like any other", () => {
  const document = `api_version: "2"
name: commands
execution:
  limits: { model_turns: 5 }
workflow:
  - name: acquire
    command: { run: fetch-it, timeout: 60 }
  - name: read
    task: Read it.
`;
  const drawn = loop.planView(bundle(document));
  assert.ok(drawn.ok, JSON.stringify(drawn));
  const { nodes, edges } = components.layoutPlan(drawn.view);
  assert.equal(nodes.find((n) => n.id === "acquire")?.kind, "command");
  assert.ok(edges.some((e) => e.kind === "execution" && e.from === "acquire" && e.to === "read"));
});

test("the published types name every kind of node the engine sends", () => {
  const read = (path) => readFileSync(new URL(path, import.meta.url), "utf8");
  const kind = JSON.parse(read("../../../crates/harness-spec/schema/plan-view.schema.json")).$defs.NodeKind;
  const sent = (kind.enum ?? kind.oneOf.flatMap((one) => one.enum ?? [one.const])).toSorted();
  const typed = read("../types/plan-view.d.ts").match(/export type NodeKind =([^;]+);/)[1];
  assert.deepEqual([...typed.matchAll(/"(\w+)"/g)].map((m) => m[1]).toSorted(), sent);
});

test("React renders the graph, the inspector, the diff and the destination", () => {
  const graph = renderToString(createElement(components.LoopGraph, { view, runState, expanded: ["sweep"] }));
  assert.match(graph, /data-node="plan"[^>]*data-status="failed"/);
  assert.match(graph, /data-node="tidy"/);
  assert.match(graph, /class="sven-loop-edge sven-loop-edge-data"/);
  assert.match(graph, /class="sven-loop-edge sven-loop-edge-execution"/);
  assert.match(graph, />End<\/text>/, "the end has a name a person knows");
  assert.doesNotMatch(graph, />\$success</);

  const node = view.nodes.find((n) => n.id === "plan");
  const inspector = renderToString(
    createElement(components.NodeInspector, { node, state: runState.nodes.plan }),
  );
  assert.match(inspector, /tasks\.plan/);
  assert.match(inspector, /boom/);

  const diff = renderToString(
    createElement(components.RevisionDiffView, {
      diff: { added: ["review"], removed: [], changed: ["plan"], unchanged: ["implement"] },
    }),
  );
  assert.match(diff, /data-change="added"[^>]*>[\s\S]*review/);

  const destination = renderToString(
    createElement(components.MessageDestination, { value: "discussion", running: false, onChange() {} }),
  );
  assert.match(destination, /<input(?=[^>]*value="running_step")(?=[^>]*disabled)[^>]*>/);
  // A change of the plan is an edit, never a destination of a message.
  assert.doesNotMatch(destination, /change_loop|Change the loop/);
  assert.match(destination, /<input(?=[^>]*value="discussion")/);
});

/** The components built for Preact, as a Preact application builds them. */
async function preactComponents() {
  const result = await esbuild.build({
    stdin: {
      contents: `export * from ${JSON.stringify(`${DIST}components.js`)};
        export { render, h } from "preact";`,
      resolveDir: DIST,
    },
    bundle: true,
    write: false,
    format: "esm",
    platform: "neutral",
    nodePaths: [new URL("../node_modules", import.meta.url).pathname],
    alias: { react: "preact/compat", "react-dom": "preact/compat" },
  });
  const code = result.outputFiles[0].text;
  assert.ok(!/from\s*["']react["']/.test(code), "nothing imports React");
  return import(`data:text/javascript;base64,${Buffer.from(code).toString("base64")}`);
}

test("Preact renders the same components, and they report what a person does", async () => {
  const preact = await preactComponents();
  const window = new Window();
  const root = window.document.createElement("div");
  window.document.body.appendChild(root);
  const seen = [];
  preact.render(
    preact.h(preact.LoopGraph, {
      view,
      runState,
      onSelect: (id) => seen.push(["select", id]),
      onToggle: (id) => seen.push(["toggle", id]),
    }),
    root,
  );
  assert.equal(root.querySelector('[data-node="plan"]').getAttribute("data-status"), "failed");
  assert.equal(root.querySelector('[data-node="tidy"]'), null);
  root.querySelector('[data-node="implement"]').dispatchEvent(new window.MouseEvent("click", { bubbles: true }));
  root.querySelector('[data-toggle="sweep"]').dispatchEvent(new window.MouseEvent("click", { bubbles: true }));
  assert.deepEqual(seen, [
    ["select", "implement"],
    ["toggle", "sweep"],
  ]);

  const chosen = [];
  preact.render(
    preact.h(preact.MessageDestination, { value: "discussion", running: true, onChange: (v) => chosen.push(v) }),
    root,
  );
  assert.equal(root.querySelector('input[value="change_loop"]'), null);
  root.querySelector('input[value="running_step"]').dispatchEvent(new window.Event("change", { bubbles: true }));
  assert.deepEqual(chosen, ["running_step"]);
  await window.happyDOM.close();
});

test("a host gives the words of the components, and what it leaves out stays English", () => {
  const html = (element) => renderToString(element);
  const named = html(createElement(components.StatusBadge, { status: "passed", labels: { passed: "Klar" } }));
  assert.match(named, />Klar</);
  assert.match(html(createElement(components.StatusBadge, { status: "failed", labels: { passed: "Klar" } })), />Failed</);

  const graph = html(
    createElement(components.LoopGraph, { view, runState, labels: { status: { pending: "x:väntar", running: "x:körs", passed: "x:klar", failed: "x:fel", retrying: "x:igen", stopped: "x:stopp" }, attempt: (n) => `försök ${n}`, start: { name: "Början", detail: "körningen börjar" } } }),
  );
  assert.match(graph, /Början/);
  assert.match(graph, /körningen börjar/);
  assert.match(graph, /x:/);
  assert.doesNotMatch(graph, /Pending|Failed|Retrying/);

  const inspector = html(createElement(components.NodeInspector, { labels: { nothing: "Inget valt" } }));
  assert.match(inspector, /Inget valt/);
  const diff = html(createElement(components.RevisionDiffView, { diff: { added: ["plan"] }, labels: { added: "Tillagda", heading: (label, count) => `${label}: ${count}` } }));
  assert.match(diff, /Tillagda: 1/);
});
