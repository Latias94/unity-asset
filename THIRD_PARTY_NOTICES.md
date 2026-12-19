# Third-Party Notices

This repository embeds two compact, permissively licensed binary reference tables to enable out-of-the-box offline Unity asset decoding without proprietary runtime dependencies.

## 1. Built-in TypeTree Package (`crates/unity-asset-binary/resources/lzma.tpk`)

- **Origin**: UnityPy / AssetRipper TPK (`lzma.tpk`)
- **Usage**: Optional (`builtin-tpk` feature) fallback TypeTree registry for Unity `SerializedFile` payloads compiled with `enable_type_tree = false`.

MIT License

Copyright (c) 2019-2026 K0lb3
Copyright (c) AssetRipper TPK contributors

Permission is hereby granted, free of charge, to any person obtaining a copy
of this software and associated documentation files (the "Software"), to deal
in the Software without restriction, including without limitation the rights
to use, copy, modify, merge, publish, distribute, sublicense, and/or sell
copies of the Software, and to permit persons to whom the Software is
furnished to do so, subject to the following conditions:

The above copyright notice and this permission notice shall be included in all
copies or substantial portions of the Software.

THE SOFTWARE IS PROVIDED "AS IS", WITHOUT WARRANTY OF ANY KIND, EXPRESS OR
IMPLIED, INCLUDING BUT NOT LIMITED TO THE WARRANTIES OF MERCHANTABILITY,
FITNESS FOR A PARTICULAR PURPOSE AND NONINFRINGEMENT. IN NO EVENT SHALL THE
AUTHORS OR COPYRIGHT HOLDERS BE LIABLE FOR ANY CLAIM, DAMAGES OR OTHER
LIABILITY, WHETHER IN AN ACTION OF CONTRACT, TORT OR OTHERWISE, ARISING FROM,
OUT OF OR IN CONNECTION WITH THE SOFTWARE OR THE USE OR OTHER DEALINGS IN THE
SOFTWARE.

## 2. FMOD FSB5 Vorbis Setup Header Table (`crates/unity-asset-decode/resources/fsb5_vorbis_headers.zlib`)

- **Origin**: Packed from the CRC32-indexed Vorbis setup header lookup table published in `fsbex` (`0.3.0`), derived from open FMOD FSB5 header tables (`fsb5_split` / `vgmstream`).
- **License**: The table is used under the MIT option of `fsbex` (MIT OR Apache-2.0).
- **Usage**: Pure-Rust (`audio` feature) lookup of Vorbis packet-5 setup/codebook headers by FSB5 `VORBISDATA` CRC32 so FSB5 Vorbis streams can be reconstructed into standard Ogg Vorbis and decoded via Symphonia without linking proprietary FMOD libraries.

MIT License

Copyright (c) 2023 astral4

Permission is hereby granted, free of charge, to any person obtaining a copy
of this software and associated documentation files (the "Software"), to deal
in the Software without restriction, including without limitation the rights
to use, copy, modify, merge, publish, distribute, sublicense, and/or sell
copies of the Software, and to permit persons to whom the Software is
furnished to do so, subject to the following conditions:

The above copyright notice and this permission notice shall be included in all
copies or substantial portions of the Software.

THE SOFTWARE IS PROVIDED "AS IS", WITHOUT WARRANTY OF ANY KIND, EXPRESS OR
IMPLIED, INCLUDING BUT NOT LIMITED TO THE WARRANTIES OF MERCHANTABILITY,
FITNESS FOR A PARTICULAR PURPOSE AND NONINFRINGEMENT. IN NO EVENT SHALL THE
AUTHORS OR COPYRIGHT HOLDERS BE LIABLE FOR ANY CLAIM, DAMAGES OR OTHER
LIABILITY, WHETHER IN AN ACTION OF CONTRACT, TORT OR OTHERWISE, ARISING FROM,
OUT OF OR IN CONNECTION WITH THE SOFTWARE OR THE USE OR OTHER DEALINGS IN THE
SOFTWARE.
