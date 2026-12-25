"""Bounded Cargo compiler-artifact observations for scoped CI commands."""

import json
import subprocess
import sys
import time

FORBIDDEN = {"rustok-server", "rustok-admin", "rustok-storefront", "rustok-distribution"}


def require(condition, message):
    if not condition:
        raise RuntimeError(message)


def read_artifact_records(lines, forbidden_ids):
    records = []
    text_lines = []
    builds = []
    executables = []
    for raw in lines:
        line = raw.strip()
        if not line.startswith("{"):
            text_lines.append(line)
            continue
        event = json.loads(line)
        reason = event.get("reason")
        if reason == "build-finished":
            builds.append(event["success"])
        if reason != "compiler-artifact":
            continue
        package_id = event["package_id"]
        require(package_id not in forbidden_ids
                and event["target"]["name"].replace("_", "-") not in FORBIDDEN,
                "observed a forbidden platform package/target")
        require(type(event["fresh"]) is bool and type(event["profile"]["test"]) is bool,
                "Cargo artifact omitted cache or test evidence")
        features = event["features"]
        require(isinstance(features, list) and all(isinstance(item, str) for item in features),
                "invalid Cargo feature evidence")
        record = {
            "package_id": package_id,
            "target": event["target"]["name"],
            "kind": sorted(event["target"]["kind"]),
            "features": sorted(features),
            "test_profile": event["profile"]["test"],
            "fresh": event["fresh"],
        }
        records.append(record)
        if event.get("executable"):
            executables.append(record)
    require(builds == [True], "missing successful Cargo build-finished event")
    return records, executables, text_lines


def summarize_artifact_records(records):
    nonfresh = [record for record in records if not record["fresh"]]
    return {
        "artifact_records": len(records),
        "fresh_artifact_records": len(records) - len(nonfresh),
        "nonfresh_artifact_records": len(nonfresh),
        "observed_package_ids": len({record["package_id"] for record in records}),
        "observed_package_feature_variants": len({
            (record["package_id"], tuple(record["features"])) for record in records
        }),
        "nonfresh_package_ids": len({record["package_id"] for record in nonfresh}),
        "artifacts": records,
    }


def print_failed_output(path):
    """Keep compiler errors and libtest refusal visible without printing every artifact."""
    messages = []
    for raw in path.read_text(encoding="utf-8").splitlines():
        if not raw.startswith("{"):
            messages.append(raw)
            continue
        try:
            event = json.loads(raw)
        except json.JSONDecodeError:
            continue
        if event.get("reason") == "compiler-message":
            message = event.get("message", {})
            if message.get("level") == "error":
                messages.append(message.get("rendered") or "Cargo compiler error")
    print("\n".join(messages[-100:]), file=sys.stderr)


def timed_cargo(root, work, label, command, env):
    """Instrument a caller-approved argv with Cargo JSON and GNU time."""
    raw = work / f"{label}.jsonl"
    timing = work / f"{label}.time"
    args = [*command[:2], "--message-format=json", *command[2:]]
    start = time.monotonic()
    with raw.open("w", encoding="utf-8") as output:
        result = subprocess.run(
            ["/usr/bin/time", "-f", "%M\t%U\t%S\t%e", "-o", str(timing), "--", *args],
            cwd=root, env=env, stdout=output, check=False,
        )
    elapsed = time.monotonic() - start
    if result.returncode != 0:
        print_failed_output(raw)
        raise RuntimeError(f"{label} exact Cargo command failed with exit {result.returncode}")
    rss, user, system, elapsed_time = timing.read_text(encoding="utf-8").strip().split("\t")
    evidence = {
        "elapsed_seconds": round(elapsed, 3),
        "gnu_time_elapsed_seconds": float(elapsed_time),
        "user_cpu_seconds": float(user),
        "system_cpu_seconds": float(system),
        "gnu_time_max_rss_kib": int(rss),
    }
    require(evidence["gnu_time_max_rss_kib"] > 0, "missing maximum RSS evidence")
    return raw, evidence


def workspace_package_ids(root, required_names):
    metadata = json.loads(subprocess.check_output(
        ["cargo", "metadata", "--locked", "--no-deps", "--format-version", "1"],
        cwd=root, text=True,
    ))
    packages = {item["name"]: item["id"] for item in metadata["packages"]}
    require((set(required_names) | FORBIDDEN).issubset(packages),
            "missing workspace package identity")
    return packages
