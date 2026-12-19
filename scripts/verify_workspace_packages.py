#!/usr/bin/env python3
"""Check all publishable crates together, using only their packaged sources."""

import json
import shutil
import subprocess
import tarfile
import tempfile
from pathlib import Path, PurePosixPath


REQUIRED_FILES = {
    "unity-asset-binary": {"NOTICE", "resources/lzma.tpk"},
    "unity-asset-decode": {"NOTICE", "resources/fsb5_vorbis_headers.zlib"},
}
EXCLUDED_DIRS = {"samples", "fixtures"}
EXCLUDED_SUFFIXES = {".ab", ".bundle", ".asset", ".prefab", ".unity"}


def cargo(*args, cwd=None):
    subprocess.run(["cargo", *args], cwd=cwd, check=True)


def unpack(archive, destination, package):
    name = package["name"]
    folder = f"{name}-{package['version']}"
    seen = set()
    files = set()
    with tarfile.open(archive, "r:gz") as tar:
        for member in tar:
            path = PurePosixPath(member.name)
            if (
                not path.parts or path.parts[0] != folder
                or ".." in path.parts or "\\" in member.name or ":" in member.name
                or not (member.isdir() or member.isfile())
                or path.as_posix().casefold() in seen
            ):
                raise ValueError(f"{archive.name}: invalid tar member {member.name!r}")
            seen.add(path.as_posix().casefold())
            if (
                EXCLUDED_DIRS.intersection(part.lower() for part in path.parts[1:])
                or path.suffix.lower() in EXCLUDED_SUFFIXES
            ):
                raise ValueError(f"{archive.name}: unexpected sample/fixture {path}")
            if member.isdir():
                continue
            if len(path.parts) == 1:
                raise ValueError(f"{archive.name}: expected a top-level directory")
            files.add(path.relative_to(folder).as_posix())
            target = destination.joinpath(*path.parts)
            target.parent.mkdir(parents=True, exist_ok=True)
            with tar.extractfile(member) as src, target.open("xb") as dst:
                shutil.copyfileobj(src, dst)

    missing = REQUIRED_FILES.get(name, set()) - files
    if missing:
        raise ValueError(f"{archive.name}: missing {', '.join(sorted(missing))}")
    return folder


def patches(folders, prefix=""):
    return "\n[patch.crates-io]\n" + "".join(
        f'{name} = {{ path = "{prefix}{folder}" }}\n'
        for name, folder in sorted(folders.items())
    )


def check_consumer(root, folders, version):
    consumer = root / "consumer"
    (consumer / "src").mkdir(parents=True)
    (consumer / "Cargo.toml").write_text(
        f'''[package]
name = "package-consumer"
version = "0.0.0"
edition = "2024"

[workspace]

[dependencies.unity-asset]
version = "={version}"
default-features = false
features = ["decode", "builtin-tpk"]
''' + patches({name: folder for name, folder in folders.items() if name != "unity-asset-cli"}, "../"),
        encoding="utf-8",
    )
    (consumer / "src/main.rs").write_text(
        "fn main() {\n"
        "    unity_asset::Environment::new().set_use_builtin_tpk(true);\n"
        "    let _ = unity_asset::decode::texture::TextureFormat::RGBA32;\n"
        "}\n",
        encoding="utf-8",
    )
    shutil.copyfile(root / "Cargo.lock", consumer / "Cargo.lock")
    cargo("check", cwd=consumer)


def main():
    metadata = json.loads(subprocess.check_output([
        "cargo", "metadata", "--no-deps", "--format-version", "1", "--locked",
    ]))
    members = set(metadata["workspace_members"])
    packages = {package["name"]: package for package in metadata["packages"]
                if package["id"] in members and package["publish"] != []}
    if len(packages) != 6 or not ({"unity-asset"} | REQUIRED_FILES.keys()) <= packages.keys():
        raise ValueError(f"expected the six release crates; found {', '.join(sorted(packages))}")

    cargo("package", "--workspace", "--no-verify", "--locked", "--allow-dirty")
    target = Path(metadata["target_directory"])
    with tempfile.TemporaryDirectory(prefix="verify-packages-", dir=target) as temporary:
        root = Path(temporary)
        folders = {}
        for name, package in sorted(packages.items()):
            archive = target / "package" / f"{name}-{package['version']}.crate"
            folders[name] = unpack(archive, root, package)
        (root / "Cargo.toml").write_text(
            f'[workspace]\nresolver = "2"\nmembers = {json.dumps(list(folders.values()))}\n'
            + patches(folders),
            encoding="utf-8",
        )
        shutil.copyfile("Cargo.lock", root / "Cargo.lock")
        cargo("check", "--workspace", "--all-targets", "--locked", cwd=root)
        check_consumer(root, folders, packages["unity-asset"]["version"])
    print(f"Verified {len(packages)} packaged crates and the minimal SDK consumer.")


if __name__ == "__main__":
    try:
        main()
    except (OSError, ValueError, subprocess.CalledProcessError, tarfile.TarError) as error:
        raise SystemExit(f"Package verification failed: {error}") from None
