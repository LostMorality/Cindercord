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

writeFileSync(new URL("../docs/plugins.md", import.meta.url), `# Plugins you can install

${plugins.length} plugins to pick from. None are installed until you choose them: open **User Settings**, go to **Plugin Catalog** under **Cindercord** and press **Install** on the ones you want. Equicord's own plugins are on the **Equicord** page next to it.

This list is written by \`scripts/plugin-list.mjs\` from a release's catalog.

| Plugin | What it does |
| --- | --- |
${rows.join("\n")}
`);
console.log(`${plugins.length} plugins`);
