// SPDX-License-Identifier: GPL-3.0-or-later
// `VencordNative` as Equicord's own web build sees it (browser/VencordNativeStub.ts): no
// native side, so `pluginHelpers` is an empty object and `VencordNative.pluginHelpers.X` is
// undefined. Plugins check exactly that to pick their web fallback ("only supported on
// desktop", no zip preview, ...); with the catch-all stub there they would take the native
// branch and fail later for an unrelated reason. Every other namespace falls through to the
// catch-all stub, which logs once when used.

type Ns = Record<string | symbol, unknown>;

// The namespaces Equicord's web stub has.
const NAMESPACES = ["themes", "updater", "settings", "quickCss", "native", "csp", "pluginHelpers"];

export function makeVencordNative(stub: () => Ns): Ns {
  // native.openExternal: Equicord's web stub opens the link in a new tab; Phoenix opens it in
  // the default browser (phoenix.ui.openUrl, Desktop Phoenix only).
  const nativeNs: Ns = {
    openExternal: async (url: unknown) => {
      const open = (phoenix.ui as { openUrl?: (u: string) => void }).openUrl;
      if (typeof open !== "function") throw new Error("opening links needs Desktop Phoenix");
      open(String(url));
    },
  };
  const nativeView = new Proxy(nativeNs, {
    get: (t, key) => (key in t ? t[key] : typeof key === "symbol" || key === "then" ? undefined : (stub().native as Ns)?.[key]),
  });
  const own: Ns = { pluginHelpers: {}, native: nativeView, themes: makeThemes(), quickCss: makeQuickCss() };
  return new Proxy(own, {
    get(t, key) {
      if (key in t) return t[key];
      if (typeof key === "symbol" || key === "then") return undefined;
      return stub()[key];
    },
    has: (t, key) => key in t || (typeof key === "string" && NAMESPACES.includes(key)),
  });
}

function hostThemes(): PhoenixThemes | null {
  const themes = (phoenix as { themes?: PhoenixThemes }).themes;
  return themes && typeof themes.list === "function" ? themes : null;
}

type PhoenixThemes = NonNullable<typeof phoenix.themes>;

function warnOnce(seen: Set<string>, what: string) {
  if (seen.has(what)) return;
  seen.add(what);
  phoenix.log.warn(`[native] ${what}`);
}

// VencordNative.themes: the installed themes as Equicord's theme headers. Uploading and deleting
// are web-only in Equicord too; here they happen in Cindercord's Themes page.
function makeThemes(): Ns {
  const seen = new Set<string>();
  return {
    getThemesList: async () => {
      const themes = hostThemes();
      if (!themes) return [];
      return themes.list().map((t) => ({
        fileName: t.id,
        name: t.name || t.id.replace(/\.theme\.css$|\.css$/i, ""),
        author: t.authors.join(", ") || "Unknown Author",
        description: t.description ?? "A Discord Theme.",
      }));
    },
    getThemeData: async (_fileName: string): Promise<string | undefined> => {
      warnOnce(seen, "theme files are read by Cindercord itself, so their text is not available to plugins");
      return undefined;
    },
    getSystemValues: async () => ({}),
    openFolder: async () => {
      const themes = hostThemes();
      if (!themes) throw new Error("themes need a newer Cindercord");
      themes.openThemesDir();
    },
    uploadTheme: async () => {
      throw new Error("uploadTheme is WEB only");
    },
    deleteTheme: async () => {
      throw new Error("deleteTheme is WEB only");
    },
  };
}

// VencordNative.quickCss: reads Cindercord's Quick CSS. It is edited in Cindercord's Themes page,
// so the editor calls open the themes folder and set() is refused with a clear message.
function makeQuickCss(): Ns {
  const seen = new Set<string>();
  const openFolder = async () => {
    const themes = hostThemes();
    if (!themes) throw new Error("Quick CSS needs a newer Cindercord");
    themes.openThemesDir();
  };
  return {
    get: async () => hostThemes()?.quickCss() ?? "",
    set: async (_css: string) => {
      throw new Error("Quick CSS is edited in Cindercord's settings, under Themes");
    },
    addChangeListener: (_cb: (css: string) => void) => warnOnce(seen, "Quick CSS changes are not reported to plugins"),
    addThemeChangeListener: (_cb: () => void) => warnOnce(seen, "theme changes are not reported to plugins"),
    openFile: openFolder,
    openEditor: openFolder,
    getEditorTheme: () => "vs-dark",
  };
}
