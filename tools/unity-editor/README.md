# Unity Asset Search (Editor UPM Package)

Lightweight, Editor-only Unity Package Manager (UPM) UI client for `unity-asset-search-daemon`.

- **Zero runtime footprint**: Editor-only assembly (`includePlatforms: ["Editor"]`), zero third-party C# dependencies, zero native DLLs loaded into Unity.
- **Survives Domain Reload**: Indexing and file watching live in the out-of-process Rust daemon (`unity-asset-search-daemon`), so script recompilation never clears the index.
- **Fast search & references**: Live debounced search across assets, hierarchy paths, C# symbols, and AssetBundle containers, plus incoming ("Used By") and outgoing ("Dependencies") reference lookup including sub-asset `fileID`s (such as Sprites inside sprite sheets).

## Installation

### Via Unity Package Manager (Git URL)

1. Open **Window > Package Manager**.
2. Click **+** > **Add package from git URL...**
3. Enter:
   ```text
   https://github.com/Latias94/unity-asset.git?path=tools/unity-editor
   ```

### Via Release Tarball (Offline)

1. Download `com.latias94.unity-asset-search-<version>.tgz` and the `unity-asset-search` archive for your OS from [GitHub Releases](https://github.com/Latias94/unity-asset/releases).
2. In **Package Manager**, click **+** > **Add package from tarball...** and select the `.tgz`.
3. Put `unity-asset-search-daemon` on your `PATH`, or configure its path under **Project Settings > Unity Asset Search**.

## Usage

- **Quick Search**: `Window > Unity Asset Search` (shortcut `Ctrl+Shift+K` / `Cmd+Shift+K`).
  - Click a hit to ping it in the Project window.
  - Double-click a hit to open the asset (for Prefabs with a matched hierarchy path, opens Prefab Stage and selects the child Transform).
- **Fast References**: Right-click any asset (or sub-asset Sprite) in the Project window and choose **Find References (Fast)**, or right-click a `MonoBehaviour` component in the Inspector and choose **Find Script References (Fast)**.
- **Custom Index Directory**: Configure an external index path (for example on an NVMe drive) under **Project Settings > Unity Asset Search**, or let the daemon register itself automatically via the user-level endpoint registry.
