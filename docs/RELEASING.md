# Releasing unity-asset 0.3

## Prepare the release

1. Set `workspace.package.version` in the root manifest and update the corresponding local dependency requirements. The six packages inherit the workspace version. Refresh the root lockfile and review the changes.
2. Update `CHANGELOG.md` and the public examples. Check format claims against [workflow coverage](UNITYPY_PARITY.md), including TPK v2, SerializedFile v23/v26, UnityFS v9, UnityWeb v6 and lossless `granit-parser` YAML editing.
3. Confirm the repository has a `CARGO_REGISTRY_TOKEN` secret with publishing access to the six crates. Check that the release workflow can create GitHub releases.
4. Merge a green revision. Tag that revision with the exact version, for example `v0.3.0`, and push the tag to start [Release](../.github/workflows/release.yml).

## Preflight

[CI](../.github/workflows/ci.yml) runs the following checks on pull requests. Its Python preflight compares `cargo metadata --no-deps` with the actual publish commands and checks local dependency order.

```sh
cargo fmt --all -- --check
cargo clippy --workspace --all-targets -- -D warnings
cargo clippy -p unity-asset-binary --no-default-features -- -D warnings
cargo clippy -p unity-asset-decode --all-features --all-targets -- -D warnings
cargo clippy -p unity-asset-cli --features decode --all-targets -- -D warnings
cargo nextest run --workspace
cargo nextest run -p unity-asset-decode --all-features
cargo nextest run -p unity-asset-cli --features decode
cargo build -p unity-asset --examples
cargo build -p unity-asset-binary --examples
cargo build -p unity-asset-decode --examples --all-features
cargo doc --workspace --no-deps
cargo test --workspace --doc
```

The `search-workspace` job runs formatting, Clippy and nextest with `--manifest-path tools/search/Cargo.toml`. That workspace has its own lockfile and release cycle.

## Tag workflow

The workflow validates the resolved versions and dependency requirements against the tag. Formatting, workspace Clippy, all three nextest suites and a core package check gate publication. Cargo publishes in this order, waiting for registry availability between packages.

1. `unity-asset-core`
2. `unity-asset-yaml` and `unity-asset-binary`, which includes the binary writers
3. `unity-asset-decode` and `unity-asset`
4. `unity-asset-cli`

After tests, cargo-dist builds archives for Linux x86-64 musl, Windows x86-64 MSVC, and macOS on Intel and Apple Silicon. The GitHub release waits for both publication and archive builds. Check the release notes, downloadable archives, CLI version and all six registry entries. The default CLI feature set includes `mmap`. Enable `decode` explicitly when installing from source for media export.
