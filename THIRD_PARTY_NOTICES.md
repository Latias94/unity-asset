# Third-Party Notices

This repository embeds two compact, permissively licensed binary reference tables to enable out-of-the-box offline Unity asset decoding without proprietary runtime dependencies.

## 1. Built-in TypeTree Package (`crates/unity-asset-binary/resources/lzma.tpk`)

- **Origin**: UnityPy / AssetRipper TPK (`lzma.tpk`)
- **License**: MIT License (Copyright (c) 2019-2026 K0lb3 / AssetRipper contributors)
- **Usage**: Optional (`builtin-tpk` feature) fallback TypeTree registry for Unity `SerializedFile` payloads compiled with `enable_type_tree = false`.

## 2. FMOD FSB5 Vorbis Setup Header Table (`crates/unity-asset-decode/resources/fsb5_vorbis_headers.zlib`)

- **Origin**: Packed from the CRC32-indexed Vorbis setup header lookup table published in `fsbex` (`0.3.0`), derived from open FMOD FSB5 header tables (`fsb5_split` / `vgmstream`).
- **License**: Dual-licensed under MIT OR Apache-2.0 (`fsbex`, Copyright (c) astral4 and contributors).
- **Usage**: Pure-Rust (`audio` feature) lookup of Vorbis packet-5 setup/codebook headers by FSB5 `VORBISDATA` CRC32 so FSB5 Vorbis streams can be reconstructed into standard Ogg Vorbis and decoded via Symphonia without linking proprietary FMOD libraries.
