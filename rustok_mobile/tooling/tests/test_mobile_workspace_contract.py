"""Static checks for Dart Pub's workspace member contract."""

import re
from pathlib import Path

REPO_ROOT = Path(__file__).resolve().parents[3]
WORKSPACE = REPO_ROOT / "rustok_mobile"


def test_every_declared_workspace_member_explicitly_uses_workspace_resolution():
    root = (WORKSPACE / "pubspec.yaml").read_text(encoding="utf-8")
    members = re.findall(r"^  - (.+)$", root, re.MULTILINE)
    assert members
    assert len(members) == len(set(members))
    for member in members:
        pubspec = WORKSPACE / member / "pubspec.yaml"
        assert pubspec.is_file(), member
        source = pubspec.read_text(encoding="utf-8")
        assert re.search(r"^resolution: workspace$", source, re.MULTILINE), member
        sdk = re.search(r"^  sdk: \^(\d+)\.(\d+)\.\d+$", source, re.MULTILINE)
        assert sdk and tuple(map(int, sdk.groups())) >= (3, 6), member


def test_workspace_includes_hosts_and_mobile_module_packages():
    root = (WORKSPACE / "pubspec.yaml").read_text(encoding="utf-8")
    for member in (
        "apps/rustok_admin_mobile",
        "apps/rustok_frontend_mobile",
        "packages/rustok_auth_mobile",
        "packages/rustok_blog_mobile",
        "packages/rustok_catalog_mobile",
        "packages/rustok_notifications_mobile",
        "packages/rustok_profiles_mobile",
        "packages/rustok_pricing_mobile",
        "packages/rustok_forum_mobile",
        "packages/rustok_pages_mobile",
        "packages/rustok_order_mobile",
        "packages/rustok_search_mobile",
    ):
        assert f"  - {member}" in root
    assert "packages/rustok_modules_mobile" not in root


def test_app_package_imports_declare_their_path_dependencies():
    """Every `package:<name>` import under an app's lib/ must be a declared
    path dependency of that app — an import without a dependency compiles
    nowhere, and the Dart toolchain is not part of this test run."""
    root = (WORKSPACE / "pubspec.yaml").read_text(encoding="utf-8")
    members = re.findall(r"^  - (.+)$", root, re.MULTILINE)
    workspace_names = set()
    for member in members:
        source = (WORKSPACE / member / "pubspec.yaml").read_text(encoding="utf-8")
        name = re.search(r"^name: ([a-zA-Z0-9_]+)$", source, re.MULTILINE)
        assert name, member
        workspace_names.add(name.group(1))
    for host in ("rustok_admin_mobile", "rustok_frontend_mobile"):
        app = WORKSPACE / "apps" / host
        pubspec = (app / "pubspec.yaml").read_text(encoding="utf-8")
        declared = set(
            re.findall(r"^  ([a-zA-Z0-9_]+):\n    path: ", pubspec, re.MULTILINE)
        )
        imported = set()
        for dart in (app / "lib").rglob("*.dart"):
            for name in re.findall(
                r"package:([a-zA-Z0-9_]+)/", dart.read_text(encoding="utf-8")
            ):
                if name in workspace_names and name != host:
                    imported.add(name)
        missing = sorted(imported - declared)
        assert not missing, (host, missing)


def test_workspace_path_dependencies_resolve_to_declared_members():
    root = (WORKSPACE / "pubspec.yaml").read_text(encoding="utf-8")
    members = set(re.findall(r"^  - (.+)$", root, re.MULTILINE))
    for member in members:
        pubspec = WORKSPACE / member / "pubspec.yaml"
        source = pubspec.read_text(encoding="utf-8")
        for dependency, path in re.findall(r"^  ([a-zA-Z0-9_]+):\n    path: (.+)$", source, re.MULTILINE):
            resolved = (pubspec.parent / path).resolve()
            relative = resolved.relative_to(WORKSPACE).as_posix()
            assert relative in members, (member, dependency, relative)
            target = (resolved / "pubspec.yaml").read_text(encoding="utf-8")
            assert re.search(rf"^name: {re.escape(dependency)}$", target, re.MULTILINE), (member, dependency)


def test_secure_storage_and_crypto_are_declared_and_legacy_crypto_locks_agree():
    storage = (WORKSPACE / "packages/app_storage/pubspec.yaml").read_text(encoding="utf-8")
    auth = (WORKSPACE / "packages/rustok_auth_mobile/pubspec.yaml").read_text(encoding="utf-8")
    catalog = (WORKSPACE / "packages/rustok_catalog_mobile/pubspec.yaml").read_text(encoding="utf-8")
    # The device-scoped durable seam is a foundation capability; the Auth and
    # Catalog modules consume it instead of owning secure storage themselves.
    assert "flutter_secure_storage: ^9.2.4" in storage
    for module in (auth, catalog):
        assert "app_storage:" in module
        assert "flutter_secure_storage" not in module
    for host in ("rustok_admin_mobile", "rustok_frontend_mobile"):
        manifest = (WORKSPACE / "apps" / host / "pubspec.yaml").read_text(encoding="utf-8")
        assert "app_storage:" in manifest
    assert "crypto: ^3.0.7" in catalog
    for host in ("rustok_admin_mobile", "rustok_frontend_mobile"):
        lockfile = WORKSPACE / "apps" / host / "pubspec.lock"
        if lockfile.exists():
            lock = lockfile.read_text(encoding="utf-8")
            crypto = re.search(r"^  crypto:\n((?:    .*\n)*)", lock, re.MULTILINE)
            assert crypto and '    version: "3.0.7"' in crypto.group(1)
