# unity-asset 0.3.0

Read Unity editor YAML, inspect compiled assets, export media and save edits from Rust or the `unity-asset` command. The SDK is synchronous. Directory operations in the CLI use Rayon.

## Try the CLI

Run from a checkout with stable Rust. The default build supports inspection, raw export and editing. Enable `decode` at build time for media export.

```sh
cargo install --path apps/unity-asset-cli --locked --features decode
unity-asset list-bundle tests/samples/banner_1
unity-asset find-object tests/samples/banner_1 --pattern '*banner_1.png' --json
unity-asset inspect-object tests/samples/banner_1 --path-id -3875358842991402074 --strict --json
unity-asset stats-pathid tests/samples --check-duplicates --jobs 0 --json
unity-asset export tests/samples --decode -o out/quickstart
unity-asset repack tests/samples/banner_1 --packer lz4 --verify -o out/banner.ab
```

The banner has a serialized CAB and a `flags=0` stream. Repack verification compares names, flags and the uncompressed bytes of every node. The sample directory has 53 objects across four bundles, including 29 negative path IDs.

## Edit YAML

`YamlDocument` uses `granit-parser` source spans. Untouched documents round-trip byte for byte, including the BOM, line endings, comments and `stripped` headers. Scalar edits patch the original span. Structural changes can regenerate a body and lose comments or shadowed duplicate keys in that body.

```rust
use unity_asset::{PathId, Result, YamlDocument};

fn main() -> Result<()> {
    let source = "--- !u!1 &-7\nGameObject:\n  m_Name: Old # keep\n";
    let mut doc = YamlDocument::parse(source)?;
    doc.set_path(PathId(-7), "m_Name", "New")?;
    assert_eq!(doc.to_yaml_string(), source.replace("Old", "New"));
    Ok(())
}
```

## Read binary objects

Add `unity-asset = "0.3.0"` to your dependencies. The facade re-exports the binary API. Directory indices include resource nodes, so check the serialized flag before reading an object table.

```rust
use unity_asset::{Result, binary::{AssetBundle, SerializedFile}};

fn main() -> Result<()> {
    let bundle = AssetBundle::from_bytes(std::fs::read("tests/samples/banner_1")?)?;
    for (index, node) in bundle.nodes().iter().enumerate() {
        if node.is_serialized_file() {
            let file: SerializedFile = bundle.serialized_file(index)?;
            for object in file.handles() {
                println!("{} {:?}", object.info().path_id, object.peek_name()?);
            }
        }
    }
    Ok(())
}
```

## Stage and save a binary edit

`Environment` loads objects and resolves references. `EditSession::view` reads staged changes. Dropping the session discards them. `plan_save` validates destinations and encodes the changes before writing. Each output file is replaced atomically. In-place changes use `Environment::commit_in_place` to refresh the loaded sources.

```rust
use unity_asset::{EditSession, Environment, ObjectView, Result, SavePlan, SaveTarget};

fn main() -> Result<()> {
    let env = Environment::load("tests/samples/banner_1")?;
    let texture = env.objects()?.into_iter()
        .find(|id| id.path_id().0 == -3875358842991402074)
        .expect("sample texture");
    let mut session: EditSession<'_> = env.edit();
    session.set_path(texture, "m_Name", "BannerCopy")?;
    assert_eq!(session.view().get_object(texture)?.name(), Some("BannerCopy"));
    let changes = session.finish();
    let plan: SavePlan = env.plan_save(&changes, SaveTarget::ExportDir("out/edited".into()))?;
    plan.write()
}
```

## Media export

`export` writes raw object bytes by default. With `--decode` the manifest distinguishes successful decoding, container extraction, classes without an adapter (`not_applicable`) and failures (`decode_error`). Streamed data can come from bundle nodes, WebFile entries or sibling files.

| Class | CLI output | Coverage and limits |
| --- | --- | --- |
| Texture2D | PNG | Base mip to RGBA8, including common raw, half/float, BC, ETC/EAC, ASTC, PVRTC and Crunch variants. The SDK also encodes selected uncompressed formats. |
| Sprite | PNG | Crops `m_RD.textureRect` or SpriteAtlas render data by key, applies packing rotation and separate alpha when present. |
| Mesh | OBJ | Decodes VertexData and indices. CompressedMesh-only geometry is unsupported. |
| AudioClip | PCM16 WAV | Supported streams include WAV, Ogg Vorbis, MP3, MP4/AAC and supported FSB5 PCM, IMA ADPCM and MPEG subsounds. |
| AudioClip with unsupported FSB5 codec | FSB | FSB5 Vorbis needs external FMOD codebook tables for setup reconstruction. The CLI preserves the original bank as `.fsb` with `extracted_container` and the reason. |
| TextAsset | TXT or BYTES | Exports `m_Script` as `.txt` for valid UTF-8 and `.bytes` otherwise. |

## Workspace

| Package | Responsibility |
| --- | --- |
| `unity-asset-core` | Values, typed arrays, class IDs, signed `PathId(i64)`, pointers and errors |
| `unity-asset-yaml` | Event scanning, lossless documents and surgical edits |
| `unity-asset-binary` | SerializedFile, AssetBundle and WebFile readers and writers, TypeTrees and TPK registries |
| `unity-asset-decode` | Optional texture, sprite, mesh and audio codecs |
| `unity-asset` | Project indexing, environments, object views, graphs and transactional editing |
| `unity-asset-cli` | One `unity-asset` executable |

The search index, daemon and client have a separate workspace and lockfile under [tools/search](tools/search/). For format versions, command recipes and release checks, see the [documentation](docs/README.md) and [architecture](ARCHITECTURE.md).

Inspired by [UnityPy](https://github.com/K0lb3/UnityPy). Licensed under [MIT](LICENSE).
