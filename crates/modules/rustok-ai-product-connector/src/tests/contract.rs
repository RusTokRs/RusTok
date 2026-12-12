use crate::AiProductConnectorModule;
use rustok_core::module::{MigrationSource, ModuleKind, RusToKModule};

#[test]
fn native_contract_matches_the_declared_module() {
    let module = AiProductConnectorModule;
    assert_eq!(module.slug(), "ai_product_connector");
    assert_eq!(module.name(), "Ai Product Connector");
    assert_eq!(
        module.description(),
        "Tenant-scoped AI catalogue enrichment and localized copy through Product"
    );
    assert_eq!(module.kind(), ModuleKind::Optional);
    assert_eq!(module.dependencies(), &["ai", "product"]);
    assert!(module.is_dependency_gated_connector());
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
    assert!(api.contains("No create/update/delete commands are advertised"));
}
