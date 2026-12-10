// SPDX-License-Identifier: GPL-3.0-or-later
// Builds the Equicord builder for desktop Cindercord into crates/runtime/assets/equicord/builder.js,
// the file the runtime crate embeds with include_str! and evaluates as
//   (function (phoenix) { <file> })   -> returns CindercordBuilder
// The shim prelude (shim/prelude.ts, minified) is built first and put into the builder as a
// string; every plugin the builder writes carries its own copy of it.
// Ported from the phone builder (cc/equicord); this copy targets the desktop runtime's API
// (crates/runtime/phoenix.d.ts) and writes // @platform desktop and // @permissions lines.
//
// usage: npm ci && node build.mjs
//        node build.mjs --check       (fail if the committed builder.js differs from a fresh build)
//        node build.mjs --typecheck   (type check shim + builder against phoenix.d.ts first; needs
//                                      `typescript`, from here or TYPESCRIPT_FROM=<folder with
//                                      node_modules/typescript>)

import { createRequire } from "node:module";
import { existsSync, mkdirSync, readdirSync, readFileSync, writeFileSync } from "node:fs";
import { dirname, join, relative, sep } from "node:path";
import { fileURLToPath } from "node:url";
import { crc32 } from "node:zlib";

const HERE = dirname(fileURLToPath(import.meta.url));
const SHIM = join(HERE, "shim");
const ASSET = join(HERE, "..", "crates", "runtime", "assets", "equicord", "builder.js");

// esbuild from `npm ci` here; ESBUILD_FROM=<folder with node_modules/esbuild> overrides it.
function loadEsbuild() {
  for (const dir of [process.env.ESBUILD_FROM, HERE].filter(Boolean)) {
    try {
      return createRequire(join(dir, "noop.js"))("esbuild");
    } catch {}
  }
  console.error("! esbuild not found: run `npm ci` in this folder, or set ESBUILD_FROM to a folder that has it");
  process.exit(1);
}
const esbuild = loadEsbuild();

// tsc over tsconfig.json (shim, builder and the runtime's phoenix.d.ts), so the shim cannot drift
// from the API it runs on. Returns the error count; throws when typescript is missing.
function typecheck() {
  let ts;
  for (const dir of [process.env.TYPESCRIPT_FROM, HERE].filter(Boolean)) {
    try {
      ts = createRequire(join(dir, "noop.js"))("typescript");
      break;
    } catch {}
  }
  if (!ts) throw new Error("typescript not found: npm i -D typescript here, or set TYPESCRIPT_FROM");
  const config = ts.getParsedCommandLineOfConfigFile(join(HERE, "tsconfig.json"), {}, {
    ...ts.sys,
    onUnRecoverableConfigFileDiagnostic: (d) => {
      throw new Error(ts.flattenDiagnosticMessageText(d.messageText, " "));
    },
  });
  const program = ts.createProgram({ rootNames: config.fileNames, options: config.options });
  const diagnostics = ts.getPreEmitDiagnostics(program);
  for (const d of diagnostics) {
    const text = ts.flattenDiagnosticMessageText(d.messageText, " ");
    if (d.file && d.start !== undefined) {
      const { line, character } = d.file.getLineAndCharacterOfPosition(d.start);
      console.error(`${relative(HERE, d.file.fileName)}(${line + 1},${character + 1}): ${text}`);
    } else console.error(text);
  }
  return diagnostics.length;
}

async function bundleText(options) {
  const r = await esbuild.build({
    bundle: true,
    format: "iife",
    target: "es2021",
    platform: "neutral",
    // neutral has no default main fields; sucrase needs them.
    mainFields: ["module", "main"],
    legalComments: "none",
    minify: true,
    write: false,
    metafile: true,
    logLevel: "warning",
    inject: [join(SHIM, "locals.ts")],
    loader: { ".ts": "ts", ".tsx": "tsx", ".js": "js" },
    ...options,
  });
  return { code: r.outputFiles[0].text, packages: bundledPackages(r.metafile) };
}

// The npm packages whose code ended up in a bundle, by their folder under node_modules.
function bundledPackages(metafile) {
  const found = new Set();
  for (const input of Object.keys(metafile.inputs)) {
    const parts = relative(HERE, join(HERE, input)).split(sep);
    const at = parts.lastIndexOf("node_modules");
    if (at < 0) continue;
    const name = parts[at + 1]?.startsWith("@") ? parts.slice(at + 1, at + 3) : parts.slice(at + 1, at + 2);
    found.add(join(...parts.slice(0, at + 1), ...name));
  }
  return [...found].sort();
}

// The licence of every bundled package, as one block comment, so the notices MIT and Apache-2.0
// ask for travel inside builder.js and with it inside every build that embeds it.
function licenceNotices(packages) {
  const blocks = packages.map((dir) => {
    const meta = JSON.parse(readFileSync(join(HERE, dir, "package.json"), "utf8"));
    const file = readdirSync(join(HERE, dir)).find((name) => /^(licen[cs]e|copying)(\.(md|txt))?$/i.test(name));
    if (!file) throw new Error(`${meta.name} ships no licence file to bundle`);
    const text = readFileSync(join(HERE, dir, file), "utf8").replaceAll("\r\n", "\n").trim().replaceAll("*/", "* /");
    return `${meta.name} ${meta.version} (${meta.license})\n\n${text}`;
  });
  if (!blocks.length) return "";
  return `/*\nThird-party code bundled into this file, with its licences:\n\n${blocks.join("\n\n----\n\n")}\n*/\n`;
}

async function buildPrelude() {
  const { code, packages } = await bundleText({ entryPoints: [join(SHIM, "prelude.ts")], globalName: "__p" });
  if (/\bglobalThis\b/.test(code)) throw new Error("prelude must not touch globalThis");
  // Every plugin the builder writes carries the prelude, which has no room for licence notices.
  if (packages.length) throw new Error(`prelude must not bundle npm packages: ${packages.join(", ")}`);
  return `var __shim=(function(phoenix){${code.trim()}
return __p.shim})(phoenix);`;
}

// Stands for the builder's version while it is bundled; replaced by the real one after.
const VERSION_PLACEHOLDER = "0.0.0+cindercord-version";

// BASE_VERSION from builder/index.ts, "+", and the CRC-32 of the bundled builder with the
// placeholder where the version goes, so any change to what a build emits changes the version
// and installed plugins are offered an update.
function builderVersion(base, code) {
  return `${base}+${(crc32(code) >>> 0).toString(16).padStart(8, "0")}`;
}

async function buildBuilder() {
  const prelude = await buildPrelude();
  const { code: bundled, packages } = await bundleText({
    entryPoints: [join(HERE, "builder", "index.ts")],
    globalName: "__cb",
    define: {
      __CINDERCORD_PRELUDE__: JSON.stringify(prelude),
      __CINDERCORD_VERSION__: JSON.stringify(VERSION_PLACEHOLDER),
    },
  });
  const base = /export const BASE_VERSION = "(\d+\.\d+\.\d+)"/.exec(readFileSync(join(HERE, "builder", "index.ts"), "utf8"))?.[1];
  if (!base) throw new Error("builder/index.ts has no BASE_VERSION");
  const placed = bundled.trim();
  if (!placed.includes(VERSION_PLACEHOLDER)) throw new Error("the bundled builder does not use __CINDERCORD_VERSION__");
  const version = builderVersion(base, placed);
  const code = placed.replaceAll(VERSION_PLACEHOLDER, version);
  // The runtime reads this first line without running the builder, to know its version.
  return `// @builder-version ${version}\n${licenceNotices(packages)}${code}\nvar CindercordBuilder=__cb.CindercordBuilder;\nreturn CindercordBuilder;\n`;
}

const check = process.argv.includes("--check");
try {
  if (process.argv.includes("--typecheck")) {
    const errors = typecheck();
    if (errors) throw new Error(`type check: ${errors} error(s)`);
    console.log("type check passed");
  }
  const text = await buildBuilder();
  if (check) {
    const current = existsSync(ASSET) ? readFileSync(ASSET, "utf8") : "";
    if (current !== text) {
      console.error("! crates/runtime/assets/equicord/builder.js is out of date: run `node build.mjs`");
      process.exit(1);
    }
    console.log("builder.js is up to date");
  } else {
    mkdirSync(dirname(ASSET), { recursive: true });
    writeFileSync(ASSET, text);
    console.log(`builder -> crates/runtime/assets/equicord/builder.js (${text.length} bytes)`);
  }
} catch (e) {
  console.error(`! builder: ${e.message}`);
  process.exit(1);
}
