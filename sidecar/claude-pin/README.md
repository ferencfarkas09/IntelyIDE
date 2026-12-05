# Claude CLI pin

IntelyIDE does **not** ship Claude Code (`@anthropic-ai/claude-code`): it is Anthropic software under Anthropic's terms. This folder holds only
the **pin**: which exact version a server gets, and the hash of every tarball it is made of. Same idea as `../sdk-pin/`, for the CLI that
agents run on a server (Settings > Servers > Set up, and the Servers console's Update).

| File | Purpose |
|---|---|
| `package.json` | one dependency, `@anthropic-ai/claude-code`, at one exact version |
| `package-lock.json` | npm lockfile v3: every entry has a `resolved` URL on `registry.npmjs.org` and a sha512 `integrity`; the eight platform packages (the native binary lives there) are listed as `optional` |

## What happens on a server

`crates/servers/src/claudepin.rs` uploads these two files to `~/.intely/claude-src` and runs, on the server:

1. `npm ci --ignore-scripts --os=linux --cpu=<x64|arm64> --libc=<glibc|musl>`: the lock file decides every file; **no install script of any package runs**;
2. links `bin/claude` to the native binary of the platform package;
3. checks that `claude --version` names the pinned version, **before** anything is moved into place;
4. only then moves the folder to `~/.intely/claude-<version>` and switches `~/.intely/claude` to it with one atomic rename.

A mismatch (a wrong version, a missing binary, a failed `npm ci`) leaves the old install exactly as it was. Update (Servers console) installs a newer pin
beside the old one the same way and only touches a Claude CLI the IDE installed itself (`~/.intely/claude`), never your own.

## Changing the pin

By hand, on purpose (it is a supply-chain trust root, `CODEOWNERS` lists it, Dependabot never lists it):

```sh
cd sidecar/claude-pin
npm pkg set dependencies.@anthropic-ai/claude-code=<x.y.z>
npm install --package-lock-only --ignore-scripts
```

Then `pnpm --filter @intely/sidecar test` (the pin test checks that `package.json` and the lock agree, that every entry has a registry URL and a sha512,
and that the platform packages stay optional) and `cargo test -p intely-servers claudepin`.
