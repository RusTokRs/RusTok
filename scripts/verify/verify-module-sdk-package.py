#!/usr/bin/env python3
"""Verify and unpack the locally packaged SDK, without pretending it is published."""

import argparse
import hashlib
import io
import json
import re
import tarfile
import tomllib
from pathlib import Path, PurePosixPath

ROOT = Path(__file__).resolve().parents[2]
SDK_RELATIVE = Path("crates/utils/rustok-module-sdk")
SDK = ROOT / SDK_RELATIVE
REGISTRY = "registry+https://github.com/rust-lang/crates.io-index"
MAX_ARCHIVE = 1024 * 1024
MAX_EXPANDED = 8 * 1024 * 1024
MAX_FILES = 128


def require(condition, message):
    if not condition:
        raise ValueError(message)


def sha256(data):
    return hashlib.sha256(data).hexdigest()


def source_files():
    files = {
        "Cargo.toml.orig": SDK / "Cargo.toml",
        "LICENSE": ROOT / "LICENSE",
        "README.md": SDK / "README.md",
        "CRATE_API.md": SDK / "CRATE_API.md",
    }
    for directory in ("src", "wit", "docs", "tests"):
        for path in (SDK / directory).rglob("*"):
            if path.is_file():
                files[path.relative_to(SDK).as_posix()] = path
    return files


def registry_packages(lock):
    packages = lock["package"]
    registry = []
    for package in packages:
        if "source" not in package:
            continue
        require(package["source"] == REGISTRY, "unexpected package source")
        require(
            re.fullmatch(r"[0-9a-f]{64}", package["checksum"]),
            "missing locked archive checksum",
        )
        registry.append({key: package[key] for key in ("name", "version", "checksum")})
    require(
        {p["name"] for p in registry} == {"allocator-api2", "lock_api", "scopeguard", "talc"}
        and len(registry) == 4,
        "unexpected SDK registry dependency closure",
    )
    return sorted(registry, key=lambda p: p["name"])


def verify(archive, output, revision):
    source_manifest = tomllib.loads((SDK / "Cargo.toml").read_text())
    version = source_manifest["package"]["version"]
    prefix = f"rustok-module-sdk-{version}"
    require(archive.name == f"{prefix}.crate", "unexpected archive identity")
    require(re.fullmatch(r"[0-9a-f]{40}", revision), "expected an exact git revision")
    require(archive.is_file() and not archive.is_symlink(), "archive must be a regular file")
    require(0 < archive.stat().st_size <= MAX_ARCHIVE, "archive exceeds compressed size budget")
    with archive.open("rb") as stream:
        content = stream.read(MAX_ARCHIVE + 1)
    require(0 < len(content) <= MAX_ARCHIVE, "archive exceeds compressed size budget")
    sources = source_files()
    expected = set(sources) | {"Cargo.toml", "Cargo.lock", ".cargo_vcs_info.json"}

    # Cargo produced this archive locally. Do not extract arbitrary tar paths
    # or permit links, duplicate members, unbounded expansion or extra files.
    observed = {}
    expanded = 0
    with tarfile.open(fileobj=io.BytesIO(content), mode="r:gz") as package:
        for member in package:
            name = member.name
            path = PurePosixPath(name)
            require(
                not path.is_absolute() and path.parts and path.parts[0] == prefix
                and name == path.as_posix() and len(path.parts) >= 2
                and all(part not in ("", ".", "..") for part in path.parts)
                and "\\" not in name and ":" not in name,
                "noncanonical package member",
            )
            relative = PurePosixPath(*path.parts[1:]).as_posix()
            require(member.isfile() and relative in expected, "unexpected archive member")
            require(relative not in observed and len(observed) < MAX_FILES, "duplicate or excess files")
            require(0 <= member.size <= MAX_EXPANDED - expanded, "package expansion exceeds budget")
            stream = package.extractfile(member)
            require(stream is not None, "archive member has no bytes")
            with stream:
                data = stream.read(member.size + 1)
            require(len(data) == member.size, "truncated archive member")
            expanded += len(data)
            observed[relative] = data
    require(set(observed) == expected, "incomplete package")
    with archive.open("rb") as stream:
        require(stream.read(MAX_ARCHIVE + 1) == content, "package bytes changed during inspection")
    for relative, source in sources.items():
        require(observed[relative] == source.read_bytes(), f"package source drift: {relative}")

    manifest = tomllib.loads(observed["Cargo.toml"].decode())
    package = manifest["package"]
    workspace = tomllib.loads((ROOT / "Cargo.toml").read_text())["workspace"]["package"]
    require(
        package["name"] == "rustok-module-sdk" and package["version"] == version
        and package["edition"] == workspace["edition"]
        and package["rust-version"] == workspace["rust-version"]
        and package["license"] == workspace["license"]
        and package["license-file"] == "LICENSE" and package["build"] is False
        and "links" not in package and "workspace" not in manifest,
        "normalized package identity or policy drift",
    )
    require(
        not any(key in manifest for key in ("dependencies", "build-dependencies", "patch", "replace"))
        and manifest["target"] == {
            'cfg(all(target_arch = "wasm32", target_os = "wasi", target_env = "p2"))': {
                "dependencies": {"talc": {
                    "version": tomllib.loads((ROOT / "Cargo.toml").read_text())["workspace"]["dependencies"]["talc"]["version"],
                    "default-features": False,
                }}
            }
        },
        "normalized package retained unexpected dependency configuration",
    )
    vcs = json.loads(observed[".cargo_vcs_info.json"])
    require(
        vcs["git"]["sha1"] == revision and not vcs["git"].get("dirty", False)
        and vcs["path_in_vcs"] == SDK_RELATIVE.as_posix(),
        "package was not made from the exact clean revision",
    )
    lock = tomllib.loads(observed["Cargo.lock"].decode())
    require(
        [p for p in lock["package"] if "source" not in p] ==
        [{"name": "rustok-module-sdk", "version": version, "dependencies": ["talc"]}],
        "package lock must identify only this local SDK",
    )
    registry = registry_packages(lock)

    # Extract only the previously verified bytes, into a new directory.
    output.mkdir(parents=True, exist_ok=False)
    for relative, data in observed.items():
        destination = output / prefix / relative
        destination.parent.mkdir(parents=True, exist_ok=True)
        with destination.open("xb") as stream:
            stream.write(data)
    result = {
        "scope": "unpublished-cargo-package",
        "revision": revision,
        "archive": archive.name,
        "version": version,
        "archive_sha256": sha256(content),
        "archive_bytes": len(content),
        "expanded_file_bytes": expanded,
        "file_sha256": {name: sha256(data) for name, data in sorted(observed.items())},
        "registry_archives": registry,
        "package_lock_sha256": sha256(observed["Cargo.lock"]),
    }
    print(json.dumps(result, sort_keys=True))


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--archive", type=Path, required=True)
    parser.add_argument("--output", type=Path, required=True)
    parser.add_argument("--revision", required=True)
    args = parser.parse_args()
    verify(args.archive, args.output, args.revision)
