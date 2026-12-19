# Running the v0.4 examples

Run these commands from the repository root. Install the CLI with `cargo install --path apps/unity-asset-cli --locked --features decode` or replace `unity-asset` with `cargo run -p unity-asset-cli --features decode --`. Use fresh output paths for the first run.

## Inspect and edit a prefab

```sh
unity-asset parse-yaml crates/unity-asset-yaml/tests/fixtures/MinimalGameObjectTransform.prefab
unity-asset parse-yaml crates/unity-asset-yaml/tests/fixtures/MinimalGameObjectTransform.prefab --format json
unity-asset edit-yaml crates/unity-asset-yaml/tests/fixtures/MinimalGameObjectTransform.prefab --anchor 1001 --field m_Name --value Renamed -o out/copy.prefab
```

The default summary counts objects and warnings. `--format detailed` prints fields. Directory input produces a JSON array in `json` mode. `--jobs 0` uses available parallelism. `edit-yaml` accepts an existing dot/index path and a JSON value or literal string. Use `--in-place` to update the source or add `--dry-run` to print the proposed YAML. The editor uses `granit-parser` spans for scalar changes.

## Locate an object and follow references

```sh
unity-asset list-bundle tests/samples/char_118_yuki.ab
unity-asset list-objects tests/samples/banner_1 --class-id 28 --json
unity-asset find-object tests/samples/banner_1 --pattern '*banner_1.png' --json
unity-asset dump-typetree-registry tests/samples/banner_1 -o out/registry.json
unity-asset inspect-object tests/samples/banner_1 --path-id -3875358842991402074 --strict --typetree-registry out/registry.json --json
unity-asset scan-pptr tests/samples/banner_1 --format json
unity-asset deps tests/samples/banner_1 --path-id 1 --format dot
unity-asset project-graph tests/samples --format summary
unity-asset stats tests/samples --kind bundle --json
unity-asset stats-pathid tests/samples --check-duplicates --json
```

Copy the full `key` from the object list into `--key` as one quoted argument to select a source and directory index. A path ID alone must identify one object. Container lookup includes resolved preload entries. Use `--typetree-registry` repeatedly for JSON registries, TPK v1/v2 files or AssetRipper directories. `--strict` requires complete object coverage. Duplicate IDs within a serialized file cause an indexing error. Different files can reuse the same ID.

## Export and retry

```sh
unity-asset export tests/samples -o out/raw --jobs 0
unity-asset export tests/samples --decode -o out/media --manifest out/run.jsonl
unity-asset export tests/samples --decode -o out/media --resume out/run.jsonl --manifest out/resumed.jsonl
unity-asset export tests/samples --decode -o out/media --retry-failed-from out/run.jsonl --manifest out/retry.jsonl
unity-asset repack tests/samples/banner_1 --packer lz4hc --verify -o out/repacked.ab
```

Each JSON Lines record carries the source, content fingerprint, object key, class and path IDs when available, output path, status and diagnostic reason. The default report is `manifest.jsonl` under the output directory. `--resume` reuses successful records with matching input, mode and existing output. `--retry-failed-from` selects failed objects or a whole source that failed to load. A retry report covers the selected work. Use a distinct report path to retain prior history.

Export returns a failure code for source, decode or write errors. `--continue-on-error` permits a partial batch and retains the diagnostics. `--dry-run` sends the report to stdout. Existing files require `--overwrite` or a matching resume record. The 35 FSB5 Vorbis clips in the audio sample produce PCM16 WAV files with status `decoded`.

For a file containing a TextAsset, use `list-objects --class-id 49` to find its signed ID. For example, `unity-asset edit-text-asset text.assets --path-id -42 --text 'new payload' -o edited.assets --verify` replaces the script. Supply `--from-file payload.bytes` for binary content. Bundle input also accepts `--packer none|lz4|lz4hc|lzma|original`.

## Media and typed edits

Build the CLI with the decode feature. Use list-objects to obtain the signed Texture2D ID and provide a non-interlaced 8-bit PNG.

~~~sh
unity-asset list-objects tests/samples/banner_1 --class-id 28 --json
unity-asset edit-texture tests/samples/banner_1 --path-id "$TEXTURE_ID" --image replacement.png --format RGBA32 -o out/banner.ab --packer lz4 --verify
unity-asset export tests/samples/char_118_yuki.ab --decode --audio-format ogg -o out/music
unity-asset export game.assets --decode --class-id 1 --cascade -o out/objects
unity-asset export game.assets --decode --class-id 23,137 -o out/renderers
~~~

The texture command uses the original format when encodable and defaults to RGBA32 otherwise. Format names such as BC7 and ASTC_RGBA_6x6 are case insensitive. Texture2DMut::set_image encodes one mip, resets streaming metadata and updates dimensions and byte count. Verification reloads the output bytes and decodes the texture. Each renderer directory contains renderer.obj, renderer.mtl and the referenced PNGs. Export resume checks decoder options, key fingerprint, schema inputs, dependencies and recorded streams.

## Rust examples

```sh
cargo run -p unity-asset --example yaml_load_summary
cargo run -p unity-asset --example env_container_lookup -- tests/samples/banner_1
cargo run -p unity-asset --example env_object_graph -- tests/samples/banner_1
cargo run -p unity-asset-binary --example sniff_kind -- tests/samples/char_118_yuki.ab
cargo run -p unity-asset-binary --example load_and_list -- tests/samples/banner_1
cargo run -p unity-asset-decode --features full --example export_textures -- tests/samples/banner_1 out/textures
```

The unified binary crate handles SerializedFile v23/v26, UnityFS v9 and UnityWeb v6. The checked-in sample bundles use UnityFS v6 and SerializedFile v17. Search commands belong to the separate [tools/search workspace](../tools/search/).
