---
name: unity-asset-search
description: >-
  Fast local search and incoming/outgoing reference lookup for Unity projects via the
  unity-asset-search CLI and background unity-asset-search-daemon (finds Prefabs, Scenes,
  Scripts, hierarchy nodes, C# MonoBehaviour usages, sub-asset Sprite fileIDs, and
  AssetBundle containers in milliseconds without Unity Editor running). Use instead of
  brute-force ripgrep over Unity YAML when searching Unity assets or tracing GUID/asset references.
---

# Unity Asset Search

Use `unity-asset-search` (backed by the local out-of-process `unity-asset-search-daemon`) to query large Unity projects in milliseconds with compact, token-efficient output.

## When to Use This Instead of `rg` / `grep`

Prefer `unity-asset-search` whenever you need to:
- **Find Prefabs, Scenes, Materials, Scripts, Textures, or Audio assets** by name, path prefix, hierarchy node, or attached C# symbol (`search`).
- **Trace incoming references ("Used By")** before deleting, renaming, or refactoring a C# script, Prefab, Material, Texture, or specific Sprite sub-asset (`refs <path>` or `refs <path>#<file_id>`).
- **Trace outgoing dependencies ("Dependencies")** of a Prefab, Scene, Material, or AssetBundle (`refs <path> -d outgoing`).
- **Search compiled AssetBundle `m_Container` entries** when the daemon is started with `--everything`.

Use `rg` directly when searching inside C# method bodies or non-asset config files.

## Quick Workflow

1. **Ensure the daemon is running** (idempotent — reuses an existing daemon for the project or starts a detached `--watch` instance on an ephemeral loopback port):
   ```sh
   unity-asset-search daemon ensure
   ```
   Pass `--index-dir <EXTERNAL_DIR>` if you prefer storing the index outside the repository (the daemon registers the project in the per-user endpoint registry so subsequent CLI and Unity Editor calls auto-discover it without repeating `--index-dir`).

2. **Check indexing readiness** (optional — if the daemon was just started on a cold project, wait until `indexing: false`):
   ```sh
   unity-asset-search status
   ```

3. **Search assets, hierarchy paths, script symbols, and exact `.meta` GUIDs**:
   ```sh
   # Multi-word search with type and folder filters (compact output by default)
   unity-asset-search search Shop Button -t Prefab --in Assets/UI -n 20

   # Find all Prefabs referencing a MonoBehaviour class name
   unity-asset-search s PlayerController -t Prefab

   # Resolve one or more exact .meta GUIDs without matching referencing files (single 1 ms call)
   unity-asset-search search guid:0123456789abcdef0123456789abcdef
   unity-asset-search search --guid 0123456789abcdef0123456789abcdef --guid fedcba9876543210fedcba9876543210 --json

   # Bare paths for shell pipelines
   unity-asset-search find -t Script --in Assets/Scripts -f paths
   ```

4. **Inspect incoming & outgoing references**:
   ```sh
   # Who references this script, prefab, or texture? (resolves .meta GUID automatically; excludes self-references by default)
   unity-asset-search refs Assets/Scripts/PlayerController.cs

   # Who references a specific Sprite sub-asset or internal object inside a scene/prefab?
   unity-asset-search refs "Assets/UI/Icons.png#21300000" --all

   # What external assets does a Prefab or Scene depend on? (excludes intra-file {fileID} self-links by default)
   unity-asset-search refs Assets/UI/ShopPanel.prefab -d outgoing --all

   # Include intra-file {fileID} self-references when needed
   unity-asset-search refs Assets/UI/ShopPanel.prefab -d outgoing --include-self

   # Full structured JSON (exact doc_file_id, doc_class_id, hierarchy_path, field_hint, source_line)
   unity-asset-search refs Assets/Scripts/PlayerController.cs --json
   ```

5. **Trigger manual reindex or stop the daemon**:
   ```sh
   # Incremental update for specific paths without waiting
   unity-asset-search reindex --path Assets/UI Assets/Scripts --no-wait

   # Full rebuild
   unity-asset-search reindex --full

   # Graceful shutdown (cleans up endpoint descriptor & user registry entry)
   unity-asset-search daemon stop
   ```

## Output & Token Discipline

- Default `--format compact` prints dense one-line hits (typically 5x–10x smaller than raw JSON and 20x+ smaller than grepping raw Unity YAML).
- Use `-f paths` when you only need unique asset paths.
- Use `--json` only when you need exact `file_id`, `class_id`, `next_cursor`, or full structured diagnostics.
- For paginated reference results (`truncated: true`), pass `--cursor <CURSOR>` or `--all` (follows up to 20 pages).

## Discovery & Safety Notes

- When `-p/--project` is omitted, `unity-asset-search` walks upward from the current working directory to the nearest Unity project root (`Assets/` + `ProjectSettings/`, then `Assets/`).
- The daemon binds loopback only (`127.0.0.1`), requires a per-instance bearer token (`endpoint.v1.json`), rejects browser `Origin` headers, and never stores tokens in the user-level endpoint registry.
- Both CLI and the optional Unity Editor UPM client (`tools/unity-editor`) share the exact same daemon and index, surviving Unity Domain Reloads.
