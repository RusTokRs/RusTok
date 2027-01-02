//! # RusToK Distribution
//!
//! Selected distribution module composition shared by executable hosts.
//! The crate owns only compile-time selection and `ModuleRegistry` assembly.
//! HTTP routing remains in `apps/server`; command providers remain in their
//! module-local CLI adapters.

#[cfg(all(feature = "mod-ai", feature = "mod-blog"))]
mod ai_blog;
#[cfg(all(
    feature = "mod-ai",
    any(feature = "mod-blog", feature = "mod-media", feature = "mod-product")
))]
mod ai_integration;
#[cfg(all(feature = "mod-ai", feature = "mod-media"))]
mod ai_media;
#[cfg(all(feature = "mod-ai", feature = "mod-order"))]
mod ai_order;
#[cfg(all(test, feature = "mod-ai", feature = "mod-order"))]
mod ai_order_tests;
#[cfg(all(feature = "mod-ai", feature = "mod-product"))]
mod ai_product;
mod channel_index;
#[cfg(feature = "mod-commerce")]
pub mod collection_index;
#[cfg(all(
    feature = "mod-inventory",
    feature = "mod-marketplace_listing",
    feature = "mod-pricing"
))]
pub mod commerce_index;

#[cfg(all(test, feature = "mod-digital_key", feature = "mod-accounting"))]
mod digital_key_accounting_tests;
mod generated_promotions;
mod static_settings;
pub use static_settings::{
    StaticModuleSettingsSchemas, compiled_module_settings_schemas,
    registered_module_settings_schema,
};
mod generation;
#[cfg(all(feature = "mod-groups", feature = "mod-taxonomy"))]
mod groups_taxonomy_port;
#[cfg(feature = "mod-inventory")]
pub mod inventory_index;
mod localized_record_index;
#[cfg(feature = "mod-marketplace_listing")]
pub mod marketplace_index;
#[cfg(feature = "mod-notifications")]
pub mod notification_intake;
#[cfg(feature = "mod-pricing")]
pub mod pricing_index;
#[cfg(feature = "mod-blog")]
mod static_write_admission;
#[cfg(feature = "mod-blog")]
pub use static_write_admission::{
    attach_standalone_blog_admission, blog_scheduled_publish_admission,
};
#[cfg(feature = "mod-forum")]
mod forum_taxonomy_port;
#[cfg(feature = "mod-forum")]
pub use forum_taxonomy_port::in_process_forum_taxonomy_port;
#[cfg(all(feature = "mod-forum", feature = "mod-media"))]
pub use forum_taxonomy_port::in_process_retained_forum_taxonomy_port;
#[cfg(all(feature = "mod-forum", feature = "mod-profiles"))]
mod forum_profiles;
#[cfg(feature = "mod-product")]
pub mod product_index;
#[cfg(feature = "mod-product")]
mod product_scope;
#[cfg(feature = "mod-product")]
pub mod product_search;
#[cfg(feature = "mod-product")]
mod product_taxonomy_port;
#[cfg(all(feature = "mod-forum", feature = "mod-profiles"))]
pub use forum_profiles::in_process_forum_profiles_mention_reader;
#[cfg(feature = "mod-profiles")]
mod profiles_taxonomy;
#[cfg(feature = "mod-profiles")]
pub use profiles_taxonomy::{
    attach_standalone_profiles_taxonomy, in_process_profiles_taxonomy_runtime,
};

#[cfg(all(feature = "mod-taxonomy", feature = "mod-media"))]
mod taxonomy_category_media_retention;
#[cfg(all(feature = "mod-taxonomy", feature = "mod-media"))]
pub use taxonomy_category_media_retention::{
    TaxonomyCategoryMediaRetentionAdapter, TaxonomyCategoryMediaRuntime,
};

use rustok_auth::AuthModule;
use rustok_cache::CacheModule;
use rustok_channel::ChannelModule;
use rustok_core::{ModuleRegistry, ModuleRuntimeExtensions};
use rustok_email::EmailModule;
use rustok_events_module::EventsModule;
use rustok_index::IndexModule;
use rustok_modules::ModulesModule;
use rustok_outbox::OutboxModule;
use rustok_rbac::RbacModule;
use rustok_search::SearchModule;
#[cfg(feature = "mod-social_graph")]
use rustok_social_graph::SocialGraphModule;
use rustok_tenant::TenantModule;
use serde::Serialize;

pub use generation::{
    GENERATED_DISTRIBUTION_CARGO_MANIFEST_PATH, GENERATED_DISTRIBUTION_MANIFEST_PATH,
    GENERATED_DISTRIBUTION_REGISTRY_PATH, GeneratedStaticDistributionFiles,
    GeneratedStaticDistributionManifest, GeneratedStaticDistributionSource,
    StaticDistributionGenerationError, generate_static_distribution,
};
#[cfg(all(feature = "mod-product", feature = "mod-media"))]
pub use product_taxonomy_port::in_process_retained_product_taxonomy_port;
#[cfg(feature = "mod-product")]
pub use product_taxonomy_port::{
    in_process_product_taxonomy_port, in_process_product_taxonomy_port_with_cleanup,
    product_category_image_media_validator,
};

/// Supply the installed Tenant reader to standalone commands that need workspace metadata.
pub fn attach_standalone_tenant_reader(
    host: rustok_api::HostRuntimeContext,
) -> rustok_api::HostRuntimeContext {
    use rustok_tenant::TenantReadFactory;

    if host
        .shared_get::<TenantReadFactory<sea_orm::DatabaseConnection>>()
        .is_some()
    {
        return host;
    }
    host.with_shared_value(TenantReadFactory(rustok_tenant::ports::tenant_read_port))
}

fn register_runtime_bridges(_extensions: &mut ModuleRuntimeExtensions) -> rustok_core::Result<()> {
    #[cfg(feature = "ai-translation")]
    {
        if _extensions.contains::<rustok_translation::SharedMachineTranslationPortFactory>() {
            return Err(rustok_core::Error::Validation(
                "machine translation runtime factory is already registered".to_string(),
            ));
        }
        _extensions.insert(rustok_translation::SharedMachineTranslationPortFactory(
            std::sync::Arc::new(rustok_ai_translation::AiMachineTranslationPortFactory),
        ));
    }
    Ok(())
}

fn register_selected_index_bridges(
    extensions: &mut ModuleRuntimeExtensions,
) -> rustok_core::Result<()> {
    channel_index::register(extensions)?;
    localized_record_index::register(extensions)?;
    #[cfg(feature = "mod-inventory")]
    inventory_index::register(extensions)?;
    #[cfg(feature = "mod-product")]
    product_index::register(extensions)?;
    Ok(())
}

/// Selected co-located Pricing → Channel participants. Hosts may replace
/// the portable active-selection adapter without substituting native transactions.
#[cfg(feature = "mod-pricing")]
pub fn in_process_pricing_channel_runtime(
    db: sea_orm::DatabaseConnection,
) -> rustok_pricing::PricingChannelRuntime {
    rustok_pricing::PricingChannelRuntime::from(
        rustok_channel::ports::in_process_channel_reference_runtime(db),
    )
}

/// Builds module-owned runtime extensions and then adds explicitly selected
/// cross-module adapters at the distribution composition boundary.
///
/// Executable hosts call this single neutral entrypoint and never import
/// adapter or owner capability types.
pub fn build_runtime_extensions(
    registry: &ModuleRegistry,
) -> rustok_core::Result<ModuleRuntimeExtensions> {
    let mut extensions = registry.build_runtime_extensions()?;
    extensions.insert(rustok_search::SearchNativeProjectionScopes {
        content: registry.contains("content"),
        product: registry.contains("product"),
    });
    register_runtime_bridges(&mut extensions)?;
    #[cfg(all(feature = "mod-ai", feature = "mod-order"))]
    if registry.contains("ai") && registry.contains("order") {
        ai_order::register(&mut extensions)?;
    }
    #[cfg(all(feature = "mod-ai", feature = "mod-blog"))]
    if registry.contains("ai") && registry.contains("blog") {
        ai_blog::register(&mut extensions)?;
    }
    #[cfg(all(feature = "mod-ai", feature = "mod-product"))]
    if registry.contains("ai") && registry.contains("product") {
        ai_product::register(&mut extensions)?;
    }
    #[cfg(all(feature = "mod-ai", feature = "mod-media"))]
    if registry.contains("ai") && registry.contains("media") {
        ai_media::register(&mut extensions)?;
    }
    #[cfg(all(feature = "mod-digital_key", feature = "mod-accounting"))]
    if registry.contains("digital_key") && registry.contains("accounting") {
        if !extensions.contains::<rustok_digital_key::integrations::DocumentPostingProvider>() {
            extensions.insert(rustok_digital_key::integrations::DocumentPostingProvider(
                rustok_accounting::in_process_document_posting_port,
            ));
        }
        rustok_digital_key::integrations::register_stock_posting_worker(&mut extensions);
    }
    #[cfg(all(feature = "mod-groups", feature = "mod-taxonomy"))]
    if registry.contains("groups")
        && registry.contains("taxonomy")
        && !extensions.contains::<rustok_groups::ports::GroupTaxonomyPortFactory>()
    {
        extensions.insert(rustok_groups::ports::GroupTaxonomyPortFactory(
            groups_taxonomy_port::in_process_group_taxonomy_port,
        ));
    }
    // Product Category deletion requires a selected capability cleanup. A
    // declaration-only factory cannot capture it; the host materializes the
    // native Product Taxonomy provider after composing the cleanup participant.
    // Explicit configured factories remain in the extension generation.
    register_selected_index_bridges(&mut extensions)?;
    materialize_index_schema_sources(&mut extensions)?;
    Ok(extensions)
}

fn materialize_index_schema_sources(
    extensions: &mut ModuleRuntimeExtensions,
) -> rustok_core::Result<()> {
    if extensions.contains::<rustok_index::SharedIndexSchemaRegistry>() {
        return Err(rustok_core::Error::Validation(
            "shared Index schema registry is already materialized".to_string(),
        ));
    }

    let shared = rustok_index::materialize_index_schema_registry(extensions).map_err(|error| {
        rustok_core::Error::Validation(format!(
            "Index source schema registry materialization failed: {error}"
        ))
    })?;
    if let Some(shared) = shared {
        extensions.insert(shared);
    }
    Ok(())
}

/// Immutable identity of the modules compiled into this distribution.
///
/// `revision` is a readable package release label; `hash` is the canonical
/// identity used by installer receipts and topology descriptors.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct CompositionIdentity {
    pub revision: String,
    pub hash: String,
    pub modules: Vec<CompositionModule>,
}

/// Canonical module metadata included in a distribution composition hash.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct CompositionModule {
    pub slug: String,
    pub version: String,
    pub kind: CompositionModuleKind,
    pub dependencies: Vec<String>,
}

/// Stable module classification retained in the composition identity.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum CompositionModuleKind {
    Core,
    Optional,
}

macro_rules! package {
    ($directory:literal) => {
        include_str!(concat!("../../", $directory, "/rustok-module.toml"))
    };
}

/// Builds the module registry for the features selected in this distribution.
pub fn build_registry() -> ModuleRegistry {
    let registry = ModuleRegistry::new()
        .register_package(ModulesModule, package!("rustok-modules"))
        .register_package(AuthModule, package!("rustok-auth"))
        .register_package(rustok_backup::BackupModule, package!("rustok-backup"))
        .register_package(CacheModule::new(), package!("rustok-cache"))
        .register_package(ChannelModule, package!("rustok-channel"))
        .register_package(EmailModule, package!("rustok-email"))
        .register_package(IndexModule, package!("rustok-index"))
        .register_package(SearchModule, package!("rustok-search"))
        .register_package(OutboxModule, package!("rustok-outbox"))
        .register_package(EventsModule, package!("rustok-events-module"))
        .register_package(
            rustok_iggy_connector::IggyConnectorModule,
            package!("rustok-iggy-connector"),
        )
        .register_package(TenantModule, package!("rustok-tenant"))
        .register_package(RbacModule, package!("rustok-rbac"))
        .register_package(
            rustok_translation::TranslationModule,
            package!("rustok-translation"),
        );

    #[cfg(feature = "mod-social_graph")]
    let registry = registry.register_package(SocialGraphModule, package!("rustok-social-graph"));

    #[cfg(feature = "mod-tax")]
    let registry = registry.register_package(rustok_tax::TaxModule, package!("rustok-tax"));
    #[cfg(feature = "mod-customer")]
    let registry =
        registry.register_package(rustok_customer::CustomerModule, package!("rustok-customer"));
    #[cfg(feature = "mod-product")]
    let registry =
        registry.register_package(rustok_product::ProductModule, package!("rustok-product"));
    #[cfg(feature = "mod-product_relations")]
    let registry = registry.register_package(
        rustok_product_relations::ProductRelationsModule,
        package!("rustok-product-relations"),
    );
    #[cfg(feature = "mod-brand")]
    let registry = registry.register_package(rustok_brand::BrandModule, package!("rustok-brand"));
    #[cfg(feature = "mod-product_bundles")]
    let registry = registry.register_package(
        rustok_product_bundles::ProductBundlesModule,
        package!("rustok-product-bundles"),
    );
    #[cfg(feature = "mod-profiles")]
    let registry =
        registry.register_package(rustok_profiles::ProfilesModule, package!("rustok-profiles"));
    #[cfg(feature = "mod-groups")]
    let registry =
        registry.register_package(rustok_groups::GroupsModule, package!("rustok-groups"));
    #[cfg(feature = "mod-region")]
    let registry =
        registry.register_package(rustok_region::RegionModule, package!("rustok-region"));
    #[cfg(feature = "mod-pricing")]
    let registry =
        registry.register_package(rustok_pricing::PricingModule, package!("rustok-pricing"));
    #[cfg(feature = "mod-inventory")]
    let registry = registry.register_package(
        rustok_inventory::InventoryModule,
        package!("rustok-inventory"),
    );
    #[cfg(feature = "mod-order")]
    let registry = registry.register_package(rustok_order::OrderModule, package!("rustok-order"));
    #[cfg(feature = "mod-payment")]
    let registry =
        registry.register_package(rustok_payment::PaymentModule, package!("rustok-payment"));
    #[cfg(feature = "mod-fulfillment")]
    let registry = registry.register_package(
        rustok_fulfillment::FulfillmentModule,
        package!("rustok-fulfillment"),
    );
    #[cfg(feature = "mod-cart")]
    let registry = registry.register_package(rustok_cart::CartModule, package!("rustok-cart"));
    #[cfg(feature = "mod-commerce")]
    let registry =
        registry.register_package(rustok_commerce::CommerceModule, package!("rustok-commerce"));
    #[cfg(feature = "mod-marketplace_seller")]
    let registry = registry.register_package(
        rustok_marketplace_seller::MarketplaceSellerModule,
        package!("rustok-marketplace-seller"),
    );
    #[cfg(feature = "mod-marketplace_listing")]
    let registry = registry.register_package(
        rustok_marketplace_listing::MarketplaceListingModule,
        package!("rustok-marketplace-listing"),
    );
    #[cfg(feature = "mod-marketplace_allocation")]
    let registry = registry.register_package(
        rustok_marketplace_allocation::MarketplaceAllocationModule,
        package!("rustok-marketplace-allocation"),
    );
    #[cfg(feature = "mod-marketplace_commission")]
    let registry = registry.register_package(
        rustok_marketplace_commission::MarketplaceCommissionModule,
        package!("rustok-marketplace-commission"),
    );
    #[cfg(feature = "mod-marketplace_balance")]
    let registry = registry.register_package(
        rustok_marketplace_balance::MarketplaceBalanceModule,
        package!("rustok-marketplace-balance"),
    );
    #[cfg(feature = "mod-marketplace_payout")]
    let registry = registry.register_package(
        rustok_marketplace_payout::MarketplacePayoutModule,
        package!("rustok-marketplace-payout"),
    );
    #[cfg(feature = "mod-marketplace")]
    let registry = registry.register_package(
        rustok_marketplace::MarketplaceModule,
        package!("rustok-marketplace"),
    );
    #[cfg(feature = "mod-accounting")]
    let registry = registry.register_package(
        rustok_accounting::AccountingModule,
        package!("rustok-accounting"),
    );
    #[cfg(feature = "mod-moderation")]
    let registry = registry.register_package(
        rustok_moderation::ModerationModule,
        package!("rustok-moderation"),
    );
    #[cfg(feature = "mod-content")]
    let registry =
        registry.register_package(rustok_content::ContentModule, package!("rustok-content"));
    #[cfg(feature = "mod-blog")]
    let registry = registry.register_package(rustok_blog::BlogModule, package!("rustok-blog"));
    #[cfg(feature = "mod-reactions")]
    let registry = registry.register_package(
        rustok_reactions::ReactionsModule,
        package!("rustok-reactions"),
    );
    #[cfg(feature = "mod-forum")]
    let registry = registry.register_package(rustok_forum::ForumModule, package!("rustok-forum"));
    #[cfg(feature = "mod-notifications")]
    let registry = registry.register_package(
        rustok_notifications::NotificationsModule,
        package!("rustok-notifications"),
    );
    #[cfg(feature = "mod-newsletter")]
    let registry = registry.register_package(
        rustok_newsletter::NewsletterModule,
        package!("rustok-newsletter"),
    );
    #[cfg(feature = "mod-comments")]
    let registry =
        registry.register_package(rustok_comments::CommentsModule, package!("rustok-comments"));
    #[cfg(feature = "mod-pages")]
    let registry = registry.register_package(rustok_pages::PagesModule, package!("rustok-pages"));
    #[cfg(feature = "mod-forms")]
    let registry = registry.register_package(rustok_forms::FormsModule, package!("rustok-forms"));
    #[cfg(feature = "mod-navigation")]
    let registry = registry.register_package(
        rustok_navigation::NavigationModule,
        package!("rustok-navigation"),
    );
    #[cfg(feature = "mod-page_builder")]
    let registry = registry.register_package(
        rustok_page_builder::PageBuilderModule,
        package!("rustok-page-builder"),
    );
    #[cfg(feature = "mod-taxonomy")]
    let registry =
        registry.register_package(rustok_taxonomy::TaxonomyModule, package!("rustok-taxonomy"));
    #[cfg(feature = "mod-alloy")]
    let registry = registry.register_package(alloy::AlloyModule, package!("alloy"));
    #[cfg(feature = "mod-flex")]
    let registry = registry.register_package(flex::FlexModule, package!("flex"));
    #[cfg(feature = "mod-media")]
    let registry = registry.register_package(rustok_media::MediaModule, package!("rustok-media"));
    #[cfg(feature = "mod-seo")]
    let registry = registry.register_package(rustok_seo::SeoModule, package!("rustok-seo"));
    #[cfg(feature = "mod-workflow")]
    let registry =
        registry.register_package(rustok_workflow::WorkflowModule, package!("rustok-workflow"));
    #[cfg(feature = "mod-security")]
    let registry =
        registry.register_package(rustok_security::SecurityModule, package!("rustok-security"));
    #[cfg(feature = "mod-ai")]
    let registry = registry.register_package(rustok_ai::AiModule, package!("rustok-ai"));
    #[cfg(feature = "mod-docs")]
    let registry = registry.register_package(rustok_docs::DocsModule, package!("rustok-docs"));
    #[cfg(feature = "mod-messenger")]
    let registry = registry.register_package(
        rustok_messenger::MessengerModule,
        package!("rustok-messenger"),
    );

    #[cfg(feature = "mod-party")]
    let registry = registry.register_package(rustok_party::PartyModule, package!("rustok-party"));
    #[cfg(feature = "mod-deal")]
    let registry = registry.register_package(rustok_deal::DealModule, package!("rustok-deal"));
    #[cfg(feature = "mod-billing")]
    let registry =
        registry.register_package(rustok_billing::BillingModule, package!("rustok-billing"));
    #[cfg(feature = "mod-finance")]
    let registry =
        registry.register_package(rustok_finance::FinanceModule, package!("rustok-finance"));
    #[cfg(feature = "mod-calls")]
    let registry = registry.register_package(rustok_calls::CallsModule, package!("rustok-calls"));
    #[cfg(feature = "mod-calendar")]
    let registry =
        registry.register_package(rustok_calendar::CalendarModule, package!("rustok-calendar"));
    #[cfg(feature = "mod-tasks")]
    let registry = registry.register_package(rustok_tasks::TasksModule, package!("rustok-tasks"));
    #[cfg(feature = "mod-digital_key")]
    let registry = registry.register_package(
        rustok_digital_key::DigitalKeyModule,
        package!("rustok-digital-key"),
    );
    #[cfg(feature = "mod-digiseller_connector")]
    let registry = registry.register_package(
        rustok_digiseller_connector::DigisellerConnectorModule,
        package!("rustok-digiseller-connector"),
    );
    #[cfg(feature = "mod-automation")]
    let registry = registry.register_package(
        rustok_automation::AutomationModule,
        package!("rustok-automation"),
    );
    generated_promotions::register_promoted_modules(registry)
}

/// Returns the deterministic identity of the selected compile-time module set.
pub fn composition_identity() -> CompositionIdentity {
    let registry = build_registry();
    let modules = registry
        .list()
        .into_iter()
        .map(|module| {
            let mut dependencies = module
                .dependencies()
                .iter()
                .map(ToString::to_string)
                .collect::<Vec<_>>();
            dependencies.sort();
            CompositionModule {
                slug: module.slug().to_string(),
                version: module.version().to_string(),
                kind: match module.kind() {
                    rustok_core::ModuleKind::Core => CompositionModuleKind::Core,
                    rustok_core::ModuleKind::Optional => CompositionModuleKind::Optional,
                },
                dependencies,
            }
        })
        .collect::<Vec<_>>();
    let revision = format!("rustok-distribution@{}", env!("CARGO_PKG_VERSION"));
    // v2 binds the settings authority to the signed host composition. An old
    // v1 hash cannot be used to authorize a different embedded package schema.
    let snapshot = serde_json::json!({
        "schema_version": 2,
        "revision": &revision,
        "modules": &modules,
        "settings_schema_digests": static_settings::settings_schema_digests(&registry, &modules),
    });
    let hash = rustok_api::manifest_hash::hash_manifest_snapshot(&snapshot);

    CompositionIdentity {
        revision,
        hash,
        modules,
    }
}

#[cfg(test)]
// Contract coverage lives in tests.rs: source_schema_catalog_materializes_after_all_modules_register
// and empty_source_catalog_does_not_publish_false_query_registry.
mod tests;

#[cfg(test)]
mod contract_tests;
