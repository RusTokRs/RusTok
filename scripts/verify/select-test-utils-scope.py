#!/usr/bin/env python3
"""Conservative owner routing for the test-utils PR workflow.

Only positively identified owner-local test changes are narrowed. Shared
implementation, unresolved diffs, production manifest changes and other lock
changes retain the complete existing matrix. No package is compiled here.
"""

import argparse
import json
import re
import subprocess
import tomllib
from pathlib import Path

WORKFLOW = ".github/workflows/test-utils-contract.yml"
SELECTOR = "scripts/verify/select-test-utils-scope.py"
SELECTOR_TEST = "scripts/tests/test_select_test_utils_scope.py"
FORUM_MIGRATIONS = "crates/modules/rustok-forum/src/migrations/"
FORUM_ALIAS_REPAIR = "m20261225_000052_repair_forum_relation_revision_copy_aliases"
PROFILES = ("shared", "blog", "digital-key", "outbox")
STANDALONE = {
    "disposable-postgres": "disposable_postgres",
    "distribution-postgres": "distribution_postgres",
    "forum-moderation-postgres": "forum_moderation_postgres",
    "forum-tenant-child-postgres": "forum_tenant_child_postgres",
    "installer-persistence-typecheck": "installer_persistence",
    "blog-postgres": "blog_postgres",
    "moderation-postgres": "moderation_postgres",
}
ALL = set(PROFILES) | set(STANDALONE)
FORUM_INTEGRITY = {"forum-tenant-child-postgres"}
OWNER_SCOPES = {
    "rustok-moderation": {"moderation-postgres"},
    "rustok-forum": {"forum-moderation-postgres", "forum-tenant-child-postgres"},
    "rustok-blog": {"blog", "blog-postgres"},
    "rustok-digital-key": {"digital-key"},
    "rustok-outbox": {"outbox"},
    "rustok-taxonomy": {"disposable-postgres"},
    "rustok-channel": {"disposable-postgres"},
    "rustok-region": {"disposable-postgres"},
    "rustok-pricing": {"disposable-postgres"},
    "rustok-modules": {"disposable-postgres"},
    "rustok-distribution": {"distribution-postgres", "forum-moderation-postgres"},
    "rustok-installer-persistence": {"installer-persistence-typecheck"},
}
MANIFESTS = {
    f"crates/modules/{name}/Cargo.toml": name
    for name in OWNER_SCOPES
    if name != "rustok-installer-persistence"
}
MANIFESTS["crates/utils/rustok-installer-persistence/Cargo.toml"] = "rustok-installer-persistence"
MATRIX_STATIC = "        profile: [shared, blog, digital-key, outbox]"
MATRIX_ROUTED = "        profile: ${{ fromJSON(needs.scope.outputs.profiles) }}"
ROUTES = {"contracts": "run_contracts", **STANDALONE}
PATH_LINE = re.compile(r'^      - "([^"\n]+)"\n?', re.M)
JOB_LINE = re.compile(r"^  ([a-z][a-z0-9_-]*):\s*$", re.M)


def git(*args):
    return subprocess.check_output(["git", *args], text=True)


def split_workflow(source):
    header, sep, rest = source.partition("\njobs:\n")
    if not sep:
        raise ValueError("workflow jobs boundary not found")
    matches = list(JOB_LINE.finditer(rest))
    if not matches or rest[:matches[0].start()].strip():
        raise ValueError("unrecognized workflow job layout")
    jobs = {}
    for index, match in enumerate(matches):
        name = match[1]
        if name in jobs:
            raise ValueError("duplicate workflow job")
        end = matches[index + 1].start() if index + 1 < len(matches) else len(rest)
        jobs[name] = rest[match.end():end].strip("\n").rstrip()
    return header, jobs


def route_line(job):
    return f"    if: needs.scope.outputs.{ROUTES[job]} == 'true'"


def validate_routing(source):
    _, jobs = split_workflow(source)
    if set(jobs) != {"scope", *ROUTES}:
        raise ValueError("unexpected workflow job inventory")
    outputs = {"run_contracts", "profiles", *STANDALONE.values()}
    scope_outputs = jobs["scope"].splitlines()
    for output in outputs:
        gate = f"      {output}: ${{{{ steps.select.outputs.{output} }}}}"
        if scope_outputs.count(gate) != 1:
            raise ValueError(f"missing exact scope output for {output}")
    for job in ROUTES:
        lines = jobs[job].splitlines()
        if lines.count("    needs: scope") != 1 or lines.count(route_line(job)) != 1:
            raise ValueError(f"missing exact routing gate for {job}")
    if jobs["contracts"].splitlines().count(MATRIX_ROUTED) != 1:
        raise ValueError("missing routed contract matrix")


def normalize_job(job, source):
    lines = [
        line for line in source.splitlines()
        if line not in ("    needs: scope", route_line(job))
    ]
    if job == "contracts":
        lines = [MATRIX_STATIC if line == MATRIX_ROUTED else line for line in lines]
    return "\n".join(lines).rstrip()


def workflow_scope(before, after):
    """Select jobs with actual execution changes, not just routing wiring.

    Unknown global configuration edits and removed jobs/trigger paths are
    deliberately broad. The new selector job itself has no build and always
    executes its tests.
    """
    old_header, old = split_workflow(before)
    new_header, new = split_workflow(after)
    if (PATH_LINE.sub("", old_header) != PATH_LINE.sub("", new_header)
            or not set(PATH_LINE.findall(old_header)) <= set(PATH_LINE.findall(new_header))
            or not set(old) <= set(new)
            or set(new) != {"scope", *ROUTES}):
        return set(ALL)
    selected = set()
    for job in ROUTES:
        if job not in old or normalize_job(job, old[job]) != normalize_job(job, new[job]):
            selected.update(PROFILES if job == "contracts" else [job])
    return selected


def fixture_manifest_scope(before, after, owner):
    """A dev-only fixture dependency change does not affect the runtime graph."""
    old = tomllib.loads(before)
    new = tomllib.loads(after)
    for document in (old, new):
        deps = document.get("dev-dependencies", {})
        deps.pop("rustok-test-utils", None)
        if not deps:
            document.pop("dev-dependencies", None)
    return set(OWNER_SCOPES[owner]) if old == new else set(ALL)


def lock_scope(before, after):
    """Narrow only exact test-utils dev dependency edge changes on known owners.

    Package versions, checksums, sources, additions/removals and other edges may
    change multiple graphs. Treat all such changes as shared/unknown.
    """
    old = tomllib.loads(before)
    new = tomllib.loads(after)

    def packages(document):
        entries = document.pop("package")
        result = {(p["name"], p["version"], p.get("source")): p for p in entries}
        if len(result) != len(entries):
            raise ValueError("ambiguous lock identities")
        return result

    old_packages, new_packages = packages(old), packages(new)
    if old != new or old_packages.keys() != new_packages.keys():
        return set(ALL)
    selected = set()
    for key, a in old_packages.items():
        b = new_packages[key]
        if a == b:
            continue
        old_edges, new_edges = set(a.get("dependencies", [])), set(b.get("dependencies", []))
        old_other = {k: v for k, v in a.items() if k != "dependencies"}
        new_other = {k: v for k, v in b.items() if k != "dependencies"}
        if (old_other != new_other or old_edges ^ new_edges != {"rustok-test-utils"}
                or key[0] not in OWNER_SCOPES):
            return set(ALL)
        selected.update(OWNER_SCOPES[key[0]])
    return selected


def forum_alias_repair_registration_scope(before, after):
    """Only the positively identified owner-local function repair may narrow.

    The compatibility workflow separately verifies the composed migration
    plan. Any other registration/production edit still selects all scopes.
    """
    additions = (
        ("mod m20261223_000051_add_forum_topic_cover_role;",
         f"mod m20261223_000051_add_forum_topic_cover_role;\nmod {FORUM_ALIAS_REPAIR};"),
        ("        Box::new(m20261223_000051_add_forum_topic_cover_role::Migration),",
         f"        Box::new(m20261223_000051_add_forum_topic_cover_role::Migration),\n"
         f"        Box::new({FORUM_ALIAS_REPAIR}::Migration),"),
        ("pub fn migration_dependencies() -> Vec<MigrationDependencyDescriptor> {\n    vec![",
         "pub fn migration_dependencies() -> Vec<MigrationDependencyDescriptor> {\n    vec![\n"
         f'        MigrationDependencyDescriptor::new(\n            "{FORUM_ALIAS_REPAIR}",\n'
         '            vec!["m20260722_000005_seed_forum_relation_revisions"],\n        ),'),
        ("    fn migration_safety_metadata(&self) -> Vec<MigrationSafetyMetadata> {\n        vec![",
         "    fn migration_safety_metadata(&self) -> Vec<MigrationSafetyMetadata> {\n        vec![\n"
         f'            MigrationSafetyMetadata::new(\n                "{FORUM_ALIAS_REPAIR}",\n'
         "                MigrationSafetyClass::MaintenanceOnly,\n"
         "                MigrationPhaseConstraint::MaintenanceWindow,\n            ),"),
    )
    candidate = before
    for old, new in additions:
        if candidate.count(old) != 1:
            return set(ALL)
        candidate = candidate.replace(old, new)
    return {"forum-moderation-postgres"} if candidate == after else set(ALL)


def path_scope(path, read_before, read_after):
    if path == WORKFLOW:
        return workflow_scope(read_before(path), read_after(path))
    if path == FORUM_MIGRATIONS + "mod.rs":
        return forum_alias_repair_registration_scope(read_before(path), read_after(path))
    if path == FORUM_MIGRATIONS + FORUM_ALIAS_REPAIR + ".rs":
        # This is the explicitly tested owner-local SQL function repair.
        # Removal or failed reads must fall back to the shared matrix.
        read_after(path)
        return {"forum-moderation-postgres"}
    if path == FORUM_MIGRATIONS + "README.md":
        return {"forum-moderation-postgres"}
    if path == "Cargo.lock":
        return lock_scope(read_before(path), read_after(path))
    if path in MANIFESTS:
        return fixture_manifest_scope(read_before(path), read_after(path), MANIFESTS[path])
    if path in (SELECTOR, SELECTOR_TEST, "crates/utils/rustok-test-utils/docs/implementation-plan.md"):
        return set()
    if path in (
        "scripts/verify/verify-forum-category-taxonomy-browser-evidence.mjs",
        "scripts/verify/verify-forum-category-taxonomy-browser-evidence.test.mjs",
        ".github/workflows/forum-category-taxonomy-browser-evidence.yml",
        "scripts/verify/verify-translation-surface-registry.mjs",
        "scripts/verify/verify-translation-surface-registry.test.mjs",
        ".github/workflows/forum-taxonomy-category-translation-owner.yml",
    ):
        # Dedicated lightweight source/Playwright-list workflows verify these
        # paths. They do not alter Rust, runtime manifests or migration history.
        return set()
    if path in (
        "crates/modules/rustok-forum/tests/tenant_child_integrity_postgres.rs",
        "crates/modules/rustok-forum/tests/tenant_relation_integrity_postgres.rs",
        "crates/modules/rustok-forum/tests/tenant_integrity.rs",
        "crates/modules/rustok-forum/tests/counter_integrity_postgres.rs",
        "crates/modules/rustok-forum/tests/reply_position_integrity_postgres.rs",
        "crates/modules/rustok-forum/tests/posting_rate_concurrency_postgres.rs",
        "crates/modules/rustok-forum/tests/topic_read_state_postgres.rs",
        "crates/modules/rustok-forum/contracts/forum-read-state-runtime-proof.json",
        "crates/modules/rustok-forum/docs/forum-16-postgres-runtime-proof.md",
        "scripts/verify/verify-forum-read-state-runtime-proof.mjs",
        "crates/modules/rustok-taxonomy/tests/localized_tenant_integrity.rs",
        "crates/modules/rustok-taxonomy/src/migrations/m20261225_000020_enforce_taxonomy_localized_tenant_identity.rs",
    ):
        return set(FORUM_INTEGRITY)
    if path == "crates/modules/rustok-forum/tests/support/postgres.rs":
        return set(OWNER_SCOPES["rustok-forum"])
    if path in (
        "scripts/verify/verify-rbac-postgres-concurrency-source.mjs",
        "scripts/verify/verify-rbac-postgres-concurrency-source.test.mjs",
        ".github/workflows/rbac-runtime-evidence.yml",
        "scripts/verify/verify-blog-category-hierarchy-command.mjs",
        "scripts/verify/verify-blog-category-hierarchy-command.test.mjs",
        ".github/workflows/blog-taxonomy-category-mirror-write-retirement.yml",
        ".github/workflows/blog-category-hierarchy-contract.yml",
        "scripts/verify/verify-product-category-closure-storage-retirement.mjs",
        "scripts/verify/select-product-category-closure-storage-scope.mjs",
        "scripts/verify/select-product-category-closure-storage-scope.test.mjs",
        ".github/workflows/product-category-closure-storage-retirement.yml",
        "apps/admin/src/features/modules/components/transition_control_card.rs",
        "scripts/verify/ui-ds-adoption-baseline.json",
    ):
        # These exact verification and host-only UI files have independent
        # contract jobs; they do not alter fixture owners or shared Rust code.
        return set()
    if path == "crates/modules/rustok-channel/admin/Cargo.toml":
        # The workspace adapter already disables defaults. Making that same
        # setting explicit is checked by UI I18n; any other manifest edit
        # stays conservative.
        before = tomllib.loads(read_before(path))
        after = tomllib.loads(read_after(path))
        old_dep = before.get("dependencies", {}).pop("rustok-grid-leptos", None)
        new_dep = after.get("dependencies", {}).pop("rustok-grid-leptos", None)
        if before == after and old_dep == {"workspace": True} and new_dep == {"workspace": True, "default-features": False}:
            return set()
        return set(ALL)
    if path in (
        "crates/modules/rustok-distribution/tests/forum_moderation_lost_response_postgres.rs",
        "crates/modules/rustok-moderation/docs/forum-lost-response-postgres-contract.md",
        "scripts/verify/verify-forum-moderation-lost-response-postgres.mjs",
        "scripts/verify/verify-forum-moderation-lost-response-postgres.test.mjs",
        "crates/modules/rustok-forum/tests/moderation_revision_migration_contract.rs",
        "crates/modules/rustok-forum/tests/moderation_revision_concurrency_postgres.rs",
        "crates/modules/rustok-forum/tests/moderation_terminal_concurrency_postgres.rs",
        "crates/modules/rustok-forum/tests/moderation_effect_contract_postgres.rs",
        "crates/modules/rustok-forum/tests/moderation_semantics_postgres.rs",
        "crates/modules/rustok-forum/tests/approved_posts_index_postgres.rs",
        "crates/modules/rustok-forum/tests/create_window_facts_index_postgres.rs",
        "crates/modules/rustok-forum/contracts/forum-approved-posts-index-hardening.json",
        "crates/modules/rustok-forum/contracts/forum-create-window-posting-facts.json",
        "scripts/verify/verify-forum-approved-posts-index-hardening.mjs",
        "scripts/verify/verify-forum-create-window-posting-facts.mjs",
        "scripts/verify/verify-forum-runtime-baseline.mjs",
        "scripts/verify/verify-forum-moderation-effect-postgres-contract.mjs",
        "scripts/verify/verify-forum-moderation-effect-postgres-contract.test.mjs",
        "crates/modules/rustok-forum/docs/forum-moderation-revision-concurrency-contract.md",
        "crates/modules/rustok-forum/docs/forum-moderation-terminal-concurrency-contract.md",
        "crates/modules/rustok-forum/docs/forum-moderation-effect-postgres-contract.md",
        "crates/modules/rustok-forum/docs/implementation-plan.md",
        "scripts/verify/verify-forum-moderation-revision-concurrency-postgres.mjs",
        "scripts/verify/verify-forum-moderation-terminal-concurrency-postgres.mjs",
        "crates/modules/rustok-forum/docs/forum-moderation-revision-migration-contract.md",
        "scripts/verify/verify-forum-moderation-revision-migration-contract.mjs",
        "scripts/verify/verify-forum-taxonomy-category-binding.mjs",
        "scripts/verify/verify-forum-taxonomy-category-binding.test.mjs",
        "scripts/verify/verify-forum-mention-persistence.mjs",
        "scripts/verify/verify-forum-mention-persistence.test.mjs",
        ".github/workflows/forum-taxonomy-category-binding.yml",
    ):
        return {"forum-moderation-postgres"}
    for owner, scopes in OWNER_SCOPES.items():
        base = f"crates/modules/{owner}/"
        if owner == "rustok-installer-persistence":
            base = "crates/utils/rustok-installer-persistence/"
        if path.startswith(base + "tests/"):
            if owner == "rustok-forum":
                # Only the exact revision target is currently in the narrow job.
                return set(ALL)
            if owner == "rustok-distribution":
                return {"distribution-postgres"}
            return set(scopes)
        # Only the already targeted owner-local test sources, not production.
        if owner == "rustok-blog" and path in (
            base + "src/services/post/tests/admin_list_filters.rs",
            base + "src/services/scheduler/scheduled_publish_worker_tests.rs",
        ):
            return set(scopes)
        if owner == "rustok-digital-key" and (path == base + "src/controllers/tests.rs"
                or path.startswith(base + "src/controllers/tests/")):
            return set(scopes)
        if owner == "rustok-moderation" and path.startswith(base + "docs/"):
            return set(scopes)
    if re.fullmatch(r"scripts/verify/verify-moderation-(?:postgres-[\w-]+|application-operation-migration)-contract\.mjs", path):
        return {"moderation-postgres"}
    if path.startswith("crates/utils/rustok-test-utils/docs/"):
        return {"shared"}
    # Includes all shared implementation, production sources, root manifests
    # and unknown changes. Never silently narrow these.
    return set(ALL)


def select(paths, read_before, read_after):
    selected = set()
    for path in paths:
        try:
            selected.update(path_scope(path, read_before, read_after))
        except (ValueError, KeyError, TypeError, OSError, subprocess.CalledProcessError):
            return set(ALL)
        if selected == ALL:
            return selected
    return selected


def select_pr(base, head):
    try:
        common = git("merge-base", base, head).strip()
        paths = git("diff", "--name-only", "--no-renames", "-z", common, head).split("\0")
        return select(
            [path for path in paths if path],
            lambda path: git("show", f"{common}:{path}"),
            lambda path: git("show", f"{head}:{path}"),
        )
    except (ValueError, OSError, subprocess.CalledProcessError):
        print("PR comparison unavailable; running every existing scope")
        return set(ALL)


def write_outputs(selected, output):
    profiles = [name for name in PROFILES if name in selected]
    # Avoid evaluating an empty matrix on a skipped job.
    values = {
        "run_contracts": str(bool(profiles)).lower(),
        "profiles": json.dumps(profiles or ["shared"]),
        **{key: str(job in selected).lower() for job, key in STANDALONE.items()},
    }
    with Path(output).open("a") as stream:
        for key, value in values.items():
            stream.write(f"{key}={value}\n")
    print("Selected Rust scopes:", ", ".join(sorted(selected)) or "(none; routing checks only)")


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--event", required=True)
    parser.add_argument("--base", default="")
    parser.add_argument("--head", required=True)
    parser.add_argument("--output", required=True)
    args = parser.parse_args()
    validate_routing(Path(WORKFLOW).read_text())
    if args.event == "pull_request" and args.base:
        selected = select_pr(args.base, args.head)
    elif args.event == "push":
        # The push trigger contains only Forum/Taxonomy integrity paths.
        # Do not expand those focused main checks to unrelated fixture owners.
        selected = set(FORUM_INTEGRITY)
    else:
        # Explicit workflow_dispatch remains the complete contract.
        selected = set(ALL)
    write_outputs(selected, args.output)


if __name__ == "__main__":
    main()
