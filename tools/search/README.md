# Local Search Workspace

Build the CLI and daemon together from the repository root. The CLI uses the
shared search core for discovery and communicates with the index over HTTP.

~~~sh
cargo build --manifest-path tools/search/Cargo.toml --workspace --locked
~~~

## CLI

Keep `unity-asset-search` (package `unity-asset-search-cli`) and
`unity-asset-search-daemon` in the same directory on PATH. From a Unity project
or a directory below it, run the following commands.

~~~sh
unity-asset-search daemon ensure
unity-asset-search status
unity-asset-search search red button -t Prefab --in Assets/UI -n 10
unity-asset-search find --type Script --format paths
unity-asset-search suggest 'in:Assets/'
unity-asset-search refs 'Assets/UI/Icons.png#21300000' --all --json
unity-asset-search refs Assets/Menu.prefab -d outgoing -f paths
unity-asset-search reindex --path Assets/UI Assets/Scripts --no-wait
unity-asset-search daemon stop
~~~

Global flags apply before or after a subcommand. Command-line values take
precedence over environment variables.

| Option | Environment variable | Purpose |
| --- | --- | --- |
| `-p, --project DIR` (alias `--project-root`) | `UNITY_SEARCH_PROJECT` | Select the project root |
| `--index-dir DIR` | `UNITY_SEARCH_INDEX_DIR` | Select a custom index directory |
| `--url URL` (alias `--base-url`) | `UNITY_SEARCH_URL` | Override the HTTP(S) base URL |
| `--token TOKEN` | `UNITY_SEARCH_TOKEN` | Override the bearer capability |

With no project specified, discovery walks up from the current directory. It
prefers the nearest ancestor containing both `Assets/` and `ProjectSettings/`,
then the nearest with `Assets/`, then the current directory.

`-f, --format compact|json|paths` defaults to compact lines. For `search` and
`refs`, `paths` prints unique paths in hit order. `--json` overrides `--format`.
JSON output contains the API payload for single requests, merged hits for
`refs --all`, and structured lifecycle data for `daemon` commands.

| Command | Behavior |
| --- | --- |
| `search` (aliases `s`, `find`) | Join query words with spaces. Supply text, `-t/--type KIND` or `--in PREFIX` (alias `--in-path`). Default limit 20. |
| `refs` (alias `references`) | Accept a 32-hex GUID, project-relative path or `path#file_id`. `--file-id` overrides a numeric suffix. `-d/--dir` (alias `--direction`) accepts `incoming` (default) or `outgoing`. Default limit 50. |
| `suggest PREFIX` | Return up to 10 suggestions by default. |
| `health`, `status` | Query API health or project indexing and watcher state. |
| `reindex` (alias `index`) | Incremental scan by default. `--full` rebuilds, `--path PATH...` scopes updates, `--no-wait` queues work and returns immediately. |
| `skill` | `skill install [--target agents\|claude\|codex] [--project] [--dir DIR]` installs the embedded `SKILL.md` offline; `skill print` writes it to stdout. |
| `bench` | Repeat `--query` or supply `--query-file`. Inline queries work when `scripts/bench_queries.txt` is absent. `--warmup` and `--repeat` default to 1. Prints JSON timings. |

Use `-n/--limit` for search, references, suggestions and benchmarks. Pass the
previous `next_cursor` to `refs --cursor`. `--all` follows up to 20 pages,
retaining the server total and any remaining cursor. Retry the query if the
index generation changes between pages.

### Daemon lifecycle

`daemon ensure` checks health and the project reported by status. It reuses a
matching daemon or launches the sibling executable. `daemon start` requires a
stopped project. Both start detached on `127.0.0.1:0` with file watching enabled
and wait up to 15 seconds for endpoint publication and readiness. Options are
`--listen ADDR`, `--no-watch`, `--everything` (alias `--search-everything`),
`--no-auto-reindex`, `--no-registry`, `--daemon-bin PATH` and `--wait-ms MS`.
`daemon status` reports running or stopped. `daemon stop` requests shutdown and
waits briefly for cleanup. Health indicates HTTP readiness. Check `status` for
index progress. The current Tantivy stores use `tantivy-v5` and `refs-tantivy-v3`
so the initial scan builds fresh indexes after an upgrade from Tantivy 0.25.

## Endpoint discovery

1. Explicit `--url` and `--token` together bypass file discovery. A single
   override replaces the corresponding discovered value.
2. Check `<index-dir>/endpoint.v1.json`, then the legacy `token` in that directory.
3. Check `Library/unity-asset-search/endpoint.v1.json`, then
   `.unity-asset-search/endpoint.v1.json` under the project.
4. Match the canonical project in the user registry and read its `endpoint_path`.
5. Use `http://127.0.0.1:9781` with the legacy project `token` file.

Malformed or unsupported descriptors are errors. The CLI disables redirects
and proxies and limits HTTP bodies, including errors and chunked responses, to
16 MiB. Treat `endpoint.v1.json` and `token` as credentials.

### User registry

`UNITY_SEARCH_REGISTRY_DIR` selects the registry directory. Defaults are
`%LOCALAPPDATA%/unity-asset-search` on Windows,
`$HOME/Library/Caches/unity-asset-search` on macOS, and
`$XDG_CACHE_HOME/unity-asset-search` or `$HOME/.cache/unity-asset-search` on Linux.

`endpoints.v1.json` contains `version` 1 and an `entries` array. Each entry
contains `project_root`, `index_dir`, `endpoint_path`, `listen_addr` and
`updated_unix_ms`. The registry never stores tokens. Writers lock
`endpoints.v1.lock` and atomically replace the file. Project matching normalizes
separators and Windows verbatim prefixes and ignores case on Windows. Clean
shutdown removes the matching registration and instance-owned descriptor.
Pass `--no-registry` to the daemon to disable registration. For a custom index
with registration disabled, supply `--index-dir` on subsequent calls.

## HTTP v1 for Editor clients

Read `listen_addr` and `token` from the version 1 endpoint descriptor. Send
`Authorization: Bearer <token>` on every request, including health. Browser
`Origin` headers are rejected. Loopback listeners require a numeric loopback
`Host` with the matching port when supplied. A non-loopback listener requires
`--allow-non-loopback` on the daemon. URL-encode query values.

| Method and route | Query and result |
| --- | --- |
| `GET /v1/health` | `ok`, `api_version` and daemon `version` |
| `GET /v1/status` | Project, scan roots, counts, indexing progress and watcher state |
| `GET /v1/search` | `q`, optional `limit`. Strict search precedes bounded fuzzy fallback. |
| `GET /v1/suggest` | Optional `prefix` and `limit` |
| `GET /v1/references` | `guid` or `path`, optional `file_id`, `direction`, `limit` and `cursor` |
| `POST /v1/reindex` | `full`, repeated `path` (legacy `paths`), `wait`. `wait=false` returns HTTP 202. |
| `POST /v1/shutdown` | HTTP 200 with `{"ok":true,"shutting_down":true}` and graceful shutdown |

A supplied `guid` takes precedence and must contain exactly 32 hexadecimal
characters. Otherwise the daemon reads `<project_root>/<path>.meta`. Missing
selectors, paths escaping the project and missing or invalid GUID metadata
return HTTP 400. Send signed 64-bit `file_id` separately in HTTP requests.

`direction=incoming` returns referencing sources. `direction=outgoing` returns
one hit per target GUID. The v1 fields `source_path`, `source_kind`, `stable_id`
and `location` then identify the target. Unresolved targets use `guid:<guid>`
and kind `External`. `contexts` and `objects` describe the referencing source,
with up to 10 of each per hit. Outgoing contexts include `target_file_id` for
nonzero IDs. The `file_id` filter applies to the referenced ID. The response
reports `direction` as `Incoming` or `Outgoing`. Use `total_hits`, `generation`,
`truncated` and `next_cursor` to page through stable IDs.

## Verification

~~~sh
cargo fmt --manifest-path tools/search/Cargo.toml --all -- --check
cargo clippy --manifest-path tools/search/Cargo.toml --workspace --all-targets --locked -- -D warnings
cargo nextest run --manifest-path tools/search/Cargo.toml --workspace --locked
cargo audit --file tools/search/Cargo.lock
~~~
