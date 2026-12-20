# Changelog

All notable changes to this project will be documented in this file.

The format is based on [Keep a Changelog](https://keepachangelog.com/en/1.0.0/),
and this project adheres to [Semantic Versioning](https://semver.org/spec/v2.0.0.html).

## [Unreleased]

## [0.4.0] - 2026-12-20

### Search & Indexing (`tools/search`)
- Parallelized project discovery (`ignore::WalkBuilder::build_parallel`), script symbol extraction, and chunked document preparation across a bounded Rayon pool, cutting full reindex time by ~8.9x and directory scans by ~35x on large Unity repositories while keeping `IndexState` and Tantivy writes strictly deterministic.
- Eliminated duplicate `File::open` calls during YAML/text extraction, added a 512-byte `.meta` GUID prefix reader with full-read fallback, and skipped unnecessary content opens for known non-Unity binary media formats.
- Extended the daemon HTTP v1 API with `POST /v1/shutdown`, path-based `GET /v1/references?path=...`, target-resolved `direction=outgoing` references (`target_file_id` + `direction` response metadata), and a token-free per-user endpoint registry (`endpoints.v1.json`) for zero-flag cross-drive index discovery.
- Redesigned the CLI executable as `unity-asset-search` (`compact` / `json` / `paths` output, upward Unity project-root auto-discovery, `search` aliases & multi-word queries, `refs <GUID|path|path#file_id>` with `--dir` / `--cursor` / `--all`, `reindex --no-wait`, detached `daemon ensure|start|stop|status`, and offline `skill install|print`).
- Added canonical root AI Agent Skills (`skills/unity-asset/SKILL.md` and `skills/unity-asset-search/SKILL.md`, installable via `npx skills add Latias94/unity-asset` or offline via `unity-asset skill install` / `unity-asset-search skill install`).

### Unity Editor Package (`tools/unity-editor`)
- Added an Editor-only Unity Package Manager client (`com.latias94.unity-asset-search`, Unity 2021.3+, zero runtime footprint, zero native DLLs) with quick search (`Ctrl+Shift+K`), incoming/outgoing reference inspection (including Sprite sub-asset `fileID`s), Prefab/Scene hierarchy jump-to-node, and Project Settings daemon management.

### Dependencies & Releases
- Upgraded root SDK dependencies across major versions: `brotli` 9, `lz4_flex` 0.14, `object` 0.41, and `symphonia` 0.6 (zero-copy stream probing and direct interleaved sample decoding), plus lockfile refreshes.
- Upgraded `tools/search` dependencies across major versions: `tantivy` 0.27 (`tantivy-v5` / `refs-tantivy-v3` stores), `reqwest` 0.13 (rustls), `notify` 9, `rand` 0.10, and `tower-http` 0.7.
- Added `[package.metadata.binstall]` to `unity-asset-cli` (`cargo binstall unity-asset-cli`), upgraded pinned `cargo-dist` to `0.34.0`, extended the Release workflow to build, checksum, and attest four-platform `unity-asset-search` binary archives and the reproducible `com.latias94.unity-asset-search-0.4.0.tgz` UPM tarball alongside `unity-asset-cli`, and removed obsolete legacy scripts and superseded design docs.

### Migration Notes
- The search CLI binary is now named `unity-asset-search` (Cargo package remains `unity-asset-search-cli`) and defaults to compact human/agent-friendly output; pass `--json` (or `-f json`) for raw JSON payloads.
- Upgrading from Tantivy 0.25 uses fresh `tantivy-v5` and `refs-tantivy-v3` index subdirectories so existing projects rebuild cleanly on first startup without index format conflicts.

### Release Artifacts
- **Rust SDK & CLI**: Published on crates.io (`unity-asset-core`, `unity-asset-yaml`, `unity-asset-binary`, `unity-asset-decode`, `unity-asset`, `unity-asset-cli`), installable via `cargo binstall unity-asset-cli` or prebuilt `unity-asset-cli-<target>` archives.
- **Local Search Binaries & Agent Skills**: Prebuilt `unity-asset-search-<target>` archives containing both `unity-asset-search` and `unity-asset-search-daemon`; install Agent Skills via `npx skills add Latias94/unity-asset` or offline via `unity-asset-search skill install` / `unity-asset skill install`.
- **Unity Editor UPM Package**: Install online via `https://github.com/Latias94/unity-asset.git?path=tools/unity-editor#v0.4.0` or offline via `com.latias94.unity-asset-search-0.4.0.tgz` (**Package Manager > + > Add package from tarball...**). Verify all release archives with `sha256sum --check SHA256SUMS`.

## [0.3.0] - 2026-12-19

### Architecture
- Rebuilt the SDK around a synchronous, runtime-agnostic `Environment`. The search product lives in its own `tools/search` workspace, keeping web, index, and watcher dependencies out of the SDK.
- Parse Unity YAML with `granit-parser` spans. Preserve untouched documents byte-for-byte, including headers, comments, line endings, and stripped objects; patch edited fields in place.
- Use one compiled TypeTree traversal for decoding, skipping, scanning PPtrs, and encoding. Preserve signed 64-bit object IDs and every bundle directory entry, including streamed resources. Memory mapping requires an explicit unsafe opt-in.
- Read pending edits through `EditSession` overlays. `SavePlan` stages before replacing, rechecks source and destination state, rejects ambiguous in-place targets, and reports which files were committed if a later phase fails.

### UnityPy v1.26.0+ Parity
- Resolve stripped schemas from the embedded TPK or generate Managed and IL2CPP script TypeTrees in Rust. Read UnityCN bundles and access 389 generated typed classes with typed pointers.
- Decode 76/76 Unity `TextureFormat` variants, including Switch deswizzling and Xbox byte-order handling. Encode 26 compressed formats in pure Rust alongside raw texture formats.
- Export tight-packed sprites, `CompressedMesh` geometry, ShaderLab, font data, and `VideoClip` streams. Export `MeshRenderer` geometry with OBJ, MTL, and referenced textures, and decode FSB5 Vorbis in pure Rust.

### SDK and CLI
- Report null, unloaded, missing, ambiguous, and invalid references separately from resolved edges. Traverse dependencies in either direction with depth, node, and edge limits.
- Inspect graph diagnostics and bound rooted CLI graph output with `--max-depth` or `--max-nodes`. Graph files are replaced atomically and stdout write failures, including broken pipes, return errors instead of panicking.

### Releases
- Verify all six packaged crates in isolation before publishing via crates.io OIDC Trusted Publishing. Wait for crates.io index visibility between dependent publishes.
- Check the pinned cargo-dist installer and the four platform archives, publish a unified `SHA256SUMS`, and attest build provenance. Manual asset rebuilds use the commit resolved from the release tag.

## [0.2.0] - 2025-12-26

### Highlights
- Major refactor and crate split to support a clear layered architecture (parsing → handles → environment → decode).
- UnityPy-like discovery and export workflows:
  - fast object handles (`ObjectHandle`) and `peek_name` for large scans
  - `find-object`, `scan-pptr`, `deps`, `export-bundle` in the CLI
- Optional decode/export helpers moved into `unity-asset-decode` (Texture2D/Sprite/AudioClip/Mesh), kept out of the core parser by default.
- Safer and more predictable parsing (strict vs lenient TypeTree modes, structured warnings, no library stderr logging).
- Better coverage of real-world Unity layouts (UnityFS/WebFile detection, streamed resources, stripped TypeTree fallbacks via external registries).

### Breaking Changes
- This is a large refactor release. In the 0.x series, breaking API changes may occur between minor versions.
- Crates are now split by concern:
  - `unity-asset` (user-facing library), `unity-asset-cli` (CLI), `unity-asset-decode` (optional decode/export),
    plus `unity-asset-core`, `unity-asset-yaml`, `unity-asset-binary`.
- Decode/export is opt-in (CLI `--features decode`, or use `unity-asset-decode` directly).

### Added
- High-level `Environment` API in `unity-asset` for loading YAML + binary sources and iterating objects across AssetBundles, SerializedFiles, and WebFiles.
- `ObjectHandle` for on-demand object reads (UnityPy-style “ObjectReader”-like handle) and fast `peek_name`.
- External TypeTree registry support (JSON/TPK; composable registries) for best-effort parsing when TypeTree is stripped.
- User-facing CLI workflows:
  - inspection/discovery: `list-bundle`, `list-objects`, `find-object`, `inspect-object`
  - scanning/graphs: `scan-pptr`, `deps`
  - export: `export-bundle` (manifest/resume; optional `--decode`)
- Documentation: `docs/REFACTORING.md` describes the refactor plan, constraints, and future work.

### Changed
- TypeTree parsing is user-controlled (strict vs lenient) and reports warnings via structured collectors instead of printing.
- Bulk object lookup is optimized for repeated queries (lazy `path_id` index; avoids unnecessary copies).

### Fixed
- UnityFS archive flags handling (including `BlocksInfoAtEnd`) and several version-sensitive SerializedFile header/object edge cases.
- WebFile detection and decompression behavior, including correct handling of uncompressed `UnityWebData*` containers.
- TypeTree alignment and common-string resolution edge cases that previously caused misreads or missing fields.

### Security
- Hardened parsing against hostile inputs (bounded string reads, checked arithmetic, decompression/resource limits).

## [0.1.0] - 2025-08-27

### Added

#### Core Features
- **YAML Processing**: Unity YAML format support with multi-document parsing
- **Binary Asset Processing**: AssetBundle and SerializedFile parsing with compression support
- **Type Safety**: Rust's type system prevents common parsing vulnerabilities
- **Async/Await API**: Optional async support for all parsing operations
- **CLI Tools**: Both synchronous and asynchronous command-line interfaces

#### Supported Formats
- **YAML Files**: .asset, .prefab, .unity, .meta files
- **Binary Assets**: AssetBundle (UnityFS, UnityWeb, UnityRaw), SerializedFile
- **Compression**: LZ4, LZMA, Brotli, Gzip support
- **Unity Versions**: 3.4 - 2023.x compatibility

#### Object Processing
- **AudioClip**: Audio processing with sample extraction
- **Texture2D**: Basic texture processing (RGBA32, RGB24, ARGB32, Alpha8)
- **Sprite**: Sprite parsing and metadata extraction
- **Mesh**: Mesh data structure parsing
- **TypeTree**: TypeTree parsing and manipulation

#### CLI Features
- **Batch Processing**: Recursive directory scanning and processing
- **Multiple Output Formats**: JSON, YAML, debug formats
- **Progress Reporting**: Real-time progress bars and statistics
- **Configurable Concurrency**: Adjustable parallel processing

### Architecture
- `unity-asset-core`: Core data structures and traits
- `unity-asset-yaml`: YAML format parsing and serialization
- `unity-asset-binary`: Binary asset parsing (AssetBundle, SerializedFile)
- `unity-asset`: Main library crate
- `unity-asset-cli`: Command-line tools

### Known Limitations
- **Texture Formats**: Limited to basic uncompressed formats (RGBA32, RGB24, ARGB32, Alpha8)
- **LZMA Decompression**: Some Unity 5.x files with specific LZMA variants may fail to decompress

### Acknowledgments
This project builds upon:
- [UnityPy](https://github.com/K0lb3/UnityPy) by @K0lb3
- [unity-rs](https://github.com/yuanyan3060/unity-rs) by @yuanyan3060

[Unreleased]: https://github.com/Latias94/unity-asset/compare/v0.4.0...HEAD
[0.4.0]: https://github.com/Latias94/unity-asset/compare/v0.3.0...v0.4.0
[0.3.0]: https://github.com/Latias94/unity-asset/compare/v0.2.0...v0.3.0
[0.2.0]: https://github.com/Latias94/unity-asset/compare/v0.1.0...v0.2.0
[0.1.0]: https://github.com/Latias94/unity-asset/releases/tag/v0.1.0
