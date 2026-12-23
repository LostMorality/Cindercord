# Cindercord for Windows

Cindercord adds plugins and themes to Discord Phoenix, Discord's new native desktop client.

- **You pick your plugins.** Nothing is installed or turned on for you. There are over 160 to choose from, each with its own switch and settings: message logger, translate, profile sets, better folders, hidden client badges, quest runner and more. See the [full list](docs/plugins.md).
- **Equicord's plugins too**: 26 more install from Equicord's own source, unchanged, with each one's limits listed before you install it. That makes more than 180 plugins you can use today, and none of them are empty placeholders.
- **Themes and Quick CSS**, copied over from your old setup.
- **Updates itself**, both Cindercord and its plugins.

Client mods are against Discord's terms of service. Use it at your own risk.

Built on Sunbird (github.com/sunbird-tools/sunbird) and Equicord (github.com/Equicord).

The Android version (translator and plugins for Discord Phoenix on phones) is in [mobile/](mobile/).

## Install (Windows)

1. Download `Cindercord-windows-x86_64.exe` from the [latest release](https://github.com/LostMorality/Cindercord/releases/latest). On an ARM PC (Snapdragon), take `Cindercord-windows-aarch64.exe`.
2. Double-click it. The file isn't signed, so Windows may show "Windows protected your PC": press **More info**, then **Run anyway**.
3. Press **Install Cindercord**. That's the only question: it downloads Discord Phoenix if you need it, sets everything up and opens Discord. Your normal Discord app stays as it is.

**Already using Sunbird or Equicord 2?** The same window offers to replace it. Your Sunbird plugins, themes and settings come along, and the old mod is uninstalled for you.

From then on, start Discord with the **Cindercord** shortcut. It updates itself.

On the first start a **Welcome to Cindercord** window asks how it should start: with Windows or not, and whether it updates on launch. You can change that any time. Its **Choose plugins** button opens the plugin list, where you install only what you want.

### Using it

Open **User Settings** and scroll to **Cindercord**. **Plugin Catalog** is where you install plugins, **Plugins** turns yours on and off and holds their settings, **Themes** picks your theme, and **Equicord** installs Equicord's plugins.

Need help with a problem? Type `/debug-private` in any chat: it shows your version, Discord build and plugins, only to you. `/debug-public` posts the same thing for others to see, and `/plugins-private` and `/plugins-public` list just your plugins.

### Coming from Equicord or Vencord?

You don't have to set anything up again. Cindercord reads what you already have (it only reads, it never changes your old setup):

- **Themes**: every time it starts, it copies the themes from Equicord, Vencord, Equibop, Vesktop and BetterDiscord, and turns on the theme you use in Equicord.
- **Quick CSS**: copied once from Equicord (or the first of the others that has one), if you have none in Cindercord yet.
- **Plugins**: open **Settings > Equicord**. If plugins you use in Equicord or Vencord can run here, an **Add my plugins** button installs them all at once.

This works the same whether you used Discord, Discord PTB or Discord Canary, since they all keep Equicord's settings in the same place.

### What gets installed

Cindercord is two files:

- `Cindercord.exe`, the launcher. It installs itself to `%LOCALAPPDATA%\Cindercord\`, keeps itself and the DLL up to date, and starts Discord Phoenix with Cindercord loaded.
- `phoenix.dll`, the runtime that runs inside Discord.

Settings, plugins and themes live in `%LOCALAPPDATA%\DiscordPhoenix\cindercord\`.

How to write a plugin and the plugin API are described in the upstream Sunbird README, kept as [README-SUNBIRD.md](README-SUNBIRD.md), and in [crates/runtime/phoenix.d.ts](crates/runtime/phoenix.d.ts).

## Equicord plugins

Settings has an **Equicord** page that lists Equicord's plugins. Install builds the plugin on your PC from Equicord's source (no prebuilt plugin is downloaded) and saves it as a Cindercord plugin.

- Each card has a badge: **Full Support** (works as on Equicord), **Partial Support** (runs, some parts are missing; the card says which) or **Unavailable** (needs something desktop Cindercord doesn't have yet; no Install button).
- Before a build runs, the page lists what it can reach (your messages, Discord as you, other websites...) and you press **Allow**. An update that wants more than the copy you have asks again.
- Plugins that send messages, react, change your account, server or status, automate things, contact other services or rewrite what you send start off. Turn them on with their switch.

### Regenerating the vendored Equicord assets

The runtime embeds three generated files from `crates/runtime/assets/equicord/`: `builder.js` (the builder and shim), `compat.json` (each plugin's badge and reason) and `snapshot.json` (the offline plugin list). `scripts/build-win.ps1` does not rebuild them. After changing anything in `equicord/builder`, `equicord/shim` or the plugin table, regenerate and commit them. You need Node.js; run `npm ci` in `equicord/` once.

```powershell
cd equicord
node build.mjs --typecheck   # writes builder.js; the type check needs TypeScript (npm i -D typescript, or set TYPESCRIPT_FROM)
node build.mjs --check       # fails when the committed builder.js is stale
node tools/compat.mjs --tsv <plugins.tsv> --inventory <equicord-inventory.jsonl> --src <Equicord checkout>   # writes compat.json and snapshot.json; add --check to verify
node tools/bulk.mjs --src <Equicord checkout> --inventory <equicord-inventory.jsonl> --out <folder>         # optional: builds and loads every plugin offline
```

Then run the tests (`cargo +stable-x86_64-pc-windows-gnu test -p phoenix-runtime`): they check the embedded files against each other.

## Uninstalling

Open the Start Menu and pick **Uninstall Cindercord**, or remove it in Windows Settings > Apps > Installed apps. Opening the file you downloaded again offers it too, along with repairing Discord.

It asks whether to keep your plugins, themes and settings for next time or delete them as well, then does the rest: it closes Discord, removes Cindercord with its shortcuts and its autostart entry, and points Discord's own shortcuts and `discord://` links back at Discord. Discord Phoenix stays installed, unless Cindercord downloaded it and you still have your normal Discord app.

For scripts: `Cindercord.exe --quiet` installs and `Cindercord.exe --quiet --uninstall` uninstalls (keeping your settings) without asking anything.

## Building on your PC

You need [rustup](https://rustup.rs) and a MinGW-w64 gcc with binutils on `PATH` (for example `winget install BrechtSanders.WinLibs.POSIX.UCRT`). MSVC is not needed.

From the repository folder, in PowerShell:

```powershell
pwsh scripts/build-win.ps1
```

That one command:

1. installs the `stable-x86_64-pc-windows-gnu` toolchain if it is missing,
2. copies the toolchain's `dlltool.exe` and your `as.exe` into `..\build\wintools` (Git's MinGW `dlltool` makes import libraries its own linker can't use),
3. builds the launcher and the DLL in release mode into `..\build\target`,
4. copies them to `..\build\out` as `Cindercord-windows-x86_64.exe` and `phoenix-windows-x86_64.dll`, next to `discord.json`.

Without `windres.exe` on `PATH` the build still works, but the files get no version info or icon, and antivirus tools trust them less.

To try a local build as an update feed, write its manifest and point the launcher at a local web server:

```powershell
pwsh scripts/make-latest.ps1 -Assets ..\build\out -Version 0.8.6
# serve ..\build\out on http://127.0.0.1:8000, then:
$env:SUNBIRD_SITE = "http://127.0.0.1:8000"
```

## Making a release

Every push to `main` that changes more than documentation releases by itself, as the next `v<version>-cc.<n>` (`<version>` is the one in the root `Cargo.toml`). Pushing a `v*` tag releases under that tag instead. Nothing is published unless the full CI passes.

The `Cindercord release` workflow (`.github/workflows/cindercord-release.yml`):

- builds the launcher and DLL for x64 and arm64 with MSVC and a static C runtime,
- bundles the plugins (`web/tools/bundle-plugins.ts`),
- writes `latest.json` with `scripts/make-latest.ps1`,
- uploads everything to the GitHub release.

Release assets:

| File | What it is |
| --- | --- |
| `Cindercord-windows-x86_64.exe`, `Cindercord-windows-aarch64.exe` | the launcher |
| `phoenix-windows-x86_64.dll`, `phoenix-windows-aarch64.dll` | the runtime |
| `latest.json` | the update manifest |
| `discord.json` | the Discord Phoenix build Cindercord supports, with its SHA-256 |
| `index.json`, `<plugin>.wasm`, `<plugin>.js` | the plugin catalog and plugins |

Installed copies read `https://github.com/LostMorality/Cindercord/releases/latest/download/latest.json`. Every file they download must match the SHA-256 and size listed there, or it is thrown away and the old file stays. `latest.json` also keeps Sunbird's `version.json` fields (`loader`, `loader_crcs`, `launcher_crcs`, `plugins`, `wasm_plugins`).

The exe is not code-signed, so Windows SmartScreen warns on first run: click **More info**, then **Run anyway**.

## Something wrong?

Found a bug or have an idea? Message **nolifepops** on Discord. Take tokens, messages and account details out of logs and screenshots first.

## Licence

GPL-3.0-only. See `LICENSE`, and `NOTICE` for where the code comes from and why Sunbird's EUPL-1.2 code may be shipped under the GPL. Third-party licence texts are in `LICENSES/`.
