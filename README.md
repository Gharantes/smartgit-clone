# smartgit-clone

An open-source Git client inspired by SmartGit.

Built with [Tauri 2](https://tauri.app) (Rust backend calling the `git` CLI, TypeScript UI).
See [docs/smartgit-analysis.md](docs/smartgit-analysis.md) for scope and milestones.

## Development

Requires Rust, Node 24+, pnpm, `git`, and the [Tauri system dependencies](https://tauri.app/start/prerequisites/).

```sh
pnpm install
pnpm tauri dev   # run the app
pnpm test        # UI tests: graph layout, file status, diff parsing
(cd src-tauri && cargo test)   # backend tests: git commands on temporary repos
```
