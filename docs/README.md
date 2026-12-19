# unity-asset 0.3 documentation

Start with the [Rust and CLI quickstart](../README.md). The synchronous SDK has five library crates and one CLI package. Search has its own Cargo workspace in [tools/search](../tools/search/).

- [Examples](EXAMPLES.md) covers YAML and binary edits, inspection, graphs and resumable exports.
- [Format coverage](UNITYPY_PARITY.md) tracks implemented UnityPy workflows and codec limits.
- [Architecture](../ARCHITECTURE.md) defines ownership, storage, reference resolution and editing contracts.
- [Release guide](RELEASING.md) covers CI checks, tag validation, publication and binary archives.
- [Architecture decisions](adr/README.md) records earlier design decisions.

For editor data, `unity-asset-yaml` uses `granit-parser` spans to retain original syntax. For compiled assets, `unity-asset-binary` owns readers and writers, including SerializedFile v23/v26, UnityFS v9, UnityWeb v6 and TPK v1/v2 schema resolution. The facade exposes these modules as `unity_asset::yaml` and `unity_asset::binary`. Enable `decode` on the facade or CLI for media support.

