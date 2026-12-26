// SPDX-License-Identifier: GPL-3.0-or-later
// Writes the desktop status table and the offline plugin list the runtime embeds:
//   crates/runtime/assets/equicord/compat.json   (format 1, desktop statuses from plugins.tsv)
//   crates/runtime/assets/equicord/snapshot.json (Equibored-shaped list, used until the live one loads)
//
// usage: node tools/compat.mjs --tsv <plugins.tsv> --inventory <equicord-inventory.jsonl>
//        --src <Equicord checkout> [--commit <sha>] [--check]
//
// Tiers map to the page's badge: A = full, B = partial, C/D/E/X = unavailable. The card's reason
// is the row's optional "shown" column, written for users. Without it the reason is built from
// the porting notes: a lead for the tier, plus the first sentence of "missing" only when it is
// plain English (no file paths, code names or porting jargon). A duplicate of a built-in plugin
// names that plugin. Rows named "own:..." are not Equicord plugins and are left out. --check
// fails when the committed files differ from what would be written.
//
// Adjustments over the table's tier:
// - An _api plugin is only the patches behind an API; every plugin that uses the API gets it
//   from the bundled shim. When the shim serves its import (API_IMPORTS, checked against
//   shim/aliases.mjs) the card says it is built in, plus the row's "shown" text when that names
//   what is lost. It stays unavailable either way: there is nothing to install. An _api row the shim doesn't serve reads like the Equicord _api
//   rows: nothing to install (unless the row says it can't work at all).
// - A row whose "shown" text is "Built into Cindercord: turn on <plugin> in Plugins." duplicates
//   a bundled native plugin (plugins/<plugin> must exist). It stays unavailable, so its card
//   names the plugin to turn on instead of offering an Equicord build that can't run here. Text
//   after that sentence says what the native leaves out, and makes the row partial.
// - A B row whose notes list nothing lost beyond starting off (the default-on policy) and not yet
//   tried live is full: starting off is not a missing feature.

import { execFileSync } from "node:child_process";
import { existsSync, readFileSync, writeFileSync } from "node:fs";
import { dirname, join, resolve } from "node:path";
import { fileURLToPath } from "node:url";

import { EXACT } from "../shim/aliases.mjs";
import { nameNatives } from "./native.mjs";

const HERE = dirname(fileURLToPath(import.meta.url));
const ASSETS = resolve(HERE, "..", "..", "crates", "runtime", "assets", "equicord");
const NATIVE_PLUGINS = resolve(HERE, "..", "..", "plugins");
const MAX_REASON = 200;

function args() {
  const out = { check: false };
  const argv = process.argv.slice(2);
  for (let i = 0; i < argv.length; i++) {
    const a = argv[i];
    const next = () => {
      if (i + 1 >= argv.length) throw new Error(`${a} needs a value`);
      return argv[++i];
    };
    if (a === "--tsv") out.tsv = resolve(next());
    else if (a === "--inventory") out.inventory = resolve(next());
    else if (a === "--src") out.src = resolve(next());
    else if (a === "--commit") out.commit = next();
    else if (a === "--check") out.check = true;
    else throw new Error(`unknown argument ${a}`);
  }
  for (const key of ["tsv", "inventory", "src"]) if (!out[key]) throw new Error(`--${key} is required`);
  return out;
}

const STATUS = { A: "full", B: "partial", C: "unavailable", D: "unavailable", E: "unavailable", X: "unavailable" };
const LEAD = {
  C: "Needs a desktop hook Cindercord doesn't have yet. ",
  D: "Needs a native Cindercord rewrite. ",
  E: "Can't work on desktop Cindercord. ",
};

function firstSentence(text) {
  const flat = String(text || "").replace(/\s+/g, " ").trim();
  if (!flat || /^nothing( needed)?\.?$/i.test(flat)) return "";
  const m = flat.match(/^.*?[.!?](\s|$)/);
  return (m ? m[0] : flat).trim();
}

// Porting notes, not user text: source paths, code names, internals and notes about other ports.
const JARGON_WORDS = new RegExp(
  [
    String.raw`webpack|\bDOM\b|\bReact\b|Electron|patch|shim|mobile|phone|translator|\bGPUI\b|WASM|Flux|stub|no-op`,
    String.raw`\bAPI\b|\bJS\b|TSX|\bCSS\b|\bSVG\b|gateway|\bREST\b|Phoenix|Rust|hook|not checked|crash|rolled back`,
    String.raw`link failure|internals|web.client|client.side|listener|phase \d|headless|eq-bulk`,
    String.raw`\b(rd|rt|src|win|plugins)\/|\.(rs|ts|tsx|js|json|md)\b|[()\[\]{}` + "`" + String.raw`=<>]|\bop \d|\w\.\w|\w\/\w`,
  ].join("|"),
  "i",
);
// Code names: camelCase, inner capitals (GuildMemberStore, DiscordNative) and CONSTANT_NAMES.
const CODE_NAMES = /\b[a-z]+[A-Z]\w*|\b[A-Z][a-z]+[A-Z]\w*|\b[A-Z0-9]+_[A-Z0-9_]+\b/;
const JARGON = { test: (text) => JARGON_WORDS.test(text) || CODE_NAMES.test(text) };
const plain = (text) => !!text && [...text].length <= 160 && !JARGON.test(text);

// Users read "the built-in X plugin" with the name the plugin list shows.
function builtInName(text) {
  const patterns = [
    /plugins\/([a-z0-9]+(?:-[a-z0-9]+)*)/,
    /\b(?:WASM|TS) (?:plugin )?([a-z0-9]+(?:-[a-z0-9]+)+)\b/,
    /\bbundled (?:(?:WASM|TS) )?(?:plugin )?([a-z0-9]+(?:-[a-z0-9]+)+)\b/,
    /\bbundles ([a-z0-9]+(?:-[a-z0-9]+)+)\b/,
  ];
  for (const re of patterns) {
    const m = text.match(re);
    if (m) return m[1];
  }
  return "";
}

// Why an X row is not offered, in user words.
function notNeeded(works, missing) {
  const both = `${works} ${missing}`;
  if (/dev-only/i.test(missing)) return "A developer tool for working on Equicord.";
  if (/API-only|internal API|Equicord-internal|support-server helper|required:true/i.test(both)) {
    return PART_OF_EQUICORD;
  }
  const builtIn = /\balready\b|built.in|\bbundle[sd]?\b|\bcovered\b|\bduplicate|\bships\b/i;
  const webOnly = /web-only|browser-only|\.web\b|\.browser\b|target=web|browser client/i;
  if (webOnly.test(missing) && !builtIn.test(works)) return "Only for Discord in a web browser.";
  if (/vesktop|equibop/i.test(missing) && !builtIn.test(works)) return "Only for the Vesktop and Equibop apps.";
  if (builtIn.test(works)) {
    const name = builtInName(works);
    const lead = name ? `Cindercord already does this with its built-in ${name} plugin.` : "Cindercord already does this with a built-in feature.";
    const extras = /\bextras?\b|not in the built-in|\blacks\b|is not in|are not in|not covered|is missing|are missing/i.test(missing);
    return extras ? `${lead} A few Equicord extras are not included.` : lead;
  }
  if (/linux-only/i.test(missing)) return "Only for Linux.";
  if (webOnly.test(both)) return "Only for Discord in a web browser.";
  if (/dev-only|\.dev\b|target=dev|developer tool|devtools/i.test(both)) return "A developer tool for working on Equicord.";
  return "Not needed on desktop Cindercord.";
}

const PART_OF_EQUICORD = "Part of Equicord itself, which other plugins lean on. Nothing to install here.";
const isApiPlugin = (dir) => /(^|\/)_api\//.test(dir);

// The import each _api plugin stands behind: the shim serves the API when aliases.mjs maps it.
const API_IMPORTS = {
  AudioPlayerAPI: "@api/AudioPlayer",
  BadgeAPI: "@api/Badges",
  ChatInputButtonAPI: "@api/ChatButtons",
  CommandsAPI: "@api/Commands",
  ContextMenuAPI: "@api/ContextMenu",
  DynamicImageModalAPI: "@utils/discord",
  HeaderBarAPI: "@api/HeaderBar",
  MemberListDecoratorsAPI: "@api/MemberListDecorators",
  MessageAccessoriesAPI: "@api/MessageAccessories",
  MessageDecorationsAPI: "@api/MessageDecorations",
  MessageEventsAPI: "@api/MessageEvents",
  MessagePopoverAPI: "@api/MessagePopover",
  MessageUpdaterAPI: "@api/MessageUpdater",
  NicknameIconsAPI: "@api/NicknameIcons",
  NoticesAPI: "@api/Notices",
  ProfileSectionsAPI: "@api/ProfileSections",
  ServerListAPI: "@api/ServerList",
  UserAreaAPI: "@api/UserArea",
  UserSettingsAPI: "@api/UserSettings",
};
const API_BUILT_IN = "Built into Cindercord. Plugins that need it get it automatically.";
const servedApi = (name, dir) => isApiPlugin(dir) && Object.hasOwn(EXACT, API_IMPORTS[name] ?? "");

// "Built into Cindercord: turn on <plugin> in Plugins." plus what the native leaves out, if anything.
const BUILT_IN = /^Built into Cindercord: turn on ([a-z0-9]+(?:-[a-z0-9]+)*) in Plugins\.(?:\s+(\S.*))?$/;
function builtInOf(row) {
  const m = BUILT_IN.exec(row.shown);
  if (!m) {
    if (/^Built into Cindercord:/.test(row.shown)) throw new Error(`${row.name}: built-in text must read "Built into Cindercord: turn on <plugin> in Plugins."`);
    return null;
  }
  if (!existsSync(join(NATIVE_PLUGINS, m[1], "Cargo.toml"))) throw new Error(`${row.name}: no bundled plugin ${m[1]}`);
  return { plugin: m[1], partial: !!m[2] };
}
const UNTRIED = /\s*Phase 2 shim is in; it builds and loads in the headless check but has not been tried in the live client\.\s*/g;
const OFF_BY_DEFAULT = /\s*Off by default because [^.]*\.\s*/g;
const nothingLost = (missing) => !missing.replace(UNTRIED, " ").replace(OFF_BY_DEFAULT, " ").trim();

function tierOf(dir, row) {
  if (servedApi(row.name, dir) && row.tier !== "E") return row.shown ? "B" : "A";
  if (isApiPlugin(dir) && row.tier !== "E") return "X";
  if (row.tier === "B" && !row.shown && nothingLost(row.missing)) return "A";
  return row.tier;
}

function reasonOf(tier, works, missing, shown, dir) {
  if (tier === "A") return "";
  if (shown) return shown;
  if (tier === "X") return isApiPlugin(dir) ? PART_OF_EQUICORD : notNeeded(works, missing);
  const why = firstSentence(missing);
  const text = plain(why) ? `${LEAD[tier] || ""}${why}` : LEAD[tier] || "";
  return text.trim() || "Some parts don't work on desktop yet.";
}

// A "shown" text goes on the card as written, so it is held to the same rules.
function checkShown(row) {
  if (!row.shown) return;
  if ([...row.shown].length > MAX_REASON) throw new Error(`${row.name}: shown text is over ${MAX_REASON} characters`);
  // The tier leads and built-in plugin names (block-keywords) are fine.
  let text = row.shown.replace(/\b[a-z0-9]+(?:-[a-z0-9]+)+\b/g, "");
  for (const lead of Object.values(LEAD)) text = text.replace(lead.trim(), "");
  if (JARGON.test(text)) {
    throw new Error(`${row.name}: shown text has porting jargon: ${row.shown}`);
  }
}

function readTsv(path) {
  const lines = readFileSync(path, "utf8").replace(/\r/g, "").split("\n").filter(Boolean);
  const head = lines.shift().split("\t");
  const at = (name) => {
    const i = head.indexOf(name);
    if (i < 0) throw new Error(`${path}: no ${name} column`);
    return i;
  };
  const [name, tier, works, missing] = ["name", "tier", "works", "missing"].map(at);
  // Optional: the reason as users read it.
  const shown = head.indexOf("shown");
  return lines.map((line) => {
    const cols = line.split("\t");
    return {
      name: cols[name],
      tier: (cols[tier] || "").charAt(0),
      works: cols[works] || "",
      missing: cols[missing] || "",
      shown: shown < 0 ? "" : (cols[shown] || "").trim(),
    };
  });
}

// Devs / EquicordDevs: key -> shown name, from src/utils/constants.ts.
function devNames(src) {
  const text = readFileSync(join(src, "src", "utils", "constants.ts"), "utf8");
  const out = new Map();
  for (const object of ["Devs", "EquicordDevs"]) {
    const start = text.indexOf(`export const ${object} =`);
    if (start < 0) continue;
    const end = text.indexOf("\n});", start);
    const block = text.slice(start, end < 0 ? undefined : end);
    const names = new Map();
    for (const m of block.matchAll(/^\s{4}(\w+):\s*\{\s*name:\s*"((?:[^"\\]|\\.)*)"/gm)) names.set(m[1], m[2]);
    out.set(object, names);
  }
  return out;
}

function entryFile(src, dir) {
  const full = join(src, dir);
  if (/\.(tsx?|jsx?)$/.test(dir)) return existsSync(full) ? full : null;
  for (const name of ["index.tsx", "index.ts", "index.jsx", "index.js"]) {
    if (existsSync(join(full, name))) return join(full, name);
  }
  return null;
}

function metaOf(src, dir, devs) {
  const file = entryFile(src, dir);
  if (!file) return { authors: [], tags: [] };
  const text = readFileSync(file, "utf8");
  const authors = [];
  const list = text.match(/authors:\s*\[([\s\S]*?)\]/);
  if (list) {
    for (const m of list[1].matchAll(/(Devs|EquicordDevs)\.(\w+)/g)) {
      const name = devs.get(m[1])?.get(m[2]);
      if (name && !authors.includes(name)) authors.push(name);
    }
  }
  const tags = [];
  const tagList = text.match(/\btags:\s*\[([\s\S]*?)\]/);
  if (tagList) for (const m of tagList[1].matchAll(/"([^"]+)"/g)) tags.push(m[1]);
  return { authors, tags };
}

const TARGETS = ["desktop", "discordDesktop", "web", "browser", "vesktop", "equibop", "dev"];

function targetOf(dir) {
  const last = dir.split("/").pop().replace(/\.(tsx?|jsx?)$/, "");
  const dot = last.lastIndexOf(".");
  if (dot < 0) return undefined;
  const target = last.slice(dot + 1);
  return TARGETS.includes(target) ? target : undefined;
}

function main() {
  const opts = args();
  const rows = readTsv(opts.tsv).filter((row) => !row.name.startsWith("own:"));
  const byName = new Map(rows.map((row) => [row.name, row]));
  const inventory = readFileSync(opts.inventory, "utf8")
    .split("\n")
    .filter((line) => line.trim())
    .map((line) => JSON.parse(line));
  const commit =
    opts.commit ||
    execFileSync("git", ["-C", opts.src, "rev-parse", "HEAD"], { encoding: "utf8" }).trim();
  const devs = devNames(opts.src);

  const missing = [];
  const plugins = [];
  const snapshot = [];
  for (const item of inventory) {
    const row = byName.get(item.name);
    if (!row) {
      missing.push(item.name);
      continue;
    }
    checkShown(row);
    const builtIn = builtInOf(row);
    const tier = tierOf(item.dir, row);
    if (!STATUS[tier]) throw new Error(`${item.name}: unknown tier ${row.tier}`);
    let status = STATUS[tier];
    let reason;
    if (servedApi(item.name, item.dir) && row.tier !== "E") {
      // Nothing to install: Equicord keeps its API plugins on, so offering them would make "Add
      // my plugins" bring over builds that do nothing. The tier still records how well it works.
      status = "unavailable";
      reason = row.shown || API_BUILT_IN;
    } else if (builtIn) {
      status = builtIn.partial ? "partial" : "unavailable";
      reason = row.shown;
    } else {
      reason = reasonOf(tier, row.works, row.missing, tier === row.tier ? row.shown : "", item.dir);
    }
    plugins.push({ dir: item.dir, name: item.name, status, tier, reason });
    const meta = metaOf(opts.src, item.dir, devs);
    const entry = {
      name: item.name,
      description: item.desc || "",
      authors: meta.authors.map((name) => ({ name })),
      filePath: item.dir,
      dirName: item.dir.replace(/^src\/(plugins|equicordplugins)\//, ""),
    };
    if (meta.tags.length) entry.tags = meta.tags;
    const target = targetOf(item.dir);
    if (target) entry.target = target;
    if (/required:true/.test(item.notes || "")) entry.required = true;
    snapshot.push(entry);
  }
  if (missing.length) throw new Error(`not in ${opts.tsv}: ${missing.join(", ")}`);
  nameNatives(plugins);
  plugins.sort((a, b) => a.dir.localeCompare(b.dir));
  snapshot.sort((a, b) => a.filePath.localeCompare(b.filePath));

  const compatText = JSON.stringify({
    format: 1,
    platform: "desktop",
    equicordCommit: commit,
    equicordVersion: JSON.parse(readFileSync(join(opts.src, "package.json"), "utf8")).version,
    equicordDate: execFileSync("git", ["-C", opts.src, "log", "-1", "--date=format-local:%Y%m%d", "--format=%cd", commit], {
      encoding: "utf8",
      env: { ...process.env, TZ: "UTC" },
    }).trim(),
    plugins,
  }) + "\n";
  const snapshotText = JSON.stringify(snapshot) + "\n";
  const outputs = [
    [join(ASSETS, "compat.json"), compatText],
    [join(ASSETS, "snapshot.json"), snapshotText],
  ];
  if (opts.check) {
    const stale = outputs.filter(([path, text]) => !existsSync(path) || readFileSync(path, "utf8") !== text);
    if (stale.length) {
      console.error(`stale: ${stale.map(([path]) => path).join(", ")} (run without --check)`);
      process.exit(1);
    }
    console.log("compat.json and snapshot.json are up to date");
    return;
  }
  for (const [path, text] of outputs) writeFileSync(path, text);
  const counts = {};
  for (const p of plugins) counts[p.status] = (counts[p.status] || 0) + 1;
  console.log(`wrote ${plugins.length} rows (${JSON.stringify(counts)}) at ${commit.slice(0, 7)}`);
}

main();
