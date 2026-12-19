# Script TypeTrees in v0.4

Binary reads prefer embedded schemas and consult the configured resolver chain for missing layouts. The built-in lzma.tpk database supplies standard classes by default. Disable this fallback with `--no-builtin-tpk` or `Environment::set_use_builtin_tpk(false)`. Toggling it invalidates cached reads and pointer scans.

## Managed and IL2CPP inputs

The typetree-gen feature enables the pure Rust AssemblyTypeTreeGenerator. The environment methods load_managed_dir, load_il2cpp_metadata, load_il2cpp and load_game_assemblies add generators after existing resolvers. Register external JSON, TPK or AssetRipper resolvers before loading assemblies. The generator uses the serialized Unity version for script resolution. Metadata-only IL2CPP can have partial field coverage. Supply the matching binary to improve type resolution.

~~~sh
unity-asset inspect-object game.assets --managed-dir Game_Data/Managed --path-id 42 --strict --json
unity-asset dump-typetree-registry --managed-dir Game_Data/Managed -o managed.json
unity-asset dump-typetree-registry --il2cpp-metadata global-metadata.dat --il2cpp-binary GameAssembly.dll -o scripts.json
unity-asset dump-typetree-registry game.assets -o embedded.json
unity-asset list-objects game.assets --typetree-registry embedded.json --json
~~~

The dump command accepts an optional asset input when an assembly source is provided. Schema 2 entries include class_id, mode and type_tree.nodes. Embedded schemas retain unity_version and script_id when available. Assembly dumps label generated trees by assembly and full_name. Use the original assembly inputs for name-based resolution. The generic JSON reader matches script IDs and class IDs, so a multi-script dump requires explicit script ID bindings before reuse as a class registry.

## Resolving a script

A MonoBehaviour references a MonoScript. Its assembly, namespace and class name select the script layout. Applications can also bind a known ScriptId using AssemblyTypeTreeGenerator::bind_script. Use inspect-object with --strict to require complete coverage before editing. EditSession rejects incomplete schemas. Repeated --typetree-registry flags retain command-line priority.
