#!/usr/bin/env python3
"""Install the pinned cargo-dist release using a verified installer."""

import hashlib
import os
import shutil
import subprocess
import tempfile
import urllib.request
from pathlib import Path

VERSION = "0.30.3"
INSTALLER = "cargo-dist-installer.sh"
URL = f"https://github.com/axodotdev/cargo-dist/releases/download/v{VERSION}/{INSTALLER}"
INSTALLER_SHA256 = "611710171d9c963884ea53a45d63dc7e8a22ee9c86f20f3767818fadc076d04e"


def main():
    shell = shutil.which("sh") or shutil.which("bash")
    if shell is None:
        raise SystemExit("cargo-dist requires sh or bash (Git Bash on Windows)")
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
