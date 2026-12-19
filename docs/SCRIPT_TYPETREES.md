# Script TypeTrees (MonoBehaviour) Workflow

UnityPy can generate MonoBehaviour TypeTrees dynamically using `TypeTreeGeneratorAPI` by inspecting game assemblies (managed `.dll` or IL2CPP metadata).

This Rust rewrite intentionally keeps that mechanism **pluggable**:

- At runtime, the parser can resolve script-specific TypeTrees via a `script_id` lookup (Hash128 from `SerializedType`).
- You can feed those TypeTrees from an **external workflow** (recommended for now), or implement a native generator later.

This document describes the external workflow that produces a JSON registry (`schema: 2`) consumable by this repository.

## Why this exists

Modern games often ship **stripped TypeTrees**. For MonoBehaviours, that means you can usually read the base header, but you cannot reliably parse or write the script-defined fields without a script-specific TypeTree.

UnityPy solves this using `Environment.typetree_generator` (backed by `TypeTreeGeneratorAPI`). This repo mirrors the capability via a `script_id`-keyed registry hook.

## Output format (JSON registry schema 2)

This synthetic registry illustrates the node layout. Use the full generated tree for a real script.

```json
{
  "schema": 2,
  "entries": [
    {
      "unity_version": "2020.3.*",
      "class_id": 114,
      "script_id": "01010101010101010101010101010101",
      "type_tree": {
        "nodes": [
          { "level": 0, "type_name": "MonoBehaviour", "name": "Base" },
          { "level": 1, "type_name": "int", "name": "score", "byte_size": 4 }
        ]
      }
    }
  ]
}
```

Notes:
- `script_id` is a 16-byte `Hash128`, encoded as 32 lowercase hex chars.
- Extra fields may be present (e.g. `assembly`, `fullname`) and are ignored by the loader.

## Prerequisites

- Python 3.10+ recommended
- A Python environment that can import UnityPy dependencies
- `TypeTreeGeneratorAPI` installed in that environment
- Install UnityPy in the Python environment or supply a separate checkout at `repo-ref/UnityPy`. The repository does not include UnityPy.

## Export script TypeTrees from UnityPy

Script: `scripts/export_unitypy_script_typetrees.py`

### Managed build (Mono / IL2CPP disabled)

Provide the `Managed` directory containing your game’s `.dll` files:

```powershell
python scripts/export_unitypy_script_typetrees.py `
  --input "./path/to/sample.bundle" `
  --managed-dir "./path/to/Game_Data/Managed" `
  --output "./script-typetrees.json" `
  --verbose
```

### IL2CPP build

Provide the game root (the folder that contains `GameAssembly.dll` and `*_Data/`):

```powershell
python scripts/export_unitypy_script_typetrees.py `
  --input "./path/to/sample.bundle" `
  --game-root "./path/to/Game" `
  --output "./script-typetrees.json" `
  --verbose
```

### Multiple inputs

You can repeat `--input` to scan multiple bundles / `.assets` files. The exporter de-duplicates by `script_id` (first seen wins).

## Load the registry in Rust

Register the resolver before requesting objects. Use `load_file` for one bundle or `load_project` for a project directory.

```rust
use std::sync::Arc;
use unity_asset::{Environment, ObjectView, Result};
use unity_asset::binary::{ReadOptions, typetree::JsonTypeTreeRegistry};

fn inspect() -> Result<()> {
    let registry = Arc::new(JsonTypeTreeRegistry::from_path("./script-typetrees.json")?);
    let mut env = Environment::new();
    env.set_schema_resolver(Some(registry.clone()));
    let source = env.load_file("./path/to/sample.bundle")?;
    // For a project directory, use env.load_project("./path/to/project")? instead.
    let view = env.snapshot();
    for id in env.objects()? {
        println!("{}", view.get_object(id)?.class_name);
    }

    // Lower-level handles take the resolver through ReadOptions.
    let options = ReadOptions {
        resolver: Some(registry.as_ref()),
        ..Default::default()
    };
    for (_, file) in env.source(source)?.serialized_files() {
        for handle in file.handles().filter(|h| h.info().class_id.0 == 114) {
            let object = handle.read_with_options(options)?;
            println!("{:?}", object.coverage);
        }
    }
    Ok(())
}
```

The CLI accepts the same registry.

```sh
cargo run -p unity-asset-cli -- list-objects ./path/to/sample.bundle --typetree-registry ./script-typetrees.json --class-id 114 --json
```

## Validation checklist

- Check that the expected script fields are present and coverage is `SchemaCoverage::Complete` before editing.
- Reload the saved file with the same resolver and verify the changed fields.
