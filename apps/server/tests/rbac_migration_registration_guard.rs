use std::path::{Path, PathBuf};

fn repo_root() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .parent()
        .and_then(Path::parent)
        .expect("apps/server should live under workspace root")
        .to_path_buf()
}

fn source(relative: &str) -> String {
    let path = repo_root().join(relative);
    std::fs::read_to_string(&path)
        .unwrap_or_else(|error| panic!("failed to read {}: {error}", path.display()))
}

#[test]
fn rbac_integrity_migration_is_registered_once_through_rbac_module() {
    let root = repo_root();
    let registry = source("crates/modules/rustok-rbac/src/lib.rs");
    let migration = source(
        "crates/modules/rustok-rbac/src/m20260714_900001_enforce_rbac_relation_tenant_integrity.rs",
    );

    assert!(registry.contains("mod m20260714_900001_enforce_rbac_relation_tenant_integrity;"));
    let module = source("crates/modules/rustok-rbac/src/module.rs");
    assert_eq!(
        module.matches("Box::new(crate::m20260714_900001_enforce_rbac_relation_tenant_integrity::Migration)").count(),
        1
    );
    assert!(!root
        .join(
            "crates/utils/rustok-migrations/src/m20260714_900001_enforce_rbac_relation_tenant_integrity.rs"
        )
        .exists());

    for required in [
        "trg_rbac_user_roles_tenant_insert",
        "trg_rbac_role_permissions_tenant_insert",
        "trg_rbac_users_tenant_update",
        "trg_rbac_roles_tenant_update",
        "trg_rbac_permissions_tenant_update",
    ] {
        assert!(
            migration.contains(required),
            "migration must retain {required}"
        );
    }
}

#[test]
fn durable_rbac_generation_migration_is_registered_once_through_rbac_module() {
    let root = repo_root();
    let registry = source("crates/modules/rustok-rbac/src/lib.rs");
    let migration =
        source("crates/modules/rustok-rbac/src/m20260714_900002_create_rbac_invalidation_state.rs");

    assert!(registry.contains("mod m20260714_900002_create_rbac_invalidation_state;"));
    let module = source("crates/modules/rustok-rbac/src/module.rs");
    assert_eq!(
        module
            .matches("Box::new(crate::m20260714_900002_create_rbac_invalidation_state::Migration)")
            .count(),
        1
    );
    assert!(!root
        .join(
            "crates/utils/rustok-migrations/src/m20260714_900002_create_rbac_invalidation_state.rs"
        )
        .exists());
    for required in [
        "rbac_invalidation_state",
        "RBAC_PERMISSION_SCOPE",
        "Generation",
        "UpdatedAt",
    ] {
        assert!(
            migration.contains(required),
            "migration must retain {required}"
        );
    }
}

#[test]
fn central_migrator_keeps_existing_dependency_and_inventory_tests() {
    let central = source("crates/utils/rustok-migrations/src/lib.rs");

    for required in [
        "module_migration_sources_cover_server_module_crates",
        "dependency_sort_rejects_missing_dependency",
        "dependency_sort_rejects_cycle",
        "dependency_sort_rejects_duplicate_descriptor_for_same_migration",
        "migrator_includes_auth_migrations_in_sorted_order",
        "collected_descriptors_reference_existing_migrations",
        "migrator_includes_search_storage_migrations",
        "migrator_includes_content_module_migrations",
    ] {
        assert!(
            central.contains(required),
            "central migration suite must retain {required}"
        );
    }
}

#[test]
fn permanent_rbac_identity_witness_migration_has_one_owner_registration() {
    const NAME: &str = "m20261127_000013_preserve_rbac_identity_witnesses";
    let registry = source("crates/modules/rustok-rbac/src/lib.rs");
    let module = source("crates/modules/rustok-rbac/src/module.rs");
    assert_eq!(registry.matches(&format!("mod {NAME};")).count(), 1);
    assert_eq!(
        module
            .matches(&format!("Box::new(crate::{NAME}::Migration)"))
            .count(),
        1
    );
    assert!(
        !repo_root()
            .join(format!("crates/utils/rustok-migrations/src/{NAME}.rs"))
            .exists()
    );
}

#[test]
fn static_revision_write_fence_has_one_owner_registration() {
    const NAME: &str = "m20261201_000216_fence_static_revision_write_modes";
    let registry = source("crates/modules/rustok-rbac/src/lib.rs");
    let module = source("crates/modules/rustok-rbac/src/module.rs");
    assert_eq!(registry.matches(&format!("mod {NAME};")).count(), 1);
    assert_eq!(
        module
            .matches(&format!("Box::new(crate::{NAME}::Migration)"))
            .count(),
        1
    );
    assert!(
        !repo_root()
            .join(format!("crates/utils/rustok-migrations/src/{NAME}.rs"))
            .exists()
    );
    let migration = source(&format!("crates/modules/rustok-rbac/src/{NAME}.rs"));
    for required in [
        "LOCK TABLE users IN ROW EXCLUSIVE MODE NOWAIT",
        "LOCK TABLE roles IN ROW EXCLUSIVE MODE NOWAIT",
        "LOCK TABLE roles IN ROW SHARE MODE NOWAIT",
        "LOCK TABLE permissions IN ROW SHARE MODE NOWAIT",
    ] {
        assert!(
            migration.contains(required),
            "missing revision guard {required}"
        );
    }
}
