#!/usr/bin/env python3
"""Verify release archives and assemble the files for a GitHub Release."""

import argparse
import hashlib
import re
import shutil
from pathlib import Path


CLI_ARCHIVES = (
    "unity-asset-cli-aarch64-apple-darwin.tar.xz",
    "unity-asset-cli-x86_64-apple-darwin.tar.xz",
    "unity-asset-cli-x86_64-pc-windows-msvc.zip",
    "unity-asset-cli-x86_64-unknown-linux-musl.tar.xz",
)

SEARCH_ARCHIVES = (
    "unity-asset-search-aarch64-apple-darwin.tar.xz",
    "unity-asset-search-x86_64-apple-darwin.tar.xz",
    "unity-asset-search-x86_64-pc-windows-msvc.zip",
    "unity-asset-search-x86_64-unknown-linux-musl.tar.xz",
)


def sha256_file(path: Path) -> str:
    digest = hashlib.sha256()
    with path.open("rb") as source:
        for chunk in iter(lambda: source.read(1024 * 1024), b""):
            digest.update(chunk)
    return digest.hexdigest()


def expected_archives(with_search: bool, unity_package_version: str | None) -> tuple[str, ...]:
    archives = list(CLI_ARCHIVES)
    if with_search:
        archives.extend(SEARCH_ARCHIVES)
    if unity_package_version:
        archives.append(f"com.latias94.unity-asset-search-{unity_package_version}.tgz")
    return tuple(archives)


def assemble(
    downloads: Path,
    output: Path,
    *,
    with_search: bool = False,
    unity_package_version: str | None = None,
) -> None:
    archives = expected_archives(with_search, unity_package_version)
    expected = set(archives) | {f"{archive}.sha256" for archive in archives}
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
    for name in sorted(archives):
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


def parse_args() -> argparse.Namespace:
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("downloads", type=Path)
    parser.add_argument("output", type=Path)
    parser.add_argument("--with-search", action="store_true")
    parser.add_argument("--unity-package-version", default=None)
    return parser.parse_args()


if __name__ == "__main__":
    args = parse_args()
    try:
        assemble(
            args.downloads,
            args.output,
            with_search=args.with_search,
            unity_package_version=args.unity_package_version,
        )
    except (OSError, ValueError) as error:
        raise SystemExit(f"Release asset verification failed: {error}") from None
