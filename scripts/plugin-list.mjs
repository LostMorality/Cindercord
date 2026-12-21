// Writes docs/plugins.md from a release's index.json:
//   gh release download -R LostMorality/Cindercord -p index.json -D <folder>
//   node scripts/plugin-list.mjs <folder>/index.json
import { readFileSync, writeFileSync } from "node:fs";

const [file] = process.argv.slice(2);
if (!file) {
   console.error("usage: node scripts/plugin-list.mjs <index.json>");
   process.exit(1);
}

const index = JSON.parse(readFileSync(file, "utf8"));
const plugins = (Array.isArray(index) ? index : index.plugins)
   .filter(({ platform }) => !platform || platform.some(name => name === "desktop" || name.startsWith("windows")))
   .sort((a, b) => a.name.localeCompare(b.name));
const cell = text => (text ?? "").replace(/\s*\(Desktop\)$/, "").replace(/\s+/g, " ").replaceAll("|", "\\|");
const rows = plugins.map(({ name, description }) => `| [${name}](../plugins/${name}) | ${cell(description)} |`);

writeFileSync(new URL("../docs/plugins.md", import.meta.url), `# Bundled plugins

${plugins.length} plugins ship with Cindercord for Windows. Turn them on in **User Settings**, on the **Plugins** page under **Cindercord**. Equicord's own plugins are on the **Equicord** page next to it.

This list is written by \`scripts/plugin-list.mjs\` from a release's catalog.

| Plugin | What it does |
| --- | --- |
${rows.join("\n")}
`);
console.log(`${plugins.length} plugins`);
