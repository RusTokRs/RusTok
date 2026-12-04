use rustok_core::module::RusToKModule;

#[test]
fn crate_api_defines_minimal_contract_sections() {
    let api = include_str!("../CRATE_API.md");
    for marker in [
        "## Public surface",
        "## Platform Capability Bindings",
        "## Domain Collaborations",
        "## Minimum Contract Set",
        "### Input DTOs/Commands",
        "### Domain Invariants",
        "### Events / Outbox Side Effects",
        "### Errors / Failure Codes",
    ] {
        assert!(
            api.contains(marker),
            "CRATE_API.md must contain section: {marker}"
        );
    }
}

#[test]
fn module_metadata_matches_contract() {
    let module = crate::SocialGraphModule;
    assert_eq!(module.slug(), "social_graph");
    assert_eq!(module.name(), "Social Graph");
    #[cfg(feature = "index")]
    assert_eq!(module.dependencies(), &["index", "events"]);
    #[cfg(not(feature = "index"))]
    assert_eq!(module.dependencies(), &["events"]);
}
