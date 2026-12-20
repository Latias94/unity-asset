#!/usr/bin/env python3
"""Validate and package tools/unity-editor into a reproducible UPM .tgz tarball."""

import gzip
import hashlib
import io
import json
import re
import sys
import tarfile
from pathlib import Path

GUID_RE = re.compile(r"^guid:\s*([0-9a-f]{32})\s*$", re.MULTILINE)
EXCLUDED_NAMES = {".DS_Store", "Thumbs.db"}


def sha256_file(path: Path) -> str:
    digest = hashlib.sha256()
    with path.open("rb") as source:
        for chunk in iter(lambda: source.read(1024 * 1024), b""):
            digest.update(chunk)
    return digest.hexdigest()


def collect_entries(pkg_root: Path) -> list[Path]:
    entries = []
    for path in sorted(pkg_root.rglob("*")):
        if path.name in EXCLUDED_NAMES or "__pycache__" in path.parts:
            continue
        if path.is_symlink():
            raise ValueError(f"symlinks are not allowed in UPM package: {path}")
        entries.append(path)
    return entries


def validate_package(pkg_root: Path, expected_version: str | None = None) -> tuple[str, str]:
    manifest_path = pkg_root / "package.json"
    if not manifest_path.is_file():
        raise ValueError(f"missing {manifest_path}")
    manifest = json.loads(manifest_path.read_text(encoding="utf-8"))
    name = manifest.get("name")
    version = manifest.get("version")
    if not isinstance(name, str) or not re.fullmatch(r"[a-z0-9._-]+", name):
        raise ValueError(f"invalid package name: {name!r}")
    if not isinstance(version, str) or not re.fullmatch(r"\d+\.\d+\.\d+", version):
        raise ValueError(f"invalid package version: {version!r}")
    if expected_version is not None and version != expected_version:
        raise ValueError(
            f"package.json version {version} does not match expected {expected_version}"
        )

    entries = collect_entries(pkg_root)
    seen_guids: dict[str, Path] = {}
    for entry in entries:
        if entry.suffix == ".meta":
            target = entry.with_suffix("")
            if not target.exists():
                raise ValueError(f"orphan .meta file without asset/folder: {entry}")
            text = entry.read_text(encoding="utf-8")
            match = GUID_RE.search(text)
            if not match:
                raise ValueError(f"missing valid 32-hex guid in {entry}")
            guid = match.group(1)
            if guid in seen_guids:
                raise ValueError(f"duplicate guid {guid} in {seen_guids[guid]} and {entry}")
            seen_guids[guid] = entry
        else:
            meta = Path(f"{entry}.meta")
            if not meta.is_file():
                raise ValueError(f"missing .meta file for {entry}")

    return name, version


def package_tarball(pkg_root: Path, output_dir: Path, expected_version: str | None = None) -> Path:
    name, version = validate_package(pkg_root, expected_version)
    output_dir.mkdir(parents=True, exist_ok=True)
    archive_name = f"{name}-{version}.tgz"
    archive_path = output_dir / archive_name

    entries = [p for p in collect_entries(pkg_root) if p.is_file()]
    buf = io.BytesIO()
    with gzip.GzipFile(filename="", mode="wb", fileobj=buf, mtime=0) as gz:
        with tarfile.open(fileobj=gz, mode="w", format=tarfile.USTAR_FORMAT) as tar:
            for file_path in entries:
                rel = file_path.relative_to(pkg_root).as_posix()
                data = file_path.read_bytes()
                info = tarfile.TarInfo(name=f"package/{rel}")
                info.size = len(data)
                info.mtime = 0
                info.mode = 0o644
                info.uid = 0
                info.gid = 0
                info.uname = ""
                info.gname = ""
                tar.addfile(info, io.BytesIO(data))

    archive_path.write_bytes(buf.getvalue())
    digest = sha256_file(archive_path)
    sidecar = output_dir / f"{archive_name}.sha256"
    sidecar.write_text(f"{digest}  {archive_name}\n", encoding="ascii", newline="\n")
    return archive_path


def main() -> int:
    if len(sys.argv) < 2 or sys.argv[1] in ("-h", "--help"):
        print("usage: package_unity_editor.py [--check] [PKG_ROOT] [OUTPUT_DIR] [EXPECTED_VERSION]")
        return 0
    if sys.argv[1] == "--check":
        pkg_root = Path(sys.argv[2]) if len(sys.argv) > 2 else Path("tools/unity-editor")
        expected = sys.argv[3] if len(sys.argv) > 3 else None
        name, version = validate_package(pkg_root, expected)
        print(f"OK: {name} {version}")
        return 0

    pkg_root = Path(sys.argv[1])
    output_dir = Path(sys.argv[2]) if len(sys.argv) > 2 else Path("dist-unity-editor")
    expected = sys.argv[3] if len(sys.argv) > 3 else None
    archive = package_tarball(pkg_root, output_dir, expected)
    print(f"Packaged: {archive}")
    return 0


if __name__ == "__main__":
    try:
        raise SystemExit(main())
    except (OSError, ValueError) as exc:
        raise SystemExit(f"Unity Editor package error: {exc}") from None
