use async_trait::async_trait;
use flex::{
    CreateFieldDefinitionCommand, FieldDefinitionService, FlexModule,
    GenericAttachedFieldDefinitionService,
};
use flex_ports::{
    FlexDonorId, FlexGenericScope, FlexGenericWriteKind,
    SharedFlexGenericAttachedValuesTransactionPort,
};
use rustok_core::{MigrationSource, SecurityContext, UserRole, field_schema::FieldType};
use rustok_outbox::{OutboxModule, OutboxTransport};
use rustok_taxonomy::{
    CreateTaxonomyTermInput, ModuleTermCreateInput, TaxonomyError, TaxonomyModule,
    TaxonomyScopeType, TaxonomyService, TaxonomyTermKind,
    in_process_taxonomy_category_revision_port,
};
use rustok_taxonomy_ports::{TaxonomyCategoryDeleteCleanupPort, verify_category_revision_batch};
use sea_orm::{
    ConnectionTrait, Database, DatabaseBackend, DatabaseConnection, DatabaseTransaction, Statement,
    TransactionTrait,
};
use sea_orm_migration::prelude::SchemaManager;
use serde_json::json;
use std::sync::Arc;
use uuid::Uuid;

async fn setup(db: &DatabaseConnection) {
    if db.get_database_backend() == DatabaseBackend::Postgres {
        // Legacy platform storage prerequisites, identical to the real Flex
        // migration fixture. The actual generic/revision schema uses owner migrations.
        db.execute_unprepared(
            "CREATE TABLE flex_schemas (
             id UUID PRIMARY KEY, tenant_id UUID NOT NULL, slug VARCHAR(64) NOT NULL DEFAULT 'default',
             name VARCHAR(255) NOT NULL DEFAULT 'schema', description TEXT, fields_config JSONB NOT NULL DEFAULT '[]',
             settings JSONB NOT NULL DEFAULT '{}', is_active BOOLEAN NOT NULL DEFAULT true,
             created_at TIMESTAMPTZ NOT NULL DEFAULT CURRENT_TIMESTAMP, updated_at TIMESTAMPTZ NOT NULL DEFAULT CURRENT_TIMESTAMP);
             CREATE TABLE flex_entries (id UUID PRIMARY KEY, tenant_id UUID NOT NULL, schema_id UUID NOT NULL,
             entity_type VARCHAR(64), entity_id UUID, data JSONB NOT NULL DEFAULT '{}', status VARCHAR(32) NOT NULL DEFAULT 'draft',
             created_at TIMESTAMPTZ NOT NULL DEFAULT CURRENT_TIMESTAMP, updated_at TIMESTAMPTZ NOT NULL DEFAULT CURRENT_TIMESTAMP);
             CREATE TABLE flex_entry_localized_values (entry_id UUID NOT NULL, locale VARCHAR(32) NOT NULL,
             tenant_id UUID NOT NULL, data JSONB NOT NULL DEFAULT '{}', created_at TIMESTAMPTZ NOT NULL DEFAULT CURRENT_TIMESTAMP,
             updated_at TIMESTAMPTZ NOT NULL DEFAULT CURRENT_TIMESTAMP, PRIMARY KEY(entry_id,locale));
             CREATE TABLE flex_attached_localized_values (id UUID PRIMARY KEY, tenant_id UUID NOT NULL,
             entity_type VARCHAR(64) NOT NULL, entity_id UUID NOT NULL, field_key VARCHAR(128) NOT NULL, locale VARCHAR(32) NOT NULL,
             value JSONB NOT NULL, created_at TIMESTAMPTZ NOT NULL DEFAULT CURRENT_TIMESTAMP,
             updated_at TIMESTAMPTZ NOT NULL DEFAULT CURRENT_TIMESTAMP, UNIQUE(tenant_id,entity_type,entity_id,field_key,locale));"
        ).await.unwrap();
    }
    let manager = SchemaManager::new(db);
    for migration in OutboxModule
        .migrations()
        .into_iter()
        .chain(FlexModule.migrations())
        .chain(TaxonomyModule.migrations())
    {
        migration
            .up(&manager)
            .await
            .unwrap_or_else(|err| panic!("{}: {err}", migration.name()));
    }
    if !manager
        .has_table("flex_attached_localized_values")
        .await
        .unwrap()
    {
        db.execute_unprepared("CREATE TABLE flex_attached_localized_values (
            id TEXT PRIMARY KEY, tenant_id TEXT NOT NULL, entity_type TEXT NOT NULL, entity_id TEXT NOT NULL,
            field_key TEXT NOT NULL, locale TEXT NOT NULL, value TEXT NOT NULL, created_at TEXT DEFAULT CURRENT_TIMESTAMP,
            updated_at TEXT DEFAULT CURRENT_TIMESTAMP, UNIQUE(tenant_id,entity_type,entity_id,field_key,locale))").await.unwrap();
    }
}
fn admin() -> SecurityContext {
    SecurityContext::new(UserRole::Admin, Some(Uuid::new_v4()))
}
async fn create_category(service: &TaxonomyService, tenant: Uuid, module: Option<&str>) -> Uuid {
    let name = format!("Category {}", Uuid::new_v4());
    if let Some(module) = module {
        let tx = service.database().begin().await.unwrap();
        let id = service
            .create_module_term_in_tx(
                &tx,
                tenant,
                TaxonomyTermKind::Category,
                module,
                ModuleTermCreateInput {
                    locale: "en".into(),
                    name,
                    slug: None,
                    canonical_key: Some(Uuid::new_v4().to_string()),
                },
            )
            .await
            .unwrap();
        tx.commit().await.unwrap();
        id
    } else {
        service
            .create_term(
                tenant,
                admin(),
                CreateTaxonomyTermInput {
                    kind: TaxonomyTermKind::Category,
                    scope_type: TaxonomyScopeType::Global,
                    scope_value: None,
                    locale: "en".into(),
                    name,
                    canonical_key: Some(Uuid::new_v4().to_string()),
                    slug: None,
                    description: None,
                    aliases: vec![],
                },
            )
            .await
            .unwrap()
    }
}
struct Cleanup {
    port: SharedFlexGenericAttachedValuesTransactionPort<DatabaseTransaction>,
    corrupt: bool,
}
#[async_trait]
impl TaxonomyCategoryDeleteCleanupPort<DatabaseTransaction, TaxonomyError> for Cleanup {
    async fn cleanup_in_tx(
        &self,
        tx: &DatabaseTransaction,
        tenant: Uuid,
        category: Uuid,
    ) -> Result<(), TaxonomyError> {
        let scope = FlexGenericScope {
            tenant_id: tenant,
            donor: FlexDonorId("taxonomy.category".into()),
            entity_id: category,
        };
        let mut proof = self
            .port
            .delete_donor_in_tx(tx, &scope)
            .await
            .map_err(|e| TaxonomyError::conflict(e.to_string()))?;
        if self.corrupt {
            proof.scope.entity_id = Uuid::new_v4();
        }
        proof
            .verify(&scope, FlexGenericWriteKind::DeleteDonor, None)
            .map_err(|e| TaxonomyError::conflict(e.to_string()))?;
        Ok(())
    }
}

async fn exercise(db: DatabaseConnection) {
    setup(&db).await;
    let tenant = Uuid::new_v4();
    let other = Uuid::new_v4();
    let taxonomy = TaxonomyService::new(db.clone());
    let category = create_category(&taxonomy, tenant, None).await;
    let blog = create_category(&taxonomy, tenant, Some("blog")).await;
    let product = Uuid::new_v4();
    let tx = db.begin().await.unwrap();
    rustok_taxonomy::sync_module_category_in_tx(
        &tx,
        tenant,
        rustok_taxonomy::SyncModuleCategoryInput {
            category_id: product,
            module_scope: "product".into(),
            canonical_key: format!("product-category-{product}"),
            locale: "en".into(),
            name: "Product category".into(),
            slug: "product-category".into(),
            aliases: vec![],
            description: None,
            parent_id: None,
            position: 0,
            icon_key: None,
            color: None,
        },
    )
    .await
    .unwrap();
    tx.commit().await.unwrap();
    let foreign = create_category(&taxonomy, other, None).await;
    let fields = GenericAttachedFieldDefinitionService::new(
        TAXONOMY_CATEGORY_ENTITY_TYPE,
        Arc::new(OutboxTransport::new(db.clone())),
    );
    for tenant_id in [tenant, other] {
        for (key, localized) in [("badge", false), ("tagline", true)] {
            fields
                .create(
                    &db,
                    tenant_id,
                    None,
                    CreateFieldDefinitionCommand {
                        field_key: key.into(),
                        field_type: FieldType::Text,
                        label: [("en".into(), key.into())].into_iter().collect(),
                        description: None,
                        is_localized: localized,
                        is_required: false,
                        default_value: None,
                        validation: None,
                        position: None,
                    },
                )
                .await
                .unwrap();
        }
    }
    let mut donors = flex_ports::FlexDonorRegistry::default();
    donors
        .declare(flex_ports::FlexDonorDescriptor {
            owner: "taxonomy",
            entity_type: "taxonomy.category",
            resource: None,
            storage: flex_ports::FlexDonorStorage::FlexValues,
            versioned: None,
        })
        .unwrap();
    let storage = flex::in_process_registered_generic_attached_values_transaction_port(donors);
    let owner = in_process_taxonomy_category_revision_port();
    let scope = |tenant_id, entity_id| FlexGenericScope {
        tenant_id,
        entity_id,
        donor: FlexDonorId("taxonomy.category".into()),
    };
    for target in [
        scope(tenant, category),
        scope(tenant, blog),
        scope(tenant, product),
        scope(other, foreign),
    ] {
        let tx = db.begin().await.unwrap();
        let fence = storage.lock_schema_in_tx(&tx, &target).await.unwrap();
        fence.verify(&target).unwrap();
        let mut proof = owner
            .lock_in_tx(&tx, target.tenant_id, target.entity_id)
            .await
            .unwrap();
        proof.verify(target.tenant_id, target.entity_id).unwrap();
        for (locale, payload) in [
            ("en", json!({"badge":"gold","tagline":"Hello"})),
            ("ru", json!({"tagline":"Привет"})),
        ] {
            let changed = storage
                .update_in_tx(&tx, &target, &fence, locale, Some(payload))
                .await
                .unwrap()
                .verify(&target, FlexGenericWriteKind::Update, Some(locale))
                .unwrap();
            assert!(changed);
            let previous = proof.revision;
            proof = owner
                .advance_in_tx(&tx, target.tenant_id, target.entity_id, previous)
                .await
                .unwrap();
            proof
                .verify_advanced(target.tenant_id, target.entity_id, previous)
                .unwrap();
        }
        assert!(
            !storage
                .update_in_tx(
                    &tx,
                    &target,
                    &fence,
                    "ru",
                    Some(json!({"tagline":"Привет"}))
                )
                .await
                .unwrap()
                .verify(&target, FlexGenericWriteKind::Update, Some("ru"))
                .unwrap()
        );
        assert_eq!(
            storage
                .read_on(&tx, &target, "de", "en")
                .await
                .unwrap()
                .verify(&target, "de", "en")
                .unwrap(),
            Some(json!({"badge":"gold","tagline":"Hello"}))
        );
        tx.commit().await.unwrap();
    }
    let canonical = scope(tenant, category);
    // An unqualified hard delete MUST refuse Category even with no Media slots.
    assert!(matches!(
        taxonomy.delete_term(tenant, category, admin()).await,
        Err(TaxonomyError::Conflict(_))
    ));
    // The equivalent generic module-term entry point must also refuse a
    // real Category, even when its media slots are empty.
    let tx = db.begin().await.unwrap();
    assert!(matches!(
        rustok_taxonomy::delete_module_term_in_tx(
            &tx,
            tenant,
            blog,
            &admin(),
            TaxonomyTermKind::Category,
            "blog",
        )
        .await,
        Err(TaxonomyError::Conflict(_))
    ));
    assert_eq!(
        storage
            .read_on(&tx, &scope(tenant, blog), "en", "en")
            .await
            .unwrap()
            .verify(&scope(tenant, blog), "en", "en")
            .unwrap(),
        Some(json!({"badge":"gold","tagline":"Hello"}))
    );
    tx.rollback().await.unwrap();
    let forged = Cleanup {
        port: storage.clone(),
        corrupt: true,
    };
    assert!(
        taxonomy
            .delete_category_with_cleanup(tenant, category, admin(), &forged)
            .await
            .is_err()
    );
    let tx = db.begin().await.unwrap();
    if db.get_database_backend() == DatabaseBackend::Postgres {
        let rolled_back = tx.query_one_raw(Statement::from_sql_and_values(
            DatabaseBackend::Postgres,
            "SELECT COUNT(*) AS count FROM flex_attached_translation_change_journal WHERE tenant_id=$1 AND entity_type=$2 AND entity_id=$3 AND lifecycle='deleted'",
            [tenant.into(),TAXONOMY_CATEGORY_ENTITY_TYPE.into(),category.into()],
        )).await.unwrap().unwrap();
        assert_eq!(rolled_back.try_get::<i64>("", "count").unwrap(), 0);
    }
    let rows = owner.read_on(&tx, tenant, &[category]).await.unwrap();
    verify_category_revision_batch(tenant, &[category], &rows).unwrap();
    assert_eq!(rows.len(), 1);
    assert_eq!(
        storage
            .read_on(&tx, &canonical, "ru", "en")
            .await
            .unwrap()
            .verify(&canonical, "ru", "en")
            .unwrap(),
        Some(json!({"badge":"gold","tagline":"Привет"}))
    );
    tx.rollback().await.unwrap();

    let tx = db.begin().await.unwrap();
    let mut stale = storage.lock_schema_in_tx(&tx, &canonical).await.unwrap();
    owner
        .lock_in_tx(&tx, tenant, category)
        .await
        .unwrap()
        .verify(tenant, category)
        .unwrap();
    stale.generation += 1;
    assert!(
        storage
            .update_in_tx(
                &tx,
                &canonical,
                &stale,
                "ru",
                Some(json!({"tagline":"must not persist"}))
            )
            .await
            .is_err()
    );
    assert_eq!(
        storage
            .read_on(&tx, &canonical, "ru", "en")
            .await
            .unwrap()
            .verify(&canonical, "ru", "en")
            .unwrap(),
        Some(json!({"badge":"gold","tagline":"Привет"}))
    );
    tx.rollback().await.unwrap();

    // Explicit field clear removes values but does NOT remove the Category.
    let tx = db.begin().await.unwrap();
    let blog_scope = scope(tenant, blog);
    let proof = owner.lock_in_tx(&tx, tenant, blog).await.unwrap();
    let changed = storage
        .clear_in_tx(&tx, &blog_scope)
        .await
        .unwrap()
        .verify(&blog_scope, FlexGenericWriteKind::Clear, None)
        .unwrap();
    assert!(changed);
    owner
        .advance_in_tx(&tx, tenant, blog, proof.revision)
        .await
        .unwrap()
        .verify_advanced(tenant, blog, proof.revision)
        .unwrap();
    assert_eq!(
        storage
            .read_on(&tx, &blog_scope, "en", "en")
            .await
            .unwrap()
            .verify(&blog_scope, "en", "en")
            .unwrap(),
        None
    );
    assert!(owner.read_on(&tx, tenant, &[blog]).await.unwrap().len() == 1);
    tx.commit().await.unwrap();

    // Hard delete flows share the same selected cleanup, including module-owned
    // categories. The foreign tenant's Category/fields must remain untouched.
    let cleanup = Cleanup {
        port: storage.clone(),
        corrupt: false,
    };
    taxonomy
        .delete_category_with_cleanup(tenant, category, admin(), &cleanup)
        .await
        .unwrap();
    taxonomy
        .delete_module_category_with_cleanup(tenant, blog, "blog", &cleanup)
        .await
        .unwrap();
    let tx = db.begin().await.unwrap();
    let rows = owner.read_on(&tx, tenant, &[product]).await.unwrap();
    verify_category_revision_batch(tenant, &[product], &rows).unwrap();
    rustok_taxonomy::delete_module_leaf_category_in_tx(
        &tx,
        tenant,
        product,
        "product",
        rows[0].revision,
        &cleanup,
    )
    .await
    .unwrap();
    tx.commit().await.unwrap();
    let tx = db.begin().await.unwrap();
    assert!(
        owner
            .read_on(&tx, tenant, &[category, blog, product])
            .await
            .unwrap()
            .is_empty()
    );
    for id in [category, blog, product] {
        let target = scope(tenant, id);
        assert_eq!(
            storage
                .read_on(&tx, &target, "ru", "en")
                .await
                .unwrap()
                .verify(&target, "ru", "en")
                .unwrap(),
            None
        );
    }
    assert_eq!(
        storage
            .read_on(&tx, &scope(other, foreign), "ru", "en")
            .await
            .unwrap()
            .verify(&scope(other, foreign), "ru", "en")
            .unwrap(),
        Some(json!({"badge":"gold","tagline":"Привет"}))
    );
    if db.get_database_backend() == DatabaseBackend::Postgres {
        for id in [category, blog, product] {
            let revision =
                flex::flex_attached_translation_deleted_revision(TAXONOMY_CATEGORY_ENTITY_TYPE, id)
                    .unwrap();
            let tombstone=tx.query_one_raw(Statement::from_sql_and_values(DatabaseBackend::Postgres,
                "SELECT resource_revision FROM flex_attached_translation_change_journal WHERE tenant_id=$1 AND entity_type=$2 AND entity_id=$3 AND lifecycle='deleted'",
                [tenant.into(),TAXONOMY_CATEGORY_ENTITY_TYPE.into(),id.into()])).await.unwrap().unwrap();
            assert_eq!(
                tombstone
                    .try_get::<String>("", "resource_revision")
                    .unwrap(),
                revision
            );
        }
    }
    tx.rollback().await.unwrap();
}

#[tokio::test]
async fn selected_category_contract_sqlite() {
    exercise(Database::connect("sqlite::memory:").await.unwrap()).await;
}

#[tokio::test]
#[ignore = "requires isolated PostgreSQL database"]
async fn selected_category_contract_postgres() {
    exercise(
        Database::connect(std::env::var("RUSTOK_CATEGORY_FLEX_TEST_DATABASE_URL").unwrap())
            .await
            .unwrap(),
    )
    .await;
}

const TAXONOMY_CATEGORY_ENTITY_TYPE: &str = "taxonomy.category";
