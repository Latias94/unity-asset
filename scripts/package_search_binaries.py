#!/usr/bin/env python3
"""Package built tools/search release binaries into platform archives with SHA256 sidecars."""

import hashlib
import io
import lzma
import sys
import tarfile
import zipfile
from pathlib import Path


def sha256_file(path: Path) -> str:
    digest = hashlib.sha256()
    with path.open("rb") as source:
        for chunk in iter(lambda: source.read(1024 * 1024), b""):
            digest.update(chunk)
    return digest.hexdigest()


def package_search(target: str, bin_dir: Path, out_dir: Path, docs_root: Path) -> Path:
    is_windows = "windows" in target
    ext = ".exe" if is_windows else ""
    binaries = [
        bin_dir / f"unity-asset-search{ext}",
        bin_dir / f"unity-asset-search-daemon{ext}",
    ]
    for binary in binaries:
        if not binary.is_file():
            raise FileNotFoundError(f"missing built search binary: {binary}")

    extra_docs = [
        (docs_root / "README.md", "README.md"),
        (docs_root.parent.parent / "LICENSE", "LICENSE"),
    ]
    prefix = f"unity-asset-search-{target}"
    out_dir.mkdir(parents=True, exist_ok=True)

    if is_windows:
        archive_name = f"{prefix}.zip"
        archive_path = out_dir / archive_name
        with zipfile.ZipFile(archive_path, "w", compression=zipfile.ZIP_DEFLATED) as zf:
            for binary in binaries:
                info = zipfile.ZipInfo(f"{prefix}/{binary.name}", date_time=(1980, 1, 1, 0, 0, 0))
                info.compress_type = zipfile.ZIP_DEFLATED
                info.external_attr = 0o755 << 16
                zf.writestr(info, binary.read_bytes())
            for doc, rel in extra_docs:
                if doc.is_file():
                    info = zipfile.ZipInfo(f"{prefix}/{rel}", date_time=(1980, 1, 1, 0, 0, 0))
                    info.compress_type = zipfile.ZIP_DEFLATED
                    info.external_attr = 0o644 << 16
                    zf.writestr(info, doc.read_bytes())
    else:
        archive_name = f"{prefix}.tar.xz"
        archive_path = out_dir / archive_name
        tar_buf = io.BytesIO()
        with tarfile.open(fileobj=tar_buf, mode="w", format=tarfile.USTAR_FORMAT) as tar:
            for binary in binaries:
                data = binary.read_bytes()
                info = tarfile.TarInfo(name=f"{prefix}/{binary.name}")
                info.size = len(data)
                info.mtime = 0
                info.mode = 0o755
                info.uid = 0
                info.gid = 0
                tar.addfile(info, io.BytesIO(data))
            for doc, rel in extra_docs:
                if doc.is_file():
                    data = doc.read_bytes()
                    info = tarfile.TarInfo(name=f"{prefix}/{rel}")
                    info.size = len(data)
                    info.mtime = 0
                    info.mode = 0o644
                    info.uid = 0
                    info.gid = 0
                    tar.addfile(info, io.BytesIO(data))
        archive_path.write_bytes(lzma.compress(tar_buf.getvalue()))

    digest = sha256_file(archive_path)
    (out_dir / f"{archive_name}.sha256").write_text(
        f"{digest}  {archive_name}\n", encoding="ascii", newline="\n"
    )
    return archive_path


def main() -> int:
    if len(sys.argv) != 4:
        raise SystemExit("usage: package_search_binaries.py TARGET BIN_DIR OUT_DIR")
    target = sys.argv[1]
    bin_dir = Path(sys.argv[2])
    out_dir = Path(sys.argv[3])
    docs_root = Path("tools/search")
    archive = package_search(target, bin_dir, out_dir, docs_root)
    print(f"Packaged: {archive}")
    return 0


if __name__ == "__main__":
    try:
        raise SystemExit(main())
    except (OSError, ValueError) as exc:
        raise SystemExit(f"Search binary packaging failed: {exc}") from None
