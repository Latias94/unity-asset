# Script TypeTrees in v0.4

Binary reads prefer embedded schemas and consult the configured resolver chain for missing layouts. The built-in lzma.tpk database supplies standard classes by default. Disable this fallback with `--no-builtin-tpk` or `Environment::set_use_builtin_tpk(false)`. Toggling it invalidates cached reads and pointer scans.

## Managed and IL2CPP inputs

The typetree-gen feature enables the pure Rust AssemblyTypeTreeGenerator. The environment methods load_managed_dir, load_il2cpp_metadata, load_il2cpp and load_game_assemblies add generators after existing resolvers. Register external JSON, TPK or AssetRipper resolvers before loading assemblies. The generator uses the serialized Unity version for script resolution. Metadata-only IL2CPP can have partial field coverage. Supply the matching binary to improve type resolution.

~~~sh
unity-asset inspect-object game.assets --managed-dir Game_Data/Managed --path-id 42 --strict --json
unity-asset dump-typetree-registry --managed-dir Game_Data/Managed --unity-version 2022.3.48f1 -o managed.json
unity-asset dump-typetree-registry game.assets --managed-dir Game_Data/Managed -o combined.json
unity-asset dump-typetree-registry --il2cpp-metadata global-metadata.dat --il2cpp-binary GameAssembly.dll -o scripts.json
unity-asset dump-typetree-registry game.assets -o embedded.json
unity-asset list-objects game.assets --typetree-registry embedded.json --json
~~~

With `--managed-dir` or `--il2cpp-metadata`, the dump command generates release layouts for each distinct Unity version in the input assets. Supply `--unity-version <VER>` to select one version explicitly. With no version information the default is `2021.3.0f1`. Embedded trees keep their original version, mode and script ID. The `--no-builtin-tpk` flag also disables built-in headers during generation.

Generated schema 2 entries retain `assembly`, `full_name`, `unity_version` and `coverage`. Reload a dump with `--typetree-registry combined.json` to resolve each script by its MonoScript identity. A partial layout stays partial after reloading.

## Resolving a script

A MonoBehaviour references a MonoScript. Its assembly, namespace and class name select the script layout. Applications can also bind a known ScriptId using AssemblyTypeTreeGenerator::bind_script. Use inspect-object with --strict to require complete coverage before editing. EditSession rejects incomplete schemas. Repeated --typetree-registry flags retain command-line priority.
