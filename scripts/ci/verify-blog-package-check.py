#!/usr/bin/env python3
"""Observe one independent reviewed Blog check target in disposable CI."""

import argparse
import json
import os
from pathlib import Path
import platform
import subprocess
import sys
import tempfile

from cargo_artifact_evidence import (
    FORBIDDEN, read_artifact_records, require, summarize_artifact_records,
    timed_cargo, workspace_package_ids,
)

TARGETS = {"rustok-blog", "rustok-blog-admin", "rustok-blog-storefront"}
OWNERS = {"blog", "channel", "content", "events", "taxonomy"}
UI_TARGETS = {"rustok-blog-admin", "rustok-blog-storefront"}


def forbidden_for(package):
    return FORBIDDEN | (UI_TARGETS - {package})


def validate_plan(plan, package):
    require(package in TARGETS and plan.get("slug") == "blog", "unreviewed Blog check target")
    scope = plan["scope"]
    require(len(scope["selected_owners"]) == len(OWNERS)
            and {owner["slug"] for owner in scope["selected_owners"]} == OWNERS,
            "unexpected Blog declared owner scope")
    require(len(scope["cargo_targets"]) == len(TARGETS)
            and {target["package"] for target in scope["cargo_targets"]} == TARGETS,
            "unexpected Blog Cargo targets")
    require(scope["starts_host"] is False and scope["starts_services"] is False
            and scope["explicit_wasm_target"] is False,
            "this evidence must not start hosts, services or a WASM build")
    checks = [(index, item["argv"]) for index, item in enumerate(plan["commands"])
              if item["argv"][:2] == ["cargo", "check"]]
    require(len(checks) == len(TARGETS)
            and {tuple(argv) for _, argv in checks} == {
                ("cargo", "check", "-p", target) for target in TARGETS
            }, "expected exactly the three independent planned checks")
    index, command = next((index, argv) for index, argv in checks if argv[-1] == package)
    matching = [graph for graph in plan["cargo_graphs"]
                if graph["command_index"] == index]
    require(len(matching) == 1, "expected exactly one graph for the selected check")
    graph = matching[0]
    require(graph["package"] == package and graph["dependency_edges"] == "normal,build",
            "the observed graph must belong to the selected check, not a test")
    names = {item["package"] for item in graph["packages"]}
    require(package in names and not forbidden_for(package).intersection(names),
            "selected Blog check graph includes a forbidden host or sibling UI package")
    require(graph["unique_package_instances"] > 1
            and graph["feature_variants"] >= graph["unique_package_instances"],
            "invalid graph counts")
    return command, graph


def check_summary(lines, owner_id, package, forbidden_ids):
    records, _, text_lines = read_artifact_records(lines, forbidden_ids)
    require(not any(record["test_profile"] for record in records)
            and not any(line.startswith("test result:") for line in text_lines),
            "a check-only observation unexpectedly compiled or ran tests")
    root = [record for record in records if record["package_id"] == owner_id
            and record["target"] == package.replace("-", "_")]
    require(len(root) == 1 and not root[0]["fresh"],
            "fresh-target check must observe the selected package's nonfresh artifact")
    return {**summarize_artifact_records(records), "root_features": root[0]["features"]}


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--package", required=True, choices=sorted(TARGETS))
    parser.add_argument("--plan", required=True, type=Path)
    parser.add_argument("--output", required=True, type=Path)
    args = parser.parse_args()
    require(os.environ.get("GITHUB_ACTIONS") == "true" and sys.platform == "linux",
            "check evidence requires a disposable Linux CI checkout")
    runner_temp = Path(os.environ["RUNNER_TEMP"]).resolve(strict=True)
    output = args.output.resolve()
    require(output.is_relative_to(runner_temp) and not output.exists(),
            "output must be a new report under RUNNER_TEMP")
    root = Path(__file__).resolve().parents[2]
    plan = json.loads(args.plan.read_text(encoding="utf-8"))
    command, graph = validate_plan(plan, args.package)
    # The existing static plan does not spell --locked; the graph does.
    # Bind execution to that same lock without selecting other features/targets.
    actual = [*command[:2], "--locked", *command[2:]]
    packages = workspace_package_ids(root, TARGETS)
    owner_id = packages[args.package]
    forbidden_ids = {packages[name] for name in forbidden_for(args.package)}
    env = dict(os.environ)
    env.update({
        "CARGO_INCREMENTAL": "0",
        "CARGO_BUILD_JOBS": "2",
        "CARGO_PROFILE_DEV_DEBUG": "0",
        "CARGO_TERM_COLOR": "never",
        "RUSTC_WRAPPER": "",
        "RUSTC_WORKSPACE_WRAPPER": "",
        "LC_ALL": "C",
    })
    env.pop("RUSTFLAGS", None)
    env.pop("CARGO_ENCODED_RUSTFLAGS", None)
    with tempfile.TemporaryDirectory(prefix="rustok-blog-check-", dir=runner_temp) as directory:
        work = Path(directory)
        env["CARGO_TARGET_DIR"] = str(work / "cargo-target")
        raw, timing = timed_cargo(root, work, args.package, actual, env)
        with raw.open(encoding="utf-8") as observed:
            evidence = check_summary(observed, owner_id, args.package, forbidden_ids)
        evidence.update(timing)
        print(json.dumps({key: value for key, value in evidence.items() if key != "artifacts"}))
        report = {
            "revision": subprocess.check_output(["git", "rev-parse", "HEAD"], cwd=root, text=True).strip(),
            "package": args.package,
            "planned_command": command,
            "executed_command": [*actual[:2], "--message-format=json", *actual[2:]],
            "scope": "host-target Cargo check with declared default features; no tests, no explicit WASM target",
            "fresh_target": True,
            "runner": {"platform": platform.platform(), "logical_cpus": os.cpu_count(), "cargo_jobs": 2},
            "rustc": subprocess.check_output(["rustc", "--version", "--verbose"], text=True).strip(),
            "cache_boundary": "fresh Cargo target; registry and source cache may be warm; no compiler wrapper",
            "memory_boundary": "GNU time maximum RSS (KiB), not simultaneous aggregate process-tree memory",
            "artifact_boundary": "Cargo check metadata artifacts, not linked release binaries, WASM or mounted UI proof",
            "graph": graph,
            "check": evidence,
        }
        output.write_text(json.dumps(report, indent=2) + "\n", encoding="utf-8")


if __name__ == "__main__":
    main()
