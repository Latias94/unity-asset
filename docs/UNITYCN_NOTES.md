# UnityCN / Tuanjie Notes

This document records format quirks observed in UnityCN/Tuanjie projects so we can keep parsing/edit behavior predictable without hardcoding any project paths or bundling proprietary assets.

## Reading encrypted bundles

Enable the SDK unitycn feature and call `env.set_unitycn_key(Some(key))` before load_file, load_bytes or load_project. The same limits apply to nested bundles and sibling dependencies. Pass None to clear the key for subsequent loads. The low-level entry point is `BundleLimits::default().with_unitycn_key(key)`.

The global CLI flag `--unitycn-key` accepts a UTF-8 string of exactly 16 bytes or a `hex:` prefix and 32 hex digits. A missing or invalid key fails bundle loading. Export resume settings include a key fingerprint. BundleWriter removes encryption flags on save.

## Version Strings

UnityCN/Tuanjie projects may use version strings like:

- `2022.3.48t6` (Tuanjie channel)
- `2022.3.48t6 (b281c1694403)` (revision suffix, as seen in `ProjectSettings/ProjectVersion.txt`)
- `2022.3.48f1c1` (UnityCN-style suffix; UnityPy treats this as an unknown/custom channel `f1c` with number `1`)

Rust-side notes:

- `UnityVersion::parse(...)` is expected to accept `t*` channels and `f*c*` suffixes.
- The parser keeps revision text in `postfix`. Compare numeric fields when the revision is irrelevant.

```rust
use unity_asset::binary::UnityVersion;

let version = UnityVersion::parse("2022.3.48f1c1")?;
assert_eq!(version.channel, Some('f'));
assert_eq!(version.type_number, 1);
assert_eq!(version.postfix, "c1");
```

## Bundle Header Flags

Modern UnityFS bundles may set:

- `0x200` for `BlockInfoNeedPaddingAtStart` (new flag set)
- `0x40` for `BlocksAndDirectoryInfoCombined`
- low bits (`0x3`) for compression type (e.g. LZ4HC)

Example seen in the wild: `flags=0x00000243`.

Important:
- UnityCN encryption uses bits that can overlap with `0x200` depending on engine version.
- When saving, we strip encryption flags (UnityPy parity) because we do not re-encrypt outputs.

## “Resource IDs” / Path IDs

Some bundles contain objects whose `path_id` values are negative 64-bit integers (still valid per the format; treat as `i64`).

Implications:
- Parsing/edit/save must preserve these values exactly.
- Any downstream feature that assumes `path_id >= 0` (e.g. converting to `u64`) may drop coverage and should be treated as best-effort.

## Scanning bundles

Run these commands on a single bundle or a directory of bundles. Duplicate checks apply within each SerializedFile.

```sh
cargo run -p unity-asset-cli -- stats ./path/to/bundles --kind bundle --json
cargo run -p unity-asset-cli -- stats-pathid ./path/to/sample.bundle --kind bundle --json
cargo run -p unity-asset-cli -- stats-pathid ./path/to/bundles --kind bundle --check-duplicates --json
```

A previous scan of 30 external UnityCN bundles counted 4,552 objects, including 2,253 negative IDs and 2,299 positive IDs. The observed range was `-9213568037368421799` through `9222975297749798082`. These files are external to the repository.
