use std::{sync::Arc, time::Duration};

use flex::{
    FlexVersionedAttachedSchemaReadPort, FlexVersionedSchemaReadService, FlexVersionedSchemaTables,
};
use flex_ports::grpc::{FlexAttachedSchemaGrpcService, GrpcFlexAttachedSchemaProvider};
use rustok_api::{PortActor, PortContext, PortError, PortErrorKind};
use rustok_events::{ContractEventPayload, DomainEvent, EventEnvelope, ProductIndexRefreshEvent};
use rustok_outbox::OutboxRelay;
use rustok_outbox_storage::{OutboxTransport, SysEvents, TransactionalEventBus};
use rustok_product::{
    migrations::m20261116_000042_add_product_flex_schema_projection::Migration,
    services::flex_schema_projection::{
        ProductFlexSchemaApplyOutcome::*, ProductFlexSchemaProjection,
    },
};
use rustok_product_ports::{
    FilteredPublishedProductsRequest, LegacyStorefrontHttpProductsRequest,
    LegacyStorefrontProductsRequest, ProductAttachedValuesWritePort, ProductAttributeFilter,
    ProductCatalogReadPort, ProductStorefrontHttpReadPort, StorefrontCatalogFacetsRequest,
    StorefrontProductListQuery,
    grpc::{
        GrpcProductCatalogCommandProvider, GrpcProductCatalogReadProvider,
        ProductCatalogGrpcBearerToken,
    },
};
use rustok_test_utils::{
    MockEventTransport,
    postgres_fixture::{PostgresChild, PostgresDatabase, with_postgres_databases},
    unique_postgres_database_name,
};
use sea_orm::{ConnectionTrait, Database, DatabaseBackend, DatabaseConnection, TransactionTrait};
use sea_orm_migration::{MigrationTrait, SchemaManager};
use uuid::Uuid;

mod definitions {
    rustok_core::define_field_definitions_entity!("product_field_definitions");
}

fn context(tenant_id: Uuid) -> PortContext {
    PortContext::new(
        tenant_id.to_string(),
        PortActor::system(),
        "en",
        "test-flex-projection",
    )
    .with_deadline(Duration::from_secs(5))
}

async fn verify_projection(
    source: DatabaseConnection,
    target: DatabaseConnection,
    standalone_fixtures: Option<(&PostgresDatabase, &PostgresDatabase)>,
) -> Result<(), Box<dyn std::error::Error + Send + Sync>> {
    let tenant = Uuid::new_v4();
    let other_tenant = Uuid::new_v4();
    use sea_orm::{ActiveModelTrait, Schema, Set};
    let source_manager = SchemaManager::new(&source);
    source_manager
        .create_table(
            Schema::new(source.get_database_backend())
                .create_table_from_entity(definitions::Entity),
        )
        .await?;
    flex::cache_generation::create_field_definition_cache_generation_table(&source_manager).await?;
    let legacy_trigger = rustok_product::migrations::migrations()
        .into_iter()
        .find(|migration| {
            migration.name() == "m20260716_000002_add_product_field_cache_generation_trigger"
        })
        .expect("Product must retain the shared-profile trigger migration");
    legacy_trigger.up(&source_manager).await?;
    let now = chrono::Utc::now();
    definitions::ActiveModel {
        id: Set(Uuid::new_v4()),
        tenant_id: Set(tenant),
        field_key: Set("tagline".into()),
        field_type: Set("text".into()),
        label: Set(serde_json::json!({"en": "Tagline", "ru": "Слоган"})),
        description: Set(Some(serde_json::json!({"en": "Public description"}))),
        is_localized: Set(true),
        is_required: Set(false),
        default_value: Set(Some(serde_json::json!("New product"))),
        validation: Set(None),
        position: Set(0),
        is_active: Set(true),
        created_at: Set(now.into()),
        updated_at: Set(now.into()),
    }
    .insert(&source)
    .await?;
    assert_eq!(cache_generation(&source).await?, 1);

    let target_manager = SchemaManager::new(&target);
    Migration.up(&source_manager).await?;
    Migration.up(&target_manager).await?;
    assert!(
        !target_manager
            .has_table("product_field_definitions")
            .await?
    );
    assert!(
        !target_manager
            .has_table("flex_product_attached_schema_revisions")
            .await?
    );

    let owner = Arc::new(FlexVersionedSchemaReadService::new(
        source.clone(),
        FlexVersionedSchemaTables::new(
            "product",
            "product_field_definitions",
            "flex_product_attached_schema_revisions",
        )?,
    ));
    owner.verify_storage().await?;
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await?;
    let endpoint = format!("http://{}", listener.local_addr()?);
    let token = "flex-fixture-token";
    let service = FlexAttachedSchemaGrpcService::new(
        owner.clone(),
        token,
        [tenant, other_tenant],
        ["product".into()],
    )?
    .into_server();
    let mut task = tokio::task::JoinSet::new();
    task.spawn(
        tonic::transport::Server::builder()
            .add_service(service)
            .serve_with_incoming(tokio_stream::wrappers::TcpListenerStream::new(listener)),
    );
    let provider = GrpcFlexAttachedSchemaProvider::new(&endpoint, token, true)?;
    let unauthorized = GrpcFlexAttachedSchemaProvider::new(&endpoint, "wrong-token", true)?;
    let error = unauthorized
        .read_versioned_attached_schema(context(tenant), "product")
        .await
        .unwrap_err();
    assert_eq!(error.kind, PortErrorKind::Forbidden);
    let error = provider
        .read_versioned_attached_schema(context(Uuid::new_v4()), "product")
        .await
        .unwrap_err();
    assert_eq!(error.kind, PortErrorKind::Forbidden);
    let error = provider
        .read_versioned_attached_schema(context(tenant), "other")
        .await
        .unwrap_err();
    assert_eq!(error.kind, PortErrorKind::Forbidden);

    let store = ProductFlexSchemaProjection::new(target.clone());
    let initial = provider
        .read_versioned_attached_schema(context(tenant), "product")
        .await?;
    assert_eq!(
        initial,
        owner
            .read_versioned_attached_schema(context(tenant), "product")
            .await?
    );
    assert_eq!(initial.revision, 0);
    assert_eq!(initial.schema.definitions.len(), 1);
    assert_eq!(store.refresh(context(tenant), &provider).await?, Advanced);
    assert_eq!(store.refresh(context(tenant), &provider).await?, Replay);

    let txn = source.begin().await?;
    txn.execute_unprepared("UPDATE product_field_definitions SET position = 4")
        .await?;
    txn.rollback().await?;
    assert_eq!(cache_generation(&source).await?, 1);
    assert_eq!(
        provider
            .read_versioned_attached_schema(context(tenant), "product")
            .await?,
        initial
    );

    source
        .execute_unprepared("UPDATE product_field_definitions SET position = 3")
        .await?;
    assert_eq!(cache_generation(&source).await?, 2);
    let reordered = provider
        .read_versioned_attached_schema(context(tenant), "product")
        .await?;
    assert_eq!(reordered.revision, 1);
    assert_eq!(reordered.schema.definitions[0].position, 3);
    assert_eq!(store.refresh(context(tenant), &provider).await?, Advanced);
    assert_eq!(store.apply(tenant, initial.clone()).await?, Stale);
    assert!(store.apply(other_tenant, reordered.clone()).await.is_err());
    let mut conflicting = reordered.clone();
    conflicting.schema.definitions[0].position = 5;
    assert_eq!(
        store.apply(tenant, conflicting).await.unwrap_err().code,
        "product.flex_schema_revision_conflict"
    );
    assert_eq!(store.apply(tenant, reordered).await?, Replay);

    legacy_trigger.down(&source_manager).await?;
    if source.get_database_backend() == DatabaseBackend::Postgres {
        source
            .execute_unprepared("TRUNCATE product_field_definitions")
            .await?;
    } else {
        source
            .execute_unprepared("DELETE FROM product_field_definitions")
            .await?;
    }
    assert_eq!(cache_generation(&source).await?, 2);
    let removed = provider
        .read_versioned_attached_schema(context(tenant), "product")
        .await?;
    assert_eq!(removed.revision, 2);
    assert!(removed.schema.definitions.is_empty());
    assert_eq!(store.apply(tenant, removed).await?, Advanced);
    let untouched = provider
        .read_versioned_attached_schema(context(other_tenant), "product")
        .await?;
    assert_eq!(untouched.revision, 0);
    assert!(untouched.schema.definitions.is_empty());
    assert_eq!(store.apply(other_tenant, untouched).await?, Advanced);

    if cfg!(feature = "service")
        && let Some((source_fixture, target_fixture)) = standalone_fixtures
    {
        let binary = option_env!("CARGO_BIN_EXE_rustok-product-catalog-service")
            .ok_or("Product service binary unavailable for the refresh test")?;
        verify_standalone_refresh(
            binary,
            (source_fixture, target_fixture),
            &source,
            &target,
            &endpoint,
            token,
            tenant,
        )
        .await?;
    }

    task.abort_all();
    assert!(task.join_next().await.unwrap().unwrap_err().is_cancelled());
    Migration.down(&target_manager).await?;
    Migration.down(&source_manager).await?;
    assert!(
        !target_manager
            .has_table("product_flex_schema_projections")
            .await?
    );
    assert!(
        !source_manager
            .has_table("flex_product_attached_schema_revisions")
            .await?
    );
    source
        .execute_unprepared("DELETE FROM product_field_definitions")
        .await?;
    Ok(())
}

async fn cache_generation(db: &DatabaseConnection) -> Result<i64, sea_orm::DbErr> {
    let row = db
        .query_one_raw(sea_orm::Statement::from_string(
            db.get_database_backend(),
            "SELECT generation FROM flex_field_definition_cache_generation WHERE id = 1",
        ))
        .await?
        .expect("shared cache generation row must exist");
    row.try_get("", "generation")
}

struct FixtureProductFlexAdmission;

#[async_trait::async_trait]
impl rustok_product::services::catalog::ProductAttachedValuesWriteAdmission
    for FixtureProductFlexAdmission
{
    async fn admit_in_transaction(
        &self,
        _db: &DatabaseConnection,
        _transaction: &sea_orm::DatabaseTransaction,
        _tenant_id: Uuid,
        _authoring_locale: Option<&str>,
    ) -> Result<(), PortError> {
        Ok(())
    }
}

async fn verify_standalone_refresh(
    binary: &str,
    (source_fixture, target_fixture): (&PostgresDatabase, &PostgresDatabase),
    source: &DatabaseConnection,
    target: &DatabaseConnection,
    endpoint: &str,
    token: &str,
    tenant: Uuid,
) -> Result<(), Box<dyn std::error::Error + Send + Sync>> {
    let target_url = target_fixture.url();
    use rustok_product::{
        entities::{Product, ProductVariant, product, product_image, product_translation},
        migrations::m20261116_000041_move_product_attached_localized_values::Migration as ValuesMigration,
    };
    use sea_orm::{ActiveModelTrait, Schema, Set};
    let manager = SchemaManager::new(target);
    let schema = Schema::new(target.get_database_backend());
    manager
        .create_type(
            schema
                .create_enum_from_active_enum::<rustok_product::entities::product::ProductStatus>()
                .ok_or("PostgreSQL Product status enum unavailable")?,
        )
        .await?;
    manager
        .create_table(schema.create_table_from_entity(Product))
        .await?;
    manager
        .create_table(schema.create_table_from_entity(ProductVariant))
        .await?;
    manager
        .create_table(schema.create_table_from_entity(product_translation::Entity))
        .await?;
    manager
        .create_table(schema.create_table_from_entity(product_image::Entity))
        .await?;
    // The current Variant entity includes the column created by the historical migration.
    // Set up its predecessor schema so the migration can install the index revision trigger.
    target
        .execute_unprepared(
            "CREATE UNIQUE INDEX uq_products_tenant_id ON products (tenant_id, id);
             ALTER TABLE product_variants DROP COLUMN index_revision;",
        )
        .await?;
    ValuesMigration.up(&manager).await?;
    rustok_outbox_storage::SysEventsMigration
        .up(&manager)
        .await?;
    let migrations = rustok_product::migrations::migrations();
    for name in [
        "m20260711_000004_normalize_product_channel_visibility",
        "m20260730_000001_add_product_index_revision",
        "m20260730_000002_add_product_variant_index_revision",
        "m20260731_000004_add_product_index_tombstones",
        "m20260806_000005_add_product_index_locale_refresh_ledger",
        "m20260806_000006_add_product_variant_index_refresh_ledger",
        "m20260806_000007_add_product_index_refresh_relay_cursors",
        "m20260907_000022_add_product_translation_change_journal",
        "m20260908_000023_add_product_variant_translation_change_journal",
        "m20260909_000025_add_product_image_translation_change_journal",
        "m20261116_000043_order_product_index_refresh_ledger_commits",
        "m20261202_000050_enforce_product_channel_visibility",
        "m20261203_000051_create_product_index_refresh_causes",
        "m20261228_000056_create_product_publication_days",
    ] {
        migrations
            .iter()
            .find(|migration| migration.name() == name)
            .unwrap_or_else(|| panic!("missing migration {name}"))
            .up(&manager)
            .await?;
    }
    verify_index_ledger_commit_order(target).await?;
    let embedded_product = Uuid::new_v4();
    let remote_product = Uuid::new_v4();
    let now = chrono::Utc::now();
    for id in [embedded_product, remote_product] {
        product::ActiveModel {
            id: Set(id),
            tenant_id: Set(tenant),
            status: Set(product::ProductStatus::Draft),
            metadata: Set(serde_json::json!({})),
            revision: Set(1),
            created_at: Set(now.into()),
            updated_at: Set(now.into()),
            ..Default::default()
        }
        .insert(target)
        .await?;
        product_translation::ActiveModel {
            id: Set(Uuid::new_v4()),
            tenant_id: Set(tenant),
            product_id: Set(id),
            locale: Set("en".into()),
            title: Set("Fixture".into()),
            handle: Set(id.to_string()),
            ..Default::default()
        }
        .insert(target)
        .await?;
    }
    target
        .execute_unprepared("DELETE FROM product_flex_schema_projections")
        .await?;

    let mut command = service_command(binary);
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await?;
    let bind = listener.local_addr()?;
    drop(listener);
    let actor = Uuid::new_v4();
    let attached_token = "catalog-attached-fixture";
    command
        .env("RUSTOK_PRODUCT_CATALOG_DATABASE_URL", target_url)
        .env("RUSTOK_PRODUCT_CATALOG_SERVICE_BIND", bind.to_string())
        .env(
            "RUSTOK_PRODUCT_CATALOG_SERVICE_ALLOW_INSECURE_LOOPBACK",
            "true",
        )
        .env(
            "RUSTOK_PRODUCT_CATALOG_GRPC_BEARER_TOKEN",
            "catalog-fixture",
        )
        .env(
            "RUSTOK_PRODUCT_CATALOG_TRUSTED_SERVICE_ACTOR",
            "test.catalog",
        )
        .env("RUSTOK_PRODUCT_USE_FLEX_SCHEMA_PROJECTION", "true")
        .env("RUSTOK_PRODUCT_FLEX_SCHEMA_GRPC_ENDPOINT", endpoint)
        .env("RUSTOK_FLEX_PRODUCT_SCHEMA_GRPC_BEARER_TOKEN", token)
        .env("RUSTOK_PRODUCT_FLEX_SCHEMA_TENANTS", tenant.to_string())
        .env("RUSTOK_PRODUCT_FLEX_SCHEMA_REFRESH_SECONDS", "1")
        .env("RUSTOK_PRODUCT_FLEX_SCHEMA_ALLOW_INSECURE_LOOPBACK", "true")
        .env(
            "RUSTOK_PRODUCT_CATALOG_COMMAND_GRPC_BEARER_TOKEN",
            "catalog-command-fixture",
        )
        .env("RUSTOK_PRODUCT_CATALOG_COMMAND_ACTOR_ID", actor.to_string())
        .env(
            "RUSTOK_PRODUCT_ATTACHED_VALUES_READ_GRPC_BEARER_TOKEN",
            "catalog-attached-read-fixture",
        )
        .env(
            "RUSTOK_PRODUCT_ATTACHED_VALUES_WRITE_GRPC_BEARER_TOKEN",
            attached_token,
        );
    let mut child = target_fixture.spawn_child(&mut command)?;
    wait_for_revision(&child, target, tenant, 2).await?;
    source.execute_raw(sea_orm::Statement::from_sql_and_values(
        source.get_database_backend(),
        "INSERT INTO product_field_definitions (id, tenant_id, field_key, field_type, label, is_localized, is_required, position, is_active, created_at, updated_at)
         VALUES ($1, $2, 'badge', 'text', '{\"en\":\"Badge\"}', false, false, 0, true, now(), now())",
        [Uuid::new_v4().into(), tenant.into()],
    )).await?;
    wait_for_revision(&child, target, tenant, 3).await?;

    let mut write_context = context(tenant).with_idempotency_key("remote-write");
    write_context.actor = PortActor::service(actor.to_string());
    let patch = Some(serde_json::json!({"badge": "gold"}));
    let embedded = rustok_product::services::CatalogService::new(
        target.clone(),
        TransactionalEventBus::new(Arc::new(OutboxTransport::new(target.clone()))),
    )
    .with_projected_flex_schema()
    .with_attached_values_write_admission(Arc::new(FixtureProductFlexAdmission));
    let embedded_context = write_context.clone().with_idempotency_key("embedded-write");
    assert_eq!(
        embedded
            .update_attached_values(embedded_context.clone(), embedded_product, patch.clone())
            .await?,
        patch
    );
    assert_eq!(
        embedded
            .update_attached_values(embedded_context, embedded_product, patch.clone())
            .await?,
        patch
    );

    let taxonomy = start_taxonomy_service(source, source_fixture, tenant).await?;
    let commerce_host = std::env::var_os("RUSTOK_PRODUCT_TEST_COMMERCE_HOST_BIN");
    if commerce_host.is_some() && taxonomy.is_none() {
        return Err("The Commerce host test requires RUSTOK_TAXONOMY_TEST_SERVICE_BIN".into());
    }
    let term_id = taxonomy
        .as_ref()
        .map_or_else(Uuid::new_v4, |service| service.term_id);
    let catalog_endpoint = tonic::transport::Endpoint::from_shared(format!("http://{bind}"))?;
    let tagged_lists = verify_standalone_storefront_lists(
        target,
        &embedded,
        catalog_endpoint.clone(),
        tenant,
        term_id,
    )
    .await?;
    let auth = ProductCatalogGrpcBearerToken::new(attached_token)?;
    let remote = GrpcProductCatalogCommandProvider::connect(catalog_endpoint.clone())
        .await?
        .with_attached_values_authentication(auth.clone());
    assert_eq!(
        remote
            .update_attached_values(write_context.clone(), remote_product, patch.clone())
            .await
            .expect_err("A schema projection is not a module lifecycle authority")
            .kind,
        PortErrorKind::Unavailable
    );
    // Seed a second admitted owner write to retain the worker backlog/dispatch proof.
    assert_eq!(
        embedded
            .update_attached_values(
                write_context
                    .clone()
                    .with_idempotency_key("embedded-second-product"),
                remote_product,
                patch.clone(),
            )
            .await?,
        patch
    );
    child.terminate().await?;
    if let Some(taxonomy) = &taxonomy {
        command
            .env("RUSTOK_PRODUCT_TAXONOMY_GRPC_ENDPOINT", &taxonomy.endpoint)
            .env(
                "RUSTOK_PRODUCT_TAXONOMY_GRPC_ALLOW_INSECURE_LOOPBACK",
                "true",
            )
            .env(
                "RUSTOK_TAXONOMY_TERM_NAMES_GRPC_BEARER_TOKEN",
                TAXONOMY_TEST_TOKEN,
            )
            .env(
                "RUSTOK_TAXONOMY_PRODUCT_CATEGORY_PARENTS_GRPC_BEARER_TOKEN",
                TAXONOMY_PARENTS_TEST_TOKEN,
            );
    }
    command
        .env("RUSTOK_PRODUCT_INDEX_REFRESH_TENANTS", tenant.to_string())
        .env("RUSTOK_PRODUCT_INDEX_REFRESH_POLL_MS", "100");
    child = target_fixture.spawn_child(&mut command)?;
    let reopened = tokio::time::timeout(Duration::from_secs(10), async {
        loop {
            if let Ok(provider) =
                GrpcProductCatalogCommandProvider::connect(catalog_endpoint.clone()).await
            {
                break provider;
            }
            tokio::time::sleep(Duration::from_millis(50)).await;
        }
    })
    .await?
    .with_attached_values_authentication(auth);
    assert_eq!(
        reopened
            .delete_attached_values(write_context, remote_product)
            .await
            .expect_err("Standalone restart must not bypass owner admission")
            .kind,
        PortErrorKind::Unavailable
    );
    if let Some(taxonomy) = taxonomy {
        let provider = GrpcProductCatalogReadProvider::connect(catalog_endpoint)
            .await?
            .with_bearer_token("catalog-fixture")?;
        tagged_lists.check(&provider, tenant, true).await?;
        let facet =
            seed_standalone_facet(target, tenant, tagged_lists.product_id, taxonomy.categories)
                .await?;
        verify_standalone_facet_sql_deadline(target, source, &provider, tenant, &facet).await?;
        if let Some(host) = commerce_host.as_deref() {
            tagged_lists
                .check_mounted(
                    target_fixture,
                    host,
                    &format!("http://{bind}"),
                    tenant,
                    taxonomy.categories[0],
                    true,
                )
                .await?;
        }
        taxonomy.child.terminate().await?;
        tagged_lists.check(&provider, tenant, false).await?;
        let scope = context(tenant).with_channel("web");
        let error = provider
            .load_storefront_catalog_facets(scope.clone(), facet.clone())
            .await
            .expect_err("a scoped facet must not ignore a standalone Taxonomy outage");
        assert_eq!(error.kind, PortErrorKind::Unavailable);
        let mut categoryless = facet;
        categoryless.query.category_id = None;
        let counts = provider
            .load_storefront_catalog_facets(scope, categoryless)
            .await?;
        assert_eq!(counts.len(), 1);
        assert_eq!(counts[0].total_products, 2);
        write_storefront_evidence("PRODUCT_STOREFRONT_FACET_TAXONOMY_OUTAGE_OK")?;
        if let Some(host) = commerce_host.as_deref() {
            tagged_lists
                .check_mounted(
                    target_fixture,
                    host,
                    &format!("http://{bind}"),
                    tenant,
                    taxonomy.categories[0],
                    false,
                )
                .await?;
        }
    }
    use sea_orm::{ColumnTrait, EntityTrait, PaginatorTrait, QueryFilter};
    tokio::time::timeout(Duration::from_secs(10), async {
        loop {
            let published = SysEvents::find()
                .filter(
                    rustok_outbox_storage::entity::Column::EventType
                        .eq(rustok_product::PRODUCT_INDEX_LOCALE_REFRESH_REQUESTED_EVENT_TYPE),
                )
                .count(target)
                .await?;
            if published >= 2 {
                break Ok::<_, sea_orm::DbErr>(());
            }
            tokio::time::sleep(Duration::from_millis(50)).await;
        }
    })
    .await??;
    child.terminate().await?;
    assert_written_once_and_dispatched(target, tenant, [embedded_product, remote_product]).await?;
    Ok(())
}

const TAXONOMY_TEST_TOKEN: &str = "standalone-taxonomy-fixture";
const TAXONOMY_PARENTS_TEST_TOKEN: &str = "standalone-taxonomy-parents-fixture";

struct TaxonomyProcess {
    child: PostgresChild,
    endpoint: String,
    term_id: Uuid,
    categories: [Uuid; 2],
}

fn service_command(binary: impl AsRef<std::ffi::OsStr>) -> tokio::process::Command {
    let mut command = tokio::process::Command::new(binary);
    for (key, _) in std::env::vars_os() {
        if key.to_string_lossy().starts_with("RUSTOK_") {
            command.env_remove(key);
        }
    }
    command.kill_on_drop(true);
    command
}

async fn start_taxonomy_service(
    db: &DatabaseConnection,
    fixture: &PostgresDatabase,
    tenant: Uuid,
) -> Result<Option<TaxonomyProcess>, Box<dyn std::error::Error + Send + Sync>> {
    use rustok_core::MigrationSource;
    use rustok_taxonomy::{
        ModuleTermCreateInput, TaxonomyModule, TaxonomyService, TaxonomyTermKind,
    };

    let Some(binary) = std::env::var_os("RUSTOK_TAXONOMY_TEST_SERVICE_BIN") else {
        return Ok(None);
    };
    let manager = SchemaManager::new(db);
    for migration in rustok_outbox::OutboxModule
        .migrations()
        .into_iter()
        .chain(TaxonomyModule.migrations())
    {
        migration.up(&manager).await?;
    }
    let owner = TaxonomyService::new(db.clone());
    let transaction = db.begin().await?;
    let term_id = owner
        .create_module_term_in_tx(
            &transaction,
            tenant,
            TaxonomyTermKind::Tag,
            "product",
            ModuleTermCreateInput {
                locale: "en".into(),
                name: "Remote tag".into(),
                slug: Some("remote-tag".into()),
                canonical_key: Some("remote-tag".into()),
            },
        )
        .await?;
    let categories = [Uuid::new_v4(), Uuid::new_v4()];
    for (id, code, parent_id) in [
        (categories[0], "facet-root", None),
        (categories[1], "facet-child", Some(categories[0])),
    ] {
        rustok_taxonomy::sync_module_category_in_tx(
            &transaction,
            tenant,
            rustok_taxonomy::SyncModuleCategoryInput {
                category_id: id,
                module_scope: "product".into(),
                canonical_key: format!("product-category-{id}"),
                locale: "en".into(),
                name: code.into(),
                slug: code.into(),
                aliases: Vec::new(),
                description: None,
                parent_id,
                position: 0,
                icon_key: None,
                color: None,
            },
        )
        .await?;
    }
    transaction.commit().await?;

    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await?;
    let bind = listener.local_addr()?;
    drop(listener);
    let mut command = service_command(binary);
    command
        .env("RUSTOK_TAXONOMY_DATABASE_URL", fixture.url())
        .env("RUSTOK_TAXONOMY_SERVICE_BIND", bind.to_string())
        .env("RUSTOK_TAXONOMY_SERVICE_ALLOW_INSECURE_LOOPBACK", "true")
        .env(
            "RUSTOK_TAXONOMY_TERM_NAMES_GRPC_BEARER_TOKEN",
            TAXONOMY_TEST_TOKEN,
        )
        .env(
            "RUSTOK_TAXONOMY_TERM_NAMES_GRPC_TENANTS",
            tenant.to_string(),
        )
        .env(
            "RUSTOK_TAXONOMY_PRODUCT_CATEGORY_PARENTS_GRPC_BEARER_TOKEN",
            TAXONOMY_PARENTS_TEST_TOKEN,
        );
    let child = fixture.spawn_child(&mut command)?;
    tokio::time::timeout(Duration::from_secs(10), async {
        loop {
            if let Some(status) = child.try_wait().await? {
                return Err(std::io::Error::other(format!(
                    "Taxonomy service exited before binding: {status}"
                )));
            }
            if tokio::net::TcpStream::connect(bind).await.is_ok() {
                return Ok::<_, std::io::Error>(());
            }
            tokio::time::sleep(Duration::from_millis(50)).await;
        }
    })
    .await??;
    Ok(Some(TaxonomyProcess {
        child,
        endpoint: format!("http://{bind}"),
        term_id,
        categories,
    }))
}

async fn seed_standalone_facet(
    db: &DatabaseConnection,
    tenant: Uuid,
    product: Uuid,
    [root, child]: [Uuid; 2],
) -> Result<StorefrontCatalogFacetsRequest, Box<dyn std::error::Error + Send + Sync>> {
    // The subprocess fixture deliberately uses a minimal Product schema.
    // Only Taxonomy has ancestry; Product supplies the category identities.
    let attribute = Uuid::new_v4();
    db.execute_unprepared(&format!(
        r#"
CREATE TABLE catalog_categories (id uuid PRIMARY KEY, tenant_id uuid, kind text, deleted_at timestamptz);
CREATE TABLE product_attributes (
    id uuid PRIMARY KEY, tenant_id uuid, code text, value_type text, scope text,
    is_localized boolean, is_filterable boolean, archived_at timestamptz
);
CREATE TABLE product_attribute_translations (attribute_id uuid, locale text, label text, facet_label text);
CREATE TABLE product_attribute_values (
    id uuid PRIMARY KEY, tenant_id uuid, product_id uuid, attribute_id uuid, value_boolean boolean, detached_at timestamptz
);
INSERT INTO catalog_categories (id, tenant_id, kind) VALUES
    ('{root}', '{tenant}', 'structural'), ('{child}', '{tenant}', 'structural');
UPDATE products SET primary_category_id = '{child}' WHERE tenant_id = '{tenant}' AND id = '{product}';
INSERT INTO product_attributes (id, tenant_id, code, value_type, scope, is_localized, is_filterable)
VALUES ('{attribute}', '{tenant}', 'featured', 'boolean', 'product', false, true);
INSERT INTO product_attribute_translations (attribute_id, locale, label)
VALUES ('{attribute}', 'en', 'Featured');
INSERT INTO product_attribute_values (id, tenant_id, product_id, attribute_id, value_boolean)
SELECT gen_random_uuid(), tenant_id, id, '{attribute}', id = '{product}'
  FROM products WHERE tenant_id = '{tenant}' AND status = 'active';
"#
    ))
    .await?;
    let mut query = StorefrontProductListQuery::default().with_pagination(1, 1);
    query.category_id = Some(root);
    query.attribute_filters.push(ProductAttributeFilter {
        code: "featured".into(),
        value: "false".into(),
    });
    Ok(StorefrontCatalogFacetsRequest {
        brand_id: None,
        locale: Some("en".into()),
        fallback_locale: Some("en".into()),
        public_channel_slug: Some("web".into()),
        query,
        facet_codes: vec!["featured".into()],
    })
}

async fn verify_standalone_facet_sql_deadline(
    product_db: &DatabaseConnection,
    taxonomy_db: &DatabaseConnection,
    provider: &dyn ProductCatalogReadPort,
    tenant: Uuid,
    request: &StorefrontCatalogFacetsRequest,
) -> Result<(), Box<dyn std::error::Error + Send + Sync>> {
    let context = context(tenant).with_channel("web");
    let baseline = provider
        .load_storefront_catalog_facets(context.clone(), request.clone())
        .await?;
    assert_eq!(baseline.len(), 1);
    assert_eq!(baseline[0].label, "Featured");
    assert_eq!(baseline[0].total_products, 1);
    assert_eq!(baseline[0].values.len(), 1);
    assert_eq!(baseline[0].values[0].value, "true");
    assert_eq!(baseline[0].values[0].count, 1);

    for (db, table) in [
        (taxonomy_db, "taxonomy_category_hierarchy"),
        (product_db, "product_attribute_values"),
    ] {
        let blocker = db.begin().await?;
        blocker
            .execute_unprepared(&format!("LOCK TABLE {table} IN ACCESS EXCLUSIVE MODE"))
            .await?;
        let waiting = || async {
            let row = db.query_one_raw(sea_orm::Statement::from_sql_and_values(
                DatabaseBackend::Postgres,
                "SELECT EXISTS (
                    SELECT 1 FROM pg_locks
                    WHERE database = (SELECT oid FROM pg_database WHERE datname = current_database())
                      AND relation = to_regclass($1) AND NOT granted
                ) AS waiting",
                [table.into()],
            ))
            .await?
            .ok_or_else(|| sea_orm::DbErr::Custom("missing facet lock observation".into()))?;
            row.try_get::<bool>("", "waiting")
        };
        let observed = async {
            while !waiting().await? {
                tokio::time::sleep(Duration::from_millis(5)).await;
            }
            Ok::<_, sea_orm::DbErr>(())
        };
        let (result, observed) = tokio::time::timeout(Duration::from_secs(4), async {
            tokio::join!(
                provider.load_storefront_catalog_facets(
                    context.clone().with_deadline(Duration::from_secs(1)),
                    request.clone(),
                ),
                observed,
            )
        })
        .await?;
        observed?;
        let error = result.expect_err("blocked standalone facet must not return counts");
        assert_eq!(error.kind, PortErrorKind::Timeout, "{table}");
        assert!(
            !waiting().await?,
            "{table}: backend still waiting after timeout"
        );
        blocker.rollback().await?;
        assert_eq!(
            provider
                .load_storefront_catalog_facets(context.clone(), request.clone())
                .await?,
            baseline,
            "{table}: facet counts changed after recovery",
        );
    }
    write_storefront_evidence("PRODUCT_STOREFRONT_FACET_SQL_CANCELLATION_OK")?;
    Ok(())
}

struct TaggedStorefrontLists {
    product_id: Uuid,
    http: LegacyStorefrontHttpProductsRequest,
    graphql: LegacyStorefrontProductsRequest,
}

impl TaggedStorefrontLists {
    async fn check(
        &self,
        provider: &GrpcProductCatalogReadProvider,
        tenant: Uuid,
        available: bool,
    ) -> Result<(), PortError> {
        let context = context(tenant).with_channel("web");
        use rustok_product_ports::{
            ProductStorefrontTagHydrationRequest, ProductStorefrontTagReadPort,
        };
        let batch = ProductStorefrontTagHydrationRequest {
            product_ids: vec![self.product_id],
            fallback_locale: "en".into(),
        };
        let hydration = provider
            .hydrate_storefront_product_tags(context.clone(), batch.clone())
            .await;
        if available {
            let item = hydration?.items.remove(0);
            assert_eq!(item.product_id, self.product_id);
            assert_eq!(item.tags, ["Remote tag"]);
        } else {
            assert_eq!(
                hydration
                    .expect_err("Taxonomy outage must fail the tag batch")
                    .kind,
                PortErrorKind::Unavailable
            );
        }
        let hidden = provider
            .hydrate_storefront_product_tags(context.clone().with_channel("retail"), batch)
            .await
            .expect_err("selected Product must still be visible on the trusted storefront");
        assert_eq!(hidden.code, "product.storefront_tag_scope_changed");

        for response in [
            provider
                .list_legacy_storefront_http_products(context.clone(), self.http.clone())
                .await,
            provider
                .list_legacy_storefront_products(context, self.graphql.clone())
                .await,
        ] {
            if available {
                let page = response?;
                assert_eq!(page.items.len(), 1);
                assert_eq!(page.items[0].tags, ["Remote tag"]);
            } else {
                let error = response.expect_err("Taxonomy outage must fail a tagged Product page");
                assert_eq!(error.kind, PortErrorKind::Unavailable);
                assert!(error.retryable);
            }
        }
        Ok(())
    }

    async fn check_mounted(
        &self,
        fixture: &PostgresDatabase,
        host: &std::ffi::OsStr,
        endpoint: &str,
        tenant: Uuid,
        category: Uuid,
        taxonomy_available: bool,
    ) -> Result<(), Box<dyn std::error::Error + Send + Sync>> {
        let mut command = service_command(host);
        let browser_probe = std::env::var_os("RUSTOK_PRODUCT_TEST_STOREFRONT_PROBE");
        if let Some(probe) = &browser_probe {
            command.env("RUSTOK_PRODUCT_TEST_STOREFRONT_PROBE", probe);
        }
        let observe_planning = taxonomy_available
            && browser_probe.is_some()
            && std::env::var_os("RUSTOK_INDEX_PLAN_EVIDENCE").is_some();
        if observe_planning {
            command
                .env("RUSTOK_INDEX_PLAN_EVIDENCE", "1")
                .env("RUST_LOG", "info,rustok_index::query_plan=trace");
        }
        let timeout = if browser_probe.is_some() && taxonomy_available {
            230
        } else {
            100
        };
        command
            .args([
                "--ignored",
                "--exact",
                "mounted_storefront_lists_use_the_selected_product_process",
                "--nocapture",
            ])
            .env("RUSTOK_ENV", "test")
            .env("RUSTOK_PRODUCT_CATALOG_PROVIDER", "grpc")
            .env("RUSTOK_PRODUCT_CATALOG_GRPC_ENDPOINT", endpoint)
            .env(
                "RUSTOK_PRODUCT_CATALOG_GRPC_ALLOW_INSECURE_LOOPBACK",
                "true",
            )
            .env(
                "RUSTOK_PRODUCT_CATALOG_GRPC_BEARER_TOKEN",
                "catalog-fixture",
            )
            .env("RUSTOK_PRODUCT_TEST_TENANT_ID", tenant.to_string())
            .env(
                "RUSTOK_PRODUCT_TEST_FACET_CATEGORY_ID",
                category.to_string(),
            )
            .env(
                "RUSTOK_PRODUCT_TEST_PRODUCT_ID",
                self.product_id.to_string(),
            )
            .env(
                "RUSTOK_PRODUCT_TEST_TAXONOMY_AVAILABLE",
                taxonomy_available.to_string(),
            )
            .stdout(std::process::Stdio::piped())
            .stderr(std::process::Stdio::piped());
        // A host using a browser/probe can own descendants. Only its verified
        // successful completion establishes that they settled; retain the
        // group on timeout, panic, failure or missing evidence.
        let requires_completion = browser_probe.is_some() && taxonomy_available;
        let child = if requires_completion {
            fixture.spawn_child_with_completion_contract(&mut command)?
        } else {
            fixture.spawn_child(&mut command)?
        };
        let output = tokio::time::timeout(
            Duration::from_secs(timeout),
            child.wait_with_output_bounded(16 * 1024 * 1024),
        )
        .await
        .map_err(|_| {
            std::io::Error::other(format!(
                "mounted storefront fixture exceeded {timeout} seconds"
            ))
        })??;
        let status = output.status;
        let stdout = String::from_utf8_lossy(&output.stdout);
        if !status.success()
            || !stdout.contains("PRODUCT_REMOTE_STOREFRONT_HTTP_OK")
            || !stdout.contains("PRODUCT_MOUNTED_STOREFRONT_LIST_FILTERS_OK")
            || !stdout.contains("PRODUCT_MOUNTED_STOREFRONT_FACETS_OK")
        {
            return Err(format!(
                "Mounted Commerce storefront fixture failed ({status:?})\n{stdout}\n{}",
                String::from_utf8_lossy(&output.stderr)
            )
            .into());
        }
        #[allow(clippy::print_stdout)]
        if observe_planning {
            fn window<'a>(
                output: &'a str,
                start: &str,
                end: &str,
            ) -> Result<&'a str, &'static str> {
                if output.matches(start).count() != 1 || output.matches(end).count() != 1 {
                    return Err("missing or repeated Index planning trace boundary");
                }
                output
                    .split_once(start)
                    .and_then(|(_, rest)| rest.split_once(end))
                    .map(|(body, _)| body)
                    .ok_or("out-of-order Index planning trace boundaries")
            }
            let observed = window(&stdout, "M91_DIRECT_PLAN_BEGIN", "M91_DIRECT_PLAN_END")?;
            let control = window(
                &stdout,
                "M91_DIRECT_PLAN_CONTROL_BEGIN",
                "M91_DIRECT_PLAN_CONTROL_END",
            )?;
            let event = "INDEX_LOGICAL_PLAN_MEASURED";
            let direct = observed.matches(event).count();
            let positive_control = control.matches(event).count();
            if direct != 0 || positive_control != 1 {
                return Err(format!(
                    "expected 0 plans during Direct and 1 positive control, got {direct} / {positive_control}"
                )
                .into());
            }
            println!("M91_DIRECT_PLAN_EVIDENCE plans={direct} control={positive_control}");
        }
        #[allow(clippy::print_stdout)]
        {
            println!(
                "Mounted Commerce storefront verified with Taxonomy available={taxonomy_available}"
            );
            println!(
                "Mounted storefront list filters verified with Taxonomy available={taxonomy_available}"
            );
            println!(
                "Mounted storefront facets verified with Taxonomy available={taxonomy_available}"
            );
            if browser_probe.is_some() && taxonomy_available {
                println!("Mounted storefront browser probe passed");
            }
        }
        if requires_completion {
            child.confirm_descendant_completion().await?;
        }
        Ok(())
    }
}

async fn verify_storefront_list_sql_cancels_under_lock(
    db: &DatabaseConnection,
    provider: &dyn ProductCatalogReadPort,
    context: PortContext,
) -> Result<(), Box<dyn std::error::Error + Send + Sync>> {
    // Observe the actual relation-lock wait for the publication first-page
    // fast path, the nonzero-offset bucket seek and the filtered count path.
    // Neither their rendered SQL nor the order of their statements is a
    // stable contract.
    for (search, page_number, per_page, expected_items) in [
        (None, 1, 12, 2),
        (None, 2, 1, 1),
        (Some("Published fixture".to_owned()), 1, 12, 2),
    ] {
        let list = FilteredPublishedProductsRequest {
            brand_id: None,
            locale: Some("en".into()),
            fallback_locale: None,
            public_channel_slug: Some("web".into()),
            query: StorefrontProductListQuery {
                search,
                page: page_number,
                per_page,
                ..Default::default()
            },
        };
        let blocker = db.begin().await?;
        blocker
            .execute_unprepared("LOCK TABLE products IN ACCESS EXCLUSIVE MODE")
            .await?;
        let read_waiting = || async {
            let row = db
                .query_one_raw(sea_orm::Statement::from_string(
                    db.get_database_backend(),
                    "SELECT EXISTS (SELECT 1 FROM pg_locks
                      WHERE locktype = 'relation'
                        AND database = (SELECT oid FROM pg_database WHERE datname = current_database())
                        AND relation = 'products'::regclass
                        AND pid <> pg_backend_pid()
                        AND mode = 'AccessShareLock' AND NOT granted) AS waiting",
                ))
                .await?
                .ok_or_else(|| sea_orm::DbErr::Custom("missing lock observation".into()))?;
            row.try_get::<bool>("", "waiting")
        };
        let observed_wait = async {
            while !read_waiting().await? {
                tokio::time::sleep(Duration::from_millis(5)).await;
            }
            Ok::<_, sea_orm::DbErr>(())
        };
        let (result, observed) = tokio::time::timeout(Duration::from_secs(5), async {
            tokio::join!(
                provider.list_filtered_published_products(
                    context.clone().with_deadline(Duration::from_secs(2)),
                    list.clone(),
                ),
                observed_wait,
            )
        })
        .await?;
        observed?;
        let error = result.expect_err("the blocked Product read must time out");
        assert_eq!(error.kind, PortErrorKind::Timeout);
        assert_eq!(error.code, "product.storefront_list_sql_deadline");
        assert!(error.retryable);
        assert!(
            !read_waiting().await?,
            "Product SQL is still waiting for the lock"
        );
        blocker.rollback().await?;

        let page = provider
            .list_filtered_published_products(context.clone(), list)
            .await?;
        assert_eq!(
            page.total, 2,
            "Product list did not recover after releasing the lock"
        );
        assert_eq!(
            page.items.len(),
            expected_items,
            "Product list did not recover the requested page"
        );
    }
    Ok(())
}

async fn verify_standalone_storefront_lists(
    db: &DatabaseConnection,
    embedded: &rustok_product::CatalogService,
    endpoint: tonic::transport::Endpoint,
    tenant: Uuid,
    term_id: Uuid,
) -> Result<TaggedStorefrontLists, Box<dyn std::error::Error + Send + Sync>> {
    use rustok_product::entities::{product, product_brand, product_tag, product_translation};
    use sea_orm::{ActiveModelTrait, Schema, Set};

    SchemaManager::new(db)
        .create_table(
            Schema::new(db.get_database_backend()).create_table_from_entity(product_tag::Entity),
        )
        .await?;

    SchemaManager::new(db)
        .create_table(
            Schema::new(db.get_database_backend())
                .create_table_from_entity(product_brand::Entity)
                .if_not_exists()
                .to_owned(),
        )
        .await?;

    let now = chrono::Utc::now();
    let brand_id = Uuid::new_v4();
    let mut brand_product = None;
    let mut visible = Vec::new();
    // Freeze identity and both sort keys so the default descending ID tie-break
    // cannot pass accidentally. Only the web-specific and global rows qualify.
    let timestamp = chrono::DateTime::parse_from_rfc3339("2026-01-01T00:00:00Z")?;
    for (key, owner, channels, published) in [
        (1, tenant, &["web"][..], true),
        (2, tenant, &[][..], true),
        (3, tenant, &["retail"][..], true),
        (4, Uuid::new_v4(), &["web"][..], true),
        (5, tenant, &["web"][..], false),
    ] {
        let id = Uuid::from_u128(0x8b1fb884_3513_48d0_8207_7eb5ad070000 + key);
        product::ActiveModel {
            id: Set(id),
            tenant_id: Set(owner),
            status: Set(product::ProductStatus::Active),
            vendor: Set(Some("Catalog fixture".into())),
            product_type: Set(Some("digital".into())),
            shipping_profile_slug: Set(Some("typed-profile".into())),
            metadata: Set(serde_json::json!({
                "channel_visibility": { "allowed_channel_slugs": channels },
                "shipping_profile_slug": "metadata-profile",
            })),
            revision: Set(1),
            created_at: Set(timestamp),
            updated_at: Set(timestamp),
            published_at: Set(published.then_some(timestamp)),
            ..Default::default()
        }
        .insert(db)
        .await?;
        product_translation::ActiveModel {
            id: Set(Uuid::new_v4()),
            tenant_id: Set(owner),
            product_id: Set(id),
            locale: Set("en".into()),
            title: Set("Published fixture".into()),
            handle: Set(id.to_string()),
            ..Default::default()
        }
        .insert(db)
        .await?;
        // Only the first public web product belongs to this brand. The retail-only and
        // foreign-tenant products also carry the same brand ID but must not be counted.
        if key != 2 {
            product_brand::ActiveModel {
                id: Set(Uuid::new_v4()),
                tenant_id: Set(owner),
                product_id: Set(id),
                brand_id: Set(brand_id),
                is_primary: Set(false),
                role: Set("collaboration".into()),
                position: Set(0),
                created_at: Set(now.into()),
            }
            .insert(db)
            .await?;
        }
        if key == 1 {
            brand_product = Some(id);
        }
        if matches!(key, 1 | 2) {
            visible.push(id);
        }
    }

    let context = context(tenant).with_channel("web");
    let http_request = LegacyStorefrontHttpProductsRequest {
        locale: Some("de".into()),
        fallback_locale: Some("en".into()),
        public_channel_slug: Some("web".into()),
        vendor: Some("Catalog fixture".into()),
        product_type: Some("digital".into()),
        search: Some("  pUbLiShEd  ".into()),
        page: 2,
        per_page: 1,
    };
    let graphql_request = LegacyStorefrontProductsRequest {
        locale: http_request.locale.clone(),
        fallback_locale: http_request.fallback_locale.clone(),
        public_channel_slug: http_request.public_channel_slug.clone(),
        vendor: http_request.vendor.clone(),
        product_type: http_request.product_type.clone(),
        search: http_request.search.clone(),
        page: http_request.page,
        per_page: http_request.per_page,
    };
    let remote = GrpcProductCatalogReadProvider::connect(endpoint.clone())
        .await?
        .with_bearer_token("catalog-fixture")?;
    verify_storefront_list_sql_cancels_under_lock(db, embedded, context.clone()).await?;
    verify_storefront_list_sql_cancels_under_lock(db, &remote, context.clone()).await?;
    write_storefront_evidence("PRODUCT_STOREFRONT_LIST_SQL_CANCELLATION_OK")?;
    for (search, expected) in [("  pUbLiShEd  ", 2), ("no-fixture-match-451e", 0)] {
        let page = remote
            .list_filtered_published_products(
                context.clone(),
                FilteredPublishedProductsRequest {
                    brand_id: None,
                    locale: Some("en".into()),
                    fallback_locale: Some("en".into()),
                    public_channel_slug: Some("web".into()),
                    query: StorefrontProductListQuery {
                        search: Some(search.into()),
                        ..Default::default()
                    },
                },
            )
            .await?;
        assert_eq!(page.total, expected);
        assert_eq!(page.items.len(), expected as usize);
        assert!(
            page.items
                .iter()
                .all(|product| visible.contains(&product.id))
        );
    }
    for page in [1, 2] {
        let result = remote
            .list_filtered_published_products(
                context.clone(),
                FilteredPublishedProductsRequest {
                    brand_id: Some(brand_id),
                    locale: Some("en".into()),
                    fallback_locale: Some("en".into()),
                    public_channel_slug: Some("web".into()),
                    query: StorefrontProductListQuery::default().with_pagination(page, 1),
                },
            )
            .await?;
        assert_eq!(result.applied_brand_id, Some(brand_id));
        assert_eq!(result.total, 1);
        assert_eq!(result.page, page);
        assert!(!result.has_next);
        let ids: Vec<_> = result.items.iter().map(|product| product.id).collect();
        if page == 1 {
            assert_eq!(ids, brand_product.into_iter().collect::<Vec<_>>());
            assert_eq!(ids.len(), 1);
        } else {
            assert!(ids.is_empty());
        }
    }
    let http = remote
        .list_legacy_storefront_http_products(context.clone(), http_request.clone())
        .await?;
    let graphql = remote
        .list_legacy_storefront_products(context.clone(), graphql_request.clone())
        .await?;
    assert_eq!(
        http.items,
        embedded
            .list_legacy_storefront_http_products(context.clone(), http_request.clone())
            .await?
            .items,
    );
    assert_eq!(
        graphql.items,
        embedded
            .list_legacy_storefront_products(context.clone(), graphql_request.clone())
            .await?
            .items,
    );
    for list in [&http, &graphql] {
        assert_eq!(
            (list.total, list.page, list.per_page, list.has_next),
            (2, 2, 1, false)
        );
        assert_eq!(list.items.len(), 1);
        assert_eq!(list.items[0].id, visible[0]);
        assert_eq!(list.items[0].title, "Published fixture");
    }
    assert_eq!(http.items[0].shipping_profile_slug, "metadata-profile");
    assert_eq!(graphql.items[0].shipping_profile_slug, "typed-profile");

    let denied = GrpcProductCatalogReadProvider::connect(endpoint)
        .await?
        .with_bearer_token("catalog-attached-read-fixture")?
        .list_legacy_storefront_http_products(context.clone(), http_request.clone())
        .await
        .expect_err("attached-value credential must not grant catalog lists");
    assert_eq!(denied.kind, PortErrorKind::Forbidden);
    let invalid = remote
        .list_legacy_storefront_http_products(
            context.clone(),
            LegacyStorefrontHttpProductsRequest {
                per_page: 101,
                ..http_request.clone()
            },
        )
        .await
        .expect_err("remote list must enforce the owner limit");
    assert_eq!(invalid.code, "product.per_page_invalid");
    let mut missing_deadline = context.clone();
    missing_deadline.deadline_ms = None;
    let timeout = remote
        .list_legacy_storefront_http_products(missing_deadline, http_request.clone())
        .await
        .expect_err("the storefront RPC requires a caller deadline");
    assert_eq!(timeout.kind, PortErrorKind::Timeout);
    assert_eq!(timeout.code, "port.deadline_required");

    use rustok_product::entities::{product_image, product_image_translation};
    use rustok_product_ports::StorefrontProductCardDetailsRequest;
    SchemaManager::new(db)
        .create_table(
            Schema::new(db.get_database_backend())
                .create_table_from_entity(product_image_translation::Entity),
        )
        .await?;
    let image_id = Uuid::new_v4();
    let media_id = Uuid::from_u128(0x8b1fb884_3513_48d0_8207_7eb5ad070100);
    product_image::ActiveModel {
        id: Set(image_id),
        product_id: Set(visible[0]),
        media_id: Set(media_id),
        position: Set(0),
    }
    .insert(db)
    .await?;
    product_image_translation::ActiveModel {
        id: Set(Uuid::new_v4()),
        image_id: Set(image_id),
        locale: Set("en".to_owned()),
        alt_text: Set(Some("Remote owner image".to_owned())),
    }
    .insert(db)
    .await?;
    // Compare one typed operation before attaching the tag whose owner is not
    // configured for embedded Product. The mounted probe checks the real tag
    // after restarting standalone Product with Taxonomy.
    let baseline_request = FilteredPublishedProductsRequest {
        brand_id: None,
        locale: Some("de".into()),
        fallback_locale: Some("en".into()),
        public_channel_slug: Some("web".into()),
        query: StorefrontProductListQuery::default().with_pagination(1, 12),
    };
    let embedded_page = embedded
        .list_filtered_published_products(context.clone(), baseline_request.clone())
        .await?;
    let remote_page = remote
        .list_filtered_published_products(context.clone(), baseline_request)
        .await?;
    assert_eq!(
        serde_json::to_value(&embedded_page)?,
        serde_json::to_value(&remote_page)?
    );
    assert_eq!(
        (
            remote_page.total,
            remote_page.page,
            remote_page.per_page,
            remote_page.has_next
        ),
        (2, 1, 12, false)
    );
    assert_eq!(
        remote_page
            .items
            .iter()
            .map(|item| item.id)
            .collect::<Vec<_>>(),
        [visible[1], visible[0]]
    );
    assert!(remote_page.items[0].primary_image.is_none());
    assert_eq!(
        remote_page.items[1]
            .primary_image
            .as_ref()
            .map(|image| image.media_id),
        Some(media_id)
    );
    assert!(
        remote_page
            .items
            .iter()
            .all(|item| item.price_from.is_none())
    );
    write_storefront_evidence("PRODUCT_STOREFRONT_DIRECT_TYPED_REFERENCE_OK")?;

    product_tag::ActiveModel {
        tenant_id: Set(tenant),
        product_id: Set(visible[0]),
        term_id: Set(term_id),
        created_at: Set(now.into()),
    }
    .insert(db)
    .await?;
    let request = StorefrontProductCardDetailsRequest {
        product_ids: vec![visible[1], visible[0]],
        fallback_locale: Some("en".into()),
        public_channel_slug: "web".into(),
        currency_code: None,
    };
    let cards = remote
        .load_storefront_product_card_details(context.clone(), request.clone())
        .await?;
    assert_eq!(
        cards.iter().map(|card| card.product_id).collect::<Vec<_>>(),
        request.product_ids
    );
    assert!(cards[0].primary_image.is_none());
    let card = cards[1]
        .primary_image
        .as_ref()
        .expect("real owner image was loaded");
    assert_eq!(card.media_id, media_id);
    assert_eq!(card.alt_text.as_deref(), Some("Remote owner image"));
    let missing_prices = remote
        .load_storefront_product_card_details(
            context.clone(),
            StorefrontProductCardDetailsRequest {
                currency_code: Some("USD".into()),
                ..request
            },
        )
        .await
        .expect_err("standalone catalog without Pricing must not project priced cards");
    assert_eq!(
        missing_prices.code,
        "product.storefront_card_pricing_unavailable"
    );

    let tagged = TaggedStorefrontLists {
        product_id: visible[0],
        http: http_request,
        graphql: graphql_request,
    };
    tagged.check(&remote, tenant, false).await?;
    Ok(tagged)
}

async fn verify_index_ledger_commit_order(
    target: &DatabaseConnection,
) -> Result<(), Box<dyn std::error::Error + Send + Sync>> {
    use rustok_product::services::ProductIndexLocaleRefreshSource;
    use sea_orm::{DbErr, RuntimeErr, Statement};

    fn append(tenant: Uuid) -> Statement {
        Statement::from_sql_and_values(
            DatabaseBackend::Postgres,
            r#"
            INSERT INTO product_index_locale_refresh_ledger
                (tenant_id, refresh_id, root_event_id, product_id, locale, source_version)
            VALUES ($1, $2, $3, $4, 'en', 1)
        "#,
            [
                tenant.into(),
                Uuid::new_v4().into(),
                Uuid::new_v4().into(),
                Uuid::new_v4().into(),
            ],
        )
    }

    let tenant = Uuid::new_v4();
    let first = target.begin().await?;
    first.execute_raw(append(tenant)).await?;
    let competing = target.begin().await?;
    competing
        .execute_unprepared("SET LOCAL lock_timeout = '150ms'")
        .await?;
    // Another tenant can advance while the first owner transaction is open.
    competing.execute_raw(append(Uuid::new_v4())).await?;
    let error = competing
        .execute_raw(append(tenant))
        .await
        .expect_err("same tenant must wait for the earlier insert to commit");
    let (DbErr::Query(RuntimeErr::SqlxError(error)) | DbErr::Exec(RuntimeErr::SqlxError(error))) =
        error
    else {
        return Err(error.into());
    };
    assert_eq!(
        error
            .as_database_error()
            .and_then(|error| error.code())
            .as_deref(),
        Some("55P03")
    );
    competing.rollback().await?;
    let source = ProductIndexLocaleRefreshSource::new(target.clone());
    assert!(source.list(tenant, 0, 2).await?.is_empty());
    first.commit().await?;
    let first_row = source.list(tenant, 0, 2).await?;
    assert_eq!(first_row.len(), 1);
    target.execute_raw(append(tenant)).await?;
    assert_eq!(
        source
            .list(tenant, first_row[0].sequence_no(), 2)
            .await?
            .len(),
        1
    );
    Ok(())
}

async fn assert_written_once_and_dispatched(
    target: &DatabaseConnection,
    tenant: Uuid,
    products: [Uuid; 2],
) -> Result<(), Box<dyn std::error::Error + Send + Sync>> {
    use rustok_outbox_storage::entity::SysEventStatus;
    use rustok_product::entities::Product;
    use sea_orm::{ColumnTrait, EntityTrait, QueryFilter};
    let roots = SysEvents::find()
        .filter(rustok_outbox_storage::entity::Column::EventType.eq("product.updated"))
        .all(target)
        .await?
        .into_iter()
        .map(|row| serde_json::from_value::<EventEnvelope>(row.payload))
        .collect::<Result<Vec<_>, _>>()?;
    assert_eq!(roots.len(), 2);
    for id in products {
        let product = Product::find_by_id(id)
            .one(target)
            .await?
            .expect("updated Product");
        assert_eq!(product.revision, 2);
        assert_eq!(product.metadata, serde_json::json!({"badge": "gold"}));
    }
    let sink = Arc::new(MockEventTransport::new());
    let relay = OutboxRelay::new(target.clone(), sink.clone());
    assert_eq!(relay.process_pending_once(None).await?, 4);
    assert_eq!(relay.process_pending_once(None).await?, 0);
    let delivered_roots = sink.events_of_type("ProductUpdated");
    let refreshes = sink.recorded_contract_events();
    assert_eq!(delivered_roots.len(), 2);
    assert_eq!(refreshes.len(), 2);
    for product_id in products {
        let root = roots
            .iter()
            .find(|root| root.event == (DomainEvent::ProductUpdated { product_id }))
            .expect("dispatched root event");
        assert!(delivered_roots.contains(&root.event));
        assert_eq!(root.tenant_id, tenant);
        let refresh = refreshes
            .iter()
            .find(|refresh| refresh.causation_id() == Some(root.id))
            .expect("dispatched refresh with exact root causation");
        assert_eq!(refresh.tenant_id(), tenant);
        assert!(
            matches!(refresh.payload()?, ContractEventPayload::ProductIndexRefresh(
            ProductIndexRefreshEvent::LocaleRefreshRequested { product_id: id, locale, .. }
        ) if *id == product_id && locale == "en")
        );
    }
    assert!(
        SysEvents::find()
            .all(target)
            .await?
            .iter()
            .all(|event| event.status == SysEventStatus::Dispatched)
    );
    Ok(())
}

async fn wait_for_revision(
    child: &PostgresChild,
    target: &DatabaseConnection,
    tenant: Uuid,
    expected: i64,
) -> Result<(), Box<dyn std::error::Error + Send + Sync>> {
    tokio::time::timeout(Duration::from_secs(12), async {
        loop {
            if let Some(status) = child.try_wait().await? {
                return Err(format!(
                    "Product service exited before storing Flex revision {expected}: {status}"
                )
                .into());
            }
            let row = target
                .query_one_raw(sea_orm::Statement::from_sql_and_values(
                    target.get_database_backend(),
                    "SELECT revision FROM product_flex_schema_projections WHERE tenant_id = $1",
                    [tenant.into()],
                ))
                .await?;
            if let Some(row) = row {
                let revision = row.try_get::<i64>("", "revision")?;
                if revision == expected {
                    return Ok(());
                }
            }
            tokio::time::sleep(Duration::from_millis(100)).await;
        }
    })
    .await?
}

// M7 consumes these records as exact standalone lines, not as diagnostic logs.
fn write_storefront_evidence(record: &str) -> std::io::Result<()> {
    use std::io::Write as _;
    writeln!(std::io::stdout().lock(), "{record}")
}

#[tokio::test]
async fn sqlite_imports_versioned_flex_schemas_across_databases()
-> Result<(), Box<dyn std::error::Error + Send + Sync>> {
    verify_projection(
        Database::connect("sqlite::memory:").await?,
        Database::connect("sqlite::memory:").await?,
        None,
    )
    .await
}

#[tokio::test]
#[ignore = "requires RUSTOK_MIGRATION_SMOKE_ADMIN_URL for disposable PostgreSQL database creation"]
async fn postgres_imports_versioned_flex_schemas_across_databases()
-> Result<(), Box<dyn std::error::Error + Send + Sync>> {
    let admin_url = std::env::var("RUSTOK_MIGRATION_SMOKE_ADMIN_URL")?;
    rustok_test_utils::assert_postgres_url(&admin_url);
    let source_name = unique_postgres_database_name("flex_snapshot_source");
    let target_name = unique_postgres_database_name("product_snapshot_target");
    with_postgres_databases(
        &admin_url,
        [&source_name, &target_name],
        |[source, target]| async move {
            verify_projection(
                source.connection(),
                target.connection(),
                Some((&source, &target)),
            )
            .await
        },
    )
    .await?;
    Ok(())
}
