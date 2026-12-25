#!/usr/bin/env python3
"""Verify the public SDK workflow triggers cover the resolved consumer graphs."""

import argparse
import json
from pathlib import Path
import re

ROOT = Path(__file__).resolve().parents[2]
WORKFLOW = ".github/workflows/test-utils-public-boundary.yml"
UTILITY = "crates/utils/rustok-test-utils"
REQUIRED_INPUTS = {
    "Cargo.toml",
    "Cargo.lock",
    "rust-toolchain.toml",
    ".cargo/config.toml",
    f"{UTILITY}/Cargo.toml",
    f"{UTILITY}/CRATE_API.md",
    f"{UTILITY}/build.rs",
    f"{UTILITY}/src/**",
    f"{UTILITY}/tests/**",
    "scripts/architecture_dependency_guard.py",
    "scripts/architecture_rules.toml",
    "scripts/tests/test_fba_contract_inventory.py",
    "scripts/verify/verify-test-utils-public-triggers.py",
    "scripts/tests/test_public_sdk_trigger_contract.py",
    WORKFLOW,
}


def trigger_paths(source: str) -> set[str]:
    """Read the canonical literal path list; reject alternate/broad syntax."""
    match = re.search(
        r"^on:\n  push:\n    branches: \[main\]\n    paths:\n"
        r"(.*?)^  workflow_dispatch:\s*$",
        source,
        re.M | re.S,
    )
    if not match:
        raise ValueError("expected main push path filter and manual dispatch")
    paths = set()
    for line in match[1].splitlines():
        if not line.strip() or line.lstrip().startswith("#"):
            continue
        entry = re.fullmatch(r'      - "([A-Za-z0-9_./-]+(?:/\*\*)?)"', line)
        if not entry or entry[1] in paths:
            raise ValueError(f"invalid or duplicate literal trigger path: {line}")
        paths.add(entry[1])
    return paths


def required_paths(graphs: list[dict]) -> set[str]:
    """Derive the union of package directories from real consumer metadata.

    The utility itself uses narrower source/test/contract triggers so writing
    verification evidence into the implementation plan does not retrigger CI.
    Other SDK packages use directory-wide filters to include embedded assets,
    build scripts and manifests. The consumer and registry paths are excluded.
    """
    if not graphs:
        raise ValueError("no consumer dependency graphs")
    required = set(REQUIRED_INPUTS)
    for graph in graphs:
        utilities = [p for p in graph["packages"] if p["name"] == "rustok-test-utils"]
        if len(utilities) != 1:
            raise ValueError("consumer graph must contain exactly one utility")
        utility = Path(utilities[0]["manifest_path"])
        if utility.parts[-4:] != (*Path(UTILITY).parts, "Cargo.toml"):
            raise ValueError(f"unexpected utility manifest: {utility}")
        sdk_root = utility.parents[3]
        for package in graph["packages"]:
            path = Path(package["manifest_path"])
            if not path.is_relative_to(sdk_root):
                continue
            directory = path.parent.relative_to(sdk_root)
            if path.name != "Cargo.toml" or not directory.parts:
                raise ValueError(f"unexpected SDK package manifest: {path}")
            if directory.as_posix() != UTILITY:
                required.add(f"{directory.as_posix()}/**")
    return required


def verify(source: str, graphs: list[dict]) -> set[str]:
    actual = trigger_paths(source)
    required = required_paths(graphs)
    missing = required - actual
    extra = actual - required
    if missing or extra:
        raise ValueError(
            f"missing SDK trigger paths: {sorted(missing)}; "
            f"unjustified trigger paths: {sorted(extra)}"
        )
    return required


def main() -> None:
    parser = argparse.ArgumentParser()
    parser.add_argument("metadata", nargs="+", type=Path)
    args = parser.parse_args()
    graphs = [json.loads(path.read_text()) for path in args.metadata]
    try:
        paths = verify((ROOT / WORKFLOW).read_text(), graphs)
    except ValueError as error:
        raise SystemExit(str(error)) from error
    print(f"Public SDK trigger coverage: {len(paths)} exact paths across {len(graphs)} resolved consumer profiles.")
    for path in sorted(paths):
        print(f"  {path}")


if __name__ == "__main__":
    main()
