# Architecture

`unity-asset` is structured as a layered synchronous Rust workspace for Unity editor YAML and compiled binary assets, plus an isolated companion search workspace under `tools/search/`.

## Core SDK Crates

| Crate | Responsibility | Key Invariants |
|---|---|---|
| `unity-asset-core` | `UnityValue` (`<= 32` B), `TypedArray`, `UnityClass`, `ClassId`, `PathId(i64)`, `Guid`, `ScriptId`, `PPtr`, `YamlRef`, `LineEnding`, `UnityAssetError`, static `class_ids` | Synchronous, zero format/runtime deps, `size_of::<UnityValue>() <= 32` |
| `unity-asset-yaml` | `YamlScanner` (zero-DOM event scanner), `YamlDocument` (header splitter + `granit-parser` span CST + surgical `PatchWriter`), canonical emitter for new docs | Byte-identical untouched round-trip; minimal diff on edit; preserves BOM, LF/CRLF, `stripped`, comments, empty keys, duplicate keys, untagged `.meta`, hex scalars |
| `unity-asset-binary` | Unified binary read + write (`write` feature): `io`, `storage` (`SharedBytes`/`DataView`), `compression` (LZ4/LZMA/Brotli/Gzip), arena `TypeTree` + compiled schema + `SchemaResolver` + TPK v1/v2, `SerializedFile` (v<9..v26), `AssetBundle` (UnityFS v6..v9 + UnityWeb/Raw v1..v6), `WebFile` | Single schema traversal for decode/skip/scan/encode; preserves all bundle nodes (`flags=0` `.resS`); exact decompressed lengths; streaming `Write + Seek` writers; `unsafe fn` boundary for `mmap` |
| `unity-asset-decode` | Media codecs (`texture`, `texture-advanced`, `audio`, `sprite`, `mesh`): shared `StreamingInfo`/`ResourceResolver`, BGRA-corrected compressed texture decoding + high-precision formats + RGBA encode, FSB5 sniffing/extraction + interleaved PCM, real Mesh `VertexData` decode + OBJ, Sprite `m_RD.textureRect` + `SpriteAtlas` | Zero fake-`Ok` stubs; every decoded format verified against real pixel/PCM/geometry fixtures |
| `unity-asset` | Facade & workflow engine: lazy `ProjectIndex`, `SourceStore`/`DocumentStore` with revision-tracked cache invalidation, `ObjectId`/`ObjectLocator`, unified `ObjectView` (`SnapshotView` & `OverlayView`), transactional `EditSession`/`ChangeSet`/`SavePlan`, single generic `ReferenceGraph<K, E>`, `ResourceStore`, TPK-derived borrowed typed views & modular domain editors | No split-brain reads; atomic rollback on edit error; deterministic collision-free saves |
| `apps/unity-asset-cli` | Single synchronous + `rayon`-parallel CLI (`inspect`, `find`, `graph`, `stats`, `export`, `edit`, `repack`) | One shared export engine, collision-free output paths, non-zero exit codes on failure |

## Isolated Search Workspace (`tools/search/`) & Unity Editor Package (`tools/unity-editor/`)

`tools/search/` hosts `unity-asset-search-core`, `unity-asset-search-index`, `unity-asset-search-daemon`, and `unity-asset-search-cli` (shipping the `unity-asset-search` CLI binary) in an independent Cargo workspace. It consumes `unity-asset-yaml::scan` and `unity-asset-binary` while keeping HTTP/indexing dependencies (`tantivy`, `axum`, `tokio`, `notify`) out of the core SDK lockfile and release graph.

`tools/unity-editor/` ships an Editor-only Unity Package Manager (UPM) client (`com.latias94.unity-asset-search`, zero runtime code, zero native DLLs) that talks to the local `unity-asset-search-daemon` over authenticated loopback HTTP (`endpoint.v1.json` + user-level endpoint registry), surviving Unity Domain Reloads and sharing the exact same index with CLI/Agent workflows.
