# unity-asset documentation

Start with the [Rust and CLI quickstart](../README.md). The synchronous SDK has five library crates and one CLI package. Local search lives in its own Cargo workspace in [tools/search](../tools/search/), with an Editor-only Unity Package Manager client in [tools/unity-editor](../tools/unity-editor/).

- [Examples](EXAMPLES.md) covers YAML and binary edits, inspection, graphs and resumable exports.
- [Format coverage](UNITYPY_PARITY.md) tracks implemented UnityPy workflows and codec limits.
- [Architecture](../ARCHITECTURE.md) defines ownership, storage, reference resolution and editing contracts.
- [Release guide](RELEASING.md) covers CI checks, tag validation, publication, search binaries, and UPM tarball delivery.
- [Local search workspace](../tools/search/README.md) documents the HTTP v1 daemon, `unity-asset-search` CLI, and endpoint discovery.
- [Unity Editor package](../tools/unity-editor/README.md) documents UPM installation and Editor quick search / reference inspection.

For editor data, `unity-asset-yaml` uses `granit-parser` spans to retain original syntax. For compiled assets, `unity-asset-binary` owns readers and writers, including SerializedFile v23/v26, UnityFS v9, UnityWeb v6 and TPK v1/v2 schema resolution. The facade exposes these modules as `unity_asset::yaml` and `unity_asset::binary`. Enable `decode` on the facade or CLI for media support.

