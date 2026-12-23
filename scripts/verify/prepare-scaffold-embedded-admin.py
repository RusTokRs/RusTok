#!/usr/bin/env python3
"""Stage unoptimized browser-fixture assets from a compiled, generated Admin.

This is not the release asset pipeline (Trunk, fingerprinting and wasm-opt).
It uses the canonical Admin document and CSS hook, staging the Trunk icon
and using the exact-lockfile wasm-bindgen browser loader. The output
must live in a disposable generated workspace for the embedded host test.
"""
from __future__ import annotations

import argparse
import os
from pathlib import Path
import shutil
import subprocess
import tempfile
import tomllib

ROOT = Path(__file__).resolve().parents[2]


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--workspace", type=Path, required=True)
    parser.add_argument("--wasm", type=Path, required=True)
    parser.add_argument("--wasm-bindgen", type=Path, required=True)
    parser.add_argument("--hydrate", action="store_true", help="Stage the explicitly exported hydration library under pkg/")
    args = parser.parse_args()
    workspace = args.workspace.resolve(strict=True)
    if workspace == ROOT or not (workspace / "crates/modules/rustok-scaffold-matrix-localized/rustok-module.toml").is_file():
        raise ValueError("Use the disposable scaffold acceptance workspace")
    app = workspace / "apps/admin"
    lock = tomllib.loads((workspace / "Cargo.lock").read_text())
    versions = {p["version"] for p in lock["package"] if p["name"] == "wasm-bindgen"}
    bindgen = args.wasm_bindgen.resolve(strict=True)
    actual = subprocess.check_output([bindgen, "--version"], text=True).strip()
    if len(versions) != 1 or actual != "wasm-bindgen " + next(iter(versions)):
        raise ValueError("wasm-bindgen CLI must match the generated workspace lockfile")
    document = (app / "index.html").read_text()
    marker = '<link data-trunk rel="rust" data-target-name="rustok-admin" data-no-demangle />'
    style = 'href="output.css"'
    icon = workspace / "assets/rustok-logo-32x32.png"
    icon_tag = f'<link data-trunk rel="icon" href="../../assets/{icon.name}" />'
    if any(document.count(tag) != 1 for tag in (marker, style, icon_tag)):
        raise ValueError("Canonical Admin document changed; review its fixture loader")
    document = document.replace(style, 'href="/admin/output.css"').replace(
        marker, '<script type="module">import init from "/admin/rustok-admin.js"; await init();</script>'
    )
    with tempfile.TemporaryDirectory(prefix="scaffold-browser-assets-", dir=app) as directory:
        stage = Path(directory)
        bindgen_output = stage / "pkg" if args.hydrate else stage
        bindgen_output.mkdir(exist_ok=True)
        subprocess.run([bindgen, "--target", "web", "--no-typescript", "--no-demangle", "--remove-name-section",
                        "--out-name", "rustok-admin", "--out-dir", bindgen_output,
                        args.wasm.resolve(strict=True)], check=True)
        subprocess.run(["node", "scripts/tailwind-build.mjs"], cwd=app,
                       env={**os.environ, "TRUNK_STAGING_DIR": str(stage)}, check=True)
        if args.hydrate:
            if "export function hydrate" not in (bindgen_output / "rustok-admin.js").read_text():
                raise ValueError("Hydration bundle must export hydrate")
        else:
            shutil.copyfile(icon, stage / icon.name)
            document = document.replace(icon_tag, f'<link rel="icon" href="/admin/{icon.name}" />')
            (stage / "index.html").write_text(document)
        # All files in dist are build artifacts in the disposable workspace.
        dist = app / "dist"
        if dist.is_symlink() or (dist.exists() and not dist.is_dir()):
            raise ValueError("Unexpected Admin fixture output directory")
        if dist.exists():
            shutil.rmtree(dist)
        shutil.copytree(stage, dist)
    print("Prepared embedded Admin hydration assets" if args.hydrate else
          "Prepared embedded Admin browser fixture assets (not a release bundle)")


if __name__ == "__main__":
    main()
