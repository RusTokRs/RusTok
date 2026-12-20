use rustok_distribution::{build_registry, build_runtime_extensions};
use rustok_index::{
    EntityName, ModuleName, PostgresIndexQueryAdmissionCatalog, PostgresIndexSourceFactoryCatalog,
    SchemaRef, SchemaVersion, SharedIndexSchemaRegistry,
};

#[test]
fn selected_channel_bridge_publishes_schema_and_source_factory() {
    let registry = build_registry();
    let extensions = build_runtime_extensions(&registry)
        .expect("selected SalesChannel Index bridge should compose");
    let schema = SchemaRef {
        module: ModuleName::new("rustok-channel").unwrap(),
        entity: EntityName::new("sales_channel").unwrap(),
        version: SchemaVersion::INITIAL,
    };

    let shared = extensions
        .get::<SharedIndexSchemaRegistry>()
        .expect("selected SalesChannel schema should materialize");
    assert!(shared.registry().get(&schema).is_some());

    let factories = extensions
        .get::<PostgresIndexSourceFactoryCatalog>()
        .expect("selected SalesChannel source factory should remain available to the host");
    assert!(factories.iter().any(|factory| {
        factory.owner_module() == "channel"
            && factory.factory_name() == "sales-channel-postgres-primary"
    }));
}

#[test]
fn channel_admission_does_not_depend_on_product_selection() {
    let registry = rustok_core::ModuleRegistry::new()
        .register(rustok_channel::ChannelModule)
        .register(rustok_index::IndexModule);
    let extensions = build_runtime_extensions(&registry).unwrap();
    let schema = SchemaRef {
        module: ModuleName::new("rustok-channel").unwrap(),
        entity: EntityName::new("sales_channel").unwrap(),
        version: SchemaVersion::INITIAL,
    };
    let admission = extensions
        .get::<PostgresIndexQueryAdmissionCatalog>()
        .and_then(|catalog| catalog.get(&schema))
        .expect("Channel and Index must register the freshness rule without Product");
    assert_eq!(admission.owner_module(), "channel");
    assert!(admission.is_governed());
}
