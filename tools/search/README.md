# Local Search Workspace

This standalone workspace provides the search core, persistent index, HTTP daemon,
and CLI without adding search or HTTP dependencies to the SDK workspace.

## CLI Connection Discovery

All commands (`health`, `status`, `search`, `suggest`, `references`, `reindex`, and
`bench`) use the same endpoint discovery and bearer authentication:

1. Look for `endpoint.v1.json` under `Library/unity-asset-search/`, then
   `.unity-asset-search/`, relative to `--project-root` (the current directory by default).
2. Read the descriptor's listen address and capability token. If no descriptor
   exists, use the legacy `token` file and `http://127.0.0.1:9781`.
3. Apply `--url` and `--token` overrides independently. `--base-url` remains an alias
   for `--url`. Use `--index-dir` to discover a custom daemon index location.

Malformed or unsupported descriptors are errors rather than silent fallbacks.
Providing both URL and token explicitly bypasses discovery. All HTTP response
bodies, including errors and chunked responses, are limited to 16 MiB. Redirects
and proxy discovery are disabled for direct daemon connections.

## HTTP Contract

The daemon requires a bearer capability on every route, including health checks.
Browser `Origin` headers are rejected. Loopback listeners require a numeric
loopback `Host`, with a matching port when supplied. Non-loopback listeners
require the explicit `--allow-non-loopback` flag.

The daemon atomically replaces `endpoint.v1.json` after binding its listener.
Publication and shutdown cleanup share an advisory lock; an older instance does
not delete a newer instance's descriptor. Treat endpoint and legacy token files
as credentials.

`/v1/references` accepts exactly 32 hexadecimal GUID characters and signed 64-bit
file IDs. Use `limit` and the returned `next_cursor` for pagination. Search tries
strict matches before bounded fuzzy fallback, preserving type and path filters.

## Verification

```sh
cargo fmt --manifest-path tools/search/Cargo.toml --all --check
cargo clippy --manifest-path tools/search/Cargo.toml --workspace --all-targets -- -D warnings
cargo nextest run --manifest-path tools/search/Cargo.toml --workspace
```
