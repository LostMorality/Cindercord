// SPDX-License-Identifier: GPL-3.0-or-later
// Which definePlugin call is "the plugin" in a module graph. A plugin may import a sibling
// plugin (`@plugins/x`), whose own definePlugin runs first, so the entry's default export wins
// when it is one of the recorded definitions; otherwise the last call does.

export type Def = Record<string, unknown>;

export function pickDefinition(defs: Def[], entryExports: unknown): Def | undefined {
  const d = (entryExports as { default?: unknown } | null | undefined)?.default as Def | undefined;
  if (d && defs.includes(d)) return d;
  return defs[defs.length - 1];
}
