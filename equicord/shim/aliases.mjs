// SPDX-License-Identifier: GPL-3.0-or-later
// Equicord import specifier -> shim file. Shared by build.mjs (esbuild, on the PC) and the
// speedproof plugin (its in-engine linker, on the phone), so both resolve imports the same way.

export const EXACT = {
  "@utils/types": "index.ts",
  "@utils/constants": "constants.ts",
  "@utils/Logger": "logger.ts",
  "@utils/index": "util.ts",
  "@utils": "util.ts",
  "@api/Settings": "settings.ts",
  "@api/Commands": "commands.ts",
  "@api/MessageEvents": "messageEvents.ts",
  "@api/DataStore": "datastore.ts",
  "@api/PluginManager": "pluginManager.ts",
  "@components/ErrorBoundary": "errorBoundary.ts",
  "@webpack/common": "common.ts",
  "@webpack": "webpack.js",
  "@shared/SettingsStore": "_stub.js",
  "@api/ContextMenu": "menu.ts",
  "@api/MessagePopover": "ui.ts",
  "@api/ChatButtons": "ui.ts",
  "@api/MessageAccessories": "ui.ts",
  "@api/MessageDecorations": "ui.ts",
  "@api/MemberListDecorators": "ui.ts",
  "@api/HeaderBar": "ui.ts",
  "@api/UserArea": "ui.ts",
  "@api/ProfileSections": "ui.ts",
  "@api/ServerList": "ui.ts",
  "@api/Notifications": "notify.ts",
  "@api/Notices": "notify.ts",
  "@api/index": "notify.ts",
  "@api/Badges": "badges.ts",
  "@api/MessageUpdater": "discordUtils.ts",
  "@api/UserSettings": "userSettings.ts",
  "@api/AudioPlayer": "audio.ts",
  "@utils/discord": "discordUtils.ts",
  "@utils/modal": "components.ts",
  "@components/Button": "components.ts",
  "@components/Card": "components.ts",
  "@components/CodeBlock": "components.ts",
  "@components/Heading": "components.ts",
  "@components/Paragraph": "components.ts",
  "@components/Text": "components.ts",
  "@components/BaseText": "components.ts",
  "@components/Span": "components.ts",
  "@components/Link": "components.ts",
  "@components/Notice": "components.ts",
  "@components/FormSwitch": "components.ts",
  "@components/Switch": "components.ts",
  "@components/ExpandableCard": "components.ts",
  "@components/Divider": "components.ts",
  "@components/ErrorCard": "components.ts",
  "@components/margins": "components.ts",
  "@components/TooltipContainer": "components.ts",
};

// Bare (non-@) package names that map to a shim instead of node_modules.
export const BARE = {
  react: "react.ts",
};

// Stylesheet imports, with or without a query ("./x.css?managed"): an empty module.
export const CSS_RE = /\.s?css(\?.*)?$/;

// Known @utils subpaths routed to the util shim.
export const UTIL_SUBPATH = /^@utils\/(text|misc|react|margins)$/;

// Everything else under these alias roots goes to the catch-all stub.
export const STUB_ROOTS = /^@(api|utils|webpack|components|shared|plugins|equicordplugins|main)\b/;

// Module file extensions in esbuild's default resolve order (.css resolves to an empty module).
export const EXTS = [".tsx", ".ts", ".jsx", ".js", ".css", ".json"];
