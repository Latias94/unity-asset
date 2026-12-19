#!/usr/bin/env python3
"""Install the pinned cargo-dist release using a verified installer."""

import hashlib
import io
import os
import shutil
import subprocess
import sys
import tempfile
import urllib.request
import zipfile
from pathlib import Path

VERSION = "0.30.3"
INSTALLER = "cargo-dist-installer.sh"
URL = f"https://github.com/axodotdev/cargo-dist/releases/download/v{VERSION}/{INSTALLER}"
INSTALLER_SHA256 = "611710171d9c963884ea53a45d63dc7e8a22ee9c86f20f3767818fadc076d04e"
WINDOWS_ARCHIVE = "cargo-dist-x86_64-pc-windows-msvc.zip"
WINDOWS_URL = f"https://github.com/axodotdev/cargo-dist/releases/download/v{VERSION}/{WINDOWS_ARCHIVE}"
WINDOWS_ARCHIVE_SHA256 = "8fe2d2ce1be4e6e2efe26700490b1765dff203595544bddf3e67378b72c0e228"


def install_windows():
    with urllib.request.urlopen(WINDOWS_URL, timeout=60) as response:
        data = response.read(64 * 1024 * 1024 + 1)
    if hashlib.sha256(data).hexdigest() != WINDOWS_ARCHIVE_SHA256:
        raise SystemExit("cargo-dist Windows archive SHA-256 mismatch")
    cargo_home = Path(os.environ.get("CARGO_HOME") or (Path.home() / ".cargo"))
    bin_dir = cargo_home / "bin"
    bin_dir.mkdir(parents=True, exist_ok=True)
    dist_bytes = None
    with zipfile.ZipFile(io.BytesIO(data)) as archive:
        for info in archive.infolist():
            name = Path(info.filename).name.lower()
            if name == "dist.exe":
                dist_bytes = archive.read(info)
            elif name == "cargo-dist.exe":
                (bin_dir / "cargo-dist.exe").write_bytes(archive.read(info))
    if dist_bytes is None:
        raise SystemExit("dist.exe missing from Windows archive")
    (bin_dir / "dist.exe").write_bytes(dist_bytes)
    if not (bin_dir / "cargo-dist.exe").exists():
        (bin_dir / "cargo-dist.exe").write_bytes(dist_bytes)


def main():
    if sys.platform == "win32":
        install_windows()
    else:
        shell = shutil.which("sh") or shutil.which("bash")
        if shell is None:
            raise SystemExit("cargo-dist requires sh or bash")
        with urllib.request.urlopen(URL, timeout=30) as response:
            data = response.read(4 * 1024 * 1024 + 1)
        if hashlib.sha256(data).hexdigest() != INSTALLER_SHA256:
            raise SystemExit("cargo-dist installer SHA-256 mismatch")
        with tempfile.TemporaryDirectory(prefix="install-cargo-dist-") as temporary:
            directory = Path(temporary)
            (directory / INSTALLER).write_bytes(data)
            env = os.environ.copy()
            if not shutil.which("sha256sum") and shutil.which("shasum"):
                shim = directory / "sha256sum"
                shim.write_text('#!/bin/sh\nexec shasum -a 256 "$@"\n', encoding="utf-8")
                shim.chmod(0o700)
                env["PATH"] = f"{directory}{os.pathsep}{env['PATH']}"
            subprocess.run([shell, INSTALLER], cwd=directory, env=env, check=True, timeout=120)
    installed = subprocess.check_output(["cargo", "dist", "--version"], text=True, timeout=30)
    if installed.split()[:2] != ["cargo-dist", VERSION]:
        raise SystemExit(f"Expected cargo-dist {VERSION}, got {installed.strip()!r}")


if __name__ == "__main__":
    main()
