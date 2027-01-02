#!/usr/bin/env python3
"""Select and run only reviewed Generated API operation-parity CI jobs.

No broad scaffold/module/workspace test fallback.
The plan is machine-readable; --run-job executes one selected job and writes
a redacted evidence packet, never raw child output.
"""
import argparse
import json
import re
import subprocess
import sys
from pathlib import Path, PurePosixPath

ROOT = Path(__file__).resolve().parents[2]
SQLITE = "generated-sqlite"
POSTGRES = "generated-postgres-parity"
CREATE = "blog-create-post"
EDIT = "blog-edit-post"
BLOG_PG = "blog-postgres"
FBA = "generated-fba"
RESPONSE = "response-utility"
PG_FIXTURE = "postgres-fixture-utility"
WORKFLOW = ".github/workflows/generated-api-affected.yml"
JOBS = {
    SQLITE: ["cargo", "xtask", "module", "verify-scaffold", "--generated-api-tests-only"],
    POSTGRES: ["cargo", "xtask", "module", "verify-scaffold", "--generated-api-postgres-parity-only", "--postgres"],
    CREATE: ["cargo", "xtask", "module", "test", "blog", "--operation", "create_post", "--json"],
    EDIT: ["cargo", "xtask", "module", "test", "blog", "--operation", "edit_post", "--json"],
    BLOG_PG: ["cargo", "xtask", "module", "test", "blog", "--operation", "create_post", "--profile", "database", "--json"],
    FBA: ["cargo", "xtask", "module", "verify-scaffold", "--generated-fba-api-tests-only"],
}
RESPONSE_CASES = (
    "correct_status_cannot_hide_invalid_json",
    "typed_paths_distinguish_missing_null_and_wrong_shape_without_leaking_values",
    "status_body_limit_and_collection_fail_closed", "formats_are_explicit",
    "malformed_pointer_cannot_pass_missing_check", "graphql_errors_and_partial_data_are_independent",
    "mounted_adapter_rejects_invalid_json_and_stream_failures",
    "malformed_graphql_envelopes_cannot_claim_no_errors",
    "duplicate_json_members_cannot_be_collapsed_into_a_successful_assertion",
    "absence_does_not_hide_malformed_array_indices_or_wrong_container_types",
    "media_type_rejects_ambiguous_and_malformed_headers", "equal_invalid_http_statuses_do_not_pass",
    "mounted_adapter_rejects_duplicate_headers_and_bounds_multi_chunk_streams",
)
PG_FIXTURE_CASES = tuple("postgres_fixture::tests::" + name for name in (
    "group_rejects_duplicate_names_before_acquisition", "group_rejects_empty_request_before_acquisition",
    "group_error_names_failed_acquisition_and_only_confirmed_databases_without_payloads",
    "work_and_cleanup_failures_preserve_typed_details_without_logging_payloads",
    "uncertain_child_reap_retains_database_and_primary_failure", "cleanup_failure_cannot_be_hidden_by_successful_work",
))
UTILITY_COMMANDS = {
    RESPONSE: [["cargo","test","--locked","-p","rustok-test-utils","--no-default-features","--features","axum",
                "--test","response",case,"--","--exact"] for case in RESPONSE_CASES],
    PG_FIXTURE: [["cargo","test","--locked","-p","rustok-test-utils","--lib",case,"--","--exact"] for case in PG_FIXTURE_CASES],
}
NATIVE = (SQLITE, POSTGRES)
BLOG = (CREATE, EDIT, BLOG_PG)
OPERATIONS = NATIVE + BLOG + (FBA,)
ALL = OPERATIONS + (RESPONSE, PG_FIXTURE)
UTILITY = "crates/utils/rustok-test-utils/"
BLOG_ROOT = "crates/modules/rustok-blog/"
SHARED = {
    "Cargo.toml", "Cargo.lock", "modules.toml",
    "xtask/src/module_api_tests.rs", "xtask/src/module_commands.rs",
    "xtask/src/module_cargo_graph.rs", "xtask/src/module_operation_previews.rs",
    "xtask/src/validation_plans.rs", "xtask/src/validation_runner.rs",
}
NATIVE_TEMPLATE = "xtask/src/scaffold/persistence/"
NATIVE_FILES = {
    "xtask/src/scaffold/persistence.rs", "xtask/src/scaffold/backend.rs",
    "xtask/src/scaffold/options.rs", "xtask/src/scaffold/mod.rs",
    "xtask/src/scaffold/matrix.rs", "xtask/src/scaffold/registration.rs",
    "scripts/ci/generated-api-selection.py",
    "scripts/ci/test_generated_api_selection.py",
}
HASH = re.compile(r"[0-9a-f]{64}")
COMMIT = re.compile(r"[0-9a-f]{40}")
CASE = re.compile(r"[A-Za-z0-9_]+(?:::[A-Za-z0-9_]+)*")
CHECKS = {"graphql", "rest", "parity", "graphql-to-rest", "rest-to-graphql", "database"}
DRAFT_CASES = {
    "graphql::admin_graphql_uses_the_tenant_settings_and_owner_commands",
    "graphql::rest::rest_contract", "graphql::rest::draft_parity",
    "graphql::rest::rest_to_graphql", "graphql::rest::graphql_to_rest",
}
PG_CASE = "graphql::rest::postgres_draft_parity"
BLOG_CASES = {
    "create_post": {"rest_creation_replays_the_original_id_and_refuses_changed_input",
                    "graphql_creation_replays_acknowledgement_and_marks_durable_rejections",
                    "create_post_parity", "create_post_rest_to_graphql", "create_post_graphql_to_rest"},
    "edit_post": {"rest_edit_requires_identity_and_replays_exact_patch",
                  "graphql_edit_replays_and_distinguishes_durable_rejection_from_unconfirmed_errors",
                  "edit_post_parity", "edit_post_rest_to_graphql", "edit_post_graphql_to_rest"},
}
BLOG_PG_CASE = "routed_commands_survive_rollback_and_revision_races"
STATUSES = {"passed", "failed", "missing", "unverified"}
DIRECTIONS = (CHECKS - {"parity", "database"}) | {"wire-comparison", "cross-comparison"}
PHASES = {"before-create", "after-create", "read-back", "compare"}
MEASURES = {"rows", "translations", "events", "receipts", "projection-match"}
OBSERVED = {
    "one exact passing case", "response field mismatch", "row count mismatch",
    "event count mismatch", "named test failed", "zero matching tests",
    "missing, skipped, ambiguous or not executed", "fixture or process unavailable",
    "reported expected/observed mismatch", "missing, duplicate or invalid directional evidence",
}


def require(condition, message):
    if not condition:
        raise ValueError(message)


def clean_path(value):
    path = PurePosixPath(value)
    require(value and path.parts and not path.is_absolute() and ".." not in path.parts
            and str(path) == value and "\\" not in value and "\x00" not in value,
            "invalid repository-relative change path")
    return value


def affected(path):
    """Reviewed routing only; unrelated owner files do not trigger a suite."""
    if path == WORKFLOW:
        return NATIVE + (FBA,), "reviewed generated CI wiring smoke profiles"
    if path in SHARED:
        return OPERATIONS, "shared operation planner or locked graph"
    if path.startswith(UTILITY + "src/") or path.startswith(UTILITY + "tests/response") or path == UTILITY + "Cargo.toml":
        return ALL, "shared fixture/response utility and exact utility contracts"
    if path == "xtask/src/scaffold/fba.rs" or path.startswith("xtask/src/scaffold/fba/"):
        return (FBA,), "selected generated FBA binding"
    if path in {"xtask/src/scaffold/backend.rs", "xtask/src/scaffold/persistence.rs", "xtask/src/scaffold/options.rs", "xtask/src/scaffold/matrix.rs"}:
        return NATIVE + (FBA,), "shared native/FBA generator or acceptance harness"
    if path in NATIVE_FILES or path.startswith(NATIVE_TEMPLATE) or path.startswith("xtask/src/scaffold/goldens/plan-api-"):
        return NATIVE, "generated native operation template or acceptance harness"
    if path.startswith(BLOG_ROOT):
        relative = path[len(BLOG_ROOT):]
        if relative.startswith("tests/post_creation_postgres"):
            return (BLOG_PG,), "reviewed shared Blog PostgreSQL aggregate"
        if relative.startswith("tests/post_creation"):
            return (CREATE,), "reviewed create-post owner contract"
        if relative.startswith("tests/post_edit_transport"):
            return (EDIT,), "reviewed edit-post transport contract"
        if relative.startswith(("contracts/", "src/", "tests/support/")) or relative == "Cargo.toml":
            return BLOG, "shared Blog adapter/owner contract"
    if path.startswith(("crates/modules/rustok-navigation/", "crates/modules/rustok-commerce/")):
        return (), "no reviewed API-operation recipe for this pilot owner; use its owner-local selection"
    return (), "outside reviewed native draft and Blog operation scope"


def plan_for(paths, revision=None):
    routed = {job: [] for job in ALL}
    omitted_paths = []
    for path in sorted(set(map(clean_path, paths))):
        jobs, reason = affected(path)
        if not jobs:
            omitted_paths.append({"path": path, "reason": reason})
        for job in jobs:
            routed[job].append({"path": path, "reason": reason})
    selected = [
        {"id": job, **({"commands": UTILITY_COMMANDS[job]} if job in UTILITY_COMMANDS else {"argv": JOBS[job]}), "reasons": routed[job],
         "external_services": ["disposable loopback PostgreSQL"] if job in {POSTGRES, BLOG_PG} else [],
         "starts_platform_host": False, "starts_ui_host": False,
         "evidence": "redacted operation cases and required negative controls" if job in NATIVE or job == FBA else "exact utility case results" if job in UTILITY_COMMANDS else "reviewed operation case results"}
        for job in ALL if routed[job]
    ]
    return {"schema": 1, "revision": revision, "selected": selected,
            "omitted_jobs": [{"id": job, "reason": "no reviewed affected path"} for job in ALL if not routed[job]],
            "omitted_paths": omitted_paths,
            "scope": "generated native draft parity, selected FBA binding, reviewed Blog pilot and exact utility contracts; no full scaffold, workspace or platform suite"}


def github_outputs(plan):
    """Pass only fixed reviewed job IDs and fixture requirements to Actions."""
    include = []
    for item in plan["selected"]:
        job = item["id"]
        require(job in ALL and job not in {row["job"] for row in include}, "unknown or duplicate CI job")
        needs_postgres = job in {POSTGRES, BLOG_PG}
        require(item["external_services"] == (["disposable loopback PostgreSQL"] if needs_postgres else []),
                "unsupported CI fixture requirement")
        include.append({"job": job, "postgres": needs_postgres})
    return {
        "has_jobs": "true" if include else "false",
        "matrix": json.dumps({"include": include}, separators=(",", ":")),
    }


def changed_paths(base, head):
    require(COMMIT.fullmatch(base) and COMMIT.fullmatch(head), "base/head must be exact commit SHAs")
    raw = subprocess.check_output(["git", "diff", "--name-only", "--no-renames", "-z", base, head, "--"], cwd=ROOT)
    return [s.decode("utf-8") for s in raw.split(b"\x00") if s]


def run(argv):
    return subprocess.run(argv, cwd=ROOT, text=True, stdout=subprocess.PIPE, stderr=subprocess.PIPE, check=False)


def number(value):
    require(type(value) is int and 0 <= value < 2**64, "invalid numeric observation")
    return value


def compact_report(report):
    """Retain only allowlisted fields; omit package paths, raw text and URLs."""
    require(report.get("operation") in {"draft", "create_post", "edit_post"}, "unreviewed operation report")
    require(report.get("profile") in {"integration", "database"}, "unreviewed execution profile")
    for key in ("owner_revision_sha256", "selection_sha256"):
        require(isinstance(report.get(key), str) and HASH.fullmatch(report[key]), "invalid evidence revision")
    require(report.get("client_host_required") is False, "unexpected client host")
    scope = report["plan"]["scope"]
    require(scope["starts_host"] is False and scope["starts_services"] is False, "unexpected host/service launch")
    results = []
    operation = report["operation"]
    profile = report["profile"]
    allowed_cases = ({PG_CASE} if profile == "database" else DRAFT_CASES) if operation == "draft" else (
        {BLOG_PG_CASE} if profile == "database" else BLOG_CASES[operation])
    for raw in report["results"]:
        require(raw["check"] in CHECKS and CASE.fullmatch(raw["case"]) and raw["case"] in allowed_cases
                and raw["status"] in STATUSES and raw["observed"] in OBSERVED,
                "unreviewed case observation")
        directions = []
        for direction in raw.get("directional_evidence", []):
            require(direction["direction"] in DIRECTIONS and direction["status"] in STATUSES,
                    "unreviewed direction")
            facts = []
            for fact in direction["checks"]:
                require(fact["phase"] in PHASES and fact["measure"] in MEASURES and fact["status"] in STATUSES,
                        "unreviewed evidence key")
                facts.append({"phase": fact["phase"], "measure": fact["measure"],
                              "expected": number(fact["expected"]),
                              "observed": None if fact["observed"] is None else number(fact["observed"]),
                              "status": fact["status"]})
            directions.append({"direction": direction["direction"], "status": direction["status"], "checks": facts})
        counts = []
        for count in raw.get("effects", []):
            require(count["measure"] in MEASURES, "unreviewed effect count")
            counts.append({"measure": count["measure"], "expected": number(count["expected"]), "observed": number(count["observed"])})
        direction_status = raw.get("directional_status", "not-declared")
        require(direction_status in {"complete", "incomplete", "mismatch", "not-declared"}, "invalid directional status")
        results.append({"check": raw["check"], "case": raw["case"], "status": raw["status"],
                        "observed": raw["observed"], "directional_status": direction_status,
                        "directional_evidence": directions, "unscoped_effects": counts})
    totals = {key: number(report["totals"][key]) for key in ("selected", "passed", "failed", "missing", "unverified")}
    require(len(results) == totals["selected"] and len({r["case"] for r in results}) == len(results)
            and all(sum(r["status"] == status for r in results) == totals[status] for status in STATUSES),
            "ambiguous case totals")
    require(report["selected"] == [[r["check"], r["case"]] for r in results], "case selection drift")
    graphs = report["plan"]["cargo_graphs"]
    require(len(graphs) == len(results), "missing selected Cargo graph")
    for graph in graphs:
        forbidden = {"rustok-server", "rustok-distribution", "rustok-admin", "rustok-storefront",
                     "rustok-blog-admin", "rustok-blog-storefront",
                     "rustok-scaffold-matrix-localized-admin", "rustok-scaffold-matrix-localized-storefront",
                     "rustok-scaffold-matrix-graphql-only-admin", "rustok-scaffold-matrix-graphql-only-storefront"}
        require(not forbidden.intersection(p["package"] for p in graph["packages"]), "platform package in graph")
    return {"operation": report["operation"], "profile": report["profile"],
            "owner_revision_sha256": report["owner_revision_sha256"], "selection_sha256": report["selection_sha256"],
            "graphs": [number(g["unique_package_instances"]) for g in graphs],
            "totals": totals, "results": results}


def generated_result(job, output):
    reports = []
    snapshots = []
    for line in output.splitlines():
        if line.startswith("Scaffold matrix source snapshot SHA-256 "):
            value = line.rsplit(" ", 1)[-1]
            require(HASH.fullmatch(value), "invalid snapshot hash")
            snapshots.append(value)
        if line.startswith('{"audience"'):
            report = json.loads(line)
            reports.append(compact_report(report))
    require(len(snapshots) == 1 and reports, "missing generated operation evidence")
    if job == SQLITE:
        require(reports[0]["totals"]["passed"] == 5 and reports[0]["totals"]["selected"] == 5
                and {r["case"] for r in reports[0]["results"]} == DRAFT_CASES,
                "missing five reviewed draft cases")
        require(reports[1]["totals"]["failed"] == 1 and reports[1]["results"][0]["observed"] == "response field mismatch"
                and reports[2]["totals"]["passed"] == 1
                and reports[2]["owner_revision_sha256"] == reports[0]["owner_revision_sha256"],
                "missing original negative/restored parity")
        require(any(r["totals"]["failed"] == 1 and any(
            test["check"] == "parity" and
            {d["direction"]: d["status"] for d in test["directional_evidence"]} ==
            {"graphql": "passed", "rest": "passed", "wire-comparison": "failed"}
            for test in r["results"]) for r in reports), "missing comparison-only negative control")
        require(sum(r["totals"]["unverified"] == 1 and r["results"][0]["directional_status"] == "incomplete"
                    for r in reports) == 2, "missing evidence absence/duplicate controls")
        for marker in [
            "Directional reports rejected comparison-only mismatch, missing and duplicate evidence; restored exact direction passed.",
            "Both scaffold aliases refused preview/apply over edited owner",
            "Identity and GraphQL-only omissions verified; all four unselected operation checks refused.",
            "Generated API contract graphql::public_graphql_requires_active_channel_and_effective_policy: 1 passed, 0 failed.",
            "Disposable response regression rejected by the generated create response title assertion.",
            "Generated REST, GraphQL, parity and bidirectional draft checks passed (SQLite)",
        ]:
            require(marker in output, "missing generated SQLite control")
    else:
        require(len(reports) == 3 and [r["totals"]["passed"] for r in reports] == [1, 0, 1]
                and reports[1]["totals"]["failed"] == 1
                and reports[0]["selection_sha256"] == reports[-1]["selection_sha256"],
                "missing PostgreSQL positive/negative/restored evidence")
        for report in (reports[0], reports[-1]):
            require(report["profile"] == "database" and report["results"][0]["case"] == "graphql::rest::postgres_draft_parity"
                    and report["results"][0]["directional_status"] == "complete"
                    and len(report["results"][0]["directional_evidence"]) == 6,
                    "incomplete reviewed PostgreSQL directions")
        require("Generated draft PostgreSQL parity and both cross-transport directions passed; negative control rejected and restored." in output,
                "missing PostgreSQL completion")
    return {"source_snapshot_sha256": snapshots[0], "reports": reports}


def utility_result(command, output, success):
    case = command[command.index("--") - 1]
    named = [line for line in output.splitlines() if line.startswith("test ") and not line.startswith("test result:")]
    totals = [line for line in output.splitlines() if line.startswith("test result:")]
    require(success and named == [f"test {case} ... ok"] and len(totals) == 1
            and totals[0].startswith("test result: ok. 1 passed; 0 failed; 0 ignored;"), "exact utility case failed or missing")
    return {"case": case, "status": "passed"}


def fba_result(output):
    snapshots = [line.rsplit(" ", 1)[-1] for line in output.splitlines()
                 if line.startswith("Scaffold matrix source snapshot SHA-256 ")]
    require(len(snapshots) == 1 and HASH.fullmatch(snapshots[0]), "missing FBA snapshot")
    for marker in [
        "Generated API contract generated_fba_admin_graphql_receipts: 1 passed, 0 failed.",
        "Disposable response regression rejected by the generated FBA create response title assertion.",
        "Disposable FBA Channel-authoring coupling rejected at the independent owner assertion.",
        "Generated FBA admin GraphQL receipt contract passed; disposable response regression rejected.",
    ]:
        require(marker in output, "missing reviewed FBA positive or negative control")
    return {"source_snapshot_sha256": snapshots[0], "case": "generated_fba_admin_graphql_receipts",
            "status": "passed", "controls": ["response mismatch rejected", "Channel-authoring coupling rejected"]}


def execute(job):
    if job in UTILITY_COMMANDS:
        results = []
        for argv in UTILITY_COMMANDS[job]:
            result = run(argv)
            results.append(utility_result(argv, result.stdout, result.returncode == 0))
        return {"cases": results}
    if job == FBA:
        result = run(JOBS[job])
        require(result.returncode == 0, "selected FBA profile failed")
        return fba_result(result.stdout)
    if job in NATIVE:
        result = run(JOBS[job])
        require(result.returncode == 0, "selected generated profile failed; inspect locally using its exact command")
        return generated_result(job, result.stdout)
    preview = run([*JOBS[job], "--dry-run"])
    require(preview.returncode == 0, "selected owner preview failed")
    reviewed = json.loads(preview.stdout)
    token = reviewed["selection_sha256"]
    require(HASH.fullmatch(token), "invalid reviewed selection token")
    result = run([*JOBS[job], "--expect-selection", token])
    require(result.returncode == 0, "selected owner operation failed; inspect locally using its exact command")
    report = json.loads(result.stdout)
    require({key: value for key, value in report.items() if key not in {"results", "totals"}} == reviewed,
            "owner preview/execution drift")
    compact = compact_report(report)
    expected_count = 1 if job == BLOG_PG else 5
    require(compact["totals"]["selected"] == compact["totals"]["passed"] == expected_count,
            "owner operation incomplete")
    return {"reports": [compact]}


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--base")
    parser.add_argument("--head")
    parser.add_argument("--path", action="append", default=[])
    parser.add_argument("--run-job", choices=ALL)
    parser.add_argument("--output", type=Path)
    parser.add_argument("--github-output", type=Path, help="append reviewed matrix outputs for an exact CI preview")
    args = parser.parse_args()
    require(bool(args.path) != bool(args.base or args.head), "supply changed paths OR exact base/head SHAs")
    require(not (args.base or args.head) or (args.base and args.head), "both base and head required")
    require(bool(args.run_job) == bool(args.output), "--run-job requires a new --output path")
    require(not args.github_output or (args.base and args.head and not args.run_job),
            "--github-output requires an exact base/head preview")
    revision = subprocess.check_output(["git", "rev-parse", "HEAD"], cwd=ROOT, text=True).strip()
    if args.head:
        require(revision == args.head, "checkout does not match requested CI head")
    plan = plan_for(args.path or changed_paths(args.base, args.head), revision)
    plan["base_revision"] = args.base
    if not args.run_job:
        if args.github_output:
            with args.github_output.open("a", encoding="utf-8") as out:
                for key, value in github_outputs(plan).items():
                    out.write(f"{key}={value}\n")
        print(json.dumps(plan, indent=2))
        return
    require(args.run_job in {job["id"] for job in plan["selected"]}, "job is outside affected selection")
    require(not args.output.resolve().is_relative_to(ROOT.resolve()),
            "retain evidence outside the tested source checkout")
    require(not subprocess.check_output(["git", "status", "--porcelain"], cwd=ROOT, text=True).strip(),
            "run from a clean committed checkout so evidence identifies the tested source")
    # Reserve the result before running so existing evidence is never overwritten.
    with args.output.open("x", encoding="utf-8") as out:
        packet = {"schema": 1, "job": args.run_job, "revision": revision, "base_revision": args.base}
        try:
            packet.update(execute(args.run_job), status="passed")
        except (ValueError, KeyError, TypeError, OSError, subprocess.SubprocessError):
            packet["status"] = "failed"
            json.dump(packet, out, indent=2)
            raise ValueError("selected job did not yield complete redacted evidence") from None
        json.dump(packet, out, indent=2)
    print(json.dumps({"job": args.run_job, "status": packet["status"], "revision": revision}))


if __name__ == "__main__":
    try:
        main()
    except (ValueError, KeyError, TypeError, OSError, subprocess.SubprocessError) as error:
        print(f"API selection refused: {error}", file=sys.stderr)
        sys.exit(1)
