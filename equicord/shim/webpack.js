// SPDX-License-Identifier: GPL-3.0-or-later
// @webpack: Equicord's module finders. Phoenix has no webpack/React module graph, so these
// return the catch-all stub. A plugin that only pulls data through stores/RestAPI never hits
// these; one that needs a Discord React module will log that it is unsupported.
"use strict";

const stub = require("./_stub.js");

// Modules Phoenix stands in for (known.ts); everything else is the catch-all stub. Loaded on the
// first lookup, so a plugin that never searches pays nothing.
let known;
function knownModules() {
  return (known ??= require("./known"));
}
function finder() {
  return stub;
}
function byProps(...props) {
  return knownModules().knownByProps(props) ?? stub;
}
function byCode(...code) {
  return knownModules().knownByCode(code) ?? stub;
}

// Equicord's findCssClasses answers {} when no CSS module matches (outside the reporter);
// here none ever does. Every class name reads as "", so `${cls.x} other` stays clean.
function cssClasses() {
  return new Proxy(
    {},
    {
      get(_t, prop) {
        return typeof prop === "string" && prop !== "then" ? "" : undefined;
      },
    },
  );
}

// Equicord resolves false when the chunk's module factory is not found; there are no chunks.
function extractAndLoadChunks() {
  return Promise.resolve(false);
}

// makeLazy(() => extractAndLoadChunks(...)): one promise, made on the first call.
function extractAndLoadChunksLazy() {
  let p;
  return function () {
    return (p ??= extractAndLoadChunks());
  };
}

module.exports = {
  __esModule: true,
  // Equicord resolves this once Discord's webpack has loaded. Phoenix's stand-ins are in place
  // before any plugin starts, so it is already resolved.
  onceReady: Promise.resolve(),
  find: finder,
  findByProps: byProps,
  findByPropsLazy: byProps,
  findByCode: byCode,
  findByCodeLazy: byCode,
  findComponentByCode: finder,
  findComponentByCodeLazy: finder,
  findStore: finder,
  findStoreLazy: finder,
  findLazy: finder,
  findExportedComponentLazy: finder,
  mapMangledModule: finder,
  mapMangledModuleLazy: finder,
  findCssClasses: cssClasses,
  findCssClassesLazy: cssClasses,
  extractAndLoadChunks,
  extractAndLoadChunksLazy,
  webpackDependencies: {},
  filters: new Proxy({}, { get: () => finder }),
  waitFor: function () {},
  wreq: stub,
};
