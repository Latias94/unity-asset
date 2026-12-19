#!/usr/bin/env python3
"""Verify cargo-dist archives and assemble the files for a GitHub Release."""

import hashlib
import re
import shutil
import sys
from pathlib import Path


ARCHIVES = (
    "unity-asset-cli-aarch64-apple-darwin.tar.xz",
    "unity-asset-cli-x86_64-apple-darwin.tar.xz",
    "unity-asset-cli-x86_64-pc-windows-msvc.zip",
    "unity-asset-cli-x86_64-unknown-linux-musl.tar.xz",
)


def sha256_file(path):
    digest = hashlib.sha256()
    with path.open("rb") as source:
        for chunk in iter(lambda: source.read(1024 * 1024), b""):
            digest.update(chunk)
    return digest.hexdigest()


def assemble(downloads, output):
    expected = set(ARCHIVES) | {f"{archive}.sha256" for archive in ARCHIVES}
    assets = {}
    for entry in downloads.glob("dist-*/*"):
        name = entry.name
        if name not in expected or entry.is_symlink() or not entry.is_file():
            raise ValueError(f"unexpected dist artifact: {entry}")
        if name in assets:
            raise ValueError(f"duplicate dist artifact: {name}")
        assets[name] = entry
    if missing := expected - assets.keys():
        raise ValueError(f"missing dist artifacts: {', '.join(sorted(missing))}")

    checksums = []
    for name in sorted(ARCHIVES):
        sidecar = assets[f"{name}.sha256"]
        match = re.fullmatch(
            rf"([0-9a-fA-F]{{64}}) [ *]{re.escape(name)}(?:\r?\n){{0,2}}",
            sidecar.read_text(encoding="ascii"),
        )
        actual = sha256_file(assets[name])
        if match is None or match.group(1).lower() != actual:
            raise ValueError(f"invalid checksum for {name}")
        checksums.append(f"{actual}  {name}\n")

    output.mkdir()
    for name, source in sorted(assets.items()):
        shutil.copyfile(source, output / name)
    with (output / "SHA256SUMS").open("w", encoding="ascii", newline="\n") as dest:
        dest.writelines(checksums)


if __name__ == "__main__":
    if len(sys.argv) != 3:
        raise SystemExit("usage: assemble_release_assets.py DOWNLOADS OUTPUT")
    try:
        assemble(Path(sys.argv[1]), Path(sys.argv[2]))
    except (OSError, ValueError) as error:
        raise SystemExit(f"Release asset verification failed: {error}") from None
