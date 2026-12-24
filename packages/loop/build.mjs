// Copyright (c) 2026 Martin Schröder <info@swedishembedded.com>
//
// SPDX-License-Identifier: Apache-2.0
//
// Builds the package's dist/ from src/ and the wasm-bindgen output in wasm/
// (`make build/loop` makes that first). The JavaScript is bundled as ES
// modules; yjs and react stay imports, so the application's one copy is
// used (a Preact application resolves react to preact/compat).

import { copyFileSync, mkdirSync, rmSync } from "node:fs";
import { fileURLToPath } from "node:url";

import * as esbuild from "esbuild";

const here = (path) => fileURLToPath(new URL(path, import.meta.url));

rmSync(here("dist"), { recursive: true, force: true });
mkdirSync(here("dist"));
await esbuild.build({
  entryPoints: { index: here("src/index.js"), components: here("src/components/index.js") },
  outdir: here("dist"),
  bundle: true,
  format: "esm",
  platform: "neutral",
  target: "es2022",
  external: ["yjs", "react"],
  legalComments: "inline",
  logLevel: "warning",
});
copyFileSync(here("wasm/sven_loop_wasm_bg.wasm"), here("dist/sven_loop_wasm_bg.wasm"));
copyFileSync(here("src/styles.css"), here("dist/styles.css"));
copyFileSync(here("../../LICENSE"), here("LICENSE"));
