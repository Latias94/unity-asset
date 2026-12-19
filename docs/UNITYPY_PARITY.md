# UnityPy workflow coverage in v0.4

This table describes the Rust SDK and CLI behavior for common UnityPy workflows. Format versions refer to on-disk headers. A Unity editor version such as `2018.4.4f1` is a separate field used for schema and codec selection.

| Workflow | Implemented behavior | Boundaries |
| --- | --- | --- |
| Load and enumerate | `Environment` indexes projects, expands WebFile entries and loads reachable sibling dependencies. `list-objects` emits locator keys. | Path IDs are signed and scoped to a serialized file. Select a key when IDs repeat. |
| Inspect schemas | Embedded TypeTrees, schema 1/2 JSON, TPK v1/v2 and AssetRipper InfoJson directories. The binary crate shares the compiled traversal for decode, skip, pointer scans and encoding. | Missing script layouts can leave partial or opaque coverage. Binary edits require complete coverage. |
| Read and save SerializedFile | `unity-asset-binary` accepts versions 1–26, including v23 `mhtt` payloads and v26 shared subtrees. | Format support does not imply a schema for every class. The `write` feature enables writers. |
| Repack bundles | UnityFS v6–v9 including explicit v9 block offsets, UnityWeb and UnityRaw v1–v6 including the v6 block directory. Preserves node order, names, flags and resource payloads. | Pre-v6 writers use legacy framing. UnityCN requires a supplied key. Saved bundles use unencrypted framing. Compressed bytes and offsets can change. |
| Read and save web data | WebFile handles UnityWebData and TuanjieWebData, including gzip and Brotli. The SDK exposes `WebFileWriter`. | CLI `repack` targets bundles. WebFile export expands recognized binary children. |
| Resolve references | `ObjectView` resolves binary PPtrs, YAML file IDs and GUIDs. Container lookup returns asset and resolved preload targets. | Graph edges require a resolved target. `scan-pptr --format json` also includes scanned pointers. |
| Edit and save | `EditSession` stages changes and `SavePlan` checks collisions and encodes outputs before file replacement. | Atomicity applies to each file. Archive and WebFile entries require export. |
| Editor YAML | `YamlScanner` handles metadata. `YamlDocument` retains source spans from `granit-parser` and patches individual fields. | The last duplicate key wins in the projection. Regenerating a body may drop shadowed keys or comments. |
| Built-in and generated schemas | Embedded lzma.tpk fallback, pure Rust .NET and IL2CPP generation, 389 generated class views and typed pointers. | The latest schema determines accessor names. Object data still uses its file schema. |
| Decode media | 76/76 texture formats, Switch swizzle, tight sprites, CompressedMesh, renderer OBJ with MTL and textures, ShaderLab, fonts, video, JSON and TextAsset bytes. | Texture editing writes one base mip with raw or supported compressed formats (26 compressed encoders). |
| Audio | Pure Rust FSB5 Vorbis to WAV or lossless Ogg, PCM, IMA ADPCM and MPEG to WAV. | Both formats preserve unsupported FSB5 banks as `.fsb` with status `extracted_container`. Invalid input reports a decode error. |

Renderer dry runs decode meshes and linked textures and list the MTL and PNG paths in `related`. Resume checks external stream fingerprints. Empty material slots select `__default__`. Unknown font data uses `.bin`.

For MonoBehaviour JSON, `partial` means the export includes only fields covered by the available script schema. The manifest records a reason. Complete script layouts produce `decoded`.

The CLI integration suite checks the bundled banner and audio streams, atlas crops, signed IDs, the 724-vertex mesh, and binary and YAML edits. The [media table](../README.md#media-export) lists output formats. The isolated [search workspace](../tools/search/) has separate tests and release ownership.
