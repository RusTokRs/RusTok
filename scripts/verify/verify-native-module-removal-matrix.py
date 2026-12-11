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


def parse_cargo_graph(output):
    packages = {}
    for line in output.splitlines():
        package, separator, features = line.partition("\t")
        match = re.match(r"^([\w-]+) v\d", package)
        if not match:
            continue
        if not separator:
            raise ValueError(f"missing Cargo feature column: {package}")
        # Deduplicated entries carry Cargo's trailing (*) marker. A crate may
        # appear under multiple resolver contexts; union them conservatively.
        features = features.removesuffix("(*)").strip()
        packages.setdefault(match[1], set()).update(filter(None, features.split(",")))
    if not packages:
        raise ValueError("Cargo returned an empty package graph")
    return {package: frozenset(features) for package, features in packages.items()}


def merge_graphs(left, right):
    return {
        package: left.get(package, frozenset()) | right.get(package, frozenset())
        for package in left.keys() | right.keys()
    }


@lru_cache(maxsize=None)
def cargo_graph(package, features, target=None):
    command = ["cargo", "tree", "--locked", "-p", package, "--no-default-features",
               "--features", features, "--edges", "normal,build", "--prefix", "none",
               "--format", "{p}\t{f}"]
    if target:
        command.extend(["--target", target])
    return parse_cargo_graph(run(*command))


class SelectionRejected(Exception):
    """The reviewed removal snapshot does not have an exact native feature plan."""


def server_features(selector, path):
    result = subprocess.run(
        [selector, "server", str(path), "apps/server/Cargo.toml"],
        cwd=ROOT, text=True, capture_output=True, check=False,
    )
    if result.returncode:
        # Report only the selector's explicit composition mismatch as a
        # catalog result; Cargo failures and other exceptions stay actionable.
        error = result.stderr.strip()
        prefix = 'Error: "Native release features include modules absent from composition: '
        if error.startswith(prefix) and error.endswith('"'):
            raise SelectionRejected(error[len(prefix):-1])
        if error:
            print(error, file=sys.stderr)
        result.check_returncode()
    return result.stdout.strip()


def selection_graph(selector, path):
    server = server_features(selector, path)
    browser = run(selector, "admin", str(path)).strip()
    embedded = cargo_graph("rustok-server", f"{server},pages-inline-edit-assets")
    return {
        "server": embedded,
        "admin": merge_graphs(
            embedded, cargo_graph("rustok-admin", f"{browser},pages-inline-edit-launch",
                                  "wasm32-unknown-unknown")
        ),
        "storefront": embedded,
    }


# The owner-local migration split intentionally keeps the historical Cargo
# crate. Do not infer absence for any other active server feature, for a
# featureless crate, or for an admin/storefront package.
def package_selection(graphs, scope, package):
    features = graphs[scope].get(package)
    if features is None:
        return "absent"
    if scope == "server" and features == {"migrations"}:
        return "schema-only"
    return "linked"


def compare_packages(full, after, expected):
    expected = sorted(set(expected))
    selected = [entry for entry in expected if package_selection(full, *entry) == "linked"]
    retained = [entry for entry in selected if package_selection(after, *entry) == "linked"]
    missing = [entry for entry in expected if entry not in selected]
    schema_only = [entry for entry in expected if package_selection(after, *entry) == "schema-only"]

    # Looking only at packages present in the baseline would miss a runtime
    # package unexpectedly activated by the removal profile itself.
    newly_linked = [entry for entry in missing if package_selection(after, *entry) == "linked"]
    if newly_linked:
        result = "unexpectedly-linked"
    elif not selected:
        result = "not-linked-in-baseline"
    elif not retained and not missing:
        result = "fully-sliced"
    elif len(retained) == len(selected):
        result = "unchanged"
    else:
        result = "partially-sliced"

    def names(entries):
        return ",".join(f"{scope}:{package}" for scope, package in entries)

    return {
        "result": result,
        "retained_packages": names(retained),
        "missing_in_baseline": names(missing),
        "schema_only_packages": names(schema_only),
        "unexpectedly_linked_packages": names(newly_linked),
    }


def matrix(selected_modules=()):
    baseline = MANIFEST.read_text()
    manifest = tomllib.loads(baseline)
    dependencies, packages = catalog_contract(manifest)
    required = {slug for slug, spec in manifest["modules"].items() if spec.get("required", False)}
    selector = selector_binary()
    full = selection_graph(selector, MANIFEST)
    with tempfile.TemporaryDirectory(prefix="rustok-removal-matrix-") as directory:
        for slug in sorted(set(selected_modules) or manifest["modules"].keys()):
            removed = removal_closure(slug, dependencies)
            row = {
                "module": slug,
                "result": "protected",
                "fixture_removes": ",".join(sorted(removed)),
                "retained_packages": "",
                "missing_in_baseline": "",
                "protected_members": ",".join(sorted(removed & required)),
                "schema_only_packages": "",
                "unexpectedly_linked_packages": "",
                "selection_blocker": "",
            }
            if not removed & required:
                path = Path(directory) / "modules.toml"
                path.write_text(removal_snapshot(baseline, manifest, removed))
                try:
                    after = selection_graph(selector, path)
                except SelectionRejected as error:
                    row.update(result="selection-rejected", selection_blocker=str(error))
                else:
                    expected = [entry for member in removed for entry in packages[member]]
                    row.update(compare_packages(full, after, expected))
            yield row


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--strict", action="store_true", help="fail if any removable module has retained runtime or UI packages or lacks evidence")
    parser.add_argument("--module", action="append", choices=sorted(tomllib.loads(MANIFEST.read_text())["modules"]),
                        help="check one module and its dependent fixture closure; repeat to select more")
    args = parser.parse_args()
    rows = list(matrix(args.module or ()))
    table = csv.DictWriter(sys.stdout, fieldnames=list(rows[0]), delimiter="\t")
    table.writeheader()
    table.writerows(rows)
    counts = Counter(row["result"] for row in rows)
    print(f"{len(rows)} catalog entries: {dict(sorted(counts.items()))}", file=sys.stderr)
    return int(args.strict and any(row["result"] not in {"protected", "fully-sliced"} for row in rows))


if __name__ == "__main__":
    sys.exit(main())
