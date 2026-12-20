use crate::DigitalKeyModule;
use rustok_core::module::{MigrationSource, ModuleKind, RusToKModule};

#[test]
fn native_contract_matches_the_declared_module() {
    let module = DigitalKeyModule;
    assert_eq!(module.slug(), "digital_key");
    assert_eq!(module.name(), "Digital Keys");
    assert_eq!(
        module.description(),
        "Encrypted digital product keys, stock accounting, and external fulfillment intake"
    );
    assert_eq!(module.kind(), ModuleKind::Optional);
    assert!(module.dependencies().is_empty());
    let migrations = module.migrations();
    assert_eq!(
        migrations
            .iter()
            .map(|migration| migration.name())
            .collect::<Vec<_>>(),
        [
            "m20261209_000001_create_digital_key_stock",
            "m20261210_000001_add_invoice_sales_channel",
            "m20261210_000002_add_invoice_paid_at",
            "m20261212_000002_create_digital_key_unit_disclosures",
            "m20261219_000002_create_digital_key_posting_queue",
            "m20261219_000003_create_digital_key_financial_facts",
            "m20261220_000002_create_digital_key_settlements",
            "m20261220_000004_create_digital_key_chargebacks",
            "m20261220_000006_create_digital_key_chargeback_recoveries",
        ]
    );
    let dependencies = module.migration_dependencies();
    assert_eq!(dependencies.len(), migrations.len());
    assert_eq!(dependencies[1].migration, migrations[1].name());
    assert_eq!(dependencies[1].after, [migrations[0].name()]);
    assert_eq!(dependencies[2].after, [migrations[1].name()]);
    assert_eq!(dependencies[3].after, [migrations[0].name()]);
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
    assert!(api.contains("/api/digital-keys/invoices"));
}
