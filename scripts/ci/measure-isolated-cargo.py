#!/usr/bin/env python3
"""Measure one reviewed Accounting unit case on a disposable Linux CI checkout."""

import argparse
import hashlib
import json
import os
import platform
from pathlib import Path
import subprocess
import sys
import tempfile
import time

from cargo_artifact_evidence import (
    FORBIDDEN, read_artifact_records, require, summarize_artifact_records,
    timed_cargo, workspace_package_ids,
)

CASE = "domain::posting::tests::test_balanced_transaction"
PACKAGE = "rustok-accounting"
SOURCE = Path("crates/modules/rustok-accounting/src/domain/posting.rs")
EXPECTED = ["cargo", "test", "--locked", "-p", PACKAGE, "--lib", CASE, "--", "--exact"]
JOBS = 2


def validate_plan(plan):
    """The live planner is authoritative; refuse drift instead of measuring another command."""
    require(plan.get("unit_case") == CASE, "expected the reviewed Accounting unit case")
    commands = plan["commands"]
    require(len(commands) == 1 and commands[0]["argv"] == EXPECTED,
            "expected exactly the reviewed Cargo test argv")
    scope = plan["scope"]
    require([owner["slug"] for owner in scope["selected_owners"]] == ["accounting"],
            "unexpected owner scope")
    require([target["package"] for target in scope["cargo_targets"]] == [PACKAGE],
            "unexpected Cargo target scope")
    require(scope["starts_host"] is False and scope["starts_services"] is False,
            "the measured case must not start a host or services")
    graphs = plan["cargo_graphs"]
    require(len(graphs) == 1, "expected one observed Cargo graph")
    graph = graphs[0]
    require(graph["command_index"] == 0 and graph["package"] == PACKAGE
            and graph["dependency_edges"] == "normal,build,dev",
            "Cargo graph must resolve the exact test context")
    names = {item["package"] for item in graph["packages"]}
    require(PACKAGE in names and not FORBIDDEN.intersection(names),
            "Cargo graph selected a forbidden platform composition")
    require(graph["unique_package_instances"] > 1
            and graph["feature_variants"] >= graph["unique_package_instances"],
            "invalid graph counts")
    return graph


def artifact_summary(lines, owner_id, forbidden_ids):
    """Count observed compiler-artifact records and prove exactly one libtest case."""
    records, executables, text_lines = read_artifact_records(lines, forbidden_ids)
    test_artifacts = [record for record in executables
                      if record["package_id"] == owner_id
                      and record["target"] == "rustok_accounting"
                      and record["test_profile"]]
    require(len(test_artifacts) == 1, "expected exactly one Accounting library test executable")
    require(text_lines.count("running 1 test") == 1
            and text_lines.count(f"test {CASE} ... ok") == 1,
            "expected exactly one successful named libtest case")
    outcomes = [line for line in text_lines if line.startswith("test result:")]
    require(len(outcomes) == 1
            and outcomes[0].startswith("test result: ok. 1 passed; 0 failed; 0 ignored;"),
            "libtest result was not exactly one unskipped passing case")
    return {
        **summarize_artifact_records(records),
        "owner_test_artifact_fresh": test_artifacts[0]["fresh"],
        "test_result": outcomes[0],
    }


def phase(root, target, label, command, metadata, env):
    raw, timing = timed_cargo(root, target, label, command, env)
    with raw.open(encoding="utf-8") as output:
        evidence = artifact_summary(output, metadata["owner_id"], metadata["forbidden_ids"])
    evidence.update({"phase": label, **timing})
    print(json.dumps({key: value for key, value in evidence.items() if key != "artifacts"}))
    return evidence


def git(root, *args):
    return subprocess.check_output(["git", *args], cwd=root, text=True).strip()


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--plan", type=Path, required=True)
    parser.add_argument("--output", type=Path, required=True)
    args = parser.parse_args()
    require(os.environ.get("GITHUB_ACTIONS") == "true" and sys.platform == "linux",
            "measurement requires a disposable Linux CI checkout")
    runner_temp = Path(os.environ["RUNNER_TEMP"]).resolve(strict=True)
    output = args.output.resolve()
    require(output.is_relative_to(runner_temp) and not output.exists(),
            "output must be a new report under RUNNER_TEMP")
    root = Path(__file__).resolve().parents[2]
    source = root / SOURCE
    require(source.is_file() and not source.is_symlink(), "reviewed source file missing")
    require(git(root, "status", "--porcelain", "--", str(SOURCE)) == "",
            "reviewed source must start clean")
    plan = json.loads(args.plan.read_text(encoding="utf-8"))
    graph = validate_plan(plan)
    packages = workspace_package_ids(root, [PACKAGE])
    identities = {"owner_id": packages[PACKAGE],
                  "forbidden_ids": {packages[name] for name in FORBIDDEN}}
    commit = git(root, "rev-parse", "HEAD")
    original = source.read_bytes()
    modified = original + b"\n// Disposable isolated build-cost invalidation probe.\n"
    env = dict(os.environ)
    env.update({
        "CARGO_INCREMENTAL": "1",
        "CARGO_BUILD_JOBS": str(JOBS),
        "CARGO_PROFILE_DEV_DEBUG": "0",
        "CARGO_PROFILE_TEST_DEBUG": "0",
        "CARGO_TERM_COLOR": "never",
        "RUSTC_WRAPPER": "",
        "RUSTC_WORKSPACE_WRAPPER": "",
        "LC_ALL": "C",
    })
    # Avoid injecting flags from an ambient runtime environment into the reviewed command.
    env.pop("RUSTFLAGS", None)
    env.pop("CARGO_ENCODED_RUSTFLAGS", None)
    with tempfile.TemporaryDirectory(prefix="rustok-accounting-cost-", dir=runner_temp) as directory:
        work = Path(directory)
        target = work / "cargo-target"
        require(not target.exists(), "measurement target directory is not fresh")
        env["CARGO_TARGET_DIR"] = str(target)
        cold = phase(root, work, "cold_target", EXPECTED, identities, env)
        require(not cold["owner_test_artifact_fresh"], "cold target unexpectedly reused the owner test")
        warm = phase(root, work, "unchanged_repeat", EXPECTED, identities, env)
        require(source.read_bytes() == original, "source changed during the unchanged repeat")
        try:
            # Change file contents, not only mtime; this is an incremental-enabled
            # owner rebuild, not a claim that rustc reused any particular CGU.
            time.sleep(1.1)
            source.write_bytes(modified)
            incremental = phase(root, work, "incremental_owner_comment", EXPECTED, identities, env)
            require(not incremental["owner_test_artifact_fresh"],
                    "owner edit did not invalidate the test artifact")
        finally:
            source.write_bytes(original)
        require(source.read_bytes() == original
                and git(root, "status", "--porcelain", "--", str(SOURCE)) == "",
                "disposable source change was not restored")
        report = {
            "revision": commit,
            "command": EXPECTED,
            "message_format_instrumentation": "--message-format=json",
            "owner": PACKAGE,
            "case": CASE,
            "runner": {"platform": platform.platform(), "logical_cpus": os.cpu_count(), "cargo_jobs": JOBS},
            "rustc": subprocess.check_output(["rustc", "--version", "--verbose"], text=True).strip(),
            "cargo": subprocess.check_output(["cargo", "--version"], text=True).strip(),
            "profile": {"incremental": True, "dev_debug": 0, "test_debug": 0},
            "fresh_target": True,
            "cache_boundary": "fresh Cargo target; registry and source cache may be warm; no compiler wrapper",
            "memory_boundary": "GNU time maximum RSS (KiB), not simultaneous aggregate process-tree memory",
            "artifact_boundary": "Cargo compiler-artifact observations; not rustc internal compilation units or linked binary proof",
            "graph": graph,
            "source_probe": {
                "path": str(SOURCE),
                "original_sha256": hashlib.sha256(original).hexdigest(),
                "modified_sha256": hashlib.sha256(modified).hexdigest(),
                "restored": True,
            },
            "phases": [cold, warm, incremental],
        }
        output.write_text(json.dumps(report, indent=2) + "\n", encoding="utf-8")


if __name__ == "__main__":
    main()
