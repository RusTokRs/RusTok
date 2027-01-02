#!/usr/bin/env python3
"""Architecture dependency guard for RusTok.

Scope is configurable via scripts/architecture_rules.toml and focuses on backend
boundaries (server/core/domain), while allowing frontend-specific workspace libs.
"""
from __future__ import annotations

import argparse
import json
import re
import subprocess
import sys
from pathlib import Path

try:
    import tomllib
except ModuleNotFoundError:  # pragma: no cover
    import tomli as tomllib  # type: ignore

ROOT = Path(__file__).resolve().parent.parent
RULES_PATH = ROOT / "scripts" / "architecture_rules.toml"


def load_rules() -> dict:
    with RULES_PATH.open("rb") as f:
        return tomllib.load(f)


def run_metadata(*, locked: bool = False) -> dict:
    command = ["cargo", "metadata", "--no-deps", "--format-version", "1"]
    if locked:
        command.extend(["--locked", "--offline"])
    raw = subprocess.check_output(command, cwd=ROOT)
    return json.loads(raw)


def kind_is_runtime(dep: dict) -> bool:
    return dep.get("kind") in (None, "build")


def package_by_name(metadata: dict) -> dict[str, dict]:
    return {pkg["name"]: pkg for pkg in metadata["packages"]}


def target_app_src_dirs(metadata: dict, target_packages: list[str]) -> list[Path]:
    by_name = package_by_name(metadata)
    dirs: list[Path] = []
    for package_name in target_packages:
        pkg = by_name.get(package_name)
        if not pkg:
            continue
        manifest_dir = Path(pkg["manifest_path"]).parent
        dirs.append(manifest_dir / "src")
    return dirs


def check_app_workspace_rules(metadata: dict, rules: dict, errors: list[str]) -> None:
    packages = metadata["packages"]
    workspace_members = set(metadata["workspace_members"])

    internal_names = {
        pkg["name"]
        for pkg in packages
        if pkg["id"] in workspace_members
        and ("/apps/" in pkg["manifest_path"] or "/crates/" in pkg["manifest_path"])
    }

    target_packages = set(rules["apps"]["target_packages"])
    allowed_dep_prefixes = tuple(rules["apps"]["allowed_internal_dep_prefixes"])
    allowed_dep_exceptions = set(rules["apps"]["allowed_internal_dep_exceptions"])

    for pkg in packages:
        if pkg["id"] not in workspace_members or pkg["name"] not in target_packages:
            continue

        for dep in pkg.get("dependencies", []):
            if not kind_is_runtime(dep):
                continue
            dep_name = dep["name"]
            if dep_name not in internal_names:
                continue
            if dep_name in allowed_dep_exceptions or dep_name.startswith(allowed_dep_prefixes):
                continue
            errors.append(
                f"{pkg['name']} depends on workspace crate '{dep_name}', "
                f"but target backend apps may depend only on rustok-* (except explicit allow-list)."
            )


def check_content_richtext_boundary(metadata: dict, errors: list[str]) -> None:
    """The Content-owned policy must remain usable without any owner runtime."""
    package = package_by_name(metadata).get("rustok-content-richtext")
    if package is None:
        errors.append("The portable rustok-content-richtext package is missing.")
        return
    allowed = {"rustok-api", "serde", "serde_json", "thiserror", "url"}
    for dep in package.get("dependencies", []):
        if not kind_is_runtime(dep):
            continue
        if dep["name"] not in allowed:
            errors.append(f"rustok-content-richtext has non-policy dependency {dep['name']!r}.")
        if dep["name"] == "rustok-api" and (
            dep.get("uses_default_features", False) or set(dep.get("features", [])) & {"server", "runtime"}
        ):
            errors.append("rustok-content-richtext enables rustok-api runtime features.")


def check_test_utils_boundary(metadata: dict, errors: list[str], root: Path = ROOT) -> None:
    """The public test foundation depends only on platform contracts, never owner runtimes.

    Inspect all declared optional/target/build edges conservatively. Test-utils
    itself also may not import a stock owner in its dev-only harness. For
    transitive dependencies, dev edges are not linked into a consumer.
    """
    packages = package_by_name(metadata)
    utility = packages.get("rustok-test-utils")
    if utility is None:
        errors.append("The public rustok-test-utils package is missing.")
        return
    if utility.get("features", {}).get("default", []):
        errors.append("Public rustok-test-utils must have an empty default feature set; test adapters require explicit opt-in.")
    allowed_direct = {"rustok-api", "rustok-core", "rustok-events", "rustok-translation-targets"}
    for dep in utility.get("dependencies", []):
        name = dep["name"]
        if name.startswith("rustok-") and name not in allowed_direct:
            errors.append(f"rustok-test-utils has non-foundation dependency {name!r}.")
    for package in packages.values():
        for dep in package.get("dependencies", []):
            if dep["name"] == utility["name"] and dep.get("kind") != "dev":
                errors.append(f"{package['name']} links rustok-test-utils outside dev-dependencies.")

    visited = {utility["name"]}
    pending = [(utility, (utility["name"],))]
    while pending:
        package, chain = pending.pop()
        for dep in package.get("dependencies", []):
            if package is not utility and not kind_is_runtime(dep):
                continue
            name = dep["name"]
            target = packages.get(name)
            if target is None:
                if dep.get("path"):
                    errors.append(f"Unresolved local test-utils dependency: {' -> '.join((*chain, name))}.")
                continue
            if name in visited:
                continue
            visited.add(name)
            dependency_chain = (*chain, name)
            try:
                path = Path(target["manifest_path"]).resolve().relative_to(root.resolve()).parts
            except ValueError:
                errors.append(f"Test-utils dependency escapes the workspace: {' -> '.join(dependency_chain)}.")
                continue
            if path[:2] == ("crates", "modules"):
                is_ports = len(path) == 5 and path[3] == "ports" and name.endswith("-ports")
                if not is_ports:
                    errors.append(f"Test-utils reaches a module implementation: {' -> '.join(dependency_chain)}.")
            elif path[:1] == ("apps",) or path[:2] == ("crates", "workers"):
                errors.append(f"Test-utils reaches a host or worker: {' -> '.join(dependency_chain)}.")
            pending.append((target, dependency_chain))


def normalize_edge(edge: str) -> tuple[str, str]:
    lhs, rhs = [p.strip() for p in edge.split("->", 1)]
    return lhs, rhs


def check_domain_edges(metadata: dict, rules: dict, errors: list[str]) -> None:
    packages = metadata["packages"]
    workspace_members = set(metadata["workspace_members"])
    domain_crates = set(rules["domain"]["crates"])
    allowed_edges = {normalize_edge(edge) for edge in rules["domain"]["allowed_edges"]}

    for pkg in packages:
        if pkg["id"] not in workspace_members or pkg["name"] not in domain_crates:
            continue
        for dep in pkg.get("dependencies", []):
            if not kind_is_runtime(dep):
                continue
            dep_name = dep["name"]
            if dep_name not in domain_crates:
                continue
            if (pkg["name"], dep_name) not in allowed_edges:
                errors.append(f"Forbidden domain dependency edge: {pkg['name']} -> {dep_name}.")


def check_tenant_dependencies(metadata: dict, errors: list[str]) -> None:
    """Keep ordinary modules and their clients independent of the Tenant package."""
    modules = ROOT / "crates" / "modules"
    for package in metadata["packages"]:
        manifest = Path(package["manifest_path"])
        owner = manifest.relative_to(modules).parts[0] if manifest.is_relative_to(modules) else None
        for dependency in package["dependencies"]:
            target = dependency["name"]
            if target == "rustok-test-host" and kind_is_runtime(dependency):
                errors.append(f"{package['name']} -> {target}: use only as a dev-dependency.")
            if owner in {None, "rustok-tenant", "rustok-distribution"}:
                continue
            if target == "rustok-tenant" or target.startswith("rustok-tenant-"):
                errors.append(
                    f"{package['name']} -> {target}: bind isolation in the host. "
                    "See DECISIONS/2026-12-26-core-tenant-isolation.md."
                )


def check_application_storage(errors: list[str], root: Path = ROOT) -> None:
    """Protect converted application paths while existing data migrations retain their keys."""
    modules = root / "crates" / "modules"
    tables = r"(?:tenants|tenant_modules|tenant_locales|tenant_identity_keys)"
    access = re.compile(
        r'\b(?:(?:FROM|JOIN|UPDATE|INTO|REFERENCES|(?:CREATE|ALTER|DROP)\s+TABLE'
        r'(?:\s+IF\s+(?:NOT\s+)?EXISTS)?)\s+(?:["`]?public["`]?\.)?'
        r'|Alias::new\(\s*|table_name\s*=\s*)["`]?' + tables + r'\b',
        re.IGNORECASE,
    )
    explicit_binding = re.compile(r"\b(?:tenant_id|TenantId|TenantContext)\b")
    raw_storage = re.compile(
        r"\b(?:DatabaseConnection|DatabaseTransaction|ConnectionTrait|EntityTrait|TransactionTrait"
        r"|db_clone|execute_raw|execute_unprepared|query_one_raw|query_all_raw)\b"
        r"|::(?:find_by_id|find|update_many|insert_many|delete_many)\s*\("
    )
    blog = modules / "rustok-blog"
    # External wire adapters still implement contracts owned by their providers.
    # Every source, including those adapters and fixtures, must avoid private tables.
    blog_wire_adapters = {
        "src/integrations/newsletter.rs",
        "src/integrations/reaction_subject.rs",
        "src/integrations/seo_targets.rs",
        "src/integrations/public_comments_snapshot.rs",
    }
    for directory in ("src", "ports/src", "admin/src", "storefront/src", "cli/src", "tests"):
        for path in sorted((blog / directory).rglob("*.rs")):
            relative = path.relative_to(blog)
            if "migrations" in relative.parts:
                continue
            source = path.read_text(encoding="utf-8")
            match = access.search(source)
            if match:
                line = source.count("\n", 0, match.start()) + 1
                errors.append(f"{path.relative_to(root)}:{line}: use host storage or rustok-test-host.")
            if (
                "tests" in relative.parts
                or path.name.endswith("_tests.rs")
                or path.name in {"tests.rs", "test_support.rs"}
                or directory == "cli/src"
                or relative.as_posix() in blog_wire_adapters
            ):
                continue
            production = re.sub(
                r"(?ms)^(?:#\[cfg\(test\)\]\s*mod \w+|#\[(?:tokio::)?test\]\s*(?:async )?fn \w+\([^)]*\))\s*\{.*?^\}",
                lambda block: "\n" * block.group().count("\n"),
                source,
            )
            for line, code in enumerate(production.splitlines(), 1):
                if not explicit_binding.search(code):
                    continue
                # Search document wire key and persisted browser journal key.
                if (relative.as_posix(), code.strip()) in {
                    ("src/services/search_projection.rs", "tenant_id: storage.for_adapter(),"),
                    ("admin/src/core/creation.rs", '#[serde(rename = "tenant_id")]'),
                }:
                    continue
                errors.append(f"{path.relative_to(root)}:{line}: use the bound Blog storage context.")

    navigation = modules / "rustok-navigation"
    for directory in ("src", "tests", "storefront/src"):
        for path in sorted((navigation / directory).rglob("*.rs")):
            relative = path.relative_to(navigation)
            if "migrations" in relative.parts:
                continue
            source = path.read_text(encoding="utf-8")
            match = access.search(source)
            if match:
                line = source.count("\n", 0, match.start()) + 1
                errors.append(f"{path.relative_to(root)}:{line}: use host storage or rustok-test-host.")
            if directory == "tests" or path.name.endswith("_tests.rs"):
                continue
            production = source.split("#[cfg(test)]\nmod ", 1)[0]
            for line, code in enumerate(production.splitlines(), 1):
                # The REST binding response retains its published field name.
                if relative.as_posix() == "src/controllers.rs" and code.strip() == '#[serde(rename = "tenant_id")]':
                    continue
                if explicit_binding.search(code):
                    errors.append(f"{path.relative_to(root)}:{line}: use the bound Navigation storage context.")

    comments = modules / "rustok-comments"
    for name in (
        "services.rs", "public_read.rs", "ports.rs", "target_lifecycle.rs",
        "entities/comment.rs", "entities/comment_thread.rs", "entities/comment_thread_identity_lock.rs",
    ):
        path = comments / "src" / name
        source = path.read_text(encoding="utf-8")
        match = access.search(source)
        if match:
            line = source.count("\n", 0, match.start()) + 1
            errors.append(f"{path.relative_to(root)}:{line}: use host storage or rustok-test-host.")
        production = re.split(r"(?m)^\s*mod (?:richtext_validation_tests|idempotency_tests) \{", source, maxsplit=1)[0]
        for line, code in enumerate(production.splitlines(), 1):
            # The transport summary keeps the wire key for remote clients and saved receipts.
            if name == "services.rs" and code.strip() == "tenant_id: storage.for_adapter(),":
                continue
            if explicit_binding.search(code):
                errors.append(f"{path.relative_to(root)}:{line}: use the bound Comments storage context.")

    newsletter = modules / "rustok-newsletter"
    for directory in ("src", "ports/src", "embedded/src"):
        for path in sorted((newsletter / directory).rglob("*.rs")):
            relative = path.relative_to(newsletter)
            if "migrations" in relative.parts:
                continue
            source = path.read_text(encoding="utf-8")
            match = access.search(source)
            if match:
                line = source.count("\n", 0, match.start()) + 1
                errors.append(f"{path.relative_to(root)}:{line}: use host storage or rustok-test-host.")
            if directory != "src" or path.name.endswith("_tests.rs"):
                continue
            production = source.split("#[cfg(test)]", 1)[0]
            for line, code in enumerate(production.splitlines(), 1):
                # The published content provider request still carries the wire key.
                if relative.as_posix() == "src/provider.rs" and code.strip() == "tenant_id: storage.for_adapter(),":
                    continue
                if explicit_binding.search(code):
                    errors.append(f"{path.relative_to(root)}:{line}: use the bound Newsletter storage context.")

    forum = modules / "rustok-forum" / "src"
    forum_bound = (
        "entities/forum_category_subscription.rs", "entities/forum_topic_subscription.rs",
        "entities/forum_subscription_policy.rs", "entities/forum_topic_vote.rs",
        "entities/forum_reply_vote.rs", "entities/forum_topic_merge_vote_reconciliation.rs",
        "entities/forum_topic_merge_subscription_reconciliation.rs",
        "services/vote.rs", "services/topic_vote_lock.rs", "services/topic_subscription_lock.rs",
        "services/topic_merge_vote_reconciliation.rs", "services/topic_merge_subscription_reconciliation.rs",
        "services/subscription/category.rs", "services/subscription/topic.rs",
        "services/subscription/auto_subscribe.rs", "services/subscription/policy.rs",
        "services/topic_write_audience.rs",
        "entities/forum_topic_read_state.rs", "entities/forum_topic_merge_read_state_reconciliation.rs",
        "services/read_tracking.rs", "services/storefront_read_state.rs",
        "services/topic_read_state_lock.rs", "services/topic_merge_read_state_reconciliation.rs",
        "entities/forum_domain_event.rs",
        "services/event.rs", "services/projection_invalidation.rs", "dto/event.rs",
        "entities/forum_topic_tag.rs", "entities/forum_topic_merge_tag_reconciliation.rs",
        "services/topic_tag_lock.rs", "services/topic_merge_tag_reconciliation.rs",
        "entities/forum_solution.rs", "entities/forum_topic_merge_solution_resolution.rs",
        "services/topic_solution_lock.rs",
        "services/topic_split.rs", "services/topic_fork/implementation.rs",
        "services/topic_move.rs", "entities/forum_topic_move_operation.rs", "graphql/topic_move_mutation.rs",
        "services/topic_reply_range_move.rs", "services/reply_move_position.rs",
        "entities/forum_reply_range_move_operation.rs", "entities/forum_reply_range_move_item.rs",
        "graphql/topic_reply_range_move_mutation.rs",
        "services/topic_merge.rs", "services/topic_merge_follow_up_reconciliation.rs",
        "graphql/topic_merge_mutation.rs", "graphql/topic_slug_rename_mutation.rs",
        "graphql/topic_route_query.rs", "services/topic_route.rs",
        "services/topic_route_tombstone_visibility.rs", "services/topic_visibility.rs",
        "services/topic_audience_read.rs", "services/topic_audience_list.rs",
        "services/reply_audience_read.rs", "services/reply.rs", "services/reply_facade.rs",
        "services/posting_rate.rs", "services/reply_publication.rs",
        "services/topic_canonical_resolution.rs",
        "graphql/category_route_query.rs", "services/category_route.rs",
        "graphql/category_lifecycle_mutation.rs", "services/category_lifecycle.rs",
        "entities/forum_category_lifecycle.rs", "entities/forum_category.rs",
        "entities/forum_category_policy.rs",
        "services/category.rs", "services/category_owner.rs",
        "services/category_command.rs", "services/category_policy.rs",
        "services/category_visibility.rs", "services/category_taxonomy_read.rs",
        "services/category_audience_read.rs", "services/public_discovery.rs",
        "services/topic_audience_lock.rs",
        "services/category_taxonomy_tree_read.rs", "services/category_taxonomy_sync.rs",
        "graphql/category_command_mutation.rs", "graphql/category_policy.rs",
    )
    for name in forum_bound:
        path = forum / name
        production = path.read_text(encoding="utf-8").split("#[cfg(test)]", 1)[0]
        for line, code in enumerate(production.splitlines(), 1):
            if explicit_binding.search(code) or access.search(code):
                errors.append(f"{path.relative_to(root)}:{line}: use the bound Forum storage context.")

    # Borrowed Forum policy/visibility/create operations must pass the admitted scope.
    # Wire facts and physical model fields are still inspected by their adapters.
    for name in (
        "services/topic_audience.rs", "services/topic_audience_visibility.rs",
        "services/category_topic_create_audience.rs", "services/category_reply_create_audience.rs",
        "services/topic_reply_create_audience.rs", "services/topic_create_audience_authorization.rs",
        "services/reply_create_audience_authorization.rs",
        "services/category_moderation_audience.rs", "services/moderation_audience_authorization.rs",
        "services/moderation_owner.rs", "services/moderation_report.rs", "moderation_subject.rs",
    ):
        path = forum / name
        production = path.read_text(encoding="utf-8").split("#[cfg(test)]", 1)[0]
        if re.search(r"\btenant_id\s*:\s*Uuid\b", production):
            errors.append(f"{path.relative_to(root)}: pass StorageScope to Forum audience owners.")
    category_audience = (forum / "services/category_audience.rs").read_text(encoding="utf-8")
    for method in ("get", "set"):
        if not re.search(r"pub async fn " + method + r"\s*\(\s*&self,\s*storage:\s*StorageScope", category_audience):
            errors.append(f"Forum category audience {method}: pass the admitted StorageScope.")
    # Search's UUID wire remains in the SearchProjectionSource adapter only.
    for name in ("services/search_result_eligibility.rs", "services/category_search_audience_scope.rs",
                 "services/category_search_scope.rs", "search_projection_author.rs"):
        content = (forum / name).read_text(encoding="utf-8").split("#[cfg(test)]", 1)[0]
        if re.search(r"\btenant_id\s*:\s*Uuid\b|ForumSearchCategoryScopeService", content):
            errors.append(f"Forum {name}: keep one admitted scope and canonical audience owner.")
    projection = (forum / "search_projection.rs").read_text(encoding="utf-8").split("#[cfg(test)]", 1)[0]
    for method in ("candidate_page", "category_candidates", "entity_candidates", "exact_category_route", "exact_topic_route"):
        if not re.search(r"async fn " + method + r"\([^)]*storage:\s*StorageScope", projection):
            errors.append(f"Forum Search {method}: pass StorageScope from the wire adapter.")
    if re.search(r"forum_(?:reply|reply_body|topic_translation|category|topic_tag)::Column::TenantId", projection):
        errors.append("Forum Search projection: use bound storage queries.")
    # Native maintenance reports and route repair retain one admitted storage binding.
    for name in ("services/counter_reconciliation.rs", "services/mention_reconciliation.rs",
                 "services/attachment_hold_reconciliation.rs", "services/solution_reconciliation.rs",
                 "services/subscription/reconciliation.rs", "services/topic_route_backfill.rs"):
        content = (forum / name).read_text(encoding="utf-8").split("#[cfg(test)]", 1)[0]
        if re.search(r"\btenant_id\s*:\s*Uuid\b", content) or "storage: StorageScope" not in content:
            errors.append(f"Forum {name}: native maintenance requires admitted StorageScope.")
    for name in ("graphql/reconciliation_query.rs", "graphql/mention_reconciliation_query.rs",
                 "graphql/subscription_reconciliation_query.rs"):
        content = (forum / name).read_text(encoding="utf-8").split("#[cfg(test)]", 1)[0]
        if "tenant.default_locale" in content or "TenantContext" in content:
            errors.append(f"Forum {name}: use the shared operator admission and host locale.")
    reaction = (forum / "reaction_subject.rs").read_text(encoding="utf-8").split("#[cfg(test)]", 1)[0]
    if re.search(r"\btenant_id\s*:\s*Uuid\b|Statement::from_string|::Column::TenantId", reaction):
        errors.append("Forum Reactions: native owner must use admitted bound rows.")
    recipient = (forum / "notification_recipient.rs").read_text(encoding="utf-8").split("#[cfg(test)]", 1)[0]
    if not re.search(r"pub async fn resolve\([^)]*storage:\s*StorageScope", recipient):
        errors.append("Forum notification recipient resolver: pass the admitted binding.")
    # Import/export orchestration is native, not a second caller-supplied
    # partition field. The serialized export fragment remains the wire adapter.
    for name, expected_count in (
        ("export_inventory.rs", 2), ("export_planner.rs", 1),
        ("export_reader.rs", 1), ("export_mapping.rs", 1),
        ("import_resolution.rs", 2), ("import_write_preparation.rs", 1),
        ("services/import_write.rs", 1),
    ):
        content = (forum / name).read_text(encoding="utf-8").split("#[cfg(test)]", 1)[0]
        if len(re.findall(r"pub storage\s*:\s*StorageScope", content)) != expected_count:
            errors.append(f"Forum {name}: retain the admitted StorageScope in native envelopes.")
        if name != "export_mapping.rs" and re.search(r"pub tenant_id\s*:\s*Uuid", content):
            errors.append(f"Forum {name}: raw partition field is not native import/export admission.")
    # These rows are used by several owners. Exact reads and inserts must
    # carry the same binding as the enclosing owner command.
    unbound_forum_rows = re.compile(
        r"\b(?:forum_domain_event|forum_solution|forum_topic_merge_solution_resolution|"
        r"forum_category_lifecycle)"
        r"::(?:Entity::(?:find|find_by_id|insert|insert_many)\s*\(|Column::TenantId\b)"
    )
    for path in sorted(forum.rglob("*.rs")):
        if "migrations" in path.parts or path.stem.endswith("_tests"):
            continue
        production = path.read_text(encoding="utf-8").split("#[cfg(test)]", 1)[0]
        for line, code in enumerate(production.splitlines(), 1):
            if unbound_forum_rows.search(code):
                errors.append(f"{path.relative_to(root)}:{line}: use bound Forum rows.")

    profiles = modules / "rustok-profiles"
    commands = {f"{name}_write.rs" for name in ("content", "handle", "locale", "media", "visibility")}
    unbound = re.compile(
        r"\b(?:profile|profile_tag|profile_translation)::Entity::(?:find|find_by_id|update_many|delete_many|insert)\s*\("
        r"|\b(?:profile|profile_tag)::Column::TenantId\b"
    )
    for directory in ("src", "ports/src", "cli/src", "storefront/src", "tests"):
        for path in sorted((profiles / directory).rglob("*.rs")):
            if "migrations" in path.relative_to(profiles).parts:
                continue
            source = path.read_text(encoding="utf-8")
            match = access.search(source)
            if directory != "tests":
                # Embedded test providers construct other owners' wire DTOs.
                production = re.sub(
                    r"(?ms)^#\[cfg\(test\)\]\s*mod \w+\s*\{.*?^\}",
                    lambda block: "\n" * block.group().count("\n"),
                    source,
                )
                match = match or explicit_binding.search(production) or unbound.search(production)
                if path.name in commands:
                    match = match or raw_storage.search(production)
            if match:
                line = source.count("\n", 0, match.start()) + 1
                errors.append(f"{path.relative_to(root)}:{line}: use the bound profile store or host fixture.")
    for owner in ("ai", "automation", "cart", "commerce", "email", "forms", "order", "seo", "workflow", "pricing"):
        package = modules / f"rustok-{owner}"
        paths = ["src", "tests"] if owner != "pricing" else []
        if owner in {"pricing", "commerce"}:
            paths.append("admin/src")
        for directory in paths:
            for path in sorted((package / directory).rglob("*.rs")):
                if {"migrations", "migration"} & set(path.relative_to(package).parts):
                    continue
                source = path.read_text(encoding="utf-8")
                match = access.search(source)
                if not match and owner in {"automation", "email", "forms"}:
                    match = explicit_binding.search(source)
                if not match and owner == "forms" and directory == "src":
                    match = raw_storage.search(source)
                if match:
                    line = source.count("\n", 0, match.start()) + 1
                    errors.append(
                        f"{path.relative_to(root)}:{line}: use a bound platform operation "
                        "or rustok-test-host fixture instead of direct Tenant access."
                    )


def parse_use_tree(s: str) -> list[str]:
    s = s.strip()
    if not s:
        return []
    if "{" not in s:
        return [part.strip() for part in s.split(",") if part.strip()]

    brace_idx = s.find("{")
    prefix = s[:brace_idx]
    depth = 0
    end_idx = -1
    for i in range(brace_idx, len(s)):
        if s[i] == "{":
            depth += 1
        elif s[i] == "}":
            depth -= 1
            if depth == 0:
                end_idx = i
                break
    if end_idx == -1:
        return []
    inner = s[brace_idx + 1 : end_idx]
    items = []
    cur = []
    d = 0
    for char in inner:
        if char == "{":
            d += 1
            cur.append(char)
        elif char == "}":
            d -= 1
            cur.append(char)
        elif char == "," and d == 0:
            item = "".join(cur).strip()
            if item:
                items.append(item)
            cur = []
        else:
            cur.append(char)
    last = "".join(cur).strip()
    if last:
        items.append(last)

    results = []
    for item in items:
        sub_items = parse_use_tree(item)
        for sub in sub_items:
            if sub == "self":
                results.append(prefix.rstrip(":"))
            else:
                results.append(prefix + sub)
    return results


def extract_use_statements(text: str) -> list[tuple[str, int]]:
    statements: list[tuple[str, int]] = []
    lines = text.splitlines()
    in_use = False
    cur_stmt: list[str] = []
    start_line = 0

    for idx, raw_line in enumerate(lines, start=1):
        line = raw_line
        comment_idx = line.find("//")
        if comment_idx != -1:
            line = line[:comment_idx]
        stripped = line.strip()
        if not stripped:
            continue

        if not in_use:
            m = re.search(r"\buse\s+(rustok_[A-Za-z0-9_]+.*)", stripped)
            if m:
                in_use = True
                start_line = idx
                cur_stmt = [m.group(1)]
                if ";" in stripped:
                    stmt_str = " ".join(cur_stmt)
                    stmt_str = stmt_str[: stmt_str.index(";")]
                    statements.append((stmt_str, start_line))
                    in_use = False
                    cur_stmt = []
        else:
            cur_stmt.append(stripped)
            if ";" in stripped:
                stmt_str = " ".join(cur_stmt)
                stmt_str = stmt_str[: stmt_str.index(";")]
                statements.append((stmt_str, start_line))
                in_use = False
                cur_stmt = []

    return statements


def check_internal_module_imports(metadata: dict, rules: dict, errors: list[str]) -> None:
    deny_segments = set(rules["imports"]["deny_internal_segments"])
    allowed_paths = tuple(rules["imports"]["explicitly_allowed_paths"])

    target_dirs = target_app_src_dirs(metadata, rules["imports"]["target_packages"])
    for src_dir in target_dirs:
        if not src_dir.exists():
            continue
        for rs_file in src_dir.glob("**/*.rs"):
            text = rs_file.read_text(encoding="utf-8", errors="ignore")
            for stmt_str, line_no in extract_use_statements(text):
                paths = parse_use_tree(stmt_str)
                for path in paths:
                    path = path.replace(" ", "")
                    if path.startswith(allowed_paths):
                        continue
                    segments = path.split("::")
                    if len(segments) >= 2 and segments[1] in deny_segments:
                        rel = rs_file.relative_to(ROOT)
                        errors.append(
                            f"{rel}:{line_no} imports internal module '{path}' outside explicit allow-list."
                        )


def check_standalone_tools(metadata: dict, rules: dict, errors: list[str]) -> None:
    """Catch optional edges that escape an individual server feature check."""
    tools = set(rules["standalone"]["tools"])

    def check(origin: str, name: str) -> None:
        matches = tools.intersection(re.split(r"[-_/]", name.lower()))
        if matches:
            errors.append(f"{origin}: {name} belongs to a standalone build")

    for package in metadata["packages"]:
        check("workspace", package["name"])
        for dependency in package["dependencies"]:
            check(package["name"], dependency["name"])
    with (ROOT / "Cargo.lock").open("rb") as lock:
        for package in tomllib.load(lock)["package"]:
            check("Cargo.lock", package["name"])
    for path in sorted(ROOT.glob("modules*.toml*")):
        if not path.name.endswith((".toml", ".toml.example")):
            continue
        with path.open("rb") as manifest:
            for slug, spec in tomllib.load(manifest)["modules"].items():
                check(path.name, slug)
                check(path.name, spec.get("crate", ""))


def report_fba_inventory(metadata: dict) -> None:
    with (ROOT / "modules.toml").open("rb") as manifest:
        owners = {
            spec["crate"]: slug
            for slug, spec in tomllib.load(manifest)["modules"].items()
            if spec.get("source") == "path"
        }
    edges = set()
    for package in metadata["packages"]:
        consumer = owners.get(package["name"])
        if consumer is None:
            continue
        for dep in package["dependencies"]:
            provider = owners.get(dep["name"])
            if provider is not None and provider != consumer and kind_is_runtime(dep):
                edges.add(
                    (consumer, provider, dep["kind"] or "normal", dep.get("target") or "", dep["optional"])
                )

    pairs = {(consumer, provider) for consumer, provider, *_ in edges}
    consumers = {consumer for consumer, _ in pairs}
    print(
        f"[fba-inventory] {len(owners)} local owners, {len(pairs)} direct runtime-package edges "
        f"from {len(consumers)} consumers. Review candidates, not confirmed violations."
    )
    for consumer, provider, kind, target, optional in sorted(edges):
        qualifiers = [kind, "optional" if optional else "required"]
        if target:
            qualifiers.append(target)
        print(f"  {consumer} -> {provider} ({', '.join(qualifiers)})")


def contract_inventory(metadata: dict, root: Path) -> dict:
    """Inventory every local native owner, including newly scaffolded source.

    Only exact workspace package paths identify native dependencies. The report
    describes declarations, not selected features or executable acceptance.
    """
    root = root.resolve()
    members = set(metadata["workspace_members"])
    packages = {
        Path(pkg["manifest_path"]).resolve(): pkg
        for pkg in metadata["packages"] if pkg["id"] in members
    }
    owners = {}
    by_path = {}
    by_name = {}

    def require_package(manifest: Path) -> dict:
        if manifest not in packages:
            raise ValueError(f"Native package is missing from the workspace: {manifest.relative_to(root)}")
        return packages[manifest]

    for manifest in sorted(root.glob("crates/modules/*/rustok-module.toml")):
        path = manifest.parent.resolve()
        if not path.is_relative_to(root):
            raise ValueError(f"Native module path escapes the workspace: {manifest}")
        with manifest.open("rb") as source:
            spec = tomllib.load(source)
        slug = spec["module"]["slug"]
        if slug in owners:
            raise ValueError(f"Duplicate native module slug: {slug}")
        package = require_package(path / "Cargo.toml")
        ports_path = path / "ports" / "Cargo.toml"
        ports = require_package(ports_path) if ports_path.is_file() else None
        if ports and ports["name"] != package["name"] + "-ports":
            raise ValueError(f"Noncanonical ports package for {slug}: {ports['name']}")
        for contract_kind, item in [("runtime", package), ("ports", ports)]:
            if item is None:
                continue
            name = item["name"]
            item_path = Path(item["manifest_path"]).resolve().parent
            if name in by_name or item_path in by_path:
                raise ValueError(f"Duplicate native package identity: {name}")
            by_name[name] = (slug, contract_kind)
            by_path[item_path] = (slug, contract_kind, name)
        owners[slug] = {
            "slug": slug,
            "package": package["name"],
            "path": path.relative_to(root).as_posix(),
            "ports": ports["name"] if ports else None,
            "requires": sorted(spec.get("dependencies", {})),
            "profiles": [],
            "scope": "unselected",
        }

    profiles = sorted(set(root.glob("modules*.toml")) | set(root.glob("modules.toml.example")))
    for profile in profiles:
        with profile.open("rb") as source:
            modules = tomllib.load(source)["modules"]
        for slug, spec in sorted(modules.items()):
            if spec.get("source") != "path":
                continue
            owner = owners.get(slug)
            if (owner is None or spec.get("crate") != owner["package"]
                    or (root / spec["path"]).resolve() != (root / owner["path"]).resolve()):
                raise ValueError(f"Unmatched native owner {slug} in {profile.name}")
            owner["profiles"].append(profile.name)
            if profile.name == "modules.toml":
                owner["scope"] = "stock_core" if spec.get("required") else "stock_optional"
            elif owner["scope"] == "unselected":
                owner["scope"] = "profile_only"

    for slug, owner in owners.items():
        package = require_package(root / owner["path"] / "Cargo.toml")
        edges = set()
        for dep in package["dependencies"]:
            if not kind_is_runtime(dep):
                continue
            target = by_path.get(Path(dep["path"]).resolve()) if dep.get("path") else None
            if target is None:
                if dep["name"] in by_name:
                    raise ValueError(f"Unmatched dependency of {slug}: {dep['name']}")
                continue
            provider, contract_kind, name = target
            if dep["name"] != name:
                raise ValueError(f"Native dependency identity mismatch for {slug}: {dep['name']}")
            if provider != slug:
                edges.add((provider, contract_kind, dep["kind"] or "normal",
                           dep.get("target") or "", dep["optional"]))
        owner["runtime_imports"] = sorted({provider for provider, kind, *_ in edges if kind == "runtime"})
        owner["ports_imports"] = sorted({provider for provider, kind, *_ in edges if kind == "ports"})
        owner["edges"] = [dict(provider=provider, package_kind=kind, dependency_kind=dep_kind,
                               target=target or None, optional=optional)
                          for provider, kind, dep_kind, target, optional in sorted(edges)]

    rows = [owners[slug] for slug in sorted(owners)]

    def counts(group: list[dict]) -> dict:
        return {
            "owners": len(group),
            "with_ports": sum(owner["ports"] is not None for owner in group),
            "package_requirements": sum(len(owner["requires"]) for owner in group),
            "ports_imports": sum(len(owner["ports_imports"]) for owner in group),
            "runtime_imports": sum(len(owner["runtime_imports"]) for owner in group),
        }
    scopes = ("stock_core", "stock_optional", "profile_only", "unselected")
    summary = {"total": counts(rows)}
    for scope in scopes:
        summary[scope] = counts([owner for owner in rows if owner["scope"] == scope])
    return {"summary": summary, "owners": rows}



# Automation and Workflow have a separate review scope. Do not infer readiness
# from their metadata or silently add them to the current reviewed board.
FBA_TABLE_EXCLUDED = {"automation", "workflow"}
FBA_TABLE_PATH = "docs/research/fluid-backend-architecture-unified-plan.md"


def check_contract_table(inventory: dict, markdown: str) -> list[str]:
    """Verify the live table's declared edges and counts, not behavioral evidence."""
    section = markdown.partition("### Public contract migration by module\n")[2].partition("### Baseline matrix\n")[0]
    if not section:
        return ["Missing Public contract migration by module section"]
    # Automation/Workflow are maintained separately. Their declarations can
    # still appear in the full inventory totals without certifying their rows.
    all_rows = {row["slug"]: row for row in inventory["owners"]}
    rows = {slug: row for slug, row in all_rows.items() if slug not in FBA_TABLE_EXCLUDED}
    errors: list[str] = []
    seen: set[str] = set()
    totals: dict[str, list[str]] = {}
    scopes = {"Stock Core": "stock_core", "Stock Optional": "stock_optional",
              "Additional profile owners": "profile_only", "Outside reviewed profiles": "unselected",
              "**Total**": None}
    for line in section.splitlines():
        if not line.startswith("|"):
            continue
        cells = [cell.strip() for cell in line.split("|")[1:-1]]
        if cells and cells[0] in scopes:
            if cells[0] in totals:
                errors.append(f"Duplicate scope total: {cells[0]}")
            totals[cells[0]] = cells[1:]
        match = re.match(r"\| \[`([^`]+)`\]", line)
        if not match:
            continue
        slug = match.group(1)
        if slug in FBA_TABLE_EXCLUDED:
            continue
        if slug in seen:
            errors.append(f"Duplicate owner row: {slug}")
        seen.add(slug)
        row = rows.get(slug)
        if row is None:
            errors.append(f"Unexpected owner row: {slug}")
            continue
        if len(cells) != 7:
            errors.append(f"Invalid owner row columns: {slug}")
            continue
        imports = []
        if row["ports_imports"]:
            imports.append("**P** " + ", ".join(row["ports_imports"]))
        if row["runtime_imports"]:
            imports.append("**R** " + ", ".join(row["runtime_imports"]))
        expected = " / ".join(imports) or "—"
        if cells[2] != (", ".join(row["requires"]) or "—"):
            errors.append(f"Stale package requirements: {slug}")
        if cells[3] != expected:
            errors.append(f"Stale imports: {slug}: expected {expected}")
        link = f"[ports](../../{row['path']}/ports/Cargo.toml)"
        if (link in cells[0]) != bool(row["ports"]) or (not row["ports"] and "[ports]" in cells[0]):
            errors.append(f"Stale portable package link: {slug}")
        if (row["ports"] and cells[4] not in {"Pass", "Blocked"}) or (not row["ports"] and cells[4] != "No package"):
            errors.append(f"Inconsistent static layout status: {slug}")
    for slug in sorted(rows.keys() - seen):
        errors.append(f"Missing owner row: {slug}")
    # Accept either the reviewed-slice aggregate or the complete declared
    # inventory. All scope totals must use the same population. In both cases
    # the row-by-row verification remains limited to the reviewed owners.
    declared_total = totals.get("**Total**", [])
    full_inventory = bool(declared_total) and declared_total[0].strip("*") == str(len(all_rows))
    total_rows = all_rows if full_inventory else rows
    for label, scope in scopes.items():
        group = [row for row in total_rows.values() if scope is None or row["scope"] == scope]
        expected = [len(group), sum(row["ports"] is not None for row in group),
                    sum(len(row["requires"]) for row in group), sum(len(row["ports_imports"]) for row in group),
                    sum(len(row["runtime_imports"]) for row in group)]
        actual = [value.strip("*") for value in totals.get(label, [])]
        if actual != [str(value) for value in expected]:
            errors.append(f"Stale scope totals: {label}: expected {expected}")
    return errors


def main() -> int:
    parser = argparse.ArgumentParser(description=__doc__)
    inventory = parser.add_mutually_exclusive_group()
    inventory.add_argument(
        "--fba-inventory", action="store_true", help="List direct runtime-package edges between stock native owners"
    )
    inventory.add_argument(
        "--fba-contract-inventory", action="store_true",
        help="Report all local native owners and their ports/runtime dependency declarations as JSON",
    )
    inventory.add_argument(
        "--check-fba-contract-table", action="store_true",
        help="Check the reviewed public-contract board's rows and counts against locked Cargo metadata",
    )
    args = parser.parse_args()
    metadata = run_metadata(locked=args.fba_contract_inventory or args.check_fba_contract_table)
    if args.check_fba_contract_table:
        try:
            errors = check_contract_table(contract_inventory(metadata, ROOT), (ROOT / FBA_TABLE_PATH).read_text())
        except (ValueError, KeyError, OSError) as error:
            print(f"[fba-contract-table] {error}", file=sys.stderr)
            return 1
        if errors:
            for error in errors:
                print(f"[fba-contract-table] {error}", file=sys.stderr)
            return 1
        print("[fba-contract-table] OK: reviewed owner rows and counts match locked metadata.")
        return 0
    if args.fba_contract_inventory:
        try:
            print(json.dumps(contract_inventory(metadata, ROOT), indent=2, ensure_ascii=False))
        except (ValueError, KeyError, OSError) as error:
            print(f"[fba-contract-inventory] {error}", file=sys.stderr)
            return 1
        return 0
    if args.fba_inventory:
        report_fba_inventory(metadata)
        return 0

    rules = load_rules()
    errors: list[str] = []

    check_app_workspace_rules(metadata, rules, errors)
    check_standalone_tools(metadata, rules, errors)
    check_domain_edges(metadata, rules, errors)
    check_tenant_dependencies(metadata, errors)
    check_application_storage(errors)
    check_content_richtext_boundary(metadata, errors)
    check_test_utils_boundary(metadata, errors)
    check_internal_module_imports(metadata, rules, errors)

    if errors:
        print("[architecture-guard] violations found:")
        for idx, err in enumerate(errors, start=1):
            print(f"  {idx}. {err}")
        return 1

    print("[architecture-guard] OK: dependency and import boundaries are respected.")
    return 0


if __name__ == "__main__":
    sys.exit(main())
