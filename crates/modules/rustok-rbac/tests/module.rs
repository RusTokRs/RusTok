use rustok_core::{MigrationSource, RusToKModule};
use rustok_rbac::RbacModule;

#[test]
fn module_metadata() {
    let module = RbacModule;
    assert_eq!(module.slug(), "rbac");
    assert_eq!(module.name(), "RBAC");
    assert_eq!(module.description(), "Role-based access control helpers.");
    assert_eq!(module.version(), env!("CARGO_PKG_VERSION"));
}

#[test]
fn module_migrations_include_release_seal() {
    let module = RbacModule;
    let migrations = module.migrations();
    let names: std::collections::BTreeSet<_> = migrations
        .iter()
        .map(|migration| migration.name())
        .collect();
    assert_eq!(names.len(), migrations.len());
    assert!(names.contains("m20261201_000222_seal_artifact_release_vocabulary"));
    assert!(names.contains("m20261201_000233_verify_relation_generation_successor"));
}
