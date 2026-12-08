#!/usr/bin/env python3
"""Compare the effective native release Cargo graph for each catalog entry.

Each case uses a temporary manifest. Its removal set includes downstream
modules only to make the fixture valid; this does not request or imply a
cascading uninstall. This is a package-graph check, not a deployment test.
"""

import argparse
from collections import Counter
import csv
from functools import lru_cache
import json
from pathlib import Path
import re
import subprocess
import sys
import tempfile
import tomllib

ROOT = Path(__file__).resolve().parents[2]
MANIFEST = ROOT / "modules.toml"


def run(*args):
    return subprocess.check_output(args, cwd=ROOT, text=True)


def selector_binary():
    output = run("cargo", "build", "--locked", "-p", "rustok-manifest",
                 "--bin", "rustok-release-composition", "--message-format=json")
    for line in output.splitlines():
        artifact = json.loads(line)
        if artifact.get("target", {}).get("name") == "rustok-release-composition":
            if executable := artifact.get("executable"):
                return executable
    raise RuntimeError("Cargo did not report the release feature selector executable")


def catalog_contract(manifest):
    dependencies, packages = {}, {}
    enabled = set(manifest["settings"]["default_enabled"])
    for slug, module in manifest["modules"].items():
        package = tomllib.loads((ROOT / module["path"] / "rustok-module.toml").read_text())
        if package["module"]["slug"] != slug:
            raise ValueError(f"{slug} package manifest identifies a different module")
        dependencies[slug] = set(module.get("depends_on", [])) | set(package.get("dependencies", {}))
        # Deployment co-requisites apply to the default-enabled composition;
        # they are constraints here, not normal dependency-ordering edges.
        if slug in enabled:
            dependencies[slug].update(package.get("co_requisites", {}))
        provides = package.get("provides", {})
        packages[slug] = [("server", module["crate"])]
        for scope in ("admin", "storefront"):
            for kind in ("ui", "support"):
                if crate := provides.get(f"{scope}_{kind}", {}).get("leptos_crate"):
                    packages[slug].append((scope, crate))
    unknown = {dep for deps in dependencies.values() for dep in deps} - manifest["modules"].keys()
    if unknown:
        raise ValueError(f"baseline dependencies not present in the catalog: {sorted(unknown)}")
    return dependencies, packages


def removal_closure(slug, dependencies):
    removed = {slug}
    while affected := {owner for owner, deps in dependencies.items()
                       if owner not in removed and deps & removed}:
        removed.update(affected)
    return removed


def removal_snapshot(baseline, manifest, removed):
    # The canonical root stores one inline table per slug. Verify the parsed
    # fixture is exactly the intended change, including unrelated build fields.
    header, modules, trailing = re.split(r"^\[modules\]\s*\n|(?=^\[settings\])",
                                         baseline, flags=re.MULTILINE)
    entries = [
        line for line in modules.splitlines(keepends=True)
        if line.partition("=")[0].strip() not in removed
    ]
    enabled = [slug for slug in manifest["settings"]["default_enabled"] if slug not in removed]
    trailing, count = re.subn(r"^default_enabled\s*=.*$",
                              f"default_enabled = {json.dumps(enabled)}", trailing,
                              flags=re.MULTILINE)
    snapshot = header + "[modules]\n" + "".join(entries) + trailing
    expected = manifest | {
        "modules": {slug: spec for slug, spec in manifest["modules"].items() if slug not in removed},
        "settings": manifest["settings"] | {"default_enabled": enabled},
    }
    if count != 1 or tomllib.loads(snapshot) != expected:
        raise ValueError("the temporary removal fixture changed unexpected settings")
    return snapshot


@lru_cache(maxsize=None)
def cargo_graph(package, features, target=None):
    command = ["cargo", "tree", "--locked", "-p", package, "--no-default-features",
               "--features", features, "--edges", "normal,build", "--prefix", "none"]
    if target:
        command.extend(["--target", target])
    return frozenset(re.findall(r"^([\w-]+) v\d", run(*command), re.MULTILINE))


def selection_graph(selector, path):
    server = run(selector, "server", str(path), "apps/server/Cargo.toml").strip()
    browser = run(selector, "admin", str(path)).strip()
    embedded = cargo_graph("rustok-server", f"{server},pages-inline-edit-assets")
    return {
        "server": embedded,
        "admin": embedded | cargo_graph("rustok-admin", f"{browser},pages-inline-edit-launch",
                                       "wasm32-unknown-unknown"),
        "storefront": embedded,
    }


def matrix():
    baseline = MANIFEST.read_text()
    manifest = tomllib.loads(baseline)
    dependencies, packages = catalog_contract(manifest)
    required = {slug for slug, spec in manifest["modules"].items() if spec.get("required", False)}
    selector = selector_binary()
    full = selection_graph(selector, MANIFEST)
    with tempfile.TemporaryDirectory(prefix="rustok-removal-matrix-") as directory:
        for slug in sorted(manifest["modules"]):
            removed = removal_closure(slug, dependencies)
            row = {
                "module": slug,
                "result": "protected",
                "fixture_removes": ",".join(sorted(removed)),
                "retained_packages": "",
                "missing_in_baseline": "",
                "protected_members": ",".join(sorted(removed & required)),
            }
            if removed & required:
                yield row
                continue
            path = Path(directory) / "modules.toml"
            path.write_text(removal_snapshot(baseline, manifest, removed))
            after = selection_graph(selector, path)
            expected = packages[slug]
            selected = [(scope, package) for scope, package in expected if package in full[scope]]
            retained = [(scope, package) for scope, package in selected if package in after[scope]]
            missing = [(scope, package) for scope, package in expected if package not in full[scope]]
            if not selected:
                row["result"] = "not-linked-in-baseline"
            elif not retained and not missing:
                row["result"] = "fully-sliced"
            elif len(retained) == len(selected):
                row["result"] = "unchanged"
            else:
                row["result"] = "partially-sliced"
            row["retained_packages"] = ",".join(f"{scope}:{package}" for scope, package in retained)
            row["missing_in_baseline"] = ",".join(f"{scope}:{package}" for scope, package in missing)
            yield row


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--strict", action="store_true", help="fail if any removable module is not fully sliced")
    args = parser.parse_args()
    rows = list(matrix())
    table = csv.DictWriter(sys.stdout, fieldnames=list(rows[0]), delimiter="\t")
    table.writeheader()
    table.writerows(rows)
    counts = Counter(row["result"] for row in rows)
    print(f"{len(rows)} catalog entries: {dict(sorted(counts.items()))}", file=sys.stderr)
    return int(args.strict and any(row["result"] not in {"protected", "fully-sliced"} for row in rows))


if __name__ == "__main__":
    sys.exit(main())
