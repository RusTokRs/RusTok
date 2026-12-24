//! Mounted Commerce consumes selected Brand capabilities without a local owner schema.
use async_graphql::{EmptySubscription, Schema};
use rustok_api::{
    AuthContext, HostRuntimeContext, ModuleEffectivePolicyDecisionView,
    ModuleEffectivePolicySelectionSource, ModuleEffectivePolicyView, Permission, TenantContext,
    graphql::GraphqlRuntimeInputs,
    module_policy::{
        ModuleEffectivePolicyReader, ModuleEffectivePolicyReaderError,
        SharedModuleEffectivePolicyReader,
    },
};
use rustok_brand_ports::*;
use rustok_commerce::graphql::{CommerceMutation, CommerceQuery};
use std::sync::Arc;
use uuid::Uuid;

struct Enabled;
#[async_trait::async_trait]
impl ModuleEffectivePolicyReader for Enabled {
    async fn resolve(
        &self,
        _: Uuid,
    ) -> Result<ModuleEffectivePolicyView, ModuleEffectivePolicyReaderError> {
        Ok(ModuleEffectivePolicyView {
            policy_revision: "brand-fixture".into(),
            decisions: ["commerce", "product", "brand"]
                .into_iter()
                .map(|slug| ModuleEffectivePolicyDecisionView {
                    module_slug: slug.into(),
                    enabled: true,
                    selection_source: ModuleEffectivePolicySelectionSource::TenantOverride,
                    policy_revision: "brand-fixture".into(),
                    denial_reasons: Vec::new(),
                })
                .collect(),
        })
    }
}

#[tokio::test]
async fn selected_brand_owner_reads_writes_replay_and_authoritative_absence() {
    use rustok_outbox::SysEventsMigration;
    use sea_orm_migration::{MigrationTrait, MigratorTrait, SchemaManager};
    let owner_db = sea_orm::Database::connect("sqlite::memory:").await.unwrap();
    rustok_brand::migrations::Migrator::up(&owner_db, None)
        .await
        .unwrap();
    SysEventsMigration
        .up(&SchemaManager::new(&owner_db))
        .await
        .unwrap();
    let events = rustok_core::events::TransactionalEventBus::new(Arc::new(
        rustok_outbox::OutboxTransport::new(owner_db.clone()),
    ));
    let selected = Arc::new(rustok_brand::BrandService::new(owner_db).with_event_bus(events, None));
    let read: Arc<dyn BrandCatalogReadPort> = selected.clone();
    let write: Arc<dyn BrandCatalogWritePort> = selected;
    let tenant_id = Uuid::new_v4();
    let user = Uuid::new_v4();
    let tenant = TenantContext {
        id: tenant_id,
        name: "test".into(),
        slug: "test".into(),
        domain: None,
        settings: Default::default(),
        default_locale: "en".into(),
        is_active: true,
    };
    let auth = AuthContext {
        user_id: user,
        session_id: Uuid::new_v4(),
        tenant_id,
        permissions: vec![Permission::PRODUCTS_READ, Permission::PRODUCTS_MANAGE],
        scopes: vec![],
        client_id: None,
        grant_type: "session".into(),
    };
    let db = sea_orm::DatabaseConnection::default();
    let base = HostRuntimeContext::new(db.clone())
        .with_shared_value(SharedModuleEffectivePolicyReader(Arc::new(Enabled)))
        .with_shared_value(read.clone())
        .with_shared_value(write.clone());
    let make = |host: HostRuntimeContext| {
        Schema::build(
            CommerceQuery,
            CommerceMutation::default(),
            EmptySubscription,
        )
        .data(db.clone())
        .data(tenant.clone())
        .data(auth.clone())
        .data(GraphqlRuntimeInputs::new(host))
        .finish()
    };
    let schema = make(
        base.clone()
            .with_shared_value(Some(read))
            .with_shared_value(Some(write)),
    );
    let create = r#"mutation { createBrand(idempotencyKey:"stable",input:{slug:"acme",name:"Acme"}) { id name } }"#;
    let first = schema.execute(create).await;
    assert!(first.errors.is_empty(), "{:?}", first.errors);
    let body = first.data.into_json().unwrap();
    let id = body["createBrand"]["id"].as_str().unwrap();
    let repeat = schema.execute(create).await;
    assert!(repeat.errors.is_empty(), "{:?}", repeat.errors);
    assert_eq!(repeat.data.into_json().unwrap(), body);
    let query = format!(
        r#"{{ brand(id:"{id}") {{ id }} brandBySlug(slug:" ACME ") {{ id }} brands {{ items {{ id }} total }} }}"#
    );
    let response = schema.execute(query.clone()).await;
    assert!(response.errors.is_empty(), "{:?}", response.errors);
    let response = response.data.into_json().unwrap();
    assert_eq!(response["brand"]["id"], id);
    assert_eq!(response["brandBySlug"]["id"], id);
    assert_eq!(response["brands"]["total"], 1);
    let update = format!(
        r#"mutation {{ updateBrand(id:"{id}",idempotencyKey:"update",input:{{name:"Renamed"}}) {{ id name }} }}"#
    );
    let result = schema.execute(update).await;
    assert!(result.errors.is_empty(), "{:?}", result.errors);
    assert_eq!(
        result.data.into_json().unwrap()["updateBrand"]["name"],
        "Renamed"
    );
    let absent = make(
        base.with_shared_value(None::<Arc<dyn BrandCatalogReadPort>>)
            .with_shared_value(None::<Arc<dyn BrandCatalogWritePort>>),
    );
    let missing = absent.execute(query).await;
    assert!(!missing.errors.is_empty());
    let missing = absent.execute(create).await;
    assert!(!missing.errors.is_empty());
    let delete = format!(r#"mutation {{ deleteBrand(id:"{id}",idempotencyKey:"delete") }}"#);
    for _ in 0..2 {
        let result = schema.execute(delete.clone()).await;
        assert!(result.errors.is_empty(), "{:?}", result.errors);
        assert_eq!(result.data.into_json().unwrap()["deleteBrand"], true);
    }
    let replay = schema.execute(create).await;
    assert!(replay.errors.is_empty(), "{:?}", replay.errors);
    assert_eq!(replay.data.into_json().unwrap(), body);
}
