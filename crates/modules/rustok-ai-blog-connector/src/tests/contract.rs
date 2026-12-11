use crate::AiBlogConnectorModule;
use rustok_core::module::{MigrationSource, ModuleKind, RusToKModule};

#[test]
fn native_contract_matches_the_declared_module() {
    let module = AiBlogConnectorModule;
    assert_eq!(module.slug(), "ai_blog_connector");
    assert_eq!(module.name(), "AI Blog Connector");
    assert_eq!(
        module.description(),
        "Unpublished editorial draft generation through the Blog owner"
    );
    assert_eq!(module.kind(), ModuleKind::Optional);
    assert_eq!(module.dependencies(), &["ai", "blog"]);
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
    assert!(api.contains("A write cannot publish or schedule"));
}
