// SPDX-License-Identifier: GPL-3.0-or-later
// Has the rows of compat.json name the bundled plugin (plugins/<name>) that does what their
// Equicord plugin does. compat.mjs does the same while it writes the table; alone, this brings
// the committed table up to date after a plugin was added.
//
// usage: node equicord/tools/native.mjs [--check]

import { existsSync, readFileSync, readdirSync, writeFileSync } from "node:fs";
import { dirname, join, resolve } from "node:path";
import { fileURLToPath } from "node:url";

const ROOT = resolve(dirname(fileURLToPath(import.meta.url)), "..", "..");
const TABLE = join(ROOT, "crates", "runtime", "assets", "equicord", "compat.json");
const PLUGINS = join(ROOT, "plugins");

// Bundled under another name than Equicord's.
const RENAMED = {
  DecodeBase64: "base-decoder",
  UnreadCountBadge: "unread-badge-count",
  VoiceChatUtilities: "voice-chat-utils",
};
// Here, but not offered yet.
const HELD = ["song-link"];

const plain = (name) => name.toLowerCase().replace(/[^a-z0-9+]/g, "");

export function nameNatives(rows) {
  const natives = readdirSync(PLUGINS).filter((name) => !HELD.includes(name) && existsSync(join(PLUGINS, name, "Cargo.toml")));
  const byName = new Map(natives.map((name) => [plain(name), name]));
  const changed = [];
  for (const row of rows) {
    const native = RENAMED[row.name] ?? byName.get(plain(row.name));
    if (!native || row.dir.includes("/_") || new RegExp(`(^|\\s)${native}\\s`).test(row.reason ?? "")) continue;
    row.status = "unavailable";
    row.reason = `Built into Cindercord: turn on ${native} in Plugins.`;
    changed.push(row.name);
  }
  return changed;
}

if (process.argv[1] && resolve(process.argv[1]) === fileURLToPath(import.meta.url)) {
  const table = JSON.parse(readFileSync(TABLE, "utf8"));
  const changed = nameNatives(table.plugins);
  if (process.argv.includes("--check")) {
    if (changed.length) console.error(`stale: ${changed.join(", ")} (run without --check)`);
    process.exitCode = changed.length ? 1 : 0;
  } else {
    writeFileSync(TABLE, `${JSON.stringify(table)}\n`);
    console.log(`${changed.length} rows changed: ${changed.join(", ")}`);
  }
}
