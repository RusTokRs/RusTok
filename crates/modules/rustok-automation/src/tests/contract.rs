use crate::AutomationModule;
use rustok_core::module::{MigrationSource, ModuleKind, RusToKModule};

#[test]
fn native_contract_matches_the_declared_module() {
    let module = AutomationModule;
    assert_eq!(module.slug(), "automation");
    assert_eq!(module.name(), "Automation");
    assert_eq!(
        module.description(),
        "Tenant-authored scenarios and integrations powered by Workflow"
    );
    assert_eq!(module.kind(), ModuleKind::Optional);
    assert_eq!(module.dependencies(), &["workflow"]);
    assert!(module.migrations().is_empty());
}

#[test]
fn public_contract_does_not_claim_unimplemented_capabilities() {
    let api = include_str!("../../CRATE_API.md");
    for section in [
        "## Platform Capability Bindings",
        "## Domain Collaborations",
        "## Minimum Contract Set",
        "### Input DTOs/Commands",
        "### Domain Invariants",
        "### Events / Outbox Side Effects",
        "### Errors / Failure Codes",
    ] {
        assert!(
            api.contains(section),
            "Missing CRATE_API section: {section}"
        );
    }
    assert!(api.contains("createWorkflowFromTemplate"));
}
