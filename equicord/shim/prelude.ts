// SPDX-License-Identifier: GPL-3.0-or-later
// The shim as it is embedded in every plugin the on-phone builder writes. Bundled by
// `node build.mjs builder` (esbuild, minified) and wrapped as
//   var __shim = (function (phoenix) { ...this bundle...; return <exports>; })(phoenix);
// so every free `phoenix` here is the plugin's own. Nothing writes globalThis: fetch, console,
// timers, URL and crypto come from locals.ts (esbuild `inject`) and are also handed to each
// plugin module as parameters.
//
// Shim modules are lazy: each one initialises on its first require, so a plugin that never
// imports @webpack/common never runs the store warm-up.

import { LOCAL_NAMES, locals } from "./locals";
import { pickDefinition, type Def } from "./define";
import { makeVencordNative } from "./native";

declare const require: (path: string) => unknown;
type Ns = Record<string | symbol, unknown>;

// Keyed by shim file name, exactly as aliases.mjs names them.
const loaders: Record<string, () => Ns> = {
  "index.ts": () => require("./index") as Ns,
  "constants.ts": () => require("./constants") as Ns,
  "logger.ts": () => require("./logger") as Ns,
  "util.ts": () => require("./util") as Ns,
  "settings.ts": () => require("./settings") as Ns,
  "commands.ts": () => require("./commands") as Ns,
  "messageEvents.ts": () => require("./messageEvents") as Ns,
  "datastore.ts": () => require("./datastore") as Ns,
  "common.ts": () => require("./common") as Ns,
  "webpack.js": () => require("./webpack.js") as Ns,
  "react.ts": () => require("./react") as Ns,
  "pluginManager.ts": () => require("./pluginManager") as Ns,
  "errorBoundary.ts": () => require("./errorBoundary") as Ns,
  "menu.ts": () => require("./menu") as Ns,
  "ui.ts": () => require("./ui") as Ns,
  "notify.ts": () => require("./notify") as Ns,
  "badges.ts": () => require("./badges") as Ns,
  "discordUtils.ts": () => require("./discordUtils") as Ns,
  "userSettings.ts": () => require("./userSettings") as Ns,
  "components.ts": () => require("./components") as Ns,
};

let stubModule: Ns | undefined;
function stub(): Ns {
  return (stubModule ??= require("./_stub.js") as Ns);
}

// A module view over a shim namespace: names the shim does not export fall through to the
// catch-all stub (it logs once if actually used), like the builder's dry run.
function asModule(ns: Ns, overrides: Ns = {}): Ns {
  const own = (k: string | symbol) => (k in overrides ? overrides : k in ns ? ns : null);
  const view: Ns = new Proxy({} as Ns, {
    get(_t, key) {
      if (key === "__esModule") return true;
      if (key === "then") return undefined;
      const src = own(key);
      if (src) return src[key];
      if (key === "default") return view;
      if (typeof key === "symbol") return undefined;
      return stub()[key];
    },
    has: () => true,
    ownKeys: () => [...new Set([...Reflect.ownKeys(ns), ...Reflect.ownKeys(overrides)])].filter((k) => k !== "__esModule"),
    getOwnPropertyDescriptor(_t, key) {
      const src = own(key);
      return src ? { value: src[key], enumerable: true, configurable: true, writable: false } : undefined;
    },
  });
  return view;
}

// definePlugin only records while the graph evaluates; start() then starts the entry's own
// definition through the real runtime (see define.ts).
const defs: Def[] = [];
const recordDefinition = (def: Def) => {
  defs.push(def);
  return def;
};

const cache: Record<string, Ns> = {};

function req(key: string): Ns {
  const hit = cache[key];
  if (hit) return hit;
  let mod: Ns;
  if (key === "_stub.js") mod = stub();
  else if (!loaders[key]) mod = stub();
  else if (key === "index.ts") mod = asModule(loaders[key](), { definePlugin: recordDefinition, default: recordDefinition });
  else mod = asModule(loaders[key]());
  cache[key] = mod;
  return mod;
}

function start(entryExports: unknown): string {
  const def = pickDefinition(defs, entryExports);
  if (!def) throw new Error("the plugin's code never called definePlugin");
  const runtime = loaders["index.ts"]() as { definePlugin: (d: Def) => unknown };
  (loaders["settings.ts"]() as { namePluginSettings: (d: Def[]) => void }).namePluginSettings(defs);
  runtime.definePlugin(def);
  return typeof def.name === "string" ? def.name : "";
}

export const shim = {
  req,
  start,
  get React() {
    return (loaders["react.ts"]() as Ns).default;
  },
  get stub() {
    return stub();
  },
  native: makeVencordNative(stub),
  locals,
  localNames: LOCAL_NAMES,
};
