#![cfg(feature = "embedded")]

use rustok_core::{MigrationSource, ModuleRegistry, ModuleRuntimeExtensions, RusToKModule};
use rustok_rbac_ports::embedded::NativePermissionDeclarations;
use sea_orm_migration::MigrationTrait;

struct Demo(&'static str, &'static [&'static str], bool);

impl MigrationSource for Demo {
    fn migrations(&self) -> Vec<Box<dyn MigrationTrait>> {
        Vec::new()
    }
}

impl RusToKModule for Demo {
    fn slug(&self) -> &'static str {
        self.0
    }
    fn name(&self) -> &'static str {
        self.0
    }
    fn description(&self) -> &'static str {
        "Native permission registration fixture"
    }
    fn version(&self) -> &'static str {
        "0.1.0"
    }
    fn register_runtime_extensions(
        &self,
        extensions: &mut ModuleRuntimeExtensions,
    ) -> rustok_core::Result<()> {
        NativePermissionDeclarations::register(extensions, self.1)?;
        if self.2 {
            NativePermissionDeclarations::register(extensions, &["other"])?;
        }
        Ok(())
    }
}

#[test]
fn host_binds_each_declaration_to_the_registering_module() {
    let extensions = ModuleRegistry::new()
        .register(Demo("partner_reports", &["approve", "export-csv"], false))
        .register(Demo("supplier_reports", &["approve"], false))
        .build_runtime_extensions()
        .unwrap();
    assert_eq!(extensions.registering_module_slug(), None);
    let catalog = extensions.get::<NativePermissionDeclarations>().unwrap();
    assert_eq!(
        catalog.keys_for("partner_reports").collect::<Vec<_>>(),
        [
            "native:partner_reports:approve",
            "native:partner_reports:export-csv"
        ]
    );
    assert!(catalog.contains("supplier_reports", "native:supplier_reports:approve"));
    assert!(!catalog.contains("supplier_reports", "native:partner_reports:approve"));
    assert!(!catalog.contains("partner_reports", "pages:read"));
    assert!(!catalog.contains("missing", "native:missing:approve"));
}

#[test]
fn registrations_reject_invalid_or_duplicate_actions_and_lists() {
    for actions in [
        &["approve", "approve"][..],
        &["*"],
        &["pages:read"],
        &["native:another:approve"],
        &["Approve"],
        &["approve "],
        &["approve--draft"],
        &[""],
        &[],
    ] {
        let result = ModuleRegistry::new()
            .register(Demo("partner_reports", actions, false))
            .build_runtime_extensions();
        assert!(result.is_err(), "accepted {actions:?}");
    }
    assert!(
        ModuleRegistry::new()
            .register(Demo("partner_reports", &["approve"], true))
            .build_runtime_extensions()
            .is_err()
    );
}

#[test]
fn no_module_can_claim_an_owner_outside_the_host_registration_hook() {
    let mut extensions = ModuleRuntimeExtensions::default();
    assert!(NativePermissionDeclarations::register(&mut extensions, &["approve"]).is_err());
    assert!(!extensions.contains::<NativePermissionDeclarations>());
}
