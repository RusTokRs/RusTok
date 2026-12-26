#!/usr/bin/env python3
"""Verify and unpack an exact local or independently published SDK archive."""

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
REGISTRY = "registry+https://github.com/rust-lang/crates.io-index"
MAX_ARCHIVE = 1024 * 1024
MAX_EXPANDED = 8 * 1024 * 1024
MAX_FILES = 128


def require(condition, message):
    if not condition:
        raise ValueError(message)


def sha256(data):
    return hashlib.sha256(data).hexdigest()


def source_files(source_root):
    sdk = source_root / SDK_RELATIVE
    files = {
        "Cargo.toml.orig": sdk / "Cargo.toml",
        "LICENSE": source_root / "LICENSE",
        "README.md": sdk / "README.md",
        "CRATE_API.md": sdk / "CRATE_API.md",
    }
    for directory in ("src", "wit", "docs", "tests"):
        for path in (sdk / directory).rglob("*"):
            if path.is_file():
                files[path.relative_to(sdk).as_posix()] = path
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


def verify_registry_index(index_bytes, version, expected_sha256):
    """Require one current, non-yanked crates.io row for the qualified bytes."""
    require(re.fullmatch(r"[0-9a-f]{64}", expected_sha256), "expected qualified archive SHA-256")
    require(0 < len(index_bytes) <= MAX_ARCHIVE, "registry index exceeds evidence budget")
    records = [json.loads(line) for line in index_bytes.splitlines() if line.strip()]
    selected = [row for row in records if row.get("vers") == version]
    require(len(selected) == 1, "exact SDK release missing or ambiguous in registry index")
    row = selected[0]
    require(
        row.get("name") == "rustok-module-sdk"
        and row.get("yanked") is False
        and row.get("cksum") == expected_sha256,
        "registry SDK identity, yanked status or checksum differs from qualified package",
    )


def verify(archive, output, revision, source_root=ROOT, registry_index=None, expected_sha256=None):
    sdk = source_root / SDK_RELATIVE
    source_manifest = tomllib.loads((sdk / "Cargo.toml").read_text())
    version = source_manifest["package"]["version"]
    prefix = f"rustok-module-sdk-{version}"
    require(archive.name == f"{prefix}.crate", "unexpected archive identity")
    require(re.fullmatch(r"[0-9a-f]{40}", revision), "expected an exact git revision")
    require(archive.is_file() and not archive.is_symlink(), "archive must be a regular file")
    require(0 < archive.stat().st_size <= MAX_ARCHIVE, "archive exceeds compressed size budget")
    with archive.open("rb") as stream:
        content = stream.read(MAX_ARCHIVE + 1)
    require(0 < len(content) <= MAX_ARCHIVE, "archive exceeds compressed size budget")
    require((registry_index is None) == (expected_sha256 is None), "registry evidence requires both index and approved digest")
    if registry_index is not None:
        with registry_index.open("rb") as stream:
            index_bytes = stream.read(MAX_ARCHIVE + 1)
        verify_registry_index(index_bytes, version, expected_sha256)
        require(sha256(content) == expected_sha256, "downloaded SDK differs from qualified archive")
    sources = source_files(source_root)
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
    workspace = tomllib.loads((source_root / "Cargo.toml").read_text())["workspace"]["package"]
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
                    "version": tomllib.loads((source_root / "Cargo.toml").read_text())["workspace"]["dependencies"]["talc"]["version"],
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
        "scope": "published-cargo-package" if registry_index is not None else "unpublished-cargo-package",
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
    parser.add_argument("--source-root", type=Path, default=ROOT)
    parser.add_argument("--registry-index", type=Path)
    parser.add_argument("--expected-sha256")
    args = parser.parse_args()
    verify(args.archive, args.output, args.revision, args.source_root.resolve(),
           args.registry_index, args.expected_sha256)
