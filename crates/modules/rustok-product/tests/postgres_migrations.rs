use std::{sync::Arc, time::Duration};

use rust_decimal::Decimal;
use rustok_api::{PortActor, PortContext};
use rustok_product::{
    CatalogService, ProductCatalogSchemaService, ProductImageTranslationTargetProvider,
    ProductTranslationTargetProvider, ProductVariantTranslationTargetProvider, entities::product,
    index_channel_visibility::decode_product_visibility,
    services::catalog::helpers::product_channel_visibility_condition,
};
use rustok_test_utils::translation::assert_change_cursor_replay;
use rustok_test_utils::{
    assert_postgres_column_contract as assert_column_contract,
    assert_postgres_column_missing as assert_column_missing,
    assert_postgres_table_missing as assert_table_missing,
};
use rustok_translation_targets::{
    OpaqueCursor, TranslationTargetChangesRequest, TranslationTargetProvider,
};
use sea_orm::{
    ConnectionTrait, DatabaseConnection, DbBackend, EntityTrait, QueryFilter, Statement,
    TransactionTrait,
};
use sea_orm_migration::{MigratorTrait, SchemaManager};
use serde_json::{Value, json};
use uuid::Uuid;

#[path = "support/postgres.rs"]
mod postgres;
use postgres::{ProductMigrator, with_product_postgres_databases};

#[tokio::test]
#[ignore = "requires PostgreSQL admin access"]
async fn target_schema_supports_lifecycle_and_removes_transitional_columns() {
    if let Err(error) = run_target_schema_checks().await {
        panic!("Product target-schema PostgreSQL checks failed: {error}");
    }
}

#[tokio::test]
#[ignore = "requires PostgreSQL admin access"]
async fn product_translation_cursor_reads_late_commits_and_replays_legacy_checkpoints() {
    with_product_postgres_databases(
        ["rustok_product_translation_order"],
        |[fixture]| async move {
            let db = fixture.connection();
            let tenant_id = Uuid::new_v4();
            let event_a = Uuid::new_v4();
            let event_b = Uuid::new_v4();
            let journal_insert = |event_id: Uuid, revision: &str| {
                Statement::from_sql_and_values(
                    DbBackend::Postgres,
                    "INSERT INTO product_translation_change_journal
                 (root_event_id, tenant_id, product_id, resource_revision, lifecycle)
                 VALUES ($1, $2, $3, $4, 'active')",
                    [
                        event_id.into(),
                        tenant_id.into(),
                        Uuid::new_v4().into(),
                        revision.to_string().into(),
                    ],
                )
            };
            let slow = db.begin().await?;
            slow.execute_raw(journal_insert(event_a, "late-commit"))
                .await?;
            let fast = db.begin().await?;
            fast.execute_raw(journal_insert(event_b, "early-commit"))
                .await?;
            tokio::time::timeout(Duration::from_secs(5), fast.commit()).await??;

            let provider = ProductTranslationTargetProvider::new(Arc::new(CatalogService::new(
                db.clone(),
                rustok_test_utils::mock_non_durable_event_bus(),
            )));
            let context = || {
                PortContext::new(
                    tenant_id.to_string(),
                    PortActor::system(),
                    "en",
                    "product-translation-commit-order",
                )
                .with_deadline(Duration::from_secs(5))
            };
            let first = provider
                .read_changes(
                    context(),
                    TranslationTargetChangesRequest {
                        after: None,
                        limit: 1,
                    },
                )
                .await?;
            assert_eq!(first.changes.len(), 1);
            assert_eq!(first.changes[0].resource_revision.as_str(), "early-commit");
            assert!(first.next_cursor.is_some());
            slow.commit().await?;
            let second = provider
                .read_changes(
                    context(),
                    TranslationTargetChangesRequest {
                        after: first.next_cursor,
                        limit: 1,
                    },
                )
                .await?;
            assert_eq!(second.changes.len(), 1);
            assert_eq!(second.changes[0].resource_revision.as_str(), "late-commit");

            let legacy = provider
                .read_changes(
                    context(),
                    TranslationTargetChangesRequest {
                        after: Some(OpaqueCursor::new("999:999")?),
                        limit: 10,
                    },
                )
                .await?;
            let replayed: Vec<_> = legacy
                .changes
                .iter()
                .map(|change| change.resource_revision.as_str())
                .collect();
            assert_eq!(replayed, ["early-commit", "late-commit"]);
            assert_eq!(legacy.next_cursor, second.next_cursor);
            Ok(())
        },
    )
    .await
    .expect("Product translation cursor must follow commit order");
}

#[tokio::test]
#[ignore = "requires PostgreSQL admin access"]
async fn product_child_translation_cursors_preserve_late_commits_in_both_streams() {
    with_product_postgres_databases(
        ["rustok_product_child_translation_order"],
        |[fixture]| async move {
            let db = fixture.connection();
            let tenant_id = Uuid::new_v4();
            let event_a = Uuid::new_v4();
            let event_b = Uuid::new_v4();
            let product_id = Uuid::new_v4();
            let journal_insert = |variant: bool, event_id: Uuid, revision: &str| {
                let sql = if variant {
                    "INSERT INTO product_variant_translation_change_journal
                 (root_event_id, tenant_id, product_id, variant_id, resource_revision, lifecycle)
                 VALUES ($1, $2, $3, $4, $5, 'active')"
                } else {
                    "INSERT INTO product_image_translation_change_journal
                 (root_event_id, tenant_id, product_id, image_id, resource_revision, lifecycle)
                 VALUES ($1, $2, $3, $4, $5, 'active')"
                };
                Statement::from_sql_and_values(
                    DbBackend::Postgres,
                    sql,
                    [
                        event_id.into(),
                        tenant_id.into(),
                        product_id.into(),
                        Uuid::new_v4().into(),
                        revision.to_string().into(),
                    ],
                )
            };
            let slow = db.begin().await?;
            slow.execute_raw(journal_insert(true, event_a, "late-commit"))
                .await?;
            slow.execute_raw(journal_insert(false, event_a, "late-commit"))
                .await?;
            let fast = db.begin().await?;
            // Opposite stream order must not create nested allocator locks.
            fast.execute_raw(journal_insert(false, event_b, "early-commit"))
                .await?;
            fast.execute_raw(journal_insert(true, event_b, "early-commit"))
                .await?;
            tokio::time::timeout(Duration::from_secs(5), fast.commit()).await??;

            let service = Arc::new(CatalogService::new(
                db.clone(),
                rustok_test_utils::mock_non_durable_event_bus(),
            ));
            let variant = ProductVariantTranslationTargetProvider::new(Arc::clone(&service));
            let image = ProductImageTranslationTargetProvider::new(service);
            let providers: [&dyn TranslationTargetProvider; 2] = [&variant, &image];
            let context = || {
                PortContext::new(
                    tenant_id.to_string(),
                    PortActor::system(),
                    "en",
                    "product-child-translation-commit-order",
                )
                .with_deadline(Duration::from_secs(5))
            };
            let mut checkpoints = Vec::new();
            for provider in providers {
                let page = provider
                    .read_changes(
                        context(),
                        TranslationTargetChangesRequest {
                            after: None,
                            limit: 1,
                        },
                    )
                    .await?;
                assert_eq!(page.changes.len(), 1);
                assert_eq!(page.changes[0].resource_revision.as_str(), "early-commit");
                assert!(page.next_cursor.is_some());
                checkpoints.push(page.next_cursor);
            }
            slow.commit().await?;
            for (provider, after) in providers.into_iter().zip(checkpoints) {
                let page = provider
                    .read_changes(
                        context(),
                        TranslationTargetChangesRequest { after, limit: 1 },
                    )
                    .await?;
                assert_eq!(page.changes.len(), 1);
                assert_eq!(page.changes[0].resource_revision.as_str(), "late-commit");

                let legacy = provider
                    .read_changes(
                        context(),
                        TranslationTargetChangesRequest {
                            after: Some(OpaqueCursor::new("999:999")?),
                            limit: 10,
                        },
                    )
                    .await?;
                let revisions: Vec<_> = legacy
                    .changes
                    .iter()
                    .map(|change| change.resource_revision.as_str())
                    .collect();
                assert_eq!(revisions, ["early-commit", "late-commit"]);
                assert_eq!(legacy.next_cursor, page.next_cursor);
            }
            Ok(())
        },
    )
    .await
    .expect("Product Variant and Image cursors must follow commit order");
}

#[tokio::test]
#[ignore = "requires PostgreSQL admin access"]
async fn product_schema_translation_cursors_preserve_late_commits_in_every_stream() {
    with_product_postgres_databases(
        ["rustok_product_schema_translation_order"],
        |[fixture]| async move {
            let db = fixture.connection();
            let tenant_id = Uuid::new_v4();
            let event_a = Uuid::new_v4();
            let event_b = Uuid::new_v4();
            let journals = [
                (
                    "product_attribute_translation_change_journal",
                    "attribute_id",
                ),
                (
                    "product_attribute_schema_translation_change_journal",
                    "schema_id",
                ),
                (
                    "product_category_form_translation_change_journal",
                    "category_id",
                ),
                (
                    "product_attribute_value_translation_change_journal",
                    "product_id, value_id",
                ),
                (
                    "product_variant_attribute_value_translation_change_journal",
                    "product_id, variant_id, value_id",
                ),
                (
                    "product_category_seo_translation_change_journal",
                    "category_id",
                ),
            ];
            let journal_insert = |table, columns: &str, event_id: Uuid, revision: &str| {
                let ids = columns.split(',').count();
                let placeholders = (1..=ids + 3)
                    .map(|index| format!("${index}"))
                    .collect::<Vec<_>>()
                    .join(", ");
                let mut values: Vec<sea_orm::Value> = vec![event_id.into(), tenant_id.into()];
                values.extend((0..ids).map(|_| sea_orm::Value::from(Uuid::new_v4())));
                values.push(revision.to_owned().into());
                Statement::from_sql_and_values(
                    DbBackend::Postgres,
                    format!(
                        "INSERT INTO {table}
                     (root_event_id, tenant_id, {columns}, resource_revision, lifecycle)
                     VALUES ({placeholders}, 'active')"
                    ),
                    values,
                )
            };
            let slow = db.begin().await?;
            for (table, columns) in journals {
                slow.execute_raw(journal_insert(table, columns, event_a, "late-commit"))
                    .await?;
            }
            let fast = db.begin().await?;
            for (table, columns) in journals.into_iter().rev() {
                fast.execute_raw(journal_insert(table, columns, event_b, "early-commit"))
                    .await?;
            }
            tokio::time::timeout(Duration::from_secs(5), fast.commit()).await??;

            let service = Arc::new(ProductCatalogSchemaService::new(
                db.clone(),
                rustok_test_utils::mock_non_durable_event_bus(),
            ));
            let attribute = ProductCatalogSchemaService::attribute_translation_target_provider(
                Arc::clone(&service),
            );
            let attribute_schema =
                ProductCatalogSchemaService::attribute_schema_translation_target_provider(
                    Arc::clone(&service),
                );
            let category_form =
                ProductCatalogSchemaService::category_form_translation_target_provider(Arc::clone(
                    &service,
                ));
            let attribute_value =
                ProductCatalogSchemaService::attribute_value_translation_target_provider(
                    Arc::clone(&service),
                );
            let variant_attribute_value =
                ProductCatalogSchemaService::variant_attribute_value_translation_target_provider(
                    Arc::clone(&service),
                );
            let category_seo =
                ProductCatalogSchemaService::category_seo_translation_target_provider(Arc::clone(
                    &service,
                ));
            let providers: [&dyn TranslationTargetProvider; 6] = [
                &attribute,
                &attribute_schema,
                &category_form,
                &attribute_value,
                &variant_attribute_value,
                &category_seo,
            ];
            let context = || {
                PortContext::new(
                    tenant_id.to_string(),
                    PortActor::system(),
                    "en",
                    "product-schema-translation-commit-order",
                )
                .with_deadline(Duration::from_secs(5))
            };
            let mut checkpoints = Vec::new();
            for provider in providers {
                let page = provider
                    .read_changes(
                        context(),
                        TranslationTargetChangesRequest {
                            after: None,
                            limit: 1,
                        },
                    )
                    .await?;
                assert_eq!(page.changes.len(), 1);
                assert_eq!(page.changes[0].resource_revision.as_str(), "early-commit");
                assert!(page.next_cursor.is_some());
                checkpoints.push(page.next_cursor);
            }
            slow.commit().await?;
            for (provider, after) in providers.into_iter().zip(checkpoints) {
                let page = provider
                    .read_changes(
                        context(),
                        TranslationTargetChangesRequest { after, limit: 1 },
                    )
                    .await?;
                assert_eq!(page.changes.len(), 1);
                assert_eq!(page.changes[0].resource_revision.as_str(), "late-commit");
                let replay = provider
                    .read_changes(
                        context(),
                        TranslationTargetChangesRequest {
                            after: Some(OpaqueCursor::new("v1:999:999")?),
                            limit: 10,
                        },
                    )
                    .await?;
                let revisions: Vec<_> = replay
                    .changes
                    .iter()
                    .map(|change| change.resource_revision.as_str())
                    .collect();
                assert_eq!(revisions, ["early-commit", "late-commit"]);
                assert_eq!(replay.next_cursor, page.next_cursor);
                assert_change_cursor_replay(provider, context()).await?;
            }
            Ok(())
        },
    )
    .await
    .expect("Product schema translation journals must follow commit order");
}

#[tokio::test]
#[ignore = "requires PostgreSQL admin access and seeds 1M products by default, 100M on explicit opt-in"]
async fn storefront_queries_use_indexes_at_representative_scales() {
    if let Err(error) = run_storefront_query_plan_checks().await {
        panic!("Product storefront PostgreSQL query-plan checks failed: {error}");
    }
}

#[tokio::test]
#[ignore = "requires PostgreSQL admin access"]
async fn tenant_storage_constraints_reject_cross_tenant_catalog_writes() {
    if let Err(error) = run_tenant_storage_checks().await {
        panic!("Product tenant-storage PostgreSQL checks failed: {error}");
    }
}

#[tokio::test]
#[ignore = "requires PostgreSQL admin access"]
async fn attribute_values_use_migrated_product_schema() {
    with_product_postgres_databases(
        ["rustok_product_attribute_values"],
        |[fixture]| async move {
            let db = fixture.connection();
            db.execute_unprepared(
                "INSERT INTO tenants (id) VALUES
                ('00000000-0000-0000-0000-000000000001'),
                ('00000000-0000-0000-0000-000000000002');
             INSERT INTO products (id, tenant_id, status) VALUES
                ('00000000-0000-0000-0000-000000000101',
                 '00000000-0000-0000-0000-000000000001', 'archived')",
            )
            .await?;
            let service = rustok_product::ProductCatalogSchemaService::new(
                db,
                rustok_test_utils::mock_non_durable_event_bus(),
            );
            let tenant_id = Uuid::from_u128(1);
            let product_id = Uuid::from_u128(0x101);

            assert!(
                service
                    .load_product_attribute_values(tenant_id, product_id, "en")
                    .await?
                    .is_empty()
            );
            assert!(
                service
                    .save_product_attribute_values(
                        tenant_id,
                        Uuid::from_u128(3),
                        product_id,
                        "en",
                        Vec::new(),
                    )
                    .await?
                    .is_empty()
            );
            assert!(matches!(
                service
                    .load_product_attribute_values(Uuid::from_u128(2), product_id, "en")
                    .await,
                Err(rustok_product::CommerceError::ProductNotFound(id)) if id == product_id
            ));
            Ok(())
        },
    )
    .await
    .expect("attribute values must work on the migrated Product schema");
}

async fn run_target_schema_checks() -> Result<(), Box<dyn std::error::Error + Send + Sync>> {
    with_product_postgres_databases(["rustok_product_schema"], |[fixture]| async move {
        let db = fixture.connection();
        assert_target_schema(&db).await?;
        assert_target_values(&db).await?;
        assert_variant_membership_revision_contract(&db).await?;

        let latest = ProductMigrator::migrations()
            .pop()
            .ok_or("Product migration plan must not be empty")?;
        ProductMigrator::down(&db, Some(1)).await?;
        let pending = ProductMigrator::get_pending_migrations(&db).await?;
        if pending.len() != 1 || pending[0].name() != latest.name() {
            return Err(
                format!("Product rollback must leave only {} pending", latest.name()).into(),
            );
        }

        ProductMigrator::up(&db, Some(1)).await?;
        assert_target_schema(&db).await
    })
    .await
}

#[tokio::test]
#[ignore = "requires PostgreSQL admin access"]
async fn channel_visibility_migration_rejects_invalid_writes_and_preserves_history() {
    with_product_postgres_databases(["rustok_product_visibility"], |[fixture]| async move {
        let db = fixture.connection();
        let migration = ProductMigrator::migrations()
            .into_iter()
            .find(|migration| {
                migration.name() == "m20261202_000050_enforce_product_channel_visibility"
            })
            .ok_or("Product channel visibility migration must be registered")?;
        let manager = SchemaManager::new(&db);
        let days = ProductMigrator::migrations()
            .into_iter()
            .find(|step| step.name() == "m20261228_000056_create_product_publication_days")
            .ok_or("Missing publication summary migration")?;
        days.down(&manager).await?;
        migration.down(&manager).await?;

        let tenant_id = Uuid::from_u128(1);
        let product_id = Uuid::from_u128(0x101);
        db.execute_raw(Statement::from_sql_and_values(
            DbBackend::Postgres,
            "INSERT INTO tenants (id) VALUES ($1)",
            [tenant_id.into()],
        ))
        .await?;
        let invalid =
            json!({"channel_visibility": {"allowed_channel_slugs": ["web", "é".repeat(51)]}});
        db.execute_raw(Statement::from_sql_and_values(
            DbBackend::Postgres,
            "INSERT INTO products (id, tenant_id, metadata) VALUES ($1, $2, $3)",
            [product_id.into(), tenant_id.into(), invalid.into()],
        ))
        .await?;
        let historical = product::Entity::find_by_id(product_id)
            .one(&db)
            .await?
            .ok_or("Product must exist before migration")?
            .metadata;
        assert!(decode_product_visibility(&historical).is_err());

        migration.up(&manager).await?;
        db.execute_unprepared(
            "UPDATE products SET status='active', published_at=to_timestamp(86401);
             INSERT INTO products (id, tenant_id, status, published_at, metadata)
             SELECT md5(i::text)::uuid, '00000000-0000-0000-0000-000000000001'::uuid,
                    'active', to_timestamp(172801), '{}'::jsonb FROM generate_series(1,2) i",
        )
        .await?;
        days.up(&manager).await?;
        let service =
            CatalogService::new(db.clone(), rustok_test_utils::mock_non_durable_event_bus());
        let read = |channel| {
            service
                .list_published_products_with_locale_fallback(tenant_id, "en", None, channel, 1, 48)
        };
        assert_eq!(read(None).await?.total, 2);
        assert_eq!(read(Some("web")).await?.total, 2);
        assert_channel_visibility_storage(&db, product_id, &historical).await?;
        assert_eq!(read(Some("web")).await?.total, 3);
        assert_eq!(read(Some("mobile")).await?.total, 2);
        let page = service
            .list_published_products_with_locale_fallback(tenant_id, "en", None, Some("web"), 2, 2)
            .await?;
        assert_eq!(page.items[0].id, product_id);
        let tx = db.begin().await?;
        tx.execute_unprepared("UPDATE products SET status='archived'")
            .await?;
        assert!(
            tx.query_one_raw(Statement::from_string(
                DbBackend::Postgres,
                "SELECT 1 FROM product_publication_days"
            ))
            .await?
            .is_none()
        );
        tx.rollback().await?;
        assert_eq!(read(Some("web")).await?.total, 3);
        db.execute_unprepared(
            "UPDATE products SET published_at=to_timestamp(259201), metadata='{}'::jsonb;
             DELETE FROM products WHERE id=md5('1')::uuid",
        )
        .await?;
        let remaining = read(None).await?;
        assert_eq!(remaining.total, 2);
        assert_eq!(remaining.items.len(), 2);
        // Moving a product within its day must change hours despite a zero daily delta.
        db.execute_unprepared(
            "UPDATE products SET published_at=to_timestamp(262801) WHERE id=md5('2')::uuid",
        )
        .await?;
        let counters = db
            .query_one_raw(Statement::from_string(
                DbBackend::Postgres,
                "SELECT count(*) AS buckets FROM product_publication_days
             WHERE (span_seconds=86400 AND day_start=259200 AND items=2)
                OR (span_seconds=3600 AND day_start IN (259200,262800) AND items=1)",
            ))
            .await?
            .ok_or("Missing publication counts")?;
        assert_eq!(counters.try_get::<i64>("", "buckets")?, 3);
        Ok(())
    })
    .await
    .expect("Product channel visibility migration checks");
}

async fn set_product_metadata(
    db: &DatabaseConnection,
    product_id: Uuid,
    metadata: &Value,
) -> Result<(), sea_orm::DbErr> {
    db.execute_raw(Statement::from_sql_and_values(
        DbBackend::Postgres,
        "UPDATE products SET metadata = $1 WHERE id = $2",
        [metadata.clone().into(), product_id.into()],
    ))
    .await?;
    Ok(())
}

async fn assert_channel_visibility_storage(
    db: &DatabaseConnection,
    product_id: Uuid,
    historical: &Value,
) -> Result<(), Box<dyn std::error::Error + Send + Sync>> {
    for metadata in [
        json!({}),
        json!({"channel_visibility": {"allowed_channel_slugs": []}}),
        json!({"channel_visibility": {"allowed_channel_slugs": ["web", "Äshop"]}}),
        json!({"channel_visibility": {"allowed_channel_slugs": ["é".repeat(50)]}}),
        json!({"channel_visibility": {"allowed_channel_slugs": (0..1024).map(|i| format!("store-{i}")).collect::<Vec<_>>()}}),
        json!({"channel_visibility": {"allowed_channel_slugs": (0..1025).map(|i| format!("store-{i}")).collect::<Vec<_>>()}}),
        json!({"channel_visibility": {"allowed_channel_slugs": ["web", 42]}}),
        json!({"channel_visibility": {"allowed_channel_slugs": ["web", "web"]}}),
        json!({"channel_visibility": {"allowed_channel_slugs": ["web", "WEB"]}}),
        json!({"channel_visibility": {"allowed_channel_slugs": ["web", " shop"]}}),
        json!({"channel_visibility": {"allowed_channel_slugs": ["web", ""]}}),
        json!({"channel_visibility": {"allowed_channel_slugs": ["web", null]}}),
        json!({"channel_visibility": {"allowed_channel_slugs": "web"}}),
        json!({"channel_visibility": {}}),
        json!({"channel_visibility": null}),
        json!([]),
        json!(null),
        historical.clone(),
    ] {
        let valid: bool = db
            .query_one_raw(Statement::from_sql_and_values(
                DbBackend::Postgres,
                "SELECT rustok_product_channel_visibility_valid($1) AS valid",
                [metadata.clone().into()],
            ))
            .await?
            .ok_or("visibility validator must return a row")?
            .try_get("", "valid")?;
        assert_eq!(
            valid,
            decode_product_visibility(&metadata).is_ok(),
            "{metadata}"
        );
    }

    db.execute_raw(Statement::from_sql_and_values(
        DbBackend::Postgres,
        "UPDATE products SET vendor = 'historical row updated' WHERE id = $1",
        [product_id.into()],
    ))
    .await?;
    let before = product::Entity::find_by_id(product_id)
        .one(db)
        .await?
        .ok_or("historical Product must exist after migration")?;
    assert_eq!(&before.metadata, historical);
    assert_eq!(before.vendor.as_deref(), Some("historical row updated"));

    let invalid = json!({"channel_visibility": {"allowed_channel_slugs": [42]}});
    let rejected_update = set_product_metadata(db, product_id, &invalid)
        .await
        .expect_err("Product metadata update must reject an invalid allowlist");
    assert!(
        rejected_update
            .to_string()
            .contains("Invalid Product channel visibility metadata")
    );
    assert_eq!(
        product::Entity::find_by_id(product_id).one(db).await?,
        Some(before.clone())
    );

    let rejected_insert = db
        .execute_raw(Statement::from_sql_and_values(
            DbBackend::Postgres,
            "INSERT INTO products (id, tenant_id, metadata) VALUES ($1, $2, $3)",
            [
                Uuid::from_u128(0x102).into(),
                before.tenant_id.into(),
                invalid.into(),
            ],
        ))
        .await
        .expect_err("Product insert must reject an invalid allowlist");
    assert!(
        rejected_insert
            .to_string()
            .contains("Invalid Product channel visibility metadata")
    );

    for channel in [None, Some("web")] {
        let visible = product::Entity::find_by_id(product_id)
            .filter(product_channel_visibility_condition(
                DbBackend::Postgres,
                channel,
            ))
            .one(db)
            .await?;
        assert!(
            visible.is_none(),
            "historical invalid metadata matched {channel:?}"
        );
    }

    let repaired = json!({"channel_visibility": {"allowed_channel_slugs": ["web"]}});
    set_product_metadata(db, product_id, &repaired).await?;
    for (channel, expected) in [(None, false), (Some("web"), true), (Some("mobile"), false)] {
        let visible = product::Entity::find_by_id(product_id)
            .filter(product_channel_visibility_condition(
                DbBackend::Postgres,
                channel,
            ))
            .one(db)
            .await?;
        assert_eq!(visible.is_some(), expected, "channel {channel:?}");
    }
    Ok(())
}

async fn run_storefront_query_plan_checks() -> Result<(), Box<dyn std::error::Error + Send + Sync>>
{
    let large = match std::env::var("RUSTOK_PRODUCT_PLAN_SCALE") {
        Err(std::env::VarError::NotPresent) => false,
        Ok(value) if value == "100m" => true,
        _ => return Err("unset RUSTOK_PRODUCT_PLAN_SCALE or set it to 100m".into()),
    };
    with_product_postgres_databases(["rustok_product_plans"], move |[fixture]| async move {
        let db = fixture.connection();
        db.execute_unprepared(
            r#"
INSERT INTO tenants (id)
SELECT md5('product-plan-tenant-' || tenant_number::text)::uuid
FROM generate_series(1, 10) AS tenant_number;
"#,
        )
        .await?;

        let mut previous_rows = 0;
        let scales: &[i32] = if large {
            &[1_000_000, 10_000_000, 100_000_000]
        } else {
            &[10_000, 100_000, 1_000_000]
        };
        for &total_rows in scales {
            while previous_rows < total_rows {
                let end = (previous_rows + 100_000).min(total_rows);
                seed_products(&db, previous_rows + 1, end, large).await?;
                previous_rows = end;
            }
            db.execute_unprepared("ANALYZE products").await?;

            let page_plan = explain_storefront_page(&db).await?;
            let count_plan = explain_storefront_count(&db).await?;
            let page_ms = execution_time_ms(&page_plan)?;
            let count_ms = execution_time_ms(&count_plan)?;
            let page_plan_text = page_plan.to_string();
            let count_plan_text = count_plan.to_string();

            let uses_publication_index = |plan: &str| {
                plan.contains("idx_products_storefront_published")
                    || plan.contains("idx_products_publication_seek")
            };
            if !uses_publication_index(&page_plan_text) {
                return Err(format!(
                    "storefront page plan at {total_rows} rows did not use \
                     a publication index: {page_plan_text}"
                )
                .into());
            }
            if !large && total_rows >= 100_000 && !uses_publication_index(&count_plan_text) {
                return Err(format!(
                    "storefront count plan at {total_rows} rows did not use \
                     a publication index: {count_plan_text}"
                )
                .into());
            }

            #[allow(clippy::print_stdout)]
            {
                println!(
                    "product_storefront_plan rows={total_rows} page_ms={page_ms:.3} \
                     count_ms={count_ms:.3}"
                );
            }
            if large {
                // A low-selectivity count may legitimately use a parallel scan.
                #[allow(clippy::print_stdout)]
                {
                    println!("single_store rows={total_rows} page={page_plan} count={count_plan}");
                }
            }
        }
        Ok(())
    })
    .await
}

async fn run_tenant_storage_checks() -> Result<(), Box<dyn std::error::Error + Send + Sync>> {
    with_product_postgres_databases(["rustok_product_tenants"], |[fixture]| async move {
        let db = fixture.connection();
        db.execute_unprepared(
            r#"
INSERT INTO tenants (id) VALUES
    ('10000000-0000-0000-0000-000000000001'),
    ('20000000-0000-0000-0000-000000000002');

INSERT INTO products (id, tenant_id) VALUES
    ('10000000-0000-0000-0000-000000000101', '10000000-0000-0000-0000-000000000001'),
    ('20000000-0000-0000-0000-000000000202', '20000000-0000-0000-0000-000000000002');

INSERT INTO taxonomy_terms (id, tenant_id, kind, scope_type, scope_value, canonical_key) VALUES
    ('10000000-0000-0000-0000-000000000111', '10000000-0000-0000-0000-000000000001', 'category', 'module', 'product', 'root'),
    ('10000000-0000-0000-0000-000000000113', '10000000-0000-0000-0000-000000000001', 'category', 'module', 'product', 'unbound'),
    ('20000000-0000-0000-0000-000000000222', '20000000-0000-0000-0000-000000000002', 'category', 'module', 'product', 'root');

INSERT INTO catalog_categories (id, tenant_id, code, path) VALUES
    ('10000000-0000-0000-0000-000000000111', '10000000-0000-0000-0000-000000000001', 'root', 'root'),
    ('20000000-0000-0000-0000-000000000222', '20000000-0000-0000-0000-000000000002', 'root', 'root');

INSERT INTO product_attributes (id, tenant_id, code, value_type) VALUES
    ('10000000-0000-0000-0000-000000000121', '10000000-0000-0000-0000-000000000001', 'material', 'text'),
    ('20000000-0000-0000-0000-000000000242', '20000000-0000-0000-0000-000000000002', 'material', 'text');

INSERT INTO product_attribute_schemas (id, tenant_id, code, status) VALUES
    ('10000000-0000-0000-0000-000000000131', '10000000-0000-0000-0000-000000000001', 'default', 'active'),
    ('20000000-0000-0000-0000-000000000262', '20000000-0000-0000-0000-000000000002', 'default', 'active');

INSERT INTO product_translations (id, product_id, tenant_id, locale, title, handle) VALUES
    ('10000000-0000-0000-0000-000000000141', '10000000-0000-0000-0000-000000000101', '10000000-0000-0000-0000-000000000001', 'en-US', 'Tenant one', 'shared'),
    ('20000000-0000-0000-0000-000000000282', '20000000-0000-0000-0000-000000000202', '20000000-0000-0000-0000-000000000002', 'en-US', 'Tenant two', 'shared');

INSERT INTO catalog_category_seo_translations (category_id, tenant_id, locale, meta_title) VALUES
    ('10000000-0000-0000-0000-000000000111', '10000000-0000-0000-0000-000000000001', 'en-US', 'Shared'),
    ('20000000-0000-0000-0000-000000000222', '20000000-0000-0000-0000-000000000002', 'en-US', 'Shared');
INSERT INTO product_attribute_translations (id, attribute_id, locale, label) VALUES
    ('10000000-0000-0000-0000-000000000161', '10000000-0000-0000-0000-000000000121', 'en-US', 'Shared'),
    ('20000000-0000-0000-0000-000000000302', '20000000-0000-0000-0000-000000000242', 'en-US', 'Shared');
INSERT INTO product_attribute_schema_translations (id, schema_id, locale, name) VALUES
    ('10000000-0000-0000-0000-000000000171', '10000000-0000-0000-0000-000000000131', 'en-US', 'Shared'),
    ('20000000-0000-0000-0000-000000000312', '20000000-0000-0000-0000-000000000262', 'en-US', 'Shared');
"#,
        )
        .await?;

        for (sql, constraint) in [
            (
                "INSERT INTO product_translations (id, product_id, tenant_id, locale, title, handle) \
                 VALUES ('30000000-0000-0000-0000-000000000001', \
                 '10000000-0000-0000-0000-000000000101', \
                 '20000000-0000-0000-0000-000000000002', 'de-DE', 'Cross', 'cross')",
                "fk_product_translations_product_tenant",
            ),
            (
                "INSERT INTO catalog_categories (id, tenant_id, code, path, level) \
                 VALUES ('10000000-0000-0000-0000-000000000113', \
                 '20000000-0000-0000-0000-000000000002', \
                 'cross', 'root/cross', 1)",
                "fk_catalog_categories_taxonomy_term",
            ),
            (
                "INSERT INTO product_attribute_schema_attributes \
                 (id, tenant_id, schema_id, attribute_id) VALUES \
                 ('30000000-0000-0000-0000-000000000003', \
                 '20000000-0000-0000-0000-000000000002', \
                 '20000000-0000-0000-0000-000000000262', \
                 '10000000-0000-0000-0000-000000000121')",
                "fk_product_attribute_schema_attributes_attribute_tenant",
            ),
            (
                "INSERT INTO category_attribute_schema_assignments \
                 (id, tenant_id, category_id, mode, schema_id) VALUES \
                 ('30000000-0000-0000-0000-000000000004', \
                 '20000000-0000-0000-0000-000000000002', \
                 '20000000-0000-0000-0000-000000000222', 'use_schema', \
                 '10000000-0000-0000-0000-000000000131')",
                "fk_category_attribute_schema_assignments_schema_tenant",
            ),
            (
                "INSERT INTO product_attribute_values \
                 (id, tenant_id, product_id, attribute_id, value_text) VALUES \
                 ('30000000-0000-0000-0000-000000000005', \
                 '20000000-0000-0000-0000-000000000002', \
                 '20000000-0000-0000-0000-000000000202', \
                 '10000000-0000-0000-0000-000000000121', 'cross')",
                "not owned by tenant",
            ),
            (
                "INSERT INTO product_categories (tenant_id, product_id, category_id) VALUES \
                 ('20000000-0000-0000-0000-000000000002', \
                 '20000000-0000-0000-0000-000000000202', \
                 '10000000-0000-0000-0000-000000000111')",
                "fk_product_categories_category_tenant",
            ),
        ] {
            assert_constraint_rejection(&db, sql, constraint).await?;
        }

        let row = db
            .query_one_raw(Statement::from_string(
                DbBackend::Postgres,
                r#"
SELECT
    (SELECT COUNT(*) FROM catalog_category_seo_translations translation
     JOIN catalog_categories owner ON owner.id = translation.category_id
     WHERE owner.tenant_id = '10000000-0000-0000-0000-000000000001') AS category_count,
    (SELECT COUNT(*) FROM product_attribute_translations translation
     JOIN product_attributes owner ON owner.id = translation.attribute_id
     WHERE owner.tenant_id = '10000000-0000-0000-0000-000000000001') AS attribute_count,
    (SELECT COUNT(*) FROM product_attribute_schema_translations translation
     JOIN product_attribute_schemas owner ON owner.id = translation.schema_id
     WHERE owner.tenant_id = '10000000-0000-0000-0000-000000000001') AS schema_count
"#,
            ))
            .await?
            .ok_or("tenant-owned translation query returned no row")?;
        for column in ["category_count", "attribute_count", "schema_count"] {
            let count: i64 = row.try_get("", column)?;
            if count != 1 {
                return Err(format!(
                    "tenant-owned translation join {column} returned {count}, expected 1"
                )
                .into());
            }
        }

        Ok(())
    })
    .await
}

async fn assert_constraint_rejection(
    db: &DatabaseConnection,
    sql: &str,
    constraint: &str,
) -> Result<(), Box<dyn std::error::Error + Send + Sync>> {
    let error = db
        .execute_raw(Statement::from_string(DbBackend::Postgres, sql))
        .await
        .expect_err("cross-tenant Product storage write must be rejected");
    if !error.to_string().contains(constraint) {
        return Err(format!(
            "cross-tenant write expected {constraint}, got an unexpected error: {error}"
        )
        .into());
    }
    Ok(())
}

async fn seed_products(
    db: &DatabaseConnection,
    first_row: i32,
    last_row: i32,
    single_store: bool,
) -> Result<(), Box<dyn std::error::Error + Send + Sync>> {
    let inserted = db.execute_raw(Statement::from_string(
        DbBackend::Postgres,
        format!(
            r#"
INSERT INTO products (
    id,
    tenant_id,
    status,
    metadata,
    created_at,
    updated_at,
    published_at
)
SELECT
    md5('product-plan-product-' || item::text)::uuid,
    md5('product-plan-tenant-' || (CASE WHEN {single_store} THEN 1 ELSE (item % 10) + 1 END)::text)::uuid,
    (
        CASE
            WHEN {single_store} THEN 'active'
            WHEN item % 13 = 0 THEN 'draft'
            WHEN item % 17 = 0 THEN 'archived'
            ELSE 'active'
        END
    )::product_status_enum,
    CASE
        WHEN NOT {single_store} AND item % 7 = 0 THEN
            '{{"channel_visibility":{{"allowed_channel_slugs":["wholesale"]}}}}'::jsonb
        ELSE '{{}}'::jsonb
    END,
    TIMESTAMPTZ '2025-01-01 00:00:00+00' + item * INTERVAL '1 second',
    TIMESTAMPTZ '2025-01-01 00:00:00+00' + item * INTERVAL '1 second',
    TIMESTAMPTZ '2025-01-01 00:00:00+00' + item * INTERVAL '1 second'
FROM generate_series({first_row}, {last_row}) AS item
"#
        ),
    ))
    .await?;
    if inserted.rows_affected() != u64::try_from(last_row - first_row + 1)? {
        return Err("incomplete product fixture batch".into());
    }
    Ok(())
}

async fn explain_storefront_page(
    db: &DatabaseConnection,
) -> Result<Value, Box<dyn std::error::Error + Send + Sync>> {
    explain_json(
        db,
        r#"
EXPLAIN (ANALYZE, BUFFERS, FORMAT JSON)
SELECT id
FROM products
WHERE tenant_id = md5('product-plan-tenant-1')::uuid
  AND status = 'active'::product_status_enum
  AND published_at IS NOT NULL
  AND rustok_product_channel_visibility_valid(products.metadata)
  AND COALESCE(
      products.metadata #> '{channel_visibility,allowed_channel_slugs}',
      '[]'::jsonb
  ) = '[]'::jsonb
ORDER BY published_at DESC, created_at DESC, id DESC
LIMIT 48
"#,
    )
    .await
}

async fn explain_storefront_count(
    db: &DatabaseConnection,
) -> Result<Value, Box<dyn std::error::Error + Send + Sync>> {
    explain_json(
        db,
        r#"
EXPLAIN (ANALYZE, BUFFERS, FORMAT JSON)
SELECT COUNT(*)
FROM products
WHERE tenant_id = md5('product-plan-tenant-1')::uuid
  AND status = 'active'::product_status_enum
  AND published_at IS NOT NULL
  AND rustok_product_channel_visibility_valid(products.metadata)
  AND COALESCE(
      products.metadata #> '{channel_visibility,allowed_channel_slugs}',
      '[]'::jsonb
  ) = '[]'::jsonb
"#,
    )
    .await
}

async fn explain_json(
    db: &DatabaseConnection,
    sql: &str,
) -> Result<Value, Box<dyn std::error::Error + Send + Sync>> {
    let row = db
        .query_one_raw(Statement::from_string(DbBackend::Postgres, sql))
        .await?
        .ok_or("EXPLAIN must return one row")?;
    Ok(row.try_get("", "QUERY PLAN")?)
}

fn execution_time_ms(plan: &Value) -> Result<f64, Box<dyn std::error::Error + Send + Sync>> {
    plan.as_array()
        .and_then(|items| items.first())
        .and_then(|item| item.get("Execution Time"))
        .and_then(Value::as_f64)
        .ok_or_else(|| "EXPLAIN plan is missing Execution Time".into())
}

async fn assert_target_schema(
    db: &DatabaseConnection,
) -> Result<(), Box<dyn std::error::Error + Send + Sync>> {
    for (table, columns) in [
        (
            "products",
            &[
                "is_gift_card",
                "discountable",
                "weight",
                "length",
                "height",
                "width",
                "hs_code",
                "origin_country",
                "mid_code",
                "external_id",
                "deleted_at",
            ][..],
        ),
        ("product_translations", &["subtitle", "material"][..]),
        ("product_options", &["name", "values"][..]),
        ("product_images", &["url", "metadata", "created_at"][..]),
        (
            "product_variants",
            &[
                "length",
                "height",
                "width",
                "hs_code",
                "origin_country",
                "mid_code",
                "metadata",
                "deleted_at",
            ][..],
        ),
        ("catalog_categories", &["parent_id", "slug", "position"][..]),
    ] {
        for column in columns {
            assert_column_missing(db, table, column).await?;
        }
    }

    assert_column_contract(db, "product_images", "media_id", "uuid", false).await?;
    assert_column_contract(db, "product_variants", "weight", "numeric", true).await?;
    assert_column_contract(db, "products", "revision", "integer", false).await?;
    assert_column_contract(db, "product_variants", "revision", "bigint", false).await?;
    assert_table_missing(db, "product_catalog_category_taxonomy_bindings").await?;
    assert_table_missing(db, "catalog_category_closure").await?;
    assert_table_missing(db, "catalog_category_translations").await?;
    Ok(())
}

async fn assert_target_values(
    db: &DatabaseConnection,
) -> Result<(), Box<dyn std::error::Error + Send + Sync>> {
    db.execute_unprepared(
        r#"
INSERT INTO tenants (id)
VALUES ('00000000-0000-0000-0000-000000000001');
INSERT INTO products (id, tenant_id)
VALUES (
    '00000000-0000-0000-0000-000000000101',
    '00000000-0000-0000-0000-000000000001'
);
INSERT INTO product_variants (id, product_id, tenant_id, weight)
VALUES (
    '00000000-0000-0000-0000-000000000121',
    '00000000-0000-0000-0000-000000000101',
    '00000000-0000-0000-0000-000000000001',
    1.25
);
"#,
    )
    .await?;

    let row = db
        .query_one_raw(Statement::from_string(
            DbBackend::Postgres,
            "SELECT weight FROM product_variants \
             WHERE id = '00000000-0000-0000-0000-000000000121'",
        ))
        .await?
        .ok_or("inserted weighted variant must exist")?;
    let weight: Decimal = row.try_get("", "weight")?;
    if weight != Decimal::new(125, 2) {
        return Err(format!("variant weight precision was not preserved: {weight}").into());
    }

    let revision_row = db
        .query_one_raw(Statement::from_string(
            DbBackend::Postgres,
            "SELECT revision, index_revision FROM product_variants \
             WHERE id = '00000000-0000-0000-0000-000000000121'",
        ))
        .await?
        .ok_or("inserted variant must expose its initial revisions")?;
    let initial_revision: i64 = revision_row.try_get("", "revision")?;
    let initial_index_revision: i64 = revision_row.try_get("", "index_revision")?;
    if initial_revision != 1 || initial_index_revision != 1 {
        return Err(format!(
            "new variant revisions must start at 1, got business={initial_revision}, index={initial_index_revision}"
        ).into());
    }

    db.execute_unprepared(
        "UPDATE product_variants SET inventory_quantity = inventory_quantity + 1 \
         WHERE id = '00000000-0000-0000-0000-000000000121'",
    )
    .await?;
    let updated_revision_row = db
        .query_one_raw(Statement::from_string(
            DbBackend::Postgres,
            "SELECT revision, index_revision FROM product_variants \
             WHERE id = '00000000-0000-0000-0000-000000000121'",
        ))
        .await?
        .ok_or("updated variant must remain available")?;
    let updated_revision: i64 = updated_revision_row.try_get("", "revision")?;
    let updated_index_revision: i64 = updated_revision_row.try_get("", "index_revision")?;
    if updated_revision != 2 || updated_index_revision != 2 {
        return Err(format!(
            "variant row updates must advance both counters once, got business={updated_revision}, index={updated_index_revision}"
        ).into());
    }

    // Pricing's owner touch updates the Index watermark without changing another field.
    // The independent business revision trigger must still advance the editor predecessor.
    db.execute_unprepared(
        "UPDATE product_variants SET index_revision = index_revision \
         WHERE id = '00000000-0000-0000-0000-000000000121'",
    )
    .await?;
    let touched_revision_row = db
        .query_one_raw(Statement::from_string(
            DbBackend::Postgres,
            "SELECT revision, index_revision FROM product_variants \
             WHERE id = '00000000-0000-0000-0000-000000000121'",
        ))
        .await?
        .ok_or("touched variant must remain available")?;
    let touched_revision: i64 = touched_revision_row.try_get("", "revision")?;
    let touched_index_revision: i64 = touched_revision_row.try_get("", "index_revision")?;
    if touched_revision != 3 || touched_index_revision != 3 {
        return Err(format!(
            "Pricing owner touch must advance both counters once, got business={touched_revision}, index={touched_index_revision}"
        ).into());
    }

    // A reused hard-delete identity must seed its business revision above the retained
    // predecessor as well as seeding the Index watermark above the tombstone. An owner
    // with no axes must retain exactly one default Variant, so exercise the committed
    // deletion/recreation on a separate configured Product instead.
    const REVISION_TENANT: &str = "00000000-0000-0000-0000-000000000001";
    const REVISION_PRODUCT: &str = "00000000-0000-0000-0000-000000000102";
    const REVISION_VARIANT: &str = "00000000-0000-0000-0000-000000000122";
    db.execute_unprepared(&format!(
        "INSERT INTO products (id, tenant_id) VALUES ('{REVISION_PRODUCT}', '{REVISION_TENANT}')"
    ))
    .await?;
    let axis = RevisionAxisFixture::seed(db, REVISION_TENANT, &[REVISION_PRODUCT]).await?;
    axis.insert_variant(db, REVISION_PRODUCT, REVISION_VARIANT)
        .await?;
    db.execute_unprepared(
        "UPDATE product_variants SET inventory_quantity = inventory_quantity + 1 \
         WHERE id = '00000000-0000-0000-0000-000000000122'",
    )
    .await?;
    db.execute_unprepared(
        "DELETE FROM product_variants WHERE id = '00000000-0000-0000-0000-000000000122'",
    )
    .await?;
    axis.insert_variant(db, REVISION_PRODUCT, REVISION_VARIANT)
        .await?;
    let recreated_revision_row = db
        .query_one_raw(Statement::from_string(
            DbBackend::Postgres,
            "SELECT revision, index_revision FROM product_variants \
             WHERE id = '00000000-0000-0000-0000-000000000122'",
        ))
        .await?
        .ok_or("recreated variant must expose retained revisions")?;
    let recreated_revision: i64 = recreated_revision_row.try_get("", "revision")?;
    let recreated_index_revision: i64 = recreated_revision_row.try_get("", "index_revision")?;
    if recreated_revision != 4 || recreated_index_revision != 4 {
        return Err(format!(
            "recreated variant revisions must advance above the delete tombstone, got business={recreated_revision}, index={recreated_index_revision}"
        ).into());
    }

    let error = db
        .execute_unprepared(
            r#"
INSERT INTO product_images (id, product_id, media_id, position)
VALUES (
    '00000000-0000-0000-0000-000000000131',
    '00000000-0000-0000-0000-000000000101',
    NULL,
    0
)
"#,
        )
        .await
        .expect_err("a Product image without a Media-owned UUID must be rejected");
    if !error.to_string().contains("media_id") {
        return Err(format!("missing media_id returned an unexpected error: {error}").into());
    }

    db.execute_unprepared(
        r#"
INSERT INTO product_images (id, product_id, media_id, position)
VALUES (
    '00000000-0000-0000-0000-000000000132',
    '00000000-0000-0000-0000-000000000101',
    '00000000-0000-0000-0000-000000000133',
    0
)
"#,
    )
    .await?;
    assert_constraint_rejection(
        db,
        r#"
INSERT INTO product_images (id, product_id, media_id, position)
VALUES (
    '00000000-0000-0000-0000-000000000134',
    '00000000-0000-0000-0000-000000000101',
    '00000000-0000-0000-0000-000000000135',
    -1
)
"#,
        "chk_product_images_position_nonnegative",
    )
    .await?;
    assert_constraint_rejection(
        db,
        r#"
INSERT INTO product_images (id, product_id, media_id, position)
VALUES (
    '00000000-0000-0000-0000-000000000136',
    '00000000-0000-0000-0000-000000000101',
    '00000000-0000-0000-0000-000000000137',
    0
)
"#,
        "uq_product_images_product_position",
    )
    .await?;

    // Build one configured axis through raw storage writes, then prove the deferred state
    // trigger also protects direct changes to product_variant_attribute_values. This closes the
    // gap where only option-row writes were previously observed by the invariant trigger.
    db.execute_unprepared(
        r#"
BEGIN;
INSERT INTO product_attributes (id, tenant_id, code, value_type, scope)
VALUES (
    '00000000-0000-0000-0000-000000000141',
    '00000000-0000-0000-0000-000000000001',
    'size',
    'select',
    'variant'
);
INSERT INTO product_attributes (id, tenant_id, code, value_type, scope)
VALUES (
    '00000000-0000-0000-0000-000000000146',
    '00000000-0000-0000-0000-000000000001',
    'color',
    'select',
    'variant'
);
INSERT INTO product_attribute_options (id, tenant_id, attribute_id, code)
VALUES (
    '00000000-0000-0000-0000-000000000142',
    '00000000-0000-0000-0000-000000000001',
    '00000000-0000-0000-0000-000000000141',
    'small'
);
INSERT INTO product_variant_axes (id, tenant_id, product_id, attribute_id, position)
VALUES (
    '00000000-0000-0000-0000-000000000143',
    '00000000-0000-0000-0000-000000000001',
    '00000000-0000-0000-0000-000000000101',
    '00000000-0000-0000-0000-000000000141',
    0
);
INSERT INTO product_variant_axis_values (id, tenant_id, axis_id, option_id, position)
VALUES (
    '00000000-0000-0000-0000-000000000144',
    '00000000-0000-0000-0000-000000000001',
    '00000000-0000-0000-0000-000000000143',
    '00000000-0000-0000-0000-000000000142',
    0
);
INSERT INTO product_variant_attribute_values (id, tenant_id, variant_id, attribute_id)
VALUES (
    '00000000-0000-0000-0000-000000000145',
    '00000000-0000-0000-0000-000000000001',
    '00000000-0000-0000-0000-000000000121',
    '00000000-0000-0000-0000-000000000141'
);
INSERT INTO product_variant_attribute_value_options (tenant_id, value_id, option_id)
VALUES (
    '00000000-0000-0000-0000-000000000001',
    '00000000-0000-0000-0000-000000000145',
    '00000000-0000-0000-0000-000000000142'
);
COMMIT;
"#,
    )
    .await?;
    assert_constraint_rejection(
        db,
        "UPDATE product_variant_attribute_values \
         SET attribute_id = '00000000-0000-0000-0000-000000000146' \
         WHERE id = '00000000-0000-0000-0000-000000000145'",
        "does not have exactly one active allowed assignment",
    )
    .await?;
    assert_constraint_rejection(
        db,
        "UPDATE product_attribute_options SET archived_at = now() \
         WHERE id = '00000000-0000-0000-0000-000000000142'",
        "inactive or mismatched variant axis option",
    )
    .await?;
    assert_constraint_rejection(
        db,
        "DELETE FROM product_variant_attribute_values \
         WHERE id = '00000000-0000-0000-0000-000000000145'",
        "does not have exactly one active allowed assignment",
    )
    .await?;
    Ok(())
}

/// A real single-axis schema shared by Products that may exchange a Variant.
/// Empty configured Products are valid; no-axis Products cannot lose their last default.
struct RevisionAxisFixture {
    tenant_id: Uuid,
    attribute_id: Uuid,
    option_id: Uuid,
}

impl RevisionAxisFixture {
    async fn seed(
        db: &DatabaseConnection,
        tenant_id: &str,
        product_ids: &[&str],
    ) -> Result<Self, Box<dyn std::error::Error + Send + Sync>> {
        let tenant_id = Uuid::parse_str(tenant_id)?;
        let attribute_id = Uuid::new_v4();
        let option_id = Uuid::new_v4();
        let tx = db.begin().await?;
        tx.execute_unprepared(&format!(
            "INSERT INTO product_attributes (id, tenant_id, code, value_type, scope)
             VALUES ('{attribute_id}', '{tenant_id}', 'revision-{attribute_id}', 'select', 'variant');
             INSERT INTO product_attribute_options (id, tenant_id, attribute_id, code)
             VALUES ('{option_id}', '{tenant_id}', '{attribute_id}', 'revision-option')"
        ))
        .await?;
        for product_id in product_ids {
            let product_id = Uuid::parse_str(product_id)?;
            let axis_id = Uuid::new_v4();
            let allowed_id = Uuid::new_v4();
            tx.execute_unprepared(&format!(
                "INSERT INTO product_variant_axes (id, tenant_id, product_id, attribute_id, position)
                 VALUES ('{axis_id}', '{tenant_id}', '{product_id}', '{attribute_id}', 0);
                 INSERT INTO product_variant_axis_values (id, tenant_id, axis_id, option_id, position)
                 VALUES ('{allowed_id}', '{tenant_id}', '{axis_id}', '{option_id}', 0)"
            ))
            .await?;
        }
        tx.commit().await?;
        Ok(Self {
            tenant_id,
            attribute_id,
            option_id,
        })
    }

    async fn insert_variant(
        &self,
        db: &DatabaseConnection,
        product_id: &str,
        variant_id: &str,
    ) -> Result<(), Box<dyn std::error::Error + Send + Sync>> {
        let product_id = Uuid::parse_str(product_id)?;
        let variant_id = Uuid::parse_str(variant_id)?;
        let value_id = Uuid::new_v4();
        let Self {
            tenant_id,
            attribute_id,
            option_id,
        } = self;
        // Persist the exact derived identity with its supporting assignment in one
        // transaction, so the deferred validation never needs a spurious revision bump.
        let tx = db.begin().await?;
        tx.execute_unprepared(&format!(
            "INSERT INTO product_variants (id, product_id, tenant_id, position, combination_identity)
             VALUES ('{variant_id}', '{product_id}', '{tenant_id}', 0, '{attribute_id}:{option_id}');
             INSERT INTO product_variant_attribute_values (id, tenant_id, variant_id, attribute_id)
             VALUES ('{value_id}', '{tenant_id}', '{variant_id}', '{attribute_id}');
             INSERT INTO product_variant_attribute_value_options (tenant_id, value_id, option_id)
             VALUES ('{tenant_id}', '{value_id}', '{option_id}')"
        ))
        .await?;
        tx.commit().await?;
        Ok(())
    }
}

async fn product_revision_pair(
    db: &DatabaseConnection,
    product_id: &str,
) -> Result<(i32, i64), Box<dyn std::error::Error + Send + Sync>> {
    let row = db
        .query_one_raw(Statement::from_string(
            DbBackend::Postgres,
            format!("SELECT revision, index_revision FROM products WHERE id = '{product_id}'"),
        ))
        .await?
        .ok_or("Product revision row must exist")?;
    Ok((
        row.try_get("", "revision")?,
        row.try_get("", "index_revision")?,
    ))
}

async fn product_variant_revision(
    db: &DatabaseConnection,
    tenant_id: &str,
    variant_id: &str,
) -> Result<i64, Box<dyn std::error::Error + Send + Sync>> {
    let row = db
        .query_one_raw(Statement::from_string(
            DbBackend::Postgres,
            format!("SELECT revision FROM product_variants WHERE tenant_id = '{tenant_id}' AND id = '{variant_id}'"),
        ))
        .await?
        .ok_or("ProductVariant revision row must exist")?;
    Ok(row.try_get("", "revision")?)
}

async fn assert_variant_membership_revision_contract(
    db: &DatabaseConnection,
) -> Result<(), Box<dyn std::error::Error + Send + Sync>> {
    const TENANT_ID: &str = "00000000-0000-0000-0000-000000000001";
    const PRODUCT_A: &str = "00000000-0000-0000-0000-000000000202";
    const PRODUCT_B: &str = "00000000-0000-0000-0000-000000000203";
    const EXHAUSTED_PRODUCT: &str = "00000000-0000-0000-0000-000000000204";
    const VARIANT_ID: &str = "00000000-0000-0000-0000-000000000223";
    const EXHAUSTED_VARIANT_ID: &str = "00000000-0000-0000-0000-000000000224";
    const PRODUCT_C: &str = "00000000-0000-0000-0000-000000000205";
    const AXIS_VARIANT_ID: &str = "00000000-0000-0000-0000-000000000225";

    db.execute_unprepared(&format!(
        "INSERT INTO products (id, tenant_id) VALUES
         ('{PRODUCT_A}', '{TENANT_ID}'),
         ('{PRODUCT_B}', '{TENANT_ID}')"
    ))
    .await?;
    if product_revision_pair(db, PRODUCT_A).await? != (1, 1)
        || product_revision_pair(db, PRODUCT_B).await? != (1, 1)
    {
        return Err("new Products must start with business and Index revisions at 1".into());
    }

    // Both owners admit this configured SKU. In particular, Product A can have zero
    // variants after deletion or transfer without breaking the single-default contract.
    let membership_axis = RevisionAxisFixture::seed(db, TENANT_ID, &[PRODUCT_A, PRODUCT_B]).await?;
    membership_axis
        .insert_variant(db, PRODUCT_A, VARIANT_ID)
        .await?;
    if product_revision_pair(db, PRODUCT_A).await? != (2, 2) {
        return Err(
            "variant insertion must advance the parent Product business and Index revisions once"
                .into(),
        );
    }

    // Simulate the Product write path: it persists the full derived identity before COMMIT.
    // Deferred option-row triggers must not rewrite the Variant after its response snapshot.
    db.execute_unprepared(&format!(
        "INSERT INTO products (id, tenant_id) VALUES ('{PRODUCT_C}', '{TENANT_ID}')"
    ))
    .await?;
    db.execute_unprepared(&format!(
        "INSERT INTO product_variants (id, product_id, tenant_id, position) VALUES ('{AXIS_VARIANT_ID}', '{PRODUCT_C}', '{TENANT_ID}', 0)"
    )).await?;
    if product_revision_pair(db, PRODUCT_C).await? != (2, 2) {
        return Err("axis test Variant insertion must advance its parent Product once".into());
    }
    const ATTRIBUTE_A: &str = "00000000-0000-0000-0000-000000000301";
    const ATTRIBUTE_B: &str = "00000000-0000-0000-0000-000000000302";
    const OPTION_A: &str = "00000000-0000-0000-0000-000000000311";
    const OPTION_B: &str = "00000000-0000-0000-0000-000000000312";
    const AXIS_A: &str = "00000000-0000-0000-0000-000000000321";
    const AXIS_B: &str = "00000000-0000-0000-0000-000000000322";
    const AXIS_VALUE_A: &str = "00000000-0000-0000-0000-000000000331";
    const AXIS_VALUE_B: &str = "00000000-0000-0000-0000-000000000332";
    const VALUE_A: &str = "00000000-0000-0000-0000-000000000341";
    const VALUE_B: &str = "00000000-0000-0000-0000-000000000342";
    let combination_identity = format!("{ATTRIBUTE_A}:{OPTION_A};{ATTRIBUTE_B}:{OPTION_B}");
    db.execute_unprepared(&format!(
        r#"
BEGIN;
INSERT INTO product_attributes (id, tenant_id, code, value_type, scope) VALUES
    ('{ATTRIBUTE_A}', '{TENANT_ID}', 'size_revision_test', 'select', 'variant'),
    ('{ATTRIBUTE_B}', '{TENANT_ID}', 'color_revision_test', 'select', 'variant');
INSERT INTO product_attribute_options (id, tenant_id, attribute_id, code) VALUES
    ('{OPTION_A}', '{TENANT_ID}', '{ATTRIBUTE_A}', 'small'),
    ('{OPTION_B}', '{TENANT_ID}', '{ATTRIBUTE_B}', 'blue');
INSERT INTO product_variant_axes (id, tenant_id, product_id, attribute_id, position) VALUES
    ('{AXIS_A}', '{TENANT_ID}', '{PRODUCT_C}', '{ATTRIBUTE_A}', 0),
    ('{AXIS_B}', '{TENANT_ID}', '{PRODUCT_C}', '{ATTRIBUTE_B}', 1);
INSERT INTO product_variant_axis_values (id, tenant_id, axis_id, option_id, position) VALUES
    ('{AXIS_VALUE_A}', '{TENANT_ID}', '{AXIS_A}', '{OPTION_A}', 0),
    ('{AXIS_VALUE_B}', '{TENANT_ID}', '{AXIS_B}', '{OPTION_B}', 0);
INSERT INTO product_variant_attribute_values (id, tenant_id, variant_id, attribute_id) VALUES
    ('{VALUE_A}', '{TENANT_ID}', '{AXIS_VARIANT_ID}', '{ATTRIBUTE_A}'),
    ('{VALUE_B}', '{TENANT_ID}', '{AXIS_VARIANT_ID}', '{ATTRIBUTE_B}');
INSERT INTO product_variant_attribute_value_options (tenant_id, value_id, option_id) VALUES
    ('{TENANT_ID}', '{VALUE_A}', '{OPTION_A}'),
    ('{TENANT_ID}', '{VALUE_B}', '{OPTION_B}');
UPDATE product_variants
SET combination_identity = '{combination_identity}'
WHERE tenant_id = '{TENANT_ID}' AND id = '{AXIS_VARIANT_ID}';
COMMIT;
"#
    ))
    .await?;
    let revision_after_axis_assignment =
        product_variant_revision(db, TENANT_ID, AXIS_VARIANT_ID).await?;
    if revision_after_axis_assignment != 2 {
        return Err(format!(
            "deferred combination identity triggers must not bump an already-current Variant revision; got {revision_after_axis_assignment}, expected 2"
        ).into());
    }
    if product_revision_pair(db, PRODUCT_C).await? != (2, 2) {
        return Err("axis value maintenance must not advance the parent Product revision".into());
    }

    // Ordinary Variant field updates are not membership changes and must not advance Product CAS.
    db.execute_unprepared(&format!(
        "UPDATE product_variants
         SET inventory_quantity = inventory_quantity + 1
         WHERE id = '{VARIANT_ID}'"
    ))
    .await?;
    if product_revision_pair(db, PRODUCT_A).await? != (2, 2) {
        return Err(
            "non-membership Variant updates must not advance the parent Product revision".into(),
        );
    }

    db.execute_unprepared(&format!(
        "DELETE FROM product_variants WHERE id = '{VARIANT_ID}'"
    ))
    .await?;
    if product_revision_pair(db, PRODUCT_A).await? != (3, 3) {
        return Err(
            "variant deletion must advance the parent Product business and Index revisions once"
                .into(),
        );
    }

    // Reusing a tombstoned Variant identity is a new membership event too.
    membership_axis
        .insert_variant(db, PRODUCT_A, VARIANT_ID)
        .await?;
    if product_revision_pair(db, PRODUCT_A).await? != (4, 4) {
        return Err("recreated Variant membership must advance the parent Product revision".into());
    }

    db.execute_unprepared(&format!(
        "UPDATE product_variants
         SET product_id = '{PRODUCT_B}'
         WHERE id = '{VARIANT_ID}'"
    ))
    .await?;
    if product_revision_pair(db, PRODUCT_A).await? != (5, 5)
        || product_revision_pair(db, PRODUCT_B).await? != (2, 2)
    {
        return Err("moving a Variant must advance both affected Product revisions once".into());
    }

    db.execute_unprepared(&format!(
        "INSERT INTO products (id, tenant_id, revision)
         VALUES ('{EXHAUSTED_PRODUCT}', '{TENANT_ID}', 2147483647)"
    ))
    .await?;
    let error = db
        .execute_unprepared(&format!(
            "INSERT INTO product_variants (id, product_id, tenant_id, position)
             VALUES ('{EXHAUSTED_VARIANT_ID}', '{EXHAUSTED_PRODUCT}', '{TENANT_ID}', 0)"
        ))
        .await
        .expect_err("variant membership must refuse an exhausted Product revision");
    if !error
        .to_string()
        .contains("product revision exhausted for variant membership change")
    {
        return Err(format!("unexpected exhausted Product revision error: {error}").into());
    }
    let exhausted_variant_count: i64 = db
        .query_one_raw(Statement::from_string(
            DbBackend::Postgres,
            format!(
                "SELECT COUNT(*) AS count FROM product_variants WHERE id = '{EXHAUSTED_VARIANT_ID}'"
            ),
        ))
        .await?
        .ok_or("exhausted Variant count query must return one row")?
        .try_get("", "count")?;
    if exhausted_variant_count != 0 {
        return Err("an exhausted Product revision must not admit a new Variant".into());
    }

    Ok(())
}
