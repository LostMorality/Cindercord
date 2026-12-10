// SPDX-License-Identifier: GPL-3.0-or-later
// Finds the require('x') calls of a transpiled module that are real code. Sucrase keeps
// comments and string literals (and turns JSX text into string literals), so the same text in
// a comment, a string or a template literal must not count as an import: esbuild ignores it,
// and here it would fail the build as "not in the release" or download dead files.

export const REQUIRE_RE = /\brequire\(\s*(['"])([^'"]+)\1\s*\)/g;

// Words after which a `/` starts a regex literal rather than a division.
const REGEX_AFTER_WORD = new Set([
  "return", "typeof", "instanceof", "in", "of", "new", "delete", "void", "throw", "case", "do", "else", "yield", "await",
]);
const PUNCT_BEFORE_REGEX = "(,=:[!&|?{};~+-*%<>^";
const isWordChar = (c: string) => /[\w$]/.test(c);

/**
 * Marks which characters of `js` (plain JS) are code: 1 in the mask, 0 inside comments, string
 * literals, template literal text (its `${...}` parts are code again) and regex literals.
 */
export function codeMask(js: string): Uint8Array {
  const n = js.length;
  const mask = new Uint8Array(n);
  // Brace depth at which each open template `${` started.
  const templates: number[] = [];
  let depth = 0;
  // The last significant token: a punctuation character, a regex-preceding word, or ")" for
  // anything that ends a value (identifier, number, literal, closing bracket).
  let last = "";
  let i = 0;
  const regexAllowed = () => last === "" || PUNCT_BEFORE_REGEX.includes(last) || REGEX_AFTER_WORD.has(last);
  // Skips template text from i to the closing backtick or the next `${`.
  const templateText = () => {
    while (i < n) {
      const c = js[i];
      if (c === "\\") {
        i += 2;
      } else if (c === "`") {
        i++;
        last = ")";
        return;
      } else if (c === "$" && js[i + 1] === "{") {
        mask[i] = mask[i + 1] = 1;
        i += 2;
        templates.push(depth);
        depth++;
        last = "{";
        return;
      } else {
        i++;
      }
    }
  };
  while (i < n) {
    const c = js[i];
    if (c === "/" && js[i + 1] === "/") {
      while (i < n && js[i] !== "\n") i++;
      continue;
    }
    if (c === "/" && js[i + 1] === "*") {
      const end = js.indexOf("*/", i + 2);
      i = end < 0 ? n : end + 2;
      continue;
    }
    if (c === "'" || c === '"') {
      i++;
      while (i < n && js[i] !== c && js[i] !== "\n") i += js[i] === "\\" ? 2 : 1;
      i++;
      last = ")";
      continue;
    }
    if (c === "`") {
      i++;
      templateText();
      continue;
    }
    if (c === "/" && regexAllowed()) {
      i++;
      let inClass = false;
      while (i < n && js[i] !== "\n") {
        const r = js[i];
        if (r === "\\") {
          i += 2;
          continue;
        }
        if (r === "[") inClass = true;
        else if (r === "]") inClass = false;
        else if (r === "/" && !inClass) break;
        i++;
      }
      i++;
      while (i < n && /[a-z]/i.test(js[i])) i++;
      last = ")";
      continue;
    }
    if (isWordChar(c)) {
      let j = i;
      while (j < n && isWordChar(js[j])) mask[j++] = 1;
      const word = js.slice(i, j);
      last = REGEX_AFTER_WORD.has(word) ? word : ")";
      i = j;
      continue;
    }
    mask[i] = 1;
    if (c === "{") {
      depth++;
    } else if (c === "}") {
      depth--;
      if (templates.length && templates[templates.length - 1] === depth) {
        templates.pop();
        i++;
        templateText();
        continue;
      }
    }
    if (c === ")" || c === "]" || c === "}") last = ")";
    else if (!/\s/.test(c)) last = c;
    i++;
  }
  return mask;
}

/** The specifiers of the module's require('x') calls that are code, in order, with repeats. */
export function requireSpecs(js: string): string[] {
  const out: string[] = [];
  let mask: Uint8Array | undefined;
  for (const m of js.matchAll(REQUIRE_RE)) {
    const at = m.index!;
    // `x.require('a')` or `myrequire('a')` is not the module's require.
    if (at > 0 && (isWordChar(js[at - 1]) || js[at - 1] === ".")) continue;
    mask ??= codeMask(js);
    if (mask[at]) out.push(m[2]);
  }
  return out;
}
