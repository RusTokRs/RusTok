#!/usr/bin/env python3
"""Bind the unsigned Content pilot handoff to the exact source and bytes.

This is an Actions-run transfer contract, not a release admission or an
installation receipt. Only the fixture's named regular files are accepted.
"""

import argparse
import hashlib
from pathlib import Path
import re


BINARIES = (
    "rustok-server",
    "rustok-cli",
    "rustok-artifact-node-controller",
    "rustok-artifact-node-agent",
    "postgres_base_distribution_import",
)
PAYLOAD = ("modules.toml", "unsigned-build-evidence.json", *BINARIES)
FILES = ("modules.toml", "unsigned-build-evidence.json", "source-commit.txt", *BINARIES)
CHECKSUMS = "SHA256SUMS"


def require(condition, message):
    if not condition:
        raise SystemExit(message)


def digest(path):
    with path.open("rb") as stream:
        return hashlib.file_digest(stream, "sha256").hexdigest()


def regular_files(directory, expected):
    require(directory.is_dir() and not directory.is_symlink(), "Invalid handoff directory")
    require({item.name for item in directory.iterdir()} == set(expected),
            "Unexpected or missing handoff file")
    for name in expected:
        item = directory / name
        require(not item.is_symlink() and item.is_file() and item.stat().st_size > 0,
                f"Invalid handoff file: {name}")


def checksum_manifest(directory):
    return "".join(f"{digest(directory / name)}  {name}\n" for name in FILES).encode("ascii")


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("operation", choices=("stage", "verify"))
    parser.add_argument("--directory", type=Path, required=True)
    parser.add_argument("--manifest", type=Path, required=True)
    parser.add_argument("--commit", required=True)
    parser.add_argument("--expected-checksums-sha256")
    args = parser.parse_args()
    require(re.fullmatch(r"[0-9a-f]{40}", args.commit), "Invalid source commit")
    directory = args.directory
    source = (args.commit + "\n").encode("ascii")

    if args.operation == "stage":
        require(args.expected_checksums_sha256 is None, "Unexpected expected checksum")
        regular_files(directory, PAYLOAD)
        require(digest(directory / "modules.toml") == digest(args.manifest),
                "Reviewed Content manifest mismatch")
        with (directory / "source-commit.txt").open("xb") as stream:
            stream.write(source)
        with (directory / CHECKSUMS).open("xb") as stream:
            stream.write(checksum_manifest(directory))
        print(digest(directory / CHECKSUMS))
    else:
        require(re.fullmatch(r"[0-9a-f]{64}", args.expected_checksums_sha256 or ""),
                "Invalid expected checksum manifest digest")
        regular_files(directory, (*FILES, CHECKSUMS))
        require(digest(directory / CHECKSUMS) == args.expected_checksums_sha256,
                "Checksum manifest digest mismatch")
        require((directory / "source-commit.txt").read_bytes() == source,
                "Source commit mismatch")
        require(digest(directory / "modules.toml") == digest(args.manifest),
                "Reviewed Content manifest mismatch")
        require((directory / CHECKSUMS).read_bytes() == checksum_manifest(directory),
                "Handoff payload checksum mismatch")
        print("PASS: exact unsigned Content handoff verified")


if __name__ == "__main__":
    main()
