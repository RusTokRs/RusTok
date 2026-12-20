use crate::ai_integration::fixtures;
use rustok_core::ModuleRegistry;
use std::sync::{
    Arc,
    atomic::{AtomicBool, AtomicUsize, Ordering},
};

use rustok_ai::product_catalog::{
    AiProductCopyUpdate, AiProductReadRequest, AiProductTranslationInput,
    SharedAiProductCatalogFactory,
};
use rustok_api::{
    HostRuntimeContext, Permission, PortActor, PortContext, PortError,
    module_policy::{
        ModuleEffectivePolicyDecisionView, ModuleEffectivePolicyReader,
        ModuleEffectivePolicyReaderError, ModuleEffectivePolicyView,
        SharedModuleEffectivePolicyReader,
    },
};
use rustok_core::events::TransactionalEventBus;
use rustok_product::{
    CatalogService, ProductCatalogCommandRuntime, ProductCatalogReadProfile,
    ProductCatalogReadRuntime,
};
use rustok_product_ports::{
    ProductCatalogReadPort, ProductProjectionRequest, PublishedProductsRequest,
    StorefrontProductList, VariantProductProjectionRequest, dto::ProductResponse,
};
use sea_orm::Database;
use serde_json::json;
use uuid::Uuid;

struct TenantPolicy {
    product: AtomicBool,
}

#[async_trait::async_trait]
impl ModuleEffectivePolicyReader for TenantPolicy {
    async fn resolve(
        &self,
        _: Uuid,
    ) -> Result<ModuleEffectivePolicyView, ModuleEffectivePolicyReaderError> {
        Ok(ModuleEffectivePolicyView {
            policy_revision: "product-test".into(),
            decisions: ["ai", "product"]
                .into_iter()
                .map(|slug| ModuleEffectivePolicyDecisionView {
                    module_slug: slug.into(),
                    enabled: match slug {
                        "product" => self.product.load(Ordering::SeqCst),
                        _ => true,
                    },
                    selection_source:
                        rustok_api::ModuleEffectivePolicySelectionSource::ManifestDefault,
                    policy_revision: "product-test".into(),
                    denial_reasons: vec![],
                })
                .collect(),
        })
    }
}

struct ReadFixture {
    calls: AtomicUsize,
    product: ProductResponse,
}

#[async_trait::async_trait]
impl ProductCatalogReadPort for ReadFixture {
    async fn read_product_projection(
        &self,
        _: PortContext,
        _: ProductProjectionRequest,
    ) -> Result<ProductResponse, PortError> {
        self.calls.fetch_add(1, Ordering::SeqCst);
        Ok(self.product.clone())
    }
    async fn read_variant_product_projection(
        &self,
        _: PortContext,
        _: VariantProductProjectionRequest,
    ) -> Result<ProductResponse, PortError> {
        panic!("AI must not read variants through this connector")
    }
    async fn list_published_products(
        &self,
        _: PortContext,
        _: PublishedProductsRequest,
    ) -> Result<StorefrontProductList, PortError> {
        panic!("AI must not list the catalogue through this connector")
    }
}

fn product_fixture(tenant: Uuid, product: Uuid) -> ProductResponse {
    serde_json::from_value(json!({
        "id": product, "tenant_id": tenant, "status": "draft", "fulfillment_requirement": "physical",
        "vendor": "vendor", "product_type": "item", "shipping_profile_slug": "physical",
        "tags": ["tag"], "metadata": {"owner_only": "not for AI"},
        "created_at": "2026-01-01T10:00:00Z", "updated_at": "2026-01-01T10:00:00Z",
        "revision": 7, "translations": [{"locale":"en", "title":"Saved copy", "handle":"stable"}],
        "variants": [], "images": [],
    })).unwrap()
}

fn update(product: Uuid) -> AiProductCopyUpdate {
    AiProductCopyUpdate {
        product_id: product,
        expected_revision: 7,
        translations: vec![AiProductTranslationInput {
            locale: "ru".into(),
            title: "Новый текст".into(),
            handle: Some("stable-ru".into()),
            description: Some("Описание".into()),
            meta_title: None,
            meta_description: None,
        }],
    }
}

#[tokio::test]
async fn registered_factory_preserves_owner_profiles_and_enforces_tenant_permissions() {
    // Channel belongs to Core and owns the schema linked by the Product index.
    let core = ModuleRegistry::new().register(rustok_channel::ChannelModule);
    let ai_only = core.clone().register(rustok_ai::AiModule);
    let owner_only = core.clone().register(rustok_product::ProductModule);
    for registry in [ai_only, owner_only] {
        let extensions = crate::build_runtime_extensions(&registry).unwrap();
        assert!(!extensions.contains::<SharedAiProductCatalogFactory>());
    }
    let registry = core
        .register(rustok_ai::AiModule)
        .register(rustok_product::ProductModule);
    let mut extensions = crate::build_runtime_extensions(&registry).unwrap();
    assert!(super::register(&mut extensions).is_err());
    let factory = extensions.get::<SharedAiProductCatalogFactory>().unwrap();
    let db = Database::connect("sqlite::memory:").await.unwrap();
    fixtures::prepare(&db, "product", "ai.product_catalog").await;
    let host = fixtures::owner_readers(
        extensions.apply_to_host_runtime(HostRuntimeContext::new(db.clone())),
        &db,
    );
    let policy = Arc::new(TenantPolicy {
        product: AtomicBool::new(true),
    });
    assert!((factory.0)(&host).is_none());
    let host = host.with_shared_value(SharedModuleEffectivePolicyReader(policy.clone()));
    assert!((factory.0)(&host).is_none());

    let tenant = Uuid::new_v4();
    let product = Uuid::new_v4();
    let fixture = Arc::new(ReadFixture {
        calls: AtomicUsize::new(0),
        product: product_fixture(tenant, product),
    });
    let owner = Arc::new(CatalogService::new(
        db.clone(),
        TransactionalEventBus::read_only(),
    ));
    let command = ProductCatalogCommandRuntime::in_process(
        host.db_clone(),
        TransactionalEventBus::read_only(),
    );
    let mismatched = host
        .clone()
        .with_shared_value(ProductCatalogReadRuntime::external(fixture.clone()))
        .with_shared_value(command.clone());
    assert!((factory.0)(&mismatched).unwrap().writer.is_none());
    let external = host
        .clone()
        .with_shared_value(ProductCatalogReadRuntime::external(fixture.clone()))
        .with_shared_value(ProductCatalogCommandRuntime::external(owner));
    assert!((factory.0)(&external).unwrap().writer.is_some());
    let missing_authority = HostRuntimeContext::new(db.clone())
        .with_shared_value(rustok_modules::DatabaseStaticModuleSettingsReader::shared(
            db.clone(),
        ))
        .with_shared_value(
            rustok_modules::DatabaseActiveModuleCompositionReader::shared(db.clone()),
        )
        .with_shared_value(SharedModuleEffectivePolicyReader(policy.clone()))
        .with_shared_value(ProductCatalogReadRuntime::external(fixture.clone()));
    assert!((factory.0)(&missing_authority).is_none());
    let missing_composition = HostRuntimeContext::new(db.clone())
        .with_shared_value(rustok_modules::DatabaseStaticModuleSettingsReader::shared(
            db.clone(),
        ))
        .with_shared_value(rustok_rbac::DatabasePersistedUserAuthorityReader::shared(
            db.clone(),
        ))
        .with_shared_value(SharedModuleEffectivePolicyReader(policy.clone()))
        .with_shared_value(ProductCatalogReadRuntime::external(fixture.clone()));
    assert!((factory.0)(&missing_composition).is_none());

    let selected = host
        .with_shared_value(ProductCatalogReadRuntime::new(
            fixture.clone(),
            ProductCatalogReadProfile::EmbeddedNative,
        ))
        .with_shared_value(command);
    let access = (factory.0)(&selected).unwrap();
    let writer = access.writer.unwrap();
    let user = Uuid::new_v4();
    let foreign_tenant = Uuid::new_v4();
    let foreign_user = Uuid::new_v4();
    for tenant in [tenant, foreign_tenant] {
        fixtures::grant(
            &db,
            tenant,
            if tenant == foreign_tenant {
                foreign_user
            } else {
                user
            },
            "manager",
            &[Permission::PRODUCTS_READ, Permission::PRODUCTS_UPDATE],
        )
        .await;
    }
    let actor = PortActor::user(user.to_string());
    let context = PortContext::new(tenant.to_string(), actor.clone(), "ru", "ai-product-test")
        .with_deadline(std::time::Duration::from_secs(30));
    let read = || AiProductReadRequest {
        product_id: product,
        locale: Some("ru".into()),
        fallback_locale: None,
    };
    let no_read = access
        .reader
        .read_product_projection(context.clone(), &[], read())
        .await
        .unwrap_err();
    assert_eq!(no_read.code, "ai_integration.permission_denied");
    assert_eq!(fixture.calls.load(Ordering::SeqCst), 0);
    let read_only = [Permission::PRODUCTS_READ];
    let no_write = writer
        .check_copy_admission(&context, &read_only)
        .await
        .unwrap_err();
    assert_eq!(no_write.code, "ai_integration.permission_denied");

    let write = [Permission::PRODUCTS_READ, Permission::PRODUCTS_UPDATE];
    writer.check_copy_admission(&context, &write).await.unwrap();
    // AI admission is not a substitute for the Product owner's write contract.
    assert_eq!(
        writer
            .update_product_copy(context.clone(), &write, update(product))
            .await
            .unwrap_err()
            .code,
        "port.idempotency_key_required"
    );
    for enabled in [&policy.product] {
        enabled.store(false, Ordering::SeqCst);
        let denied_read = access
            .reader
            .read_product_projection(context.clone(), &read_only, read())
            .await
            .unwrap_err();
        assert_eq!(denied_read.code, "ai_integration.disabled");
        let denied_write = writer
            .update_product_copy(
                context.clone().with_idempotency_key("ai-product-copy:test"),
                &write,
                update(product),
            )
            .await
            .unwrap_err();
        assert_eq!(denied_write.code, "ai_integration.disabled");
        assert_eq!(fixture.calls.load(Ordering::SeqCst), 0);
        enabled.store(true, Ordering::SeqCst);
    }

    let foreign = PortContext::new(
        foreign_tenant.to_string(),
        PortActor::user(foreign_user.to_string()),
        "ru",
        "ai-product-test",
    );
    let wrong_scope = access
        .reader
        .read_product_projection(foreign, &read_only, read())
        .await
        .unwrap_err();
    assert_eq!(wrong_scope.code, "ai_product.owner_scope_mismatch");
    let snapshot = access
        .reader
        .read_product_projection(context.clone(), &read_only, read())
        .await
        .unwrap();
    assert_eq!(snapshot.id, product);
    assert_eq!(snapshot.revision, 7);
    assert_eq!(snapshot.translations[0].handle, "stable");
    assert_eq!(fixture.calls.load(Ordering::SeqCst), 2);
    fixtures::set_intent(&db, tenant, "product_catalog", "disabled").await;
    assert_eq!(
        writer
            .check_copy_admission(&context, &write)
            .await
            .unwrap_err()
            .code,
        "ai_integration.disabled"
    );
    fixtures::set_intent(&db, tenant, "product_catalog", "enabled").await;
    writer.check_copy_admission(&context, &write).await.unwrap();
    fixtures::execute(&db, "DELETE FROM role_permissions", []).await;
    let read_count = fixture.calls.load(Ordering::SeqCst);
    assert_eq!(
        access
            .reader
            .read_product_projection(context.clone(), &read_only, read())
            .await
            .unwrap_err()
            .code,
        "ai_integration.permission_denied"
    );
    assert_eq!(fixture.calls.load(Ordering::SeqCst), read_count);
    assert_eq!(
        writer
            .update_product_copy(
                context
                    .clone()
                    .with_idempotency_key("ai-product-copy:revoked"),
                &write,
                update(product)
            )
            .await
            .unwrap_err()
            .code,
        "ai_integration.permission_denied"
    );
}

#[test]
fn command_mapping_is_text_only_and_always_uses_a_predecessor_revision() {
    let input = super::copy_input(update(Uuid::new_v4()));
    assert_eq!(input.expected_revision, Some(7));
    assert!(input.attribute_values.is_empty());
    assert!(
        input.status.is_none()
            && input.metadata.is_none()
            && input.tags.is_none()
            && input.brands.is_none()
    );
    assert!(input.vendor.is_keep() && input.seller_id.is_keep() && input.product_type.is_keep());
    assert!(input.shipping_profile_slug.is_keep() && input.primary_category_id.is_keep());
    let translations = input.translations.unwrap();
    assert_eq!(translations.len(), 1);
    assert_eq!(translations[0].locale, "ru");
}
