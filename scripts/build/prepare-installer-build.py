#!/usr/bin/env python3
"""Prepare an exact, unsigned native server/CLI pair for the existing admission flow.

This operator-side program never opens an installer database, signs, publishes,
or deploys artifacts. The setup wizard only exports its reviewed manifest.
"""

import argparse
import hashlib
import json
import os
from pathlib import Path
import re
import shutil
import subprocess
import tempfile
import tomllib
import uuid


ROOT = Path(__file__).resolve().parents[2]


def digest(path):
    with path.open("rb") as stream:
        return hashlib.file_digest(stream, "sha256").hexdigest()


def require(condition, message):
    if not condition:
        raise SystemExit(message)


def run(*args, env=None, capture=False):
    return subprocess.run(
        args, cwd=ROOT, env=env, check=True, text=True,
        stdout=subprocess.PIPE if capture else None,
    ).stdout


# Compare executable Cargo membership against the shipped owner catalog,
# not a hand-maintained feature list. Neutral ports and shared orchestration
# crates are not module owners; commerce-foundation is checkout-specific.
CONTENT_OWNER_MANIFESTS = (
    "modules.toml", "modules.content.toml", "modules.digital-case.toml",
    "modules.marketplace.toml",
)


def content_owner_boundary():
    catalogs = {
        file: tomllib.loads((ROOT / file).read_text())["modules"]
        for file in CONTENT_OWNER_MANIFESTS
    }
    content = catalogs["modules.content.toml"]
    selected = {spec["crate"] for spec in content.values()}
    known = {
        spec["crate"] for modules in catalogs.values() for spec in modules.values()
    }
    return set(content), selected, (known - selected) | {"rustok-commerce-foundation"}


def verify_content_boundary(plan, env):
    require(plan["installer_cli_features"] == ["content"],
            "Content boundary requires the exact Content profile")
    slugs, selected, forbidden = content_owner_boundary()
    require(len(plan["modules"]) == len(slugs) and set(plan["modules"]) == slugs,
            "Content boundary requires the reviewed Content owners")
    for package, features in [
        ("rustok-server", plan["server_features"]),
        ("rustok-cli", plan["installer_cli_features"]),
    ]:
        args = [
            "cargo", "tree", "--locked", "-p", package, "--no-default-features",
            "--features", ",".join(features), "--target", plan["target"],
            "--edges", "normal,build", "--prefix", "none",
        ]
        graph = run(*args, env=env, capture=True)
        packages = {line.split()[0] for line in graph.splitlines() if line.strip()}
        missing = sorted((selected | {package}) - packages)
        require(not missing, f"{package}: Content dependency graph lacks expected owners: {', '.join(missing)}")
        unexpected = sorted(packages & forbidden)
        require(not unexpected, f"{package}: unexpected Content owners: {', '.join(unexpected)}")
        print(f"{package}: Content normal/build dependency boundary passed")


def build_binary(package, features, plan, target_dir, env):
    args = [
        "cargo", "build", "--locked", "-p", package, "--bin", package,
        "--no-default-features", "--release", "--target", plan["target"],
        "--target-dir", str(target_dir),
    ]
    if features:
        args.extend(["--features", ",".join(features)])
    run(*args, env=env)
    suffix = ".exe" if "windows" in plan["target"] else ""
    binary = target_dir / plan["target"] / "release" / (package + suffix)
    require(binary.is_file(), f"Cargo did not produce {package}")
    return binary


def stage_binary(package, features, plan, target, env, work, discard_intermediates):
    if discard_intermediates:
        # Only remove a private target created by this invocation. Even a
        # shared parent cache supplied by the operator is never recursively deleted.
        target.mkdir(parents=True, exist_ok=True)
        with tempfile.TemporaryDirectory(prefix=f"{package}-", dir=target) as temporary:
            binary = build_binary(package, features, plan, Path(temporary), env)
            staged = work / binary.name
            shutil.copy2(binary, staged)
            return staged
    binary = build_binary(package, features, plan, target, env)
    staged = work / binary.name
    shutil.copy2(binary, staged)
    return staged


def verify_pair(server, cli, plan, manifest, env):
    nonce = str(uuid.uuid4())
    server_probe = json.loads(run(str(server), "native-startup-probe", nonce, env=env, capture=True))
    cli_probe = json.loads(run(str(cli), "native-composition-probe", env=env, capture=True))
    require(server_probe["nonce"] == nonce, "Server probe returned another challenge")
    require(
        re.fullmatch(r"[0-9a-f]{64}", cli_probe["hash"]) is not None
        and cli_probe["hash"] == server_probe["composition_hash"]
        and cli_probe["revision"] == server_probe["composition_revision"],
        "CLI and server compiled different distributions",
    )
    modules = {module["slug"]: module for module in cli_probe["modules"]}
    require(sorted(modules) == sorted(plan["modules"]), "Compiled owner membership differs from reviewed input")
    for slug, spec in manifest["modules"].items():
        if spec.get("version") is not None:
            require(modules[slug]["version"] == spec["version"], f"Compiled version mismatch: {slug}")
        require(
            (modules[slug]["kind"] == "core") == spec.get("required", False),
            f"Compiled owner classification mismatch: {slug}",
        )
    return cli_probe


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--manifest", type=Path, required=True)
    parser.add_argument("--manifest-sha256", required=True, help="Exact SHA-256 of the reviewed TOML bytes")
    parser.add_argument("--output-dir", type=Path, required=True, help="New directory; never overwrites an existing result")
    parser.add_argument("--target-dir", type=Path, default=ROOT / "target" / "installer-preparation")
    parser.add_argument("--plan-only", action="store_true", help="Resolve exact server and CLI features without linking")
    parser.add_argument("--verify-content-boundary", action="store_true",
                        help="Check exact Content server/CLI dependency graphs without linking")
    parser.add_argument("--discard-intermediates", action="store_true",
                        help="Build in disposable separate target directories; retain only staged binaries and evidence")
    args = parser.parse_args()
    source = args.manifest.resolve(strict=True)
    output = args.output_dir.resolve()
    require(not output.exists(), "Output directory already exists")
    require(re.fullmatch(r"[0-9a-f]{64}", args.manifest_sha256) is not None, "Manifest SHA-256 must be lowercase hex")

    with tempfile.TemporaryDirectory(prefix="rustok-installer-input-") as work:
        staged = Path(work) / "modules.toml"
        shutil.copyfile(source, staged)
        require(digest(staged) == args.manifest_sha256, "Reviewed manifest SHA-256 mismatch")
        env = dict(os.environ, RUSTOK_MODULES_MANIFEST=str(staged))
        plan = json.loads(run(
            "cargo", "run", "--locked", "--quiet", "-p", "rustok-manifest",
            "--bin", "rustok-release-composition", "--", "installer",
            str(staged), str(ROOT / "apps/server/Cargo.toml"), env=env, capture=True,
        ))
        plan["manifest_sha256"] = args.manifest_sha256
        if args.verify_content_boundary:
            verify_content_boundary(plan, env)
        if args.plan_only:
            output.mkdir(parents=True, exist_ok=False)
            shutil.copyfile(staged, output / "modules.toml")
            (output / "preparation-plan.json").write_text(json.dumps(plan, indent=2) + "\n")
            print(output / "preparation-plan.json")
            return

        # The simple monolithic native pair intentionally does not build
        # embedded browser bundles or cross-compiled, unprobeable binaries.
        require(plan["profile"] == "release", "Prepare installation from a release-profile manifest")
        require(not plan["embed_admin"] and not plan["embed_storefront"], "Use the existing embedded frontend release builders for this topology")
        host = next(line.removeprefix("host: ") for line in run("rustc", "-vV", capture=True).splitlines() if line.startswith("host: "))
        require(plan["target"] == host, "Native preparation must run on the reviewed compilation target")
        target = args.target_dir.resolve()
        # Separate invocations and target directories prevent Cargo feature
        # unification from concealing an installer/server graph mismatch.
        server = stage_binary("rustok-server", plan["server_features"], plan,
                              target / "server", env, Path(work), args.discard_intermediates)
        cli = stage_binary("rustok-cli", plan["installer_cli_features"], plan,
                           target / "cli", env, Path(work), args.discard_intermediates)
        require(digest(staged) == args.manifest_sha256, "Staged input changed during build")
        with staged.open("rb") as stream:
            manifest = tomllib.load(stream)
        composition = verify_pair(server, cli, plan, manifest, env)
        output.mkdir(parents=True, exist_ok=False)
        shutil.copyfile(staged, output / "modules.toml")
        artifacts = {}
        for binary in (server, cli):
            copy = output / binary.name
            shutil.copy2(binary, copy)
            artifact_hash = digest(copy)
            require(artifact_hash == digest(binary), f"Artifact changed during staging: {binary.name}")
            artifacts[binary.name] = {"sha256": artifact_hash}
        # Written last: a partial artifact directory is never a completed
        # preparation. This evidence is NOT a signed release or install receipt.
        result = {
            "schema_version": 1,
            "status": "unsigned_prepared",
            "plan": plan,
            "composition": composition,
            "artifacts": artifacts,
        }
        evidence = output / "unsigned-build-evidence.json"
        evidence.write_text(json.dumps(result, indent=2) + "\n")
        print(evidence)


if __name__ == "__main__":
    main()
