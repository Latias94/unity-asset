---
name: unity-asset
description: >-
  Inspect, decode, export, graph, repack, and losslessly edit Unity YAML (.prefab, .unity,
  .asset, .mat, .meta) and compiled binary assets (AssetBundle, SerializedFile, WebFile)
  using the unity-asset CLI. Use when examining compiled bundles, decoding Texture2D/Sprite/
  AudioClip/Mesh/Shader/Font/VideoClip media, building PPtr/GUID dependency graphs, or
  surgically patching Unity YAML fields without corrupting formatting or comments.
---

# Unity Asset CLI

Use `unity-asset` to inspect, decode, export, graph, repack, and surgically edit Unity editor YAML and compiled binary assets directly from the command line without opening Unity Editor.

## Core Workflows

### 1. Inspect Bundles, Objects, and Containers
```sh
# List every bundle directory node (including flags=0 .resS/.resource streams)
unity-asset list-bundle path/to/bundle.ab --json

# Enumerate objects with signed 64-bit path IDs and reusable locator keys
unity-asset list-objects path/to/bundle.ab --json

# Search AssetBundle m_Container paths and preload tables
unity-asset find-object path/to/bundle.ab --pattern '*ui*' --json

# Inspect a single object (supports negative 64-bit path IDs)
unity-asset inspect-object path/to/bundle.ab --path-id -3875358842991402074 --strict --json

# Summarize container versions or audit duplicate signed path IDs
unity-asset stats path/to/bundles --jobs 0 --json
unity-asset stats-pathid path/to/bundles --check-duplicates --jobs 0 --json
```

### 2. Decode & Export Media (Requires `--features decode` / Release Binary)
```sh
# Export decoded textures (PNG), sprites (PNG), meshes/renderers (OBJ+MTL+PNG),
# audio (WAV or lossless OGG for FSB5 Vorbis), shaders, fonts, video, and MonoBehaviour JSON
unity-asset export path/to/bundle.ab --decode -o out/export

# Export lossless FSB5 Vorbis as .ogg instead of PCM16 WAV
unity-asset export path/to/bundle.ab --decode --audio-format ogg -o out/audio

# Export GameObject/MonoBehaviour with referenced sub-objects
unity-asset export path/to/bundle.ab --decode --class-id 1 --cascade -o out/prefabs
```
- Provide `--managed-dir <DIR>` or `--il2cpp-metadata <FILE> --il2cpp-binary <FILE>` to generate script TypeTrees for stripped MonoBehaviours.
- Provide `--typetree-registry <PATH>` for external JSON/TPK/AssetRipper InfoJson registries, or `--unitycn-key <KEY>` for UnityCN bundles.

### 3. Dependency Graphs & Pointer Scans
```sh
# Scan binary PPtrs and resolved targets
unity-asset scan-pptr path/to/bundle.ab --format json

# Outgoing dependencies (optionally bounded)
unity-asset deps path/to/bundle.ab --max-depth 3 --max-nodes 200 --format json

# Combined YAML + binary project graph
unity-asset graph path/to/Assets --max-depth 2 --format json
```

### 4. Lossless Editing & Bundle Repacking
```sh
# Surgically patch a YAML field while preserving untouched documents, BOM, CRLF/LF, comments, and stripped headers
unity-asset edit-yaml path/to/Hero.prefab --anchor -7 --path m_Name --value HeroV2 --output path/to/Hero.prefab

# Replace a TextAsset's m_Script in a SerializedFile or AssetBundle
unity-asset edit-text-asset path/to/bundle.ab --path-id 123 --text-file updated.txt -o out/edited.ab

# Replace a Texture2D image (raw or compressed formats)
unity-asset edit-texture path/to/bundle.ab --path-id 456 --image new.png -o out/edited.ab

# Repack an AssetBundle with LZ4/LZMA/none compression and byte-level node verification
unity-asset repack path/to/bundle.ab --packer lz4 --verify -o out/repacked.ab
```

## Notes

- All 64-bit `path_id` / `fileID` values are signed (`i64`); pass negative IDs directly (`--path-id -123`).
- For fast full-project interactive search and incoming/outgoing GUID reference queries across tens of thousands of editor files, prefer the companion `unity-asset-search` CLI and skill.
