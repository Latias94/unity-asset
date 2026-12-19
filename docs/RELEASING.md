# Releasing unity-asset

## Prepare the release

1. Update `workspace.package.version` and the version requirements for local dependencies. Refresh the root `Cargo.lock`. The six release crates inherit the workspace version.
2. Update `CHANGELOG.md` with a dated entry for the version, and check format claims against the [UnityPy workflow coverage](UNITYPY_PARITY.md).
3. In GitHub, create a protected `crates-io-production` environment with required reviewers and restrict deployments to release tags. In crates.io, configure a GitHub Trusted Publisher for each of the six crates: select this repository, `release.yml`, and the `crates-io-production` environment. The workflow obtains a short-lived token from `rust-lang/crates-io-auth-action@v1` via OIDC; it needs no long-lived registry token secret.
4. Merge a green revision, then push the matching version tag (for example, `v0.3.0`) to start [Release](../.github/workflows/release.yml).

## Preflight

[CI](../.github/workflows/ci.yml) compares the release job's publish steps with Cargo metadata and checks their dependency order. It also tests the standalone search workspace and audits both lockfiles.

```sh
cargo fmt --all -- --check
cargo clippy --workspace --all-targets --locked -- -D warnings
cargo nextest run --workspace --locked
cargo nextest run -p unity-asset-decode --all-features --locked
cargo nextest run -p unity-asset --all-features --locked
cargo nextest run -p unity-asset-cli --all-features --locked
python scripts/verify_workspace_packages.py
```

The package verifier checks all six `.crate` archives for required resources and notices and excludes samples and fixtures. It unpacks the archives into a temporary workspace, checks all targets with local registry patches pointing at the unpacked crates, and builds a separate minimal SDK consumer with `decode` and `builtin-tpk`. This catches packaging failures before the first crate publishes, without relying on repository sources to satisfy package dependencies.

## Tag workflow

1. Validate the tag against the package versions and local dependency requirements. Run the preflight and build the CLI for Linux x86-64 musl, Windows x86-64 MSVC, and both macOS architectures using the SHA-256-verified cargo-dist installer.
2. Verify each archive against its cargo-dist checksum, generate `SHA256SUMS`, and attest build provenance for the verified bundle. Tests and attestation must pass before registry publication starts.
3. In `crates-io-production`, publish `unity-asset-core`, `unity-asset-yaml`, `unity-asset-binary`, `unity-asset-decode`, `unity-asset`, and `unity-asset-cli`, in that order. After each of the first five publishes, wait for the exact version to appear in the sparse index before proceeding.
4. Create the GitHub Release from the tag's changelog entry and the verified bundle. Check the released CLI version and six registry entries. Use `sha256sum --check SHA256SUMS` to check the archives and `gh attestation verify <archive> --repo Latias94/unity-asset` to verify provenance.

For a partial failure, check which versions already exist on crates.io before retrying; published versions cannot be replaced. The [manual dist workflow](../.github/workflows/upload-dist-assets.yml) rebuilds assets from the exact commit at an existing release tag and verifies their checksums before uploading. It does not publish crates or create new provenance attestations.
