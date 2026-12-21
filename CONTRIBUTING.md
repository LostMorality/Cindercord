# Contributing

Read [AGENTS.md](AGENTS.md) before changing code. It maps the crates, the build and debug loops, and the signing, privacy and style rules. It comes from upstream Sunbird, so where it mentions Gerrit, this page applies instead.

## Where changes go

- **Cindercord itself** (the Windows installer, the Equicord page, the plugins only Cindercord has): open a pull request here, against `main`.
- **Anything Sunbird has too** (the runtime, the hooks, a plugin that is also in [Sunbird](https://github.com/sunbird-tools/sunbird)): send it to Sunbird. Cindercord picks it up when it next merges Sunbird, and more people get it.
- **An Equicord plugin's own code**: send it to [Equicord](https://github.com/Equicord/Equicord). Cindercord builds those from Equicord's source and never changes them.

## Before you open a pull request

Build once with `pwsh scripts/build-win.ps1` (see [Building on your PC](README.md#building-on-your-pc)), then run:

```powershell
cargo +stable-x86_64-pc-windows-gnu clippy --workspace --all-targets -- -D warnings
cargo +stable-x86_64-pc-windows-gnu test --workspace
```

CI runs both again, along with the Linux, Android and ARM checks. All of them have to pass before a change is merged.

Say what you tested and on which Discord Phoenix build. Take tokens, message content and account details out of logs and screenshots.

By contributing you agree that your change is released under GPL-3.0-only, like the rest of Cindercord.
