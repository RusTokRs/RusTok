#!/usr/bin/env python3
"""Stage a locked opt-in Admin release library as a single fingerprinted bundle."""
from __future__ import annotations

import argparse
import hashlib
import os
from pathlib import Path
import re
import subprocess
import tempfile
import tomllib


def file_hash(path: Path) -> str:
    with path.open("rb") as source:
        return hashlib.file_digest(source, "sha256").hexdigest()


def bundle_hash(directory: Path) -> str:
    # The JS, WASM and every generated snippet share one versioned namespace.
    # Frame both the relative names and their content hashes unambiguously.
    digest = hashlib.sha256()
    files = sorted(directory.rglob("*"))
    for path in files:
        if path.is_symlink():
            raise ValueError("Hydration bundle must not contain symlinks")
        if not path.is_file():
            continue
        name = path.relative_to(directory).as_posix().encode("utf-8")
        digest.update(len(name).to_bytes(8, "big"))
        digest.update(name)
        digest.update(bytes.fromhex(file_hash(path)))
    return digest.hexdigest()


def main() -> None:
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--workspace", type=Path, required=True)
    parser.add_argument("--target-dir", type=Path, required=True)
    parser.add_argument("--wasm-bindgen", type=Path, required=True)
    parser.add_argument("--wasm-opt", type=Path, required=True)
    parser.add_argument("--wasm-opt-sha256", required=True)
    args = parser.parse_args()
    root = args.workspace.resolve(strict=True)
    app = root / "apps/admin"
    wasm = args.target_dir.resolve(strict=True) / "wasm32-unknown-unknown/release/rustok_admin.wasm"
    if not wasm.is_file() or wasm.stat().st_size == 0:
        raise ValueError("Compiled Admin release WASM is missing")
    bindgen = args.wasm_bindgen.resolve(strict=True)
    optimizer = args.wasm_opt.resolve(strict=True)
    lock = tomllib.loads((root / "Cargo.lock").read_text())
    versions = {package["version"] for package in lock["package"] if package["name"] == "wasm-bindgen"}
    version = subprocess.check_output([bindgen, "--version"], text=True).strip()
    if len(versions) != 1 or version != "wasm-bindgen " + next(iter(versions)):
        raise ValueError("wasm-bindgen must match Cargo.lock")
    if not re.fullmatch(r"[0-9a-f]{64}", args.wasm_opt_sha256) or file_hash(optimizer) != args.wasm_opt_sha256:
        raise ValueError("wasm-opt does not match the reviewed SHA-256")
    optimizer_version = subprocess.check_output([optimizer, "--version"], text=True).strip()
    dist = app / "dist"
    if dist.is_symlink() or (dist.exists() and not dist.is_dir()):
        raise ValueError("Unexpected Admin dist directory")
    with tempfile.TemporaryDirectory(prefix="admin-hydration-release-", dir=app) as temporary:
        work = Path(temporary)
        stage = work / "dist"
        output = stage / "pkg" / "unversioned"
        output.mkdir(parents=True)
        subprocess.run([bindgen, "--target", "web", "--no-typescript", "--no-demangle",
                        "--remove-name-section", "--out-name", "rustok-admin",
                        "--out-dir", output, wasm], check=True)
        js = output / "rustok-admin.js"
        binary = output / "rustok-admin_bg.wasm"
        if "export function hydrate" not in js.read_text():
            raise ValueError("Admin release library must export hydrate")
        optimized = output / "optimized.wasm"
        subprocess.run([optimizer, "--all-features", "-Oz", "--strip-debug",
                        binary, "-o", optimized], check=True)
        optimized.replace(binary)
        with binary.open("rb") as source:
            if source.read(4) != b"\0asm":
                raise ValueError("Optimized Admin WASM has invalid magic")
        fingerprint = bundle_hash(output)
        output.rename(stage / "pkg" / fingerprint)
        (stage / "pkg" / "hydration-bundle.txt").write_text(fingerprint + "\n")
        env = {**os.environ, "TRUNK_STAGING_DIR": str(stage)}
        subprocess.run(["node", "scripts/tailwind-build.mjs"], cwd=app, env=env, check=True)
        subprocess.run(["node", "scripts/copy-richtext-assets.mjs"], cwd=app, env=env, check=True)
        if not (stage / "output.css").is_file() or (stage / "output.css").stat().st_size == 0:
            raise ValueError("Admin release CSS is missing")
        # Preserve the previous output until the complete new tree validates.
        backup = work / "previous-dist"
        if dist.exists():
            dist.rename(backup)
        try:
            stage.rename(dist)
        except OSError:
            if backup.exists():
                backup.rename(dist)
            raise
    print(f"Prepared opt-in Admin release hydration assets: {fingerprint} ({version}; {optimizer_version})")


if __name__ == "__main__":
    main()
