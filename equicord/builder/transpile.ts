// SPDX-License-Identifier: GPL-3.0-or-later
// TypeScript/JSX -> CommonJS with sucrase, the import hoist that keeps ES semantics, and the
// parameter list every module function receives (shared by the dry run and the emitted plugin).

import { transform } from "sucrase";
import { LOCAL_NAMES } from "../shim/locals";
import { RAW } from "./resolve";


// Sucrase rewrites each import in place (it keeps line numbers), but ES imports are hoisted:
// Equicord code like `export const Native = getNative();` above its `import { getNative }`
// works under esbuild and would read an unassigned var here. Move the import statements
// (blanked in place, so line numbers hold) to the top, after the __esModule marker so a cycle
// partner that requires this module mid-way still sees an ES module.
const IMPORT_STMT_RE =
  /var _\w+ = (?:_interopRequire\w+\()?require\('[^']+'\)\)?;|var _\w+ = _interopRequire\w+\(_\w+\);|(?<=^|\n)[ \t]*require\('[^']+'\);/g;
const ES_MARKER = 'Object.defineProperty(exports, "__esModule", {value: true});';
// Function declarations (statement position: first on their line). Only the ones sucrase
// writes a module-level `exports.x = name;` for matter, and those are module-level bindings.
const TOP_FUNCTION_RE = /(?<=^|\n)[ \t]*(?:async )?function\*? ?([A-Za-z_$][\w$]*)\s*\(/g;
// Sucrase's export assignment for a declaration: on its own line, or right after the body.
const EXPORT_ASSIGN_RE = /(?<=^|\n|\} )exports\.([A-Za-z_$][\w$]*) = ([A-Za-z_$][\w$]*);/g;
// Sucrase's copy of an imported binding it re-exports (`import { Q } from "./q"; export { Q };`
// gives `exports.Q = _q.Q;`). ES re-exports are live bindings; this copy is taken once, so a
// cycle partner that has not finished yet would leave it undefined for good. `export default Q`
// is written `exports. default = ...` (a one-time value in ES too) and does not match.
const REEXPORT_RE = /(?<=^|\n|[;}] |[ \t])exports\.([A-Za-z_$][\w$]*) = (_[\w$]*)\.([A-Za-z_$][\w$]*);/g;
// Sucrase writes an anonymous `export default function () {}` as an assignment of a function
// expression, which runs in place. In ES it is a hoistable declaration (bound before any module
// of a cycle runs, named "default"), so it is rewritten into a named declaration below.
const ANON_DEFAULT_RE = /(?<=^|\n|;)([ \t]*)exports\. default = (async )?function(\*?) ?\(/;
const ANON_DEFAULT_NAME = "__default$";
// The var a hoisted import statement binds.
const IMPORT_VAR_RE = /^var (_[\w$]*) = /;
// Sucrase's `export * from "./q"` copies the names q has *now*. The module records the call so
// the linker can run it again once every module finished (ES links star exports up front).
const STAR_EXPORT_RE = /\b_createStarExport\((_[\w$]*)\);/g;

function lineAt(text: string, offset: number): number {
  let n = 0;
  for (let i = text.indexOf("\n"); i >= 0 && i < offset; i = text.indexOf("\n", i + 1)) n++;
  return n;
}

const escapeRe = (s: string) => s.replace(/[$]/g, "\\$");

/**
 * Hoists sucrase's import statements, and the export assignments of top-level function
 * declarations (ES binds those before any module of a cycle runs, so a cycle partner may call
 * them at its top level). `src` is the original source: a bare `require('x');` line is only an
 * import when that line of the source is one (sucrase keeps line numbers), so the same text
 * inside a template literal stays where it is.
 */
export function hoistImports(js: string, src?: string): string {
  const srcLines = src?.split("\n");
  const functions = new Set<string>();
  for (const m of js.matchAll(TOP_FUNCTION_RE)) functions.add(m[1]);
  // A name also bound by const/let/var/class at the top is not (only) a hoisted function.
  for (const name of [...functions]) {
    if (new RegExp(String.raw`(?:^|\n)\s*(?:const|let|var|class)\s+${escapeRe(name)}(?![\w$])`).test(js)) functions.delete(name);
  }
  const hoisted: string[] = [];
  let body = js.replace(IMPORT_STMT_RE, (m: string, offset: number) => {
    if (srcLines && m.trimStart().startsWith("require(")) {
      const line = srcLines[lineAt(js, offset + m.length - m.trimStart().length)];
      if (line === undefined || !/^\s*import\b/.test(line)) return m;
    }
    hoisted.push(m.trim());
    return "";
  });
  const importVars = new Set<string>();
  for (const h of hoisted) {
    const m = IMPORT_VAR_RE.exec(h);
    if (m) importVars.add(m[1]);
  }
  const live: string[] = [];
  if (importVars.size) {
    body = body.replace(REEXPORT_RE, (m: string, key: string, obj: string, name: string) => {
      if (!importVars.has(obj)) return m;
      live.push(
        `Object.defineProperty(exports, ${JSON.stringify(key)}, {enumerable: true, configurable: true, get: function () { return ${obj} == null ? void 0 : ${obj}[${JSON.stringify(name)}]; }});`,
      );
      return "";
    });
    body = body.replace(STAR_EXPORT_RE, (m: string, obj: string) =>
      importVars.has(obj)
        ? `${m}(module.__stars || (module.__stars = [])).push(function () { _createStarExport(${obj}); });`
        : m,
    );
  }
  const exportsFirst: string[] = [];
  if (!functions.has(ANON_DEFAULT_NAME) && ANON_DEFAULT_RE.test(body)) {
    body = body.replace(ANON_DEFAULT_RE, (_m: string, indent: string, isAsync: string | undefined, star: string) =>
      `${indent}${isAsync ?? ""}function${star} ${ANON_DEFAULT_NAME}(`);
    exportsFirst.push(
      `Object.defineProperty(${ANON_DEFAULT_NAME}, "name", {value: "default", configurable: true});exports.default = ${ANON_DEFAULT_NAME};`,
    );
  }
  if (functions.size) {
    body = body.replace(EXPORT_ASSIGN_RE, (m: string, _key: string, name: string) => {
      if (!functions.has(name)) return m;
      exportsFirst.push(m);
      return "";
    });
  }
  if (!hoisted.length && !exportsFirst.length) return js;
  const marker = js.includes(ES_MARKER) ? ES_MARKER : "";
  return `"use strict";${marker}${exportsFirst.join("")}${live.join("")}${hoisted.join("")}\n${body}`;
}

/**
 * Runs the star exports the evaluated modules recorded (see STAR_EXPORT_RE) until none adds a
 * name: after the whole graph ran, so names a cycle partner defined late are exported too.
 * The emitted linker (emit.ts) inlines the same loop.
 */
export function finishStarExports(modules: Iterable<{ exports: unknown; __stars?: (() => void)[] }>): void {
  const list = [...modules].filter((m) => m.__stars?.length);
  for (let pass = 0; pass < 8; pass++) {
    let before = 0;
    let after = 0;
    for (const m of list) before += Object.keys(m.exports as object).length;
    for (const m of list) for (const f of m.__stars!) f();
    for (const m of list) after += Object.keys(m.exports as object).length;
    if (after === before) return;
  }
}

/** One source file -> CommonJS module body. JSON becomes `module.exports = <json>`. */
export function transpile(path: string, code: string): string {
  if (path.startsWith(RAW)) {
    // Equicord's file:// import: the file's text as the default export.
    return `module.exports = {__esModule: true, default: ${JSON.stringify(code)}};`;
  }
  if (/\.json$/.test(path)) {
    const text = code.charCodeAt(0) === 0xfeff ? code.slice(1) : code;
    return `module.exports = ${JSON.stringify(JSON.parse(text))};`;
  }
  const transforms: ("typescript" | "jsx" | "imports")[] = /\.[jt]sx$/.test(path)
    ? ["typescript", "jsx", "imports"]
    : ["typescript", "imports"];
  return hoistImports(
    transform(code, {
      transforms,
      filePath: path,
      jsxPragma: "React.createElement",
      jsxFragmentPragma: "React.Fragment",
      // QuickJS already runs ES2023 (optional chaining, class fields, ...), so skip those passes.
      disableESTransforms: true,
      production: true,
    }).code,
    code,
  );
}

// Equicord's build-time defines, as Phoenix would see them (a web-like client, no native side).
export const DEFINE_LITERALS: Record<string, boolean | number | string> = {
  IS_WEB: true,
  IS_EXTENSION: false,
  IS_USERSCRIPT: false,
  IS_STANDALONE: true,
  IS_UPDATER_DISABLED: true,
  IS_DEV: false,
  IS_REPORTER: false,
  IS_COMPANION_TEST: false,
  IS_ANTI_CRASH_TEST: false,
  IS_DISCORD_DESKTOP: false,
  IS_VESKTOP: false,
  IS_EQUIBOP: false,
  VERSION: "cindercord",
  BUILD_TIMESTAMP: 0,
};
// Defines that are objects on desktop; the catch-all stub here.
export const DEFINE_STUBS = ["Vencord"];
// VencordNative is Equicord's web stub instead (shim/native.ts): `pluginHelpers` is empty, so
// plugins take their web fallback.
export const NATIVE_PARAM = "VencordNative";

/**
 * Parameters of every module function, in order:
 * require, module, exports, React, the define literals, the define stubs, VencordNative, then
 * the locals (fetch, console, timers, URL, URLSearchParams, crypto).
 */
export const MODULE_PARAMS: string[] = [
  "require", "module", "exports", "React",
  ...Object.keys(DEFINE_LITERALS), ...DEFINE_STUBS, NATIVE_PARAM, ...LOCAL_NAMES,
];

/**
 * A module body as the statement inside its module function. The code runs in an inner
 * function so its own top-level `const`/`let`/`class` may reuse a parameter name
 * (`const { VencordNative } = window;` is a SyntaxError right in the parameter scope).
 */
export function wrapBody(js: string): string {
  if (WRITES_FUNCTION_PROTOTYPE.test(js)) return `(function(Function){\n${js}\n})(__functionView);`;
  return `(function(){\n${js}\n})();`;
}

// A module that defines or assigns properties on Function.prototype (a webpack-runtime trap)
// gets the locals' `__functionView` as its `Function`: the shared built-ins are frozen, so the
// writes go to a prototype of the plugin's own (see locals.ts).
const WRITES_FUNCTION_PROTOTYPE =
  /\b(?:Object|Reflect)\.(?:defineProperty|defineProperties|setPrototypeOf)\(\s*Function\.prototype\b|\bFunction\.prototype(?:\.[A-Za-z_$][\w$]*|\[[^\]\n]*\])\s*(?:[-+*/%&|^]|\*\*|<<|>>>?|&&|\|\||\?\?)?=(?!=)/;
