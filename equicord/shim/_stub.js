// SPDX-License-Identifier: GPL-3.0-or-later
// Catch-all for Equicord import paths we have not mapped yet. esbuild resolves any named import
// from this module to a property on the Proxy, so plugins that import an unsupported helper still
// bundle; the helper is a no-op that logs once when first used. This is what lets a real plugin
// compile before every API it touches is implemented.
//
// What a stub hands back is safe to keep using (PORT-PLAN 2.1 #2): calling one returns another
// stub (so `find(...).getX().forEach(...)` does nothing instead of throwing), and that result is
// a thenable resolving to undefined (so `await stubCall()` and `.then()` work). Reading through a
// stub returns stubs; as text it is "", as a number 0, iterated it is empty.
"use strict";

const warned = new Set();
function emptyIterator() {
  return [][Symbol.iterator]();
}
function toPrimitive(hint) {
  return hint === "number" ? 0 : "";
}
function makeStub(label, thenable) {
  const fn = function () {};
  return new Proxy(fn, {
    get(_t, prop) {
      if (prop === "__esModule") return true;
      if (prop === "default") return thenable ? makeStub(label + ".default", false) : module.exports;
      // Iterable as empty, so `[...UNMAPPED_LIST]` and for-of over a stub don't throw.
      if (prop === Symbol.iterator) return emptyIterator;
      if (prop === Symbol.toPrimitive) return toPrimitive;
      if (typeof prop === "symbol") return undefined;
      // A module stub is not a thenable (an `await import()` or a module returned from an async
      // function must stay itself); a call's result resolves to undefined.
      if (prop === "then") {
        if (!thenable) return undefined;
        return function (onOk) {
          return Promise.resolve(undefined).then(typeof onOk === "function" ? onOk : undefined);
        };
      }
      if (prop === "toString" || prop === "valueOf") return () => "";
      if (prop === "toJSON") return () => null;
      if (prop === "length" || prop === "size") return 0;
      // sucrase calls imported functions as `_mod.fn.call(void 0, ...)`: the real call/apply/bind
      // forward to the apply trap, so the stub is called (and logged) as itself.
      if (prop === "call" || prop === "apply" || prop === "bind") return Function.prototype[prop];
      return makeStub(label + "." + String(prop), false);
    },
    set() {
      return true;
    },
    apply() {
      warn(label + "()");
      return makeStub(label + "()", true);
    },
    construct() {
      warn("new " + label + "()");
      return makeStub("new " + label + "()", false);
    },
  });
}

function warn(what) {
  if (warned.has(what)) return;
  warned.add(what);
  try {
    phoenix.log.warn("[shim] unsupported API used: " + what);
  } catch (_) {
    /* phoenix not ready */
  }
}

module.exports = makeStub("unmapped", false);
