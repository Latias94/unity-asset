# unity-asset

Rust SDK and CLI for parsing, inspecting, decoding, and losslessly editing Unity assets (both editor YAML and compiled binary formats).

## Verification Commands

```bash
# Format & lint
cargo fmt --all -- --check
cargo clippy --workspace --all-targets -- -D warnings
cargo clippy -p unity-asset-binary --no-default-features -- -D warnings
cargo clippy -p unity-asset-decode --all-features --all-targets -- -D warnings

# Tests
cargo nextest run --workspace
cargo nextest run -p unity-asset-decode --all-features

# Standalone search product workspace
cargo nextest run --manifest-path tools/search/Cargo.toml --workspace
```

## Architecture & Subsystem Contracts

See [ARCHITECTURE.md](ARCHITECTURE.md) for full crate ownership, data flow, and format contracts.

- **Synchronous, runtime-agnostic core**: `unity-asset-core`, `unity-asset-yaml`, `unity-asset-binary`, `unity-asset-decode`, and `unity-asset` stay synchronous with zero Tokio/async-runtime dependency; concurrency uses `rayon` or caller-owned threads.
- **Unified binary read/write**: `unity-asset-binary` owns both parsing and writing (gated by the `write` feature). A single compiled TypeTree schema traversal drives `decode`, `skip`, `scan_pptrs`, and `encode` so all four consume identical byte spans.
- **Exact bundle directory preservation**: `DirectoryNode::is_serialized_file()` checks `flags & 0x4 != 0`. Saving a bundle preserves every directory node including `flags == 0` streamed resources (`.resS` / `.resource`).
- **Signed 64-bit object IDs everywhere**: `PathId(i64)` preserves negative 64-bit IDs across binary, YAML, graphs, CLI, and `tools/search`; only `0` represents a null reference.
- **Explicit soundness for `mmap`**: Safe public load functions own their bytes or read through `File`; memory-mapped loading is exposed only through explicitly documented `unsafe fn` APIs.
- **Lossless Unity YAML editing**: `unity-asset-yaml` splits Unity headers (`BOM`, `LF/CRLF`, `%YAML`, `%TAG`, `--- !u!<class> &<id> [stripped]`), parses bodies with `granit-parser` spans, passes untouched documents through byte-for-byte, and patches edited fields surgically. Empty scalars never serialize as `{fileID: 0}`.
- **Zero fake-`Ok` policy**: Unsupported texture/audio/mesh/format features return `Err(UnityAssetError::Unsupported(...))`. Never emit placeholder geometry, mislabeled audio containers, or tautological test assertions.
- **Transactional editing**: `EditSession` owns an isolated `ChangeSet` queried through `ObjectView` (eliminating split-brain reads); failed closures/encoding roll back cleanly; `SavePlan` rejects output path collisions before writing.
- **Isolated search workspace**: `tools/search/` is a separate Cargo workspace excluded from the root workspace so search dependencies (`tantivy`, `axum`, `notify`) stay decoupled from the core SDK.
