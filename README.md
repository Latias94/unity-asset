# unity-asset

[![CI](https://github.com/Latias94/unity-asset/actions/workflows/ci.yml/badge.svg)](https://github.com/Latias94/unity-asset/actions/workflows/ci.yml)
[![Crates.io](https://img.shields.io/crates/v/unity-asset.svg)](https://crates.io/crates/unity-asset)
[![Docs.rs](https://docs.rs/unity-asset/badge.svg)](https://docs.rs/unity-asset)
[![License: MIT](https://img.shields.io/badge/license-MIT-blue.svg)](LICENSE)

Synchronous Rust SDK, CLI, local search daemon, and Unity Editor UPM client for reading, searching, decoding, and losslessly editing Unity YAML and compiled binary assets.

- **Core SDK & `unity-asset` CLI**: Lossless Unity YAML editing (`granit-parser` spans), compiled AssetBundle / SerializedFile / WebFile reading & writing, 76/76 texture formats + FSB5/Vorbis audio + mesh/sprite export, and UnityPy v1.26.0+ parity.
- **Local Search (`tools/search`)**: Out-of-process Rust daemon (`unity-asset-search-daemon`) + compact CLI (`unity-asset-search`) + reusable Agent Skill for millisecond asset search and incoming/outgoing GUID/sub-asset reference lookup.
- **Unity Editor UPM Package (`tools/unity-editor`)**: Editor-only `com.latias94.unity-asset-search` package (Unity 2021.3+, zero runtime code, zero native DLLs) that talks to the local daemon and survives Domain Reloads.

## Install & Try the CLI

Install prebuilt binaries with [`cargo-binstall`](https://github.com/cargo-bins/cargo-binstall) or [GitHub Releases](https://github.com/Latias94/unity-asset/releases), or build from crates.io with stable Rust (MSRV 1.98). Enable `decode` for media export.

```sh
cargo binstall unity-asset-cli
# Or build from source:
# cargo install unity-asset-cli --locked --features decode
unity-asset list-bundle tests/samples/banner_1
unity-asset find-object tests/samples/banner_1 --pattern '*banner_1.png' --json
unity-asset inspect-object tests/samples/banner_1 --path-id -3875358842991402074 --strict --json
unity-asset stats-pathid tests/samples --check-duplicates --jobs 0 --json
unity-asset export tests/samples --decode -o out/quickstart
unity-asset repack tests/samples/banner_1 --packer lz4 --verify -o out/banner.ab
```

The sample banner has a serialized CAB and a `flags=0` stream. Repack verification compares names, flags, and the uncompressed bytes of every node. The sample directory has 53 objects across four bundles, including 29 negative path IDs.

## Local Search, Agent Skill & Unity Editor

Run fast local asset search and incoming/outgoing reference inspection from any terminal, AI coding agent, or Unity Editor without keeping Unity open or losing the index on Domain Reload:

```sh
# Start or reuse the background --watch daemon for the current Unity project
unity-asset-search daemon ensure

# Multi-word search with type and path filters (compact output by default; add --json for full JSON)
unity-asset-search search Shop Button -t Prefab --in Assets/UI -n 20

# Trace incoming references ("Used By") by asset path or Sprite sub-asset fileID
unity-asset-search refs Assets/Scripts/PlayerController.cs
unity-asset-search refs "Assets/UI/Icons.png#21300000" --all

# Trace outgoing dependencies ("Dependencies") of a Prefab or Scene
unity-asset-search refs Assets/UI/ShopPanel.prefab -d outgoing --all
```

- **Prebuilt binaries**: Download `unity-asset-search-<target>.{zip,tar.xz}` from [GitHub Releases](https://github.com/Latias94/unity-asset/releases) or build from source (`cargo build --manifest-path tools/search/Cargo.toml --release --locked`).
- **AI Agent Skills**: Install both skills (`unity-asset` and `unity-asset-search`) online via `npx skills add Latias94/unity-asset`, or offline straight from the binaries via `unity-asset-search skill install` and `unity-asset skill install` (supports `--target agents|claude|codex`, `--project`, and `--dir`). Skill definitions live under [skills/](skills/).
- **Unity Editor UPM Package**: Add via Unity Package Manager **Git URL** (`https://github.com/Latias94/unity-asset.git?path=tools/unity-editor`) or download `com.latias94.unity-asset-search-<version>.tgz` from [GitHub Releases](https://github.com/Latias94/unity-asset/releases) and use **Add package from tarball...**. See [tools/unity-editor/README.md](tools/unity-editor/README.md).

## Edit YAML

`YamlDocument` uses `granit-parser` source spans. Untouched documents round-trip byte for byte, including the BOM, line endings, comments, and `stripped` headers. Scalar edits patch the original span. Structural changes can regenerate a body and lose comments or shadowed duplicate keys in that body.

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

Add `unity-asset = "0.4"` to your dependencies. The facade re-exports the binary API. Directory indices include resource nodes, so check the serialized flag before reading an object table.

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

## Typed SDK workflows

The default SDK enables the embedded `lzma.tpk` fallback, UnityCN bundle reading, pure Rust .NET and IL2CPP script generation, and `generated-classes`. The checked-in layer contains 389 classes with direct field accessors. Regenerate it with `cargo run --locked -p unity-asset --no-default-features --features builtin-tpk --example generate_typed_classes`. Each class uses its newest available TPK layout. Getters return `None` for fields absent from older objects.

Use `env.get_typed::<generated::GameObjectRef>(id)?` to read a class and `session.edit_typed::<generated::GameObjectMut>(id, |object| object.set_m_name("Hero"))?` to stage a change. Handwritten views in `typed` use the same entry points. Resolve a `typed::TypedPPtr<T>` against the current snapshot or session view.

Configure the environment before loading files. See [UnityCN keys](docs/UNITYCN_NOTES.md), [script schemas](docs/SCRIPT_TYPETREES.md), and [texture editing](docs/EXAMPLES.md).

## Media export

`export` writes raw object bytes by default. With `--decode` the manifest distinguishes successful decoding, container extraction, classes without an adapter (`not_applicable`), and failures (`decode_error`). Streamed data can come from bundle nodes, WebFile entries, or sibling files.

| Class | CLI output | Coverage and limits |
| --- | --- | --- |
| Texture2D | PNG | 76/76 texture formats decode with the full feature set. Platform-aware reads handle Switch swizzling and Xbox byte order. The encoder supports raw formats and 26 compressed targets. |
| Sprite | PNG | Packed atlas lookup, rotation, separate alpha, and tight mesh masking. |
| Mesh | OBJ | VertexData and CompressedMesh geometry. |
| MeshRenderer and SkinnedMeshRenderer | OBJ, MTL, PNG | Resolves MeshFilter or direct mesh links, material slots, and referenced textures. |
| AudioClip | PCM16 WAV or OGG | Pure Rust FSB5 Vorbis reconstruction, PCM, IMA ADPCM, and MPEG plus standard WAV, Vorbis, MP3, and MP4/AAC streams. Use `--audio-format ogg` for lossless FSB5 Vorbis extraction. Unsupported FSB5 codecs retain the bank with status `extracted_container`. |
| Shader and Font | ShaderLab or embedded font | Shader source or reconstructed ShaderLab and TTF, OTF, TTC, or web font data. |
| VideoClip | MP4, WebM, OGV and other containers | Extracts embedded or streamed video. |
| MonoBehaviour and GameObject | JSON | Decoded properties. Use `--cascade` with `--class-id 1` to follow references. |
| TextAsset | TXT or BYTES | Exports `m_Script` as `.txt` for valid UTF-8 and `.bytes` otherwise. |

## Workspace

| Package | Responsibility |
| --- | --- |
| `unity-asset-core` | Values, typed arrays, class IDs, signed `PathId(i64)`, pointers, and errors |
| `unity-asset-yaml` | Event scanning, lossless documents, and surgical edits |
| `unity-asset-binary` | SerializedFile, AssetBundle, and WebFile readers and writers, TypeTrees, and TPK registries |
| `unity-asset-decode` | Optional media codecs, ShaderLab, and font extraction |
| `unity-asset` | Project indexing, environments, object views, graphs, and transactional editing |
| `unity-asset-cli` | One `unity-asset` executable |

The isolated search workspace lives under [tools/search](tools/search/) and the Unity Editor UPM client lives under [tools/unity-editor](tools/unity-editor/). For format versions, command recipes, and release checks, see the [documentation](docs/README.md) and [architecture](ARCHITECTURE.md).

Inspired by [UnityPy](https://github.com/K0lb3/UnityPy). Licensed under [MIT](LICENSE).
