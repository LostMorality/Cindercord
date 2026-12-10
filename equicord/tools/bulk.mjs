// SPDX-License-Identifier: GPL-3.0-or-later
// Builds every Equicord plugin with the embedded builder (crates/runtime/assets/equicord/builder.js)
// and loads what it built in the real desktop runtime, offline. Both halves are ignored tests in
// crates/runtime/src/js/equicord_check.rs: bulk_build (builder in a locked-down realm, many at
// once) and bulk_load (start_hooked on a platform with stand-in UI and gateway, one process per
// batch because the runtime starts once per process).
//
// usage: node tools/bulk.mjs --src <Equicord checkout> --inventory <jsonl> --out <folder>
//        [--tag <short commit>] [--threads 8] [--batch 40] [--loaders 4] [--no-load]
// Needs cargo +stable-x86_64-pc-windows-gnu (PATH and CARGO_TARGET_DIR as for the normal build).
// Exits 1 when a loaded plugin shows a button, menu row or setting label over 21 characters
// (summary.json lists them under load.longLabels).

import { execFileSync, spawn } from "node:child_process";
import { existsSync, mkdirSync, readFileSync, rmSync, writeFileSync } from "node:fs";
import { dirname, join, resolve } from "node:path";
import { fileURLToPath } from "node:url";

const HERE = dirname(fileURLToPath(import.meta.url));
const WIN = resolve(HERE, "..", "..");
const TOOLCHAIN = "+stable-x86_64-pc-windows-gnu";

function args() {
  const out = { threads: 8, batch: 40, loaders: 4, load: true, tag: "local" };
  const argv = process.argv.slice(2);
  for (let i = 0; i < argv.length; i++) {
    const a = argv[i];
    const next = () => {
      if (i + 1 >= argv.length) throw new Error(`${a} needs a value`);
      return argv[++i];
    };
    if (a === "--src") out.src = resolve(next());
    else if (a === "--inventory") out.inventory = resolve(next());
    else if (a === "--out") out.out = resolve(next());
    else if (a === "--tag") out.tag = next();
    else if (a === "--threads") out.threads = Number(next());
    else if (a === "--batch") out.batch = Number(next());
    else if (a === "--loaders") out.loaders = Number(next());
    else if (a === "--no-load") out.load = false;
    else throw new Error(`unknown argument ${a}`);
  }
  for (const key of ["src", "inventory", "out"]) if (!out[key]) throw new Error(`--${key} is required`);
  for (const key of ["threads", "batch", "loaders"]) {
    if (!Number.isInteger(out[key]) || out[key] < 1) throw new Error(`--${key} must be a whole number above 0`);
  }
  return out;
}

// The phoenix-runtime lib test executable, built if needed.
function testExe() {
  const text = execFileSync(
    "cargo",
    [TOOLCHAIN, "test", "-p", "phoenix-runtime", "--lib", "--no-run", "--message-format=json"],
    { cwd: WIN, encoding: "utf8", maxBuffer: 256 << 20, stdio: ["ignore", "pipe", "inherit"] },
  );
  for (const line of text.split("\n")) {
    if (!line.startsWith("{")) continue;
    const m = JSON.parse(line);
    if (m.reason === "compiler-artifact" && m.target?.name === "phoenix_runtime" && m.profile?.test && m.executable) {
      return m.executable;
    }
  }
  throw new Error("cargo built no phoenix-runtime test executable");
}

function run(exe, test, env, log) {
  return new Promise((done, fail) => {
    const child = spawn(exe, [test, "--ignored", "--exact", "--nocapture", "--test-threads", "1"], {
      cwd: WIN,
      env: { ...process.env, ...env },
      stdio: ["ignore", "pipe", "pipe"],
    });
    const chunks = [];
    child.stdout.on("data", (d) => chunks.push(d));
    child.stderr.on("data", (d) => chunks.push(d));
    child.on("error", fail);
    child.on("close", (code) => {
      writeFileSync(log, Buffer.concat(chunks));
      done(code);
    });
  });
}

const LABEL_MAX = 21;
// UI the stand-in records whose `label` (and children's) is drawn as a button or menu row.
const LABELLED = new Set(["addMessageAction", "addComposerButton", "addHeaderButton", "addAccountButton", "addServerListButton"]);

const safe = (name) => name.replace(/[^A-Za-z0-9_-]/g, "_");

// The first line of an error, without the plugin tag and the noise that differs per plugin, so
// the same cause counts once.
function reason(text) {
  return String(text ?? "")
    .split("\n")[0]
    .replace(/^\[[^\]]+\]\s*/, "")
    .replace(/"[^"]{0,80}"/g, '"…"')
    .replace(/\b\d+\b/g, "N")
    .slice(0, 140);
}

function top(counts, n = 12) {
  return Object.entries(counts)
    .sort((a, b) => b[1] - a[1])
    .slice(0, n);
}

async function main() {
  const opt = args();
  const rows = readFileSync(opt.inventory, "utf8")
    .split("\n")
    .filter((l) => l.trim())
    .map((l) => JSON.parse(l));
  const buildDir = join(opt.out, "build");
  const loadDir = join(opt.out, "load");
  rmSync(opt.out, { recursive: true, force: true });
  mkdirSync(buildDir, { recursive: true });
  const jobs = rows.map((r) => ({ name: r.name, dir: r.dir, desc: r.desc ?? "", out: `eq-${safe(r.name)}.js` }));
  const jobsFile = join(opt.out, "jobs.jsonl");
  writeFileSync(jobsFile, jobs.map((j) => JSON.stringify(j)).join("\n") + "\n");

  console.log(`building the test executable`);
  const exe = testExe();
  console.log(`building ${jobs.length} plugins, ${opt.threads} at a time`);
  const t0 = Date.now();
  const code = await run(
    exe,
    "js::equicord_check::bulk_build",
    { EQ_SRC: opt.src, EQ_JOBS: jobsFile, EQ_OUT: buildDir, EQ_TAG: opt.tag, EQ_THREADS: String(opt.threads) },
    join(opt.out, "build.log"),
  );
  if (code !== 0 || !existsSync(join(buildDir, "build.jsonl"))) throw new Error(`bulk_build exited ${code}, see build.log`);
  const built = readFileSync(join(buildDir, "build.jsonl"), "utf8")
    .split("\n")
    .filter((l) => l.trim())
    .map((l) => JSON.parse(l));
  const ok = built.filter((b) => b.answer?.ok === true);
  const failed = built.filter((b) => b.answer?.ok !== true);
  const buildReasons = {};
  for (const b of failed) {
    const key = b.error ? `harness: ${reason(b.error)}` : `${b.answer.code} at ${b.answer.step}: ${reason(b.answer.detail)}`;
    buildReasons[key] = (buildReasons[key] ?? 0) + 1;
  }
  const perms = {};
  let off = 0;
  for (const b of ok) {
    for (const p of b.answer.permissions ?? []) perms[p] = (perms[p] ?? 0) + 1;
    if (b.answer.defaultOff) off++;
  }
  console.log(`built ${ok.length}/${built.length} in ${((Date.now() - t0) / 1000).toFixed(0)} s`);

  const summary = {
    tag: opt.tag,
    total: built.length,
    built: ok.length,
    failed: failed.length,
    builtOutsideApi: ok.filter((b) => !/\/_(api|core)\//.test(b.dir + "/")).length,
    totalOutsideApi: built.filter((b) => !/\/_(api|core)\//.test(b.dir + "/")).length,
    defaultOff: off,
    permissions: perms,
    buildFailures: failed.map((b) => ({
      name: b.name,
      dir: b.dir,
      code: b.answer?.code ?? "harness",
      step: b.answer?.step,
      detail: b.error ?? b.answer?.detail,
    })),
    topBuildReasons: top(buildReasons),
  };

  if (opt.load && ok.length) {
    const batches = [];
    for (let i = 0; i < ok.length; i += opt.batch) batches.push(ok.slice(i, i + opt.batch));
    console.log(`loading ${ok.length} builds in ${batches.length} batches, ${opt.loaders} at a time`);
    const reports = [];
    let next = 0;
    const worker = async () => {
      while (next < batches.length) {
        const at = next++;
        const home = join(loadDir, `b${String(at).padStart(2, "0")}`);
        mkdirSync(join(home, "plugins"), { recursive: true });
        const names = [];
        for (const b of batches[at]) {
          writeFileSync(join(home, "plugins", b.out), readFileSync(join(buildDir, b.out)));
          names.push(b.out.replace(/\.js$/, ""));
        }
        writeFileSync(join(home, "plugins.json"), JSON.stringify({ enabled: names }));
        const report = join(home, "report.json");
        const exit = await run(exe, "js::equicord_check::bulk_load", { EQ_HOME: home, EQ_REPORT: report }, join(home, "load.log"));
        if (exit !== 0 || !existsSync(report)) {
          reports.push({ batch: at, crashed: exit, names });
        } else {
          reports.push({ batch: at, ...JSON.parse(readFileSync(report, "utf8")) });
        }
      }
    };
    await Promise.all(Array.from({ length: Math.min(opt.loaders, batches.length) }, worker));
    const states = {};
    const loadReasons = {};
    const smokeErrors = {};
    const crashed = [];
    const perPlugin = [];
    const uiByPlugin = {};
    for (const r of reports) {
      for (const u of Array.isArray(r.ui) ? r.ui : []) (uiByPlugin[u.plugin] ??= []).push(u);
      if (r.crashed !== undefined) {
        crashed.push({ batch: r.batch, exit: r.crashed, plugins: r.names });
        continue;
      }
      for (const p of r.plugins) {
        if (!p.name.startsWith("eq-")) continue;
        states[p.state] = (states[p.state] ?? 0) + 1;
        if (p.state === "failed") {
          const key = reason(p.error);
          loadReasons[key] = (loadReasons[key] ?? 0) + 1;
        }
        perPlugin.push({
          name: p.name,
          shown: p.shown,
          state: p.state,
          error: p.error,
          permissions: p.permissions,
          settingTitles: p.settingTitles ?? [],
          errors: p.errors.slice(0, 5),
          warnings: (p.warnings ?? []).slice(0, 8),
        });
      }
      for (const [event, result] of Object.entries(r.smoke ?? {})) {
        for (const [plugin, error] of result.errors ?? []) {
          const key = `${event}: ${reason(error)}`;
          (smokeErrors[key] ??= []).push(plugin);
        }
      }
      for (const [plugin, error] of r.send?.errors ?? []) (smokeErrors[`send: ${reason(error)}`] ??= []).push(plugin);
    }
    summary.load = {
      states,
      loaded: (states.on ?? 0),
      crashedBatches: crashed,
      topLoadReasons: top(loadReasons),
      smokeErrors: top(Object.fromEntries(Object.entries(smokeErrors).map(([k, v]) => [k, v.length])), 20).map(
        ([k, n]) => [k, n, smokeErrors[k].slice(0, 6)],
      ),
    };
    for (const p of perPlugin) if (uiByPlugin[p.name]) p.ui = uiByPlugin[p.name];
    // The house rule: no button, menu row or setting toggle label over LABEL_MAX characters.
    const longLabels = [];
    for (const p of perPlugin) {
      const shown = [...(p.ui ?? []).filter((u) => LABELLED.has(u.kind)).flatMap((u) => [u.label, ...(u.children ?? [])]), ...p.settingTitles];
      for (const label of shown) {
        if (typeof label === "string" && [...label].length > LABEL_MAX) longLabels.push({ plugin: p.name, label });
      }
    }
    summary.load.longLabels = longLabels;
    writeFileSync(join(opt.out, "plugins.json"), JSON.stringify(perPlugin, null, 1));
    console.log(`loaded: ${JSON.stringify(states)}${crashed.length ? `, ${crashed.length} batch(es) crashed` : ""}`);
    if (longLabels.length) {
      console.error(`! ${longLabels.length} label(s) over ${LABEL_MAX} characters:`);
      for (const l of longLabels.slice(0, 20)) console.error(`  ${l.plugin}: ${JSON.stringify(l.label)}`);
      process.exitCode = 1;
    }
  }
  writeFileSync(join(opt.out, "summary.json"), JSON.stringify(summary, null, 1));
  console.log(`summary -> ${join(opt.out, "summary.json")}`);
}

main().catch((e) => {
  console.error(`! bulk: ${e.message}`);
  process.exit(1);
});
