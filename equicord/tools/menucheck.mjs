// SPDX-License-Identifier: GPL-3.0-or-later
// Loads plugins the builder made (eq-<Name>.js) against a recording stand-in of `phoenix`, offline,
// and prints what each one registered: menu rows on people, channels and servers (with whether
// they show for a sample of each), message rows, toolbar, message box and account buttons, slash
// commands with their options, and what it logged as missing.
//
// usage: node tools/menucheck.mjs <eq-Name.js>... [--json <out.json>]
import { readFileSync, writeFileSync } from "node:fs";
import { basename } from "node:path";

const files = [];
let jsonOut;
for (let i = 2; i < process.argv.length; i++) {
  if (process.argv[i] === "--json") jsonOut = process.argv[++i];
  else files.push(process.argv[i]);
}
if (!files.length) {
  console.error("usage: node tools/menucheck.mjs <eq-Name.js>... [--json <out.json>]");
  process.exit(2);
}

const ME = "1000000000000000010";
const contexts = {
  user: { target: "user", id: "1000000000000000011", userId: "1000000000000000011", currentUserId: ME },
  channel: { target: "channel", id: "1000000000000000012", channelId: "1000000000000000012", guildId: "1000000000000000013", currentUserId: ME },
  guild: { target: "guild", id: "1000000000000000013", guildId: "1000000000000000013", currentUserId: ME },
};

function load(file) {
  const noop = () => {};
  const rec = { menu: [], message: [], header: [], composer: [], account: [], serverList: [], commands: [], warnings: [], errors: [] };
  // A remover takes the row out of what was recorded, as Phoenix takes it out of the menu.
  const added = (list, o) => {
    list.push(o);
    return Object.assign(() => {
      const at = list.indexOf(o);
      if (at >= 0) list.splice(at, 1);
    }, { update: noop });
  };
  const say = (into) => (...a) => into.push(a.map(String).join(" "));
  const ui = {
    addMenuAction: (o) => added(rec.menu, o),
    addMessageAction: (o) => added(rec.message, o),
    addHeaderButton: (o) => added(rec.header, o),
    addComposerButton: (o) => added(rec.composer, o),
    addAccountButton: (o) => added(rec.account, o),
    addServerListButton: (o) => added(rec.serverList, o),
    onEvent: () => noop,
    toast: noop,
    copy: noop,
    choose: async () => -1,
    showSheet: async () => -1,
  };
  const fallback = (target) => new Proxy(target, { get: (t, k) => (k in t ? t[k] : () => noop) });
  const phoenix = fallback({
    platform: "windows",
    log: { info: noop, debug: noop, warn: say(rec.warnings), error: say(rec.errors) },
    storage: { get: () => undefined, set: noop, delete: noop, keys: () => [] },
    settings: { define: () => ({}) },
    onUnload: noop,
    fail: noop,
    sleep: async () => {},
    fetch: async () => {
      throw new Error("offline");
    },
    on: noop,
    enqueue: noop,
    gateway: {},
    messages: fallback({ onSend: () => noop, addLocal: () => "1", runSendHooks: (t) => t }),
    commands: { register: (o) => (rec.commands.push(o), noop), list: () => [] },
    ui: fallback(ui),
    discord: fallback({ get: async () => ({ ok: false, status: 0, json: () => null, text: () => "" }) }),
  });
  try {
    Function("phoenix", readFileSync(file, "utf8"))(phoenix);
  } catch (e) {
    rec.errors.push(`load: ${e?.stack ?? e}`);
  }
  return rec;
}

// Registrations finish after pending promise jobs, as in the runtime's job loop.
const settle = () => new Promise((r) => setTimeout(r, 0));

const report = {};
for (const file of files) {
  const name = basename(file).replace(/^eq-|\.js$/g, "");
  const rec = load(file);
  await settle();
  const shown = (o) => {
    try {
      return !!o.visible?.(contexts[o.target]) || !o.visible;
    } catch (e) {
      return `throws: ${e?.message ?? e}`;
    }
  };
  const relabel = (o) => {
    try {
      return o.relabel?.(contexts[o.target]);
    } catch (e) {
      return `throws: ${e?.message ?? e}`;
    }
  };
  report[name] = {
    menuRows: rec.menu.map((o) => ({
      target: o.target,
      label: o.label,
      shownOnSample: shown(o),
      children: o.children?.map((c) => c.label),
      relabel: o.relabel ? relabel(o) : undefined,
    })),
    messageRows: rec.message.map((o) => o.label),
    toolbar: rec.header.map((o) => o.label),
    composer: rec.composer.map((o) => o.label),
    account: rec.account.map((o) => o.label),
    commands: rec.commands.map((c) => ({
      name: c.name,
      options: c.options?.map((o) => `${o.name}:${o.type}${o.required ? "!" : ""}${o.choices ? `[${o.choices.length}]` : ""}`),
      subcommands: c.subcommands?.map((s) => s.name),
    })),
    warnings: [...new Set(rec.warnings)],
    errors: rec.errors,
  };
}
const text = JSON.stringify(report, null, 1);
if (jsonOut) writeFileSync(jsonOut, text);
console.log(text);
