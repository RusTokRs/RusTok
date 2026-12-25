use async_trait::async_trait;
use rustok_core::{MigrationSource, ModuleRegistry, ModuleRuntimeExtensions, RusToKModule};
use rustok_index::{
    EntityName, FieldCardinality, FieldName, IndexField, IndexModule, IndexSchema,
    IndexSchemaSourceCatalog, IndexValueType, LocaleMode, ModuleName, SchemaRef, SchemaVersion,
    SharedIndexSchemaRegistry, register_index_schema_source,
};
use sea_orm_migration::MigrationTrait;

use super::{build_runtime_extensions, composition_identity};

struct DemoIndexSourceModule;

impl MigrationSource for DemoIndexSourceModule {
    fn migrations(&self) -> Vec<Box<dyn MigrationTrait>> {
        Vec::new()
    }
}

#[async_trait]
impl RusToKModule for DemoIndexSourceModule {
    fn slug(&self) -> &'static str {
        "demo_source"
    }

    fn name(&self) -> &'static str {
        "Demo source"
    }

    fn description(&self) -> &'static str {
        "Test source-owned Index schema publisher"
    }

    fn version(&self) -> &'static str {
        "0.1.0"
    }

    fn register_runtime_extensions(
        &self,
        extensions: &mut ModuleRuntimeExtensions,
    ) -> rustok_core::Result<()> {
        register_index_schema_source(extensions, self.slug(), demo_schema()).map_err(|error| {
            rustok_core::Error::Validation(format!("demo source registration failed: {error}"))
        })
    }
}

fn demo_schema() -> IndexSchema {
    IndexSchema {
        reference: SchemaRef {
            module: ModuleName::new("demo-source").unwrap(),
            entity: EntityName::new("item").unwrap(),
            version: SchemaVersion::INITIAL,
        },
        locale_mode: LocaleMode::None,
        fields: vec![IndexField {
            name: FieldName::new("id").unwrap(),
            value_type: IndexValueType::Uuid,
            cardinality: FieldCardinality::One,
            nullable: false,
            selectable: true,
            filterable: true,
            sortable: true,
        }],
        links: Vec::new(),
    }
}

#[test]
fn selected_composition_identity_is_stable_and_contains_modules() {
    let first = composition_identity();
    let second = composition_identity();

    assert_eq!(first, second);
    assert_eq!(first.hash.len(), 64);
    assert!(
        first
            .hash
            .chars()
            .all(|character| character.is_ascii_hexdigit())
    );
    assert!(first.modules.iter().any(|module| module.slug == "tenant"));
    assert_eq!(
        first
            .modules
            .iter()
            .any(|module| module.slug == "social_graph"),
        cfg!(feature = "mod-social_graph")
    );
    assert_eq!(
        first.modules.iter().any(|module| module.slug == "flex"),
        cfg!(feature = "mod-flex")
    );
    #[cfg(feature = "mod-reactions")]
    assert!(
        first
            .modules
            .iter()
            .any(|module| module.slug == "reactions")
    );
    #[cfg(feature = "mod-ai")]
    assert!(first.modules.iter().any(|module| module.slug == "ai"));
    #[cfg(feature = "mod-security")]
    assert!(first.modules.iter().any(|module| module.slug == "security"));
}

#[cfg(feature = "mod-profiles")]
#[test]
fn profiles_distribution_selects_declared_owners() {
    let registry = super::build_registry();
    let profiles = registry.get("profiles").unwrap();
    for slug in ["media", "social_graph", "taxonomy"] {
        assert!(profiles.dependencies().contains(&slug), "{slug}");
        assert!(registry.contains(slug), "{slug}");
    }
}

#[cfg(feature = "mod-forum")]
#[test]
fn forum_distribution_selects_media_without_forcing_page_builder() {
    let registry = super::build_registry();
    let forum = registry.get("forum").unwrap();
    for slug in ["content", "events", "media", "taxonomy"] {
        assert!(forum.dependencies().contains(&slug), "{slug}");
        assert!(registry.contains(slug), "{slug}");
    }
    assert_eq!(
        registry.contains("page_builder"),
        cfg!(feature = "mod-page_builder")
    );
}

#[cfg(feature = "mod-docs")]
#[test]
fn documents_distribution_selects_flex() {
    let registry = super::build_registry();
    assert!(registry.contains("docs"));
    assert!(registry.contains("flex"));
}

#[cfg(feature = "mod-cart")]
#[test]
fn cart_distribution_contains_its_native_dependencies() {
    let registry = super::build_registry();
    let cart = registry.get("cart").unwrap();
    assert_eq!(cart.dependencies(), &["tax", "region", "fulfillment"]);
    for slug in cart.dependencies() {
        assert!(registry.contains(slug), "{slug}");
        assert!(!registry.is_core(slug), "{slug}");
    }
}

#[cfg(not(feature = "mod-tax"))]
#[test]
fn unselected_tax_is_not_registered() {
    assert!(!super::build_registry().contains("tax"));
}

#[cfg(all(feature = "mod-taxonomy", not(feature = "mod-content")))]
#[test]
fn selected_taxonomy_composes_without_content() {
    let registry = super::build_registry();

    assert!(registry.contains("taxonomy"));
    assert!(registry.contains("outbox"));
    assert!(!registry.contains("content"));
    build_runtime_extensions(&registry).expect("Taxonomy should compose independently of Content");
}

#[test]
fn source_schema_catalog_materializes_after_all_modules_register() {
    let registry = ModuleRegistry::new()
        .register(IndexModule)
        .register(DemoIndexSourceModule);
    let extensions = build_runtime_extensions(&registry)
        .expect("source-owned schema registry should materialize");

    let catalog = extensions
        .get::<IndexSchemaSourceCatalog>()
        .expect("Index module should seed the source catalog");
    assert_eq!(catalog.len(), 1);
    let shared = extensions
        .get::<SharedIndexSchemaRegistry>()
        .expect("non-empty source catalog should publish a shared registry");
    assert!(shared.registry().get(&demo_schema().reference).is_some());
}

#[test]
fn empty_source_catalog_does_not_publish_false_query_registry() {
    let registry = ModuleRegistry::new().register(IndexModule);
    let extensions = build_runtime_extensions(&registry)
        .expect("empty source catalog should remain a valid module composition");
    assert!(extensions.contains::<IndexSchemaSourceCatalog>());
    assert!(!extensions.contains::<SharedIndexSchemaRegistry>());
}

#[cfg(feature = "mod-social_graph")]
#[tokio::test]
async fn selected_social_graph_publication_materializes_schema_replay_and_event_route() {
    let registry = super::build_registry();
    let mut extensions = super::build_runtime_extensions(&registry)
        .expect("selected Social Graph Index contribution should compose");
    let schema = rustok_social_graph::index::social_graph_relation_index_schema()
        .unwrap()
        .reference;
    let shared = extensions.get::<SharedIndexSchemaRegistry>().unwrap();
    assert!(shared.registry().get(&schema).is_some());
    let connection = sea_orm::Database::connect("sqlite::memory:").await.unwrap();
    assert!(
        rustok_index::materialize_postgres_index_sources(&mut extensions, connection).unwrap() >= 1
    );
    let sources = extensions
        .get::<rustok_index::IndexSourceCatalog>()
        .unwrap();
    let source = sources.source_for_schema(&schema).unwrap();
    assert_eq!(source.owner_module(), "social_graph");
    assert_eq!(
        source.source_name(),
        rustok_social_graph::index_source::SOCIAL_GRAPH_RELATION_INDEX_SOURCE
    );
    let events = extensions
        .get::<rustok_index::SharedIndexMutationEventRegistry>()
        .unwrap();
    let route = events
        .get(rustok_social_graph::index_source::SOCIAL_GRAPH_RELATION_INDEX_EVENT_DOMAIN)
        .unwrap();
    assert_eq!(route.schema(), &schema);
    assert_eq!(route.source_name(), source.source_name());
}

#[cfg(feature = "mod-product")]
#[test]
fn selected_product_bridge_publishes_schema_and_source_factory() {
    let registry = super::build_registry();
    let extensions = super::build_runtime_extensions(&registry)
        .expect("selected Product Index bridge should compose");
    let schema = SchemaRef {
        module: ModuleName::new("rustok-product").unwrap(),
        entity: EntityName::new("product").unwrap(),
        version: SchemaVersion::new(super::product_index::PRODUCT_SCHEMA_ROUTING_KEY),
    };
    let shared = extensions
        .get::<SharedIndexSchemaRegistry>()
        .expect("selected Product schema should materialize");
    assert!(shared.registry().get(&schema).is_some());
    let factories = extensions
        .get::<rustok_index::PostgresIndexSourceFactoryCatalog>()
        .expect("selected Product source factory should remain available to the host");
    assert!(factories.iter().any(|factory| {
        factory.owner_module() == "product"
            && factory.factory_name() == super::product_index::PRODUCT_INDEX_SOURCE
    }));
    // A declaration-only native Product factory cannot capture the selected
    // Category cleanup; the serving host must materialize the actual binding.
    assert!(!extensions.contains::<rustok_product::ports::ProductTaxonomyPortFactory>());
    let host = extensions.apply_to_host_runtime(rustok_api::HostRuntimeContext::new(
        sea_orm::DatabaseConnection::default(),
    ));
    assert!(
        host.shared_get::<rustok_product::ports::ProductTaxonomyPortFactory>()
            .is_none()
    );
}

#[cfg(feature = "ai-translation")]
#[tokio::test]
async fn selected_ai_translation_bridge_publishes_factory_and_stays_optional_without_keyring() {
    let registry = super::build_registry();
    let extensions =
        super::build_runtime_extensions(&registry).expect("distribution runtime extensions");
    let factory = extensions
        .get::<rustok_translation::SharedMachineTranslationPortFactory>()
        .cloned()
        .expect("selected AI Translation bridge must publish its owner-neutral factory");
    let database = sea_orm::Database::connect("sqlite::memory:")
        .await
        .expect("isolated runtime database");
    let context = rustok_api::HostRuntimeContext::new(database).with_shared_value(factory);

    assert!(
        rustok_translation::machine_translation_port_from_context(&context)
            .expect("missing deployment keyring is an optional provider state")
            .is_none(),
        "manual Translation workflows must remain available when AI keyring provisioning is absent"
    );
}
