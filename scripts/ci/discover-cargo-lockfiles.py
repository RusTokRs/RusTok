#!/usr/bin/env python3
"""List tracked Cargo lockfile roots for the independent dependency audit."""
from __future__ import annotations

import argparse
import json
import pathlib
import subprocess


def discover(root: pathlib.Path) -> list[str]:
    root = root.resolve()
    tracked = subprocess.check_output(
        ["git", "-C", str(root), "ls-files", "-z", "--", "*Cargo.lock", "*Cargo.toml"]
    )
    paths = {
        pathlib.PurePosixPath(entry.decode("utf-8"))
        for entry in tracked.split(b"\0")
        if entry
    }
    lockfiles = sorted(path for path in paths if path.name == "Cargo.lock")
    if not lockfiles:
        raise ValueError("No tracked Cargo.lock files found")

    for lockfile in lockfiles:
        manifest = lockfile.with_name("Cargo.toml")
        if manifest not in paths:
            raise ValueError(f"Missing tracked Cargo.toml for {lockfile}")
        for relative in (lockfile, manifest):
            file = root / relative
            if file.resolve() != file or not file.is_file():
                raise ValueError(f"Expected regular non-symlink file: {relative}")

        # The canonical exception verifier currently governs only the root
        # .cargo/audit.toml. Do not silently admit another suppression scope.
        if lockfile.parent != pathlib.PurePosixPath("."):
            config = root / lockfile.parent / ".cargo" / "audit.toml"
            if config.exists() or config.is_symlink():
                raise ValueError(
                    f"Standalone audit configuration is not governed by the exception register: "
                    f"{config.relative_to(root)}"
                )

    return sorted({str(lockfile.parent) for lockfile in lockfiles})


def main() -> None:
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--root", type=pathlib.Path, default=pathlib.Path.cwd())
    args = parser.parse_args()
    try:
        print(json.dumps(discover(args.root)))
    except (OSError, ValueError, subprocess.CalledProcessError) as error:
        raise SystemExit(str(error)) from error


if __name__ == "__main__":
    main()
