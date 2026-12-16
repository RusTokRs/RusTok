#![cfg(feature = "mod-product")]

use std::{collections::BTreeSet, env, error::Error};

use rustok_core::{MigrationSource, ModuleRegistry};
use rustok_index::{
    EntityKey, EntityName, FieldName, FieldPath, FilterExpr, IndexModule, IndexMutation,
    IndexQuery, IndexQueryPage, IndexQueryPort, IndexQueryScope, IndexSourceLoadRequest,
    IndexValue, LinkName, LocaleKey, LocalizedEntityQuery, ModuleName, MutationApplyOutcome,
    MutationDelivery, OrderDirection, OrderExpr, Pagination, PostgresMutationStore,
    PostgresSchemaRegistrationStore, SchemaRef, SchemaVersion, SharedIndexQueryRuntime,
    SharedIndexSchemaRegistry, SharedIndexSourceRegistry, materialize_index_source_registry,
    materialize_postgres_index_query_runtime, materialize_postgres_index_sources,
};
use rustok_runtime::{HostRuntimeContext, ModuleWorkRegistrations, ModuleWorkScheduler};
use sea_orm::{
    ConnectOptions, ConnectionTrait, Database, DatabaseConnection, DbBackend, Statement,
};
use sea_orm_migration::SchemaManager;
use uuid::Uuid;

const DATABASE_ENV: &str = "RUSTOK_INDEX_TEST_DATABASE_URL";
const PRODUCT_SOURCE: &str = "product-postgres-primary";
const PRODUCT_VARIANT_SOURCE: &str = "product-variant-postgres-primary";
const SALES_CHANNEL_SOURCE: &str = "sales-channel-postgres-primary";

const TENANT_ID: Uuid = Uuid::from_u128(1);
const PRODUCT_A_ID: Uuid = Uuid::from_u128(101);
const PRODUCT_B_ID: Uuid = Uuid::from_u128(102);
const PRODUCT_A_TRANSLATION_ID: Uuid = Uuid::from_u128(111);
const PRODUCT_B_TRANSLATION_ID: Uuid = Uuid::from_u128(112);
const VARIANT_A_ID: Uuid = Uuid::from_u128(201);
const VARIANT_B_ID: Uuid = Uuid::from_u128(202);
const CHANNEL_A_ID: Uuid = Uuid::from_u128(301);
const CHANNEL_B_ID: Uuid = Uuid::from_u128(302);

const VARIANT_A_OLD_SKU: &str = "middle-stale-sku";
const VARIANT_A_CURRENT_SKU: &str = "alpha-current-sku";
const VARIANT_B_SKU: &str = "zulu-stable-sku";
const CHANNEL_A_OLD_NAME: &str = "Middle stale channel";
const CHANNEL_A_CURRENT_NAME: &str = "Alpha current channel";
const CHANNEL_B_NAME: &str = "Zulu stable channel";

type TestResult<T> = Result<T, Box<dyn Error + Send + Sync>>;

struct TestDatabase {
    control: DatabaseConnection,
    migration: DatabaseConnection,
    work: DatabaseConnection,
    source: DatabaseConnection,
    mutation: DatabaseConnection,
    query: DatabaseConnection,
    writer: DatabaseConnection,
    database_url: String,
    schema_name: String,
}

impl TestDatabase {
    async fn setup() -> TestResult<Option<Self>> {
        Self::setup_with_product(true).await
    }

    async fn setup_with_product(include_product: bool) -> TestResult<Option<Self>> {
        let Some(database_url) = database_url() else {
            #[allow(clippy::print_stderr)]
            {
                eprintln!(
                    "{DATABASE_ENV} is not set to a PostgreSQL URL; skipping linked-target availability equivalence harness"
                );
            }
            return Ok(None);
        };
        let control = connect(&database_url).await?;
        let suffix = Uuid::new_v4().simple().to_string();
        let schema_name = format!("rustok_index_link_availability_{suffix}");
        control
            .execute_unprepared(&format!(r#"CREATE SCHEMA "{schema_name}""#))
            .await?;
        let migration = scoped_connection(
            &database_url,
            &schema_name,
            &format!("idx_link_availability_migration_{suffix}"),
        )
        .await?;
        create_migration_prerequisites(&migration).await?;
        let manager = SchemaManager::new(&migration);
        if include_product {
            for step in rustok_channel::migrations::migrations() {
                step.up(&manager).await?;
            }
            for step in rustok_product::migrations::migrations() {
                step.up(&manager).await?;
            }
        }
        for step in IndexModule.migrations() {
            step.up(&manager).await?;
        }
        if include_product {
            seed_owner_rows(&migration).await?;
        } else {
            migration
                .execute_raw(Statement::from_sql_and_values(
                    DbBackend::Postgres,
                    "INSERT INTO tenants (id) VALUES ($1)",
                    [TENANT_ID.into()],
                ))
                .await?;
        }

        Ok(Some(Self {
            control,
            migration,
            work: scoped_connection(
                &database_url,
                &schema_name,
                &format!("idx_link_availability_work_{suffix}"),
            )
            .await?,
            source: scoped_connection(
                &database_url,
                &schema_name,
                &format!("idx_link_availability_source_{suffix}"),
            )
            .await?,
            mutation: scoped_connection(
                &database_url,
                &schema_name,
                &format!("idx_link_availability_mutation_{suffix}"),
            )
            .await?,
            query: scoped_connection(
                &database_url,
                &schema_name,
                &format!("idx_link_availability_query_{suffix}"),
            )
            .await?,
            writer: scoped_connection(
                &database_url,
                &schema_name,
                &format!("idx_link_availability_writer_{suffix}"),
            )
            .await?,
            database_url,
            schema_name,
        }))
    }

    async fn fresh_query_runtime(&self) -> TestResult<SharedIndexQueryRuntime> {
        let suffix = Uuid::new_v4().simple().to_string();
        let query = scoped_connection(
            &self.database_url,
            &self.schema_name,
            &format!("idx_link_availability_restart_query_{suffix}"),
        )
        .await?;
        let registry = ModuleRegistry::new()
            .register(IndexModule)
            .register(rustok_channel::ChannelModule)
            .register(rustok_product::ProductModule);
        let mut extensions = rustok_distribution::build_runtime_extensions(&registry)?;
        // Compose only the read boundary. Reconciliation and source loading
        // must not be available from this query-only runtime.
        assert!(!extensions.contains::<SharedIndexSourceRegistry>());
        let runtime = materialize_postgres_index_query_runtime(&mut extensions, query)?
            .ok_or("fresh Index query runtime is missing")?;
        assert!(!extensions.contains::<SharedIndexSourceRegistry>());
        Ok(runtime)
    }

    async fn cleanup(self) -> TestResult<()> {
        self.migration.close().await?;
        self.work.close().await?;
        self.source.close().await?;
        self.mutation.close().await?;
        self.query.close().await?;
        self.writer.close().await?;
        self.control
            .execute_unprepared(&format!(
                r#"DROP SCHEMA IF EXISTS "{}" CASCADE"#,
                self.schema_name
            ))
            .await?;
        self.control.close().await?;
        Ok(())
    }
}

struct Runtime {
    sources: SharedIndexSourceRegistry,
    schemas: SharedIndexSchemaRegistry,
    query: SharedIndexQueryRuntime,
    mutations: PostgresMutationStore,
    scheduler: ModuleWorkScheduler,
}

#[tokio::test]
async fn linked_target_availability_preserves_filter_order_count_and_runtime_restart_parity()
-> TestResult<()> {
    let Some(database) = TestDatabase::setup().await? else {
        return Ok(());
    };
    let result = run_scenarios(&database).await;
    let cleanup = database.cleanup().await;
    result?;
    cleanup
}

#[tokio::test]
#[ignore = "requires an isolated PostgreSQL database"]
async fn localized_m8_scope_uses_current_owner_links_in_a_query_only_runtime() -> TestResult<()> {
    let Some(database) = TestDatabase::setup().await? else {
        return Ok(());
    };
    let result = run_localized_m8_scenario(&database).await;
    let cleanup = database.cleanup().await;
    result?;
    cleanup
}

#[tokio::test]
#[ignore = "requires an isolated PostgreSQL database"]
async fn axis_terms_match_one_variant_before_count_and_pagination() -> TestResult<()> {
    let Some(database) = TestDatabase::setup().await? else {
        return Ok(());
    };
    let result = run_axis_terms_scenario(&database).await;
    let cleanup = database.cleanup().await;
    result?;
    cleanup
}

async fn run_axis_terms_scenario(database: &TestDatabase) -> TestResult<()> {
    use rustok_distribution::product_index::attribute_terms::variant_axis_scope;
    use rustok_product_ports::{ProductVariantAxisSelection, VariantAxisValueInput};

    seed_m8_variant_and_translation(&database.writer).await?;
    let [color, axis, red, blue, green, red_value, blue_value] =
        [601, 602, 603, 604, 605, 606, 607].map(Uuid::from_u128);
    database.writer.execute_unprepared(&format!(
        r#"
        BEGIN;
        INSERT INTO product_attributes (id, tenant_id, code, value_type, scope, is_filterable)
            VALUES ('{color}', '{TENANT_ID}', 'color', 'select', 'both', TRUE);
        INSERT INTO product_attribute_options (id, tenant_id, attribute_id, code) VALUES
            ('{red}', '{TENANT_ID}', '{color}', 'red'),
            ('{blue}', '{TENANT_ID}', '{color}', 'blue'),
            ('{green}', '{TENANT_ID}', '{color}', 'green');
        INSERT INTO product_variant_axes (id, tenant_id, product_id, attribute_id, position)
            VALUES ('{axis}', '{TENANT_ID}', '{PRODUCT_A_ID}', '{color}', 1);
        INSERT INTO product_variant_axis_values (id, tenant_id, axis_id, option_id, position) VALUES
            ('{}', '{TENANT_ID}', '{axis}', '{red}', 0),
            ('{}', '{TENANT_ID}', '{axis}', '{blue}', 1),
            ('{}', '{TENANT_ID}', '{axis}', '{green}', 2);
        INSERT INTO product_variant_attribute_values (id, tenant_id, variant_id, attribute_id) VALUES
            ('{red_value}', '{TENANT_ID}', '{VARIANT_A_ID}', '{color}'),
            ('{blue_value}', '{TENANT_ID}', '{EXTRA_VARIANT_ID}', '{color}');
        INSERT INTO product_variant_attribute_value_options (tenant_id, value_id, option_id) VALUES
            ('{TENANT_ID}', '{red_value}', '{red}'),
            ('{TENANT_ID}', '{blue_value}', '{blue}');
        COMMIT;
        "#, Uuid::from_u128(608), Uuid::from_u128(609), Uuid::from_u128(610)
    )).await?;
    let [category, category_mode, color_binding, size_binding] =
        [611, 612, 613, 614].map(Uuid::from_u128);
    let [size, small, large] = [501, 503, 504].map(Uuid::from_u128);
    // Use the real Taxonomy owner and Product's current effective form. Raw
    // axis terms alone are not sufficient evidence of query admission.
    seed_axis_query_category(database, category, category_mode, color_binding,
        size_binding, color, size).await?;

    let runtime = build_runtime(database).await?;
    run_scheduler_until_idle(&runtime.scheduler, 40).await?;
    for product in [PRODUCT_A_ID, PRODUCT_B_ID] {
        materialize_current(&runtime, PRODUCT_SOURCE, product_key(product)?).await?;
    }
    for variant in [VARIANT_A_ID, VARIANT_B_ID, EXTRA_VARIANT_ID] {
        materialize_current(&runtime, PRODUCT_VARIANT_SOURCE, variant_key(variant)?).await?;
    }
    use rustok_index::{PostgresIndexQueryAdmissionCatalog, PostgresIndexQueryPort};
    use std::sync::Arc;
    let registry = ModuleRegistry::new()
        .register(IndexModule)
        .register(rustok_channel::ChannelModule)
        .register(rustok_product::ProductModule);
    let extensions = rustok_distribution::build_runtime_extensions(&registry)?;
    let admissions = extensions.get::<PostgresIndexQueryAdmissionCatalog>()
        .cloned().ok_or("missing Product Index admissions")?;
    let port = PostgresIndexQueryPort::with_admissions(
        database.query.clone(), runtime.schemas.shared(), admissions,
    );
    let catalog = Arc::new(rustok_product::CatalogService::new(
        database.query.clone(), rustok_core::events::TransactionalEventBus::read_only(),
    ).with_taxonomy_port(rustok_distribution::in_process_product_taxonomy_port(
        database.query.clone(),
    )));
    let pair = |attribute_id, option_id| VariantAxisValueInput { attribute_id, option_id };
    for (pairs, expected) in [
        (vec![pair(color, red), pair(size, small)], true),
        (vec![pair(color, blue), pair(size, large)], true),
        (vec![pair(color, red), pair(size, large)], false),
        (vec![pair(color, green)], false),
        (vec![pair(color, red), pair(color, blue)], true),
    ] {
        let selection = ProductVariantAxisSelection::try_from(pairs)?;
        let mut query = base_product_query()?;
        query.pagination = Pagination::Offset { limit: 1, offset: 0 };
        let ids: &[Uuid] = if expected { &[PRODUCT_A_ID] } else { &[] };
        assert_ids_ordered(
            execute_axis_query_in_snapshot(&port, catalog.clone(), query, selection, None).await?,
            ids, u64::from(expected),
        );
    }

    let red_small = ProductVariantAxisSelection::try_from(vec![pair(color, red), pair(size, small)])?;
    let before = live_variant_revision(&database.writer, VARIANT_A_ID).await?;
    // Commit a category policy change from a separate connection AFTER owner
    // admission, but BEFORE the Index page and count statements. The in-flight
    // request must keep its original read snapshot, and the next request must
    // observe the withdrawal even though the Variant terms are unchanged.
    assert_ids_ordered(execute_axis_query_in_snapshot(
        &port, catalog.clone(), base_product_query()?, red_small.clone(),
        Some((database.writer.clone(), color_binding)),
    ).await?, &[PRODUCT_A_ID], 1);
    assert_ids_ordered(execute_axis_query_in_snapshot(
        &port, catalog.clone(), base_product_query()?, red_small.clone(), None,
    ).await?, &[], 0);
    assert_eq!(live_variant_revision(&database.writer, VARIANT_A_ID).await?, before);
    database.writer.execute_raw(Statement::from_sql_and_values(
        DbBackend::Postgres,
        "UPDATE category_attributes SET visibility_overrides = '{}'::jsonb WHERE tenant_id = $1 AND id = $2",
        [TENANT_ID.into(), color_binding.into()],
    )).await?;
    assert_ids_ordered(execute_axis_query_in_snapshot(
        &port, catalog.clone(), base_product_query()?, red_small.clone(), None,
    ).await?, &[PRODUCT_A_ID], 1);

    // Globally invalid dictionary choices are errors, not legitimate empty
    // populations. Do not return a previously materialized matching result.
    for filterable in [false, true] {
        database.writer.execute_raw(Statement::from_sql_and_values(
            DbBackend::Postgres,
            "UPDATE product_attributes SET is_filterable = $3 WHERE tenant_id = $1 AND id = $2",
            [TENANT_ID.into(), color.into(), filterable.into()],
        )).await?;
        let result = execute_axis_query_in_snapshot(
            &port, catalog.clone(), base_product_query()?, red_small.clone(), None,
        ).await;
        if filterable {
            assert_ids_ordered(result?, &[PRODUCT_A_ID], 1);
        } else {
            assert!(matches!(result, Err(rustok_index::IndexQueryExecutionError::Storage {
                operation: "owner read", ..
            })));
        }
    }
    assert_eq!(live_variant_revision(&database.writer, VARIANT_A_ID).await?, before);

    // Reassign the existing Blue SKU from Large to Small without changing
    // its identity. The old materialized tuple must immediately cease to
    // qualify, even before replay delivers the new revision.
    let blue_large = ProductVariantAxisSelection::try_from(vec![pair(color, blue), pair(size, large)])?;
    let blue_small = ProductVariantAxisSelection::try_from(vec![pair(color, blue), pair(size, small)])?;
    let old = load_axis_variant_delivery(&runtime, EXTRA_VARIANT_ID).await?;
    let old_revision = old.mutation().source_version();
    reassign_fixture_axis_option(&database.writer, Uuid::from_u128(508), large, small).await?;
    let current = load_axis_variant_delivery(&runtime, EXTRA_VARIANT_ID).await?;
    let current_revision = current.mutation().source_version();
    assert!(current_revision > old_revision);
    for selection in [blue_large.clone(), blue_small.clone()] {
        assert_ids_ordered(execute_axis_query_in_snapshot(
            &port, catalog.clone(), base_product_query()?, selection, None,
        ).await?, &[], 0);
    }
    assert_ids_ordered(execute_axis_query_in_snapshot(
        &port, catalog.clone(), base_product_query()?, red_small.clone(), None,
    ).await?, &[PRODUCT_A_ID], 1);

    assert_eq!(
        runtime.mutations.apply(runtime.schemas.registry(), &current).await?,
        MutationApplyOutcome::Applied { source_version: current_revision },
    );
    assert_eq!(
        runtime.mutations.apply(runtime.schemas.registry(), &current).await?,
        MutationApplyOutcome::Duplicate { source_version: current_revision },
    );
    // A retry of the already delivered old event cannot restore Large.
    assert_eq!(
        runtime.mutations.apply(runtime.schemas.registry(), &old).await?,
        MutationApplyOutcome::Duplicate { source_version: old_revision },
    );
    assert_ids_ordered(execute_axis_query_in_snapshot(
        &port, catalog.clone(), base_product_query()?, blue_large.clone(), None,
    ).await?, &[], 0);
    assert_ids_ordered(execute_axis_query_in_snapshot(
        &port, catalog.clone(), base_product_query()?, blue_small.clone(), None,
    ).await?, &[PRODUCT_A_ID], 1);
    let small_only = ProductVariantAxisSelection::try_from(vec![pair(size, small)])?;
    // Both SKUs now match Small; root count and identity must still be one.
    assert_ids_ordered(execute_axis_query_in_snapshot(
        &port, catalog.clone(), base_product_query()?, small_only, None,
    ).await?, &[PRODUCT_A_ID], 1);

    // Capture a different, undelivered revision, then restore the Small
    // assignment and deliver the newest revision first. This exercises actual
    // out-of-order source delivery, not just inbox deduplication.
    reassign_fixture_axis_option(&database.writer, Uuid::from_u128(508), small, large).await?;
    let delayed = load_axis_variant_delivery(&runtime, EXTRA_VARIANT_ID).await?;
    let delayed_revision = delayed.mutation().source_version();
    reassign_fixture_axis_option(&database.writer, Uuid::from_u128(508), large, small).await?;
    let restored = load_axis_variant_delivery(&runtime, EXTRA_VARIANT_ID).await?;
    let restored_revision = restored.mutation().source_version();
    assert!(current_revision < delayed_revision && delayed_revision < restored_revision);
    assert_eq!(
        runtime.mutations.apply(runtime.schemas.registry(), &restored).await?,
        MutationApplyOutcome::Applied { source_version: restored_revision },
    );
    assert_eq!(
        runtime.mutations.apply(runtime.schemas.registry(), &delayed).await?,
        MutationApplyOutcome::StaleIgnored {
            incoming_source_version: delayed_revision,
            current_source_version: restored_revision,
        },
    );
    assert_ids_ordered(execute_axis_query_in_snapshot(
        &port, catalog.clone(), base_product_query()?, blue_large, None,
    ).await?, &[], 0);
    assert_ids_ordered(execute_axis_query_in_snapshot(
        &port, catalog.clone(), base_product_query()?, blue_small, None,
    ).await?, &[PRODUCT_A_ID], 1);

    // A selection that exceeds the entire Query Graph complexity budget must
    // fail admission rather than be silently truncated to a smaller selection.
    let oversized = ProductVariantAxisSelection::try_from(
        (1..=8u128).flat_map(|attribute| (1..=20u128).map(move |option| {
            pair(Uuid::from_u128(attribute), Uuid::from_u128(option + 100))
        })).collect::<Vec<_>>(),
    )?;
    let mut query = base_product_query()?;
    query.filter = variant_axis_scope(&oversized)?;
    assert!(matches!(query.validate_shape(), Err(rustok_index::DomainError::FilterTooComplex)));
    Ok(())
}

async fn load_axis_variant_delivery(
    runtime: &Runtime,
    variant_id: Uuid,
) -> TestResult<MutationDelivery> {
    let mut mutations = runtime.sources.load(IndexSourceLoadRequest::new(vec![variant_key(variant_id)?])?)
        .await?.into_mutations();
    assert_eq!(mutations.len(), 1);
    let mutation = mutations.remove(0);
    assert_eq!(mutation.key().entity_id, variant_id);
    assert!(matches!(&mutation, IndexMutation::Upsert { .. }));
    Ok(MutationDelivery::from_event(PRODUCT_VARIANT_SOURCE, mutation)?)
}

async fn reassign_fixture_axis_option(
    writer: &DatabaseConnection,
    value_id: Uuid,
    previous: Uuid,
    next: Uuid,
) -> TestResult<()> {
    let changed = writer.execute_raw(Statement::from_sql_and_values(
        DbBackend::Postgres,
        "UPDATE product_variant_attribute_value_options SET option_id = $4 WHERE tenant_id = $1 AND value_id = $2 AND option_id = $3",
        [TENANT_ID.into(), value_id.into(), previous.into(), next.into()],
    )).await?;
    assert_eq!(changed.rows_affected(), 1);
    Ok(())
}

// Fixture-only composition. The public storefront still uses the selected
// Direct owner; no raw graph result is substituted for a public catalog page.
async fn execute_axis_query_in_snapshot(
    port: &rustok_index::PostgresIndexQueryPort,
    catalog: std::sync::Arc<rustok_product::CatalogService>,
    mut query: IndexQuery,
    selection: rustok_product_ports::ProductVariantAxisSelection,
    withdraw_category_binding: Option<(DatabaseConnection, Uuid)>,
) -> Result<IndexQueryPage, rustok_index::IndexQueryExecutionError> {
    use rustok_distribution::product_index::attribute_terms::resolve_variant_axis_filter_in;
    use sea_orm::DbErr;

    port.execute_query_from_snapshot(
        std::time::Instant::now() + std::time::Duration::from_secs(10),
        move |txn| Box::pin(async move {
            if let Some(axis) = resolve_variant_axis_filter_in(
                catalog.as_ref(), txn, query.scope.tenant_id, &selection,
            ).await.map_err(|error| DbErr::Custom(error.to_string()))? {
                query.filter = Some(match query.filter.take() {
                    Some(root) => FilterExpr::And(vec![root, axis]),
                    None => axis,
                });
            }
            if let Some((writer, binding)) = withdraw_category_binding {
                let changed = writer.execute_raw(Statement::from_sql_and_values(
                    DbBackend::Postgres,
                    "UPDATE category_attributes SET visibility_overrides = '{\"is_filterable\":false}'::jsonb WHERE tenant_id = $1 AND id = $2",
                    [query.scope.tenant_id.into(), binding.into()],
                )).await?;
                if changed.rows_affected() != 1 {
                    return Err(DbErr::Custom("fixture category withdrawal did not apply".into()));
                }
            }
            Ok(query)
        }),
    ).await
}

#[allow(clippy::too_many_arguments)]
async fn seed_axis_query_category(
    database: &TestDatabase,
    category: Uuid,
    category_mode: Uuid,
    color_binding: Uuid,
    size_binding: Uuid,
    color: Uuid,
    size: Uuid,
) -> TestResult<()> {
    use sea_orm::TransactionTrait;
    use rustok_taxonomy::{SyncModuleCategoryInput, sync_module_category_in_tx};
    let txn = database.writer.begin().await?;
    sync_module_category_in_tx(&txn, TENANT_ID, SyncModuleCategoryInput {
        category_id: category,
        module_scope: "product".into(),
        canonical_key: format!("product-category-{category}"),
        locale: "en".into(),
        name: "Axis fixture".into(),
        slug: "axis-fixture".into(),
        aliases: Vec::new(),
        description: None,
        parent_id: None,
        position: 0,
        icon_key: None,
        color: None,
    }).await?;
    txn.execute_unprepared(&format!(r#"
        INSERT INTO catalog_categories (id, tenant_id, code, kind, path, level)
            VALUES ('{category}', '{TENANT_ID}', 'axis-fixture', 'structural', 'axis-fixture', 0);
        INSERT INTO category_attribute_schema_assignments (id, tenant_id, category_id, mode)
            VALUES ('{category_mode}', '{TENANT_ID}', '{category}', 'custom');
        UPDATE product_attributes SET is_filterable = TRUE
            WHERE tenant_id = '{TENANT_ID}' AND id IN ('{color}', '{size}');
        INSERT INTO category_attributes (id, tenant_id, category_id, attribute_id, variant_axis_policy)
            VALUES ('{color_binding}', '{TENANT_ID}', '{category}', '{color}', 'allowed'),
                   ('{size_binding}', '{TENANT_ID}', '{category}', '{size}', 'allowed');
        UPDATE products SET primary_category_id = '{category}'
            WHERE tenant_id = '{TENANT_ID}' AND id = '{PRODUCT_A_ID}';
    "#)).await?;
    txn.commit().await?;
    Ok(())
}

const EXTRA_VARIANT_ID: Uuid = Uuid::from_u128(203);
const EXTRA_SKU: &str = "zz-unmatched-sku";

async fn seed_m8_variant_and_translation(db: &DatabaseConnection) -> TestResult<()> {
    let [attribute, axis, small, large] = [501, 502, 503, 504].map(Uuid::from_u128);
    let (first_value, extra_value) = (Uuid::from_u128(507), Uuid::from_u128(508));
    // Let the Product constraints derive both combination identities; inserting
    // two default variants or writing an invented identity is not a valid fixture.
    db.execute_unprepared(&format!(
        r#"
        BEGIN;
        INSERT INTO product_attributes (id, tenant_id, code, value_type, scope)
            VALUES ('{attribute}', '{TENANT_ID}', 'size', 'select', 'variant');
        INSERT INTO product_attribute_options (id, tenant_id, attribute_id, code) VALUES
            ('{small}', '{TENANT_ID}', '{attribute}', 'small'),
            ('{large}', '{TENANT_ID}', '{attribute}', 'large');
        INSERT INTO product_variant_axes (id, tenant_id, product_id, attribute_id, position)
            VALUES ('{axis}', '{TENANT_ID}', '{PRODUCT_A_ID}', '{attribute}', 0);
        INSERT INTO product_variant_axis_values (id, tenant_id, axis_id, option_id, position) VALUES
            ('{}', '{TENANT_ID}', '{axis}', '{small}', 0),
            ('{}', '{TENANT_ID}', '{axis}', '{large}', 1);
        INSERT INTO product_variant_attribute_values (id, tenant_id, variant_id, attribute_id)
            VALUES ('{first_value}', '{TENANT_ID}', '{VARIANT_A_ID}', '{attribute}');
        INSERT INTO product_variant_attribute_value_options (tenant_id, value_id, option_id)
            VALUES ('{TENANT_ID}', '{first_value}', '{small}');
        SET CONSTRAINTS ALL IMMEDIATE;
        SET CONSTRAINTS ALL DEFERRED;
        INSERT INTO product_variants (id, product_id, tenant_id, sku) VALUES
            ('{EXTRA_VARIANT_ID}', '{PRODUCT_A_ID}', '{TENANT_ID}', '{EXTRA_SKU}');
        INSERT INTO product_variant_attribute_values (id, tenant_id, variant_id, attribute_id)
            VALUES ('{extra_value}', '{TENANT_ID}', '{EXTRA_VARIANT_ID}', '{attribute}');
        INSERT INTO product_variant_attribute_value_options (tenant_id, value_id, option_id)
            VALUES ('{TENANT_ID}', '{extra_value}', '{large}');
        INSERT INTO product_translations (id, product_id, tenant_id, locale, title, handle) VALUES
            ('{}', '{PRODUCT_A_ID}', '{TENANT_ID}', 'it', 'Third_locale only', 'product-a-it');
        COMMIT;
    "#,
        Uuid::from_u128(505),
        Uuid::from_u128(506),
        Uuid::from_u128(113)
    ))
    .await?;
    Ok(())
}

async fn run_localized_m8_scenario(database: &TestDatabase) -> TestResult<()> {
    seed_m8_variant_and_translation(&database.writer).await?;
    let runtime = build_runtime(database).await?;
    run_scheduler_until_idle(&runtime.scheduler, 40).await?;
    for product_id in [PRODUCT_A_ID, PRODUCT_B_ID] {
        materialize_current(&runtime, PRODUCT_SOURCE, product_key(product_id)?).await?;
    }
    let mut italian = product_key(PRODUCT_A_ID)?;
    italian.locale = Some(LocaleKey::new("it")?);
    materialize_current(&runtime, PRODUCT_SOURCE, italian).await?;
    for variant_id in [VARIANT_A_ID, VARIANT_B_ID, EXTRA_VARIANT_ID] {
        materialize_current(&runtime, PRODUCT_VARIANT_SOURCE, variant_key(variant_id)?).await?;
    }
    for channel_id in [CHANNEL_A_ID, CHANNEL_B_ID] {
        materialize_current(&runtime, SALES_CHANNEL_SOURCE, channel_key(channel_id)?).await?;
    }
    let query_runtime = database.fresh_query_runtime().await?;
    let mut base = base_product_query()?;
    let title = FieldPath::new(FieldName::new("title")?);
    let sku = variants_sku_path()?;
    let channel = sales_channels_name_path()?;
    let values = |strings: [&str; 3]| {
        strings
            .into_iter()
            .map(|s| IndexValue::String(s.to_owned()))
            .collect()
    };
    let variant_scope = FilterExpr::AnyLinked {
        link: LinkName::new("variants")?,
        predicate: Box::new(FilterExpr::In(
            sku.clone(),
            values([VARIANT_A_OLD_SKU, VARIANT_A_CURRENT_SKU, VARIANT_B_SKU]),
        )),
    };
    let channel_scope = FilterExpr::AnyLinked {
        link: LinkName::new("sales_channels")?,
        predicate: Box::new(FilterExpr::In(
            channel.clone(),
            values([CHANNEL_A_OLD_NAME, CHANNEL_A_CURRENT_NAME, CHANNEL_B_NAME]),
        )),
    };
    base.scope.locale = Some(LocaleKey::new("fr")?);
    base.fields.extend([sku.clone(), channel.clone()]);
    base.filter = Some(FilterExpr::And(vec![variant_scope, channel_scope.clone()]));
    base.order_by.push(OrderExpr {
        field: sku.clone(),
        direction: OrderDirection::MaxDesc,
    });
    base.pagination = Pagination::Cursor {
        first: 1,
        after: None,
    };
    let request = LocalizedEntityQuery::new(
        base,
        Some(LocaleKey::new("en")?),
        Some(FilterExpr::Or(vec![
            FilterExpr::TextLike(title.clone(), r"Third\_locale%".to_owned()),
            FilterExpr::Eq(title.clone(), IndexValue::String("Product B".to_owned())),
        ])),
    )
    .with_localized_projection_fields([title.clone()]);

    let first = query_runtime
        .execute_localized_query(request.clone())
        .await?;
    let cursor = first
        .next_cursor
        .clone()
        .ok_or("expected a second localized page")?;
    assert_ids_ordered(first, &[PRODUCT_B_ID], 2);
    let mut second_request = request.clone();
    second_request.query.pagination = Pagination::Cursor {
        first: 1,
        after: Some(cursor),
    };
    let second = query_runtime
        .execute_localized_query(second_request)
        .await?;
    assert!(second.next_cursor.is_none());
    assert_ids_ordered(second.clone(), &[PRODUCT_A_ID], 2);
    let product = &second.items[0];
    assert!(
        product.fields.iter().any(|field| field.path == title
            && field.value == IndexValue::String("Product A".to_owned()))
    );
    let linked_values = |path: &FieldPath| {
        product
            .nested_relations
            .iter()
            .flat_map(|group| &group.items)
            .flat_map(|item| &item.fields)
            .filter(|field| &field.path == path)
            .map(|field| match &field.value {
                IndexValue::String(value) => value.as_str(),
                _ => panic!("expected linked string at {path:?}"),
            })
            .collect::<BTreeSet<_>>()
    };
    assert_eq!(
        linked_values(&sku),
        BTreeSet::from([VARIANT_A_OLD_SKU, EXTRA_SKU])
    );
    assert_eq!(
        linked_values(&channel),
        BTreeSet::from([CHANNEL_A_OLD_NAME])
    );

    // Positive control: without the Variant scope the extra SKU puts A first.
    let mut unscoped = request.clone();
    unscoped.query.filter = Some(channel_scope);
    assert_ids_ordered(
        query_runtime.execute_localized_query(unscoped).await?,
        &[PRODUCT_A_ID],
        2,
    );

    update_variant_a_sku(&database.writer).await?;
    update_channel_a_name(&database.writer).await?;
    let stale = query_runtime
        .execute_localized_query(request.clone())
        .await?;
    assert!(stale.next_cursor.is_none());
    assert_ids_ordered(stale, &[PRODUCT_B_ID], 1);
    materialize_current(&runtime, SALES_CHANNEL_SOURCE, channel_key(CHANNEL_A_ID)?).await?;
    assert_ids_ordered(
        query_runtime
            .execute_localized_query(request.clone())
            .await?,
        &[PRODUCT_B_ID],
        1,
    );
    materialize_current(&runtime, PRODUCT_VARIANT_SOURCE, variant_key(VARIANT_A_ID)?).await?;
    let first = query_runtime
        .execute_localized_query(request.clone())
        .await?;
    let cursor = first
        .next_cursor
        .clone()
        .ok_or("refreshed Product A must return on the second page")?;
    assert_ids_ordered(first, &[PRODUCT_B_ID], 2);
    let mut last_request = request;
    last_request.query.pagination = Pagination::Cursor {
        first: 1,
        after: Some(cursor),
    };
    let restored = query_runtime.execute_localized_query(last_request).await?;
    assert_ids_ordered(restored.clone(), &[PRODUCT_A_ID], 2);
    let fields = restored.items[0]
        .nested_relations
        .iter()
        .flat_map(|group| &group.items)
        .flat_map(|item| &item.fields);
    for (path, expected) in [
        (sku, VARIANT_A_CURRENT_SKU),
        (channel, CHANNEL_A_CURRENT_NAME),
    ] {
        assert!(
            fields.clone().any(|field| field.path == path
                && field.value == IndexValue::String(expected.to_owned()))
        );
    }
    Ok(())
}

#[cfg(all(feature = "mod-pricing", feature = "mod-region"))]
#[path = "product_linked_target_availability_equivalence_postgres/current_price_order.rs"]
mod current_price_order;

#[cfg(all(feature = "mod-pricing", feature = "mod-region"))]
mod m8_base_price {
    use std::{collections::BTreeMap, sync::Arc, time::Duration};

    use rust_decimal::Decimal;
    use rustok_api::{PortActor, PortContext};
    use rustok_core::events::{MemoryTransport, TransactionalEventBus};
    use rustok_index::{
        CursorCodec, FieldCardinality, IndexField, IndexLink, IndexLinkValue, IndexRecord,
        IndexSchema, IndexValueType, LinkCardinality, LinkedEntityKey, LocaleMode,
        PostgresIndexQueryPort, SchemaRegistry,
    };
    use rustok_pricing::{PricingService, STOREFRONT_CARD_PRICE_READ_CLAIM};
    use sea_orm::TransactionTrait;

    use super::*;

    const PRICE_INDEX_STORAGE_ID: Uuid = Uuid::from_u128(901);

    async fn provision_price_index_storage(
        db: &DatabaseConnection,
        storage_id: Uuid,
    ) -> TestResult<()> {
        db.execute_raw(Statement::from_sql_and_values(
            DbBackend::Postgres,
            "INSERT INTO index_storage_identity (singleton, storage_id) VALUES (true, $1)",
            [storage_id.into()],
        ))
        .await?;
        Ok(())
    }

    #[tokio::test]
    #[ignore = "requires an isolated PostgreSQL database"]
    async fn pricing_base_prices_sort_only_matching_variants_in_a_frozen_index() -> TestResult<()> {
        let Some(database) = TestDatabase::setup().await? else {
            return Ok(());
        };
        let result = exercise(&database).await;
        let cleanup = database.cleanup().await;
        result?;
        cleanup
    }

    #[tokio::test]
    #[ignore = "requires an isolated PostgreSQL database"]
    async fn pricing_base_revision_survives_concurrent_writes_rollback_and_price_deletion()
    -> TestResult<()> {
        let Some(database) = TestDatabase::setup().await? else {
            return Ok(());
        };
        let result = exercise_base_revision(&database).await;
        let cleanup = database.cleanup().await;
        result?;
        cleanup
    }

    async fn base_revision(db: &DatabaseConnection, variant_id: Uuid) -> TestResult<Option<i64>> {
        let row = db
            .query_one_raw(Statement::from_sql_and_values(
                DbBackend::Postgres,
                "SELECT revision FROM pricing_base_price_revisions WHERE variant_id = $1",
                [variant_id.into()],
            ))
            .await?;
        Ok(row.map(|row| row.try_get("", "revision")).transpose()?)
    }

    async fn exercise_base_revision(database: &TestDatabase) -> TestResult<()> {
        const BASE: Uuid = Uuid::from_u128(711);
        const BULK: Uuid = Uuid::from_u128(712);
        const SCOPED: Uuid = Uuid::from_u128(713);
        let manager = SchemaManager::new(&database.migration);
        for step in rustok_region::migrations::migrations() {
            step.up(&manager).await?;
        }
        let mut revision_migration = None;
        for step in rustok_pricing::migrations::migrations() {
            if step.name().ends_with("_track_base_price_revisions") {
                revision_migration = Some(step);
                break;
            }
            step.up(&manager).await?;
        }
        let writer = &database.writer;
        let insert_base = format!(
            "INSERT INTO prices (id, variant_id, currency_code, amount, amount_decimal) VALUES ('{BASE}', '{VARIANT_A_ID}', 'USD', 2000, 20.00)"
        );
        writer.execute_unprepared(&insert_base).await?;
        writer.execute_unprepared(&format!(
            "INSERT INTO prices (id, variant_id, currency_code, amount, amount_decimal, min_quantity) VALUES ('{BULK}', '{VARIANT_B_ID}', 'USD', 3000, 30.00, 2)"
        )).await?;
        let service = PricingService::new(
            database.source.clone(),
            TransactionalEventBus::new(Arc::new(MemoryTransport::new())),
        );
        let context = PortContext::new(
            TENANT_ID.to_string(),
            PortActor::service("m8-pricing-proof"),
            "en",
            "m8-pricing-proof",
        )
        .with_claim(STOREFRONT_CARD_PRICE_READ_CLAIM)
        .with_channel("beta")
        .with_deadline(Duration::from_secs(10));
        let read_untouched = || {
            service.read_versioned_storefront_variant_base_prices(
                context.clone(),
                vec![PRODUCT_B_ID],
                "USD".to_owned(),
            )
        };
        // Missing revision storage must not be mistaken for an untouched SKU.
        assert_eq!(
            read_untouched().await.unwrap_err().kind,
            rustok_api::PortErrorKind::Unavailable
        );
        revision_migration
            .ok_or("base revision migration missing")?
            .up(&manager)
            .await?;
        assert_eq!(base_revision(writer, VARIANT_A_ID).await?, Some(1));
        assert_eq!(base_revision(writer, VARIANT_B_ID).await?, None);

        let untouched = read_untouched().await?;
        assert_eq!(untouched.len(), 1);
        assert_eq!(untouched[0].item.variant_id, VARIANT_B_ID);
        assert_eq!(
            (
                untouched[0].item.price.as_ref(),
                untouched[0].base_price_revision
            ),
            (None, 1)
        );

        writer.execute_unprepared(&format!(
            "UPDATE prices SET updated_at = clock_timestamp() WHERE id = '{BASE}'; UPDATE prices SET amount = 2900, amount_decimal = 29.00 WHERE id = '{BULK}'"
        )).await?;
        assert_eq!(base_revision(writer, VARIANT_A_ID).await?, Some(1));
        assert_eq!(base_revision(writer, VARIANT_B_ID).await?, None);

        let base_update =
            format!("UPDATE prices SET amount = 2100, amount_decimal = 21.00 WHERE id = '{BASE}'");
        let tx = writer.begin().await?;
        tx.execute_unprepared(&base_update).await?;
        tx.rollback().await?;
        assert_eq!(base_revision(writer, VARIANT_A_ID).await?, Some(1));

        writer.execute_unprepared(&format!(
            "INSERT INTO prices (id, variant_id, currency_code, amount, amount_decimal, channel_id, channel_slug) VALUES ('{SCOPED}', '{VARIANT_A_ID}', 'USD', 2500, 25.00, '{CHANNEL_A_ID}', 'alpha')"
        )).await?;
        assert_eq!(base_revision(writer, VARIANT_A_ID).await?, Some(2));

        let channel_update = format!(
            "UPDATE prices SET amount = 2600, amount_decimal = 26.00 WHERE id = '{SCOPED}'"
        );
        tokio::try_join!(
            writer.execute_unprepared(&base_update),
            database.source.execute_unprepared(&channel_update)
        )?;
        assert_eq!(base_revision(writer, VARIANT_A_ID).await?, Some(4));

        writer.execute_unprepared(&format!(
            "UPDATE prices SET min_quantity = 2 WHERE id = '{SCOPED}'; DELETE FROM prices WHERE id = '{BASE}'"
        )).await?;
        assert_eq!(base_revision(writer, VARIANT_A_ID).await?, Some(6));
        writer.execute_unprepared(&insert_base).await?;
        assert_eq!(base_revision(writer, VARIANT_A_ID).await?, Some(7));
        Ok(())
    }

    #[tokio::test]
    #[ignore = "requires an isolated PostgreSQL database"]
    async fn pricing_pending_refresh_cannot_acknowledge_a_newer_revision() -> TestResult<()> {
        let Some(database) = TestDatabase::setup().await? else {
            return Ok(());
        };
        let result = exercise_pending_refresh(&database).await;
        let cleanup = database.cleanup().await;
        result?;
        cleanup
    }

    async fn pending_revision(db: &DatabaseConnection, variant: Uuid) -> TestResult<Option<i64>> {
        let row = db.query_one_raw(Statement::from_sql_and_values(
            DbBackend::Postgres,
            "SELECT revision FROM pricing_base_price_revisions WHERE variant_id = $1 AND refreshed_revision < revision",
            [variant.into()],
        )).await?;
        Ok(row.map(|row| row.try_get("", "revision")).transpose()?)
    }

    async fn complete_refresh(
        db: &impl ConnectionTrait,
        variant: Uuid,
        revision: i64,
    ) -> TestResult<bool> {
        let row = db
            .query_one_raw(Statement::from_sql_and_values(
                DbBackend::Postgres,
                "SELECT pricing_complete_base_price_refresh($1, $2) AS applied",
                [variant.into(), revision.into()],
            ))
            .await?
            .ok_or("missing refresh completion result")?;
        Ok(row.try_get("", "applied")?)
    }

    async fn exercise_pending_refresh(database: &TestDatabase) -> TestResult<()> {
        seed_m8_variant_and_translation(&database.writer).await?;
        let manager = SchemaManager::new(&database.migration);
        for step in rustok_region::migrations::migrations() {
            step.up(&manager).await?;
        }
        let writer = &database.writer;
        let reader = &database.source;
        let price_id = Uuid::from_u128(714);
        let mut retirement = None;
        for step in rustok_pricing::migrations::migrations() {
            if step
                .name()
                .ends_with("_track_base_price_variant_retirement")
            {
                retirement = Some(step);
                continue;
            }
            if step.name().ends_with("_track_pending_base_price_refresh") {
                // Simulate a Price change in the already deployed revision storage.
                writer
                    .execute_unprepared(&format!(
                        "INSERT INTO prices (id, variant_id, currency_code, amount, amount_decimal)
                     VALUES ('{price_id}', '{EXTRA_VARIANT_ID}', 'USD', 2000, 20.00)"
                    ))
                    .await?;
            }
            step.up(&manager).await?;
        }
        assert_eq!(pending_revision(reader, EXTRA_VARIANT_ID).await?, Some(2));
        assert_eq!(pending_revision(reader, VARIANT_B_ID).await?, None);
        assert!(!complete_refresh(reader, EXTRA_VARIANT_ID, 3).await?);
        let rollback = reader.begin().await?;
        assert!(complete_refresh(&rollback, EXTRA_VARIANT_ID, 2).await?);
        rollback.rollback().await?;
        assert_eq!(pending_revision(reader, EXTRA_VARIANT_ID).await?, Some(2));

        let reader_pid = reader
            .query_one_raw(Statement::from_string(
                DbBackend::Postgres,
                "SELECT pg_backend_pid() AS pid",
            ))
            .await?
            .ok_or("missing refresh worker connection ID")?
            .try_get::<i32>("", "pid")?;
        let tx = writer.begin().await?;
        tx.execute_unprepared(&format!(
            "UPDATE prices SET amount = 2100, amount_decimal = 21.00 WHERE id = '{price_id}'"
        ))
        .await?;
        assert_eq!(pending_revision(reader, EXTRA_VARIANT_ID).await?, Some(2));
        let release = async {
            tokio::time::timeout(Duration::from_secs(5), async {
                for _ in 0..500 {
                    let row = tx
                        .query_one_raw(Statement::from_sql_and_values(
                            DbBackend::Postgres,
                            "SELECT pg_backend_pid() = ANY (pg_blocking_pids($1)) AS waiting",
                            [reader_pid.into()],
                        ))
                        .await?
                        .ok_or("missing refresh lock result")?;
                    if row.try_get::<bool>("", "waiting")? {
                        return Ok::<_, Box<dyn Error + Send + Sync>>(());
                    }
                    tokio::time::sleep(Duration::from_millis(10)).await;
                }
                Err("refresh completion did not wait on the concurrent write".into())
            })
            .await??;
            tx.commit().await?;
            Ok::<_, Box<dyn Error + Send + Sync>>(())
        };
        let (applied, ()) =
            tokio::try_join!(complete_refresh(reader, EXTRA_VARIANT_ID, 2), release)?;
        assert!(!applied);
        assert_eq!(pending_revision(reader, EXTRA_VARIANT_ID).await?, Some(3));
        assert!(complete_refresh(reader, EXTRA_VARIANT_ID, 3).await?);
        assert!(!complete_refresh(reader, EXTRA_VARIANT_ID, 3).await?);
        assert_eq!(pending_revision(reader, EXTRA_VARIANT_ID).await?, None);

        // A cascade removes the Price, not the SKU's still-pending handoff.
        writer
            .execute_unprepared(&format!(
                "DELETE FROM product_variants WHERE id = '{EXTRA_VARIANT_ID}'"
            ))
            .await?;
        assert_eq!(pending_revision(reader, EXTRA_VARIANT_ID).await?, Some(4));
        assert!(!complete_refresh(reader, EXTRA_VARIANT_ID, 3).await?);
        assert!(complete_refresh(reader, EXTRA_VARIANT_ID, 4).await?);
        assert_eq!(pending_revision(reader, EXTRA_VARIANT_ID).await?, None);
        // Upgrading existing owners gives previously retained tracked SKUs
        // a newer revision too, even when the old cleanup was acknowledged.
        retirement
            .ok_or("missing retirement migration")?
            .up(&manager)
            .await?;
        assert_eq!(pending_revision(reader, EXTRA_VARIANT_ID).await?, Some(5));
        assert_eq!(pending_revision(reader, VARIANT_B_ID).await?, None);
        Ok(())
    }

    #[tokio::test]
    #[ignore = "requires an isolated PostgreSQL database"]
    async fn pricing_snapshot_applies_and_deletes_only_the_selected_price_scope() -> TestResult<()>
    {
        let Some(database) = TestDatabase::setup().await? else {
            return Ok(());
        };
        let result = exercise_index_price_refresh(&database).await;
        let cleanup = database.cleanup().await;
        result?;
        cleanup
    }

    #[tokio::test]
    #[ignore = "requires an isolated PostgreSQL database"]
    async fn pricing_index_admission_excludes_stale_amounts_before_order_and_count()
    -> TestResult<()> {
        let Some(database) = TestDatabase::setup().await? else {
            return Ok(());
        };
        let result = exercise_price_query_admission(&database).await;
        let cleanup = database.cleanup().await;
        result?;
        cleanup
    }

    async fn exercise_price_query_admission(database: &TestDatabase) -> TestResult<()> {
        use rustok_distribution::pricing_index::{
            apply_base_price_index_snapshot, base_price_index_entity_id, base_price_index_schema,
            register_base_price_query_admission,
        };
        use rustok_index::PostgresIndexQueryAdmissionCatalog;

        let manager = SchemaManager::new(&database.migration);
        for step in rustok_region::migrations::migrations()
            .into_iter()
            .chain(rustok_pricing::migrations::migrations())
        {
            step.up(&manager).await?;
        }
        let writer = &database.writer;
        let price_a = Uuid::from_u128(719);
        let price_b = Uuid::from_u128(720);
        writer
            .execute_unprepared(&format!(
                "INSERT INTO prices (id, variant_id, currency_code, amount, amount_decimal)
             VALUES ('{price_a}', '{VARIANT_A_ID}', 'USD', 1525, 15.25),
                    ('{price_b}', '{VARIANT_B_ID}', 'USD', 2075, 20.75)"
            ))
            .await?;
        let pricing = PricingService::new(
            database.source.clone(),
            TransactionalEventBus::new(Arc::new(MemoryTransport::new())),
        );
        let context = PortContext::new(
            TENANT_ID.to_string(),
            PortActor::service("m8-base-price-admission"),
            "en",
            "m8-base-price-admission",
        )
        .with_claim(STOREFRONT_CARD_PRICE_READ_CLAIM)
        .with_channel("alpha")
        .with_deadline(Duration::from_secs(10));
        let snapshot = |product_ids| {
            pricing.read_storefront_variant_base_price_snapshot(
                context.clone(),
                product_ids,
                "USD".to_owned(),
            )
        };
        let seeded = snapshot(vec![PRODUCT_A_ID, PRODUCT_B_ID]).await?;
        apply_base_price_index_snapshot(&database.mutation, &seeded).await?;

        let mut registry = SchemaRegistry::new();
        registry.register_batch([base_price_index_schema()?])?;
        let mut admissions = PostgresIndexQueryAdmissionCatalog::new();
        let schema = register_base_price_query_admission(&mut admissions)?;
        let port = PostgresIndexQueryPort::with_admissions(
            database.query.clone(),
            Arc::new(registry),
            admissions,
        );
        let amount = FieldPath::new(FieldName::new("amount")?);
        let query = IndexQuery {
            scope: IndexQueryScope {
                tenant_id: TENANT_ID,
                locale: None,
            },
            schema,
            fields: vec![amount.clone()],
            filter: Some(FilterExpr::And(vec![
                FilterExpr::Eq(
                    FieldPath::new(FieldName::new("channel_id")?),
                    IndexValue::Uuid(CHANNEL_A_ID),
                ),
                FilterExpr::Eq(
                    FieldPath::new(FieldName::new("channel_slug")?),
                    IndexValue::String("alpha".to_owned()),
                ),
                FilterExpr::Eq(
                    FieldPath::new(FieldName::new("currency_code")?),
                    IndexValue::String("USD".to_owned()),
                ),
            ])),
            order_by: vec![OrderExpr {
                field: amount,
                direction: OrderDirection::Asc,
            }],
            pagination: Pagination::Cursor {
                first: 1,
                after: None,
            },
            include_exact_count: true,
        };
        let key = |variant_id| base_price_index_entity_id(variant_id, CHANNEL_A_ID, "alpha", "USD");
        let a = key(VARIANT_A_ID);
        let b = key(VARIANT_B_ID);
        assert_ids_ordered(port.execute_query(query.clone()).await?, &[a], 2);

        writer
            .execute_unprepared(&format!(
                "UPDATE prices SET amount = 3025, amount_decimal = 30.25 WHERE id = '{price_a}'"
            ))
            .await?;
        let page = port.execute_query(query.clone()).await?;
        assert!(!page.has_more);
        assert!(page.next_cursor.is_none());
        assert_ids_ordered(page, &[b], 1);

        let updated = snapshot(vec![PRODUCT_A_ID]).await?;
        apply_base_price_index_snapshot(&database.mutation, &updated).await?;
        let first = port.execute_query(query.clone()).await?;
        let token = first
            .next_cursor
            .clone()
            .ok_or("expected the refreshed SKU on page two")?;
        assert_ids_ordered(first, &[b], 2);
        let mut continuation = query.clone();
        continuation.pagination = Pagination::Cursor {
            first: 1,
            after: Some(token),
        };
        let second = port.execute_query(continuation).await?;
        let owner_amount = updated.items()[0]
            .item
            .price
            .as_ref()
            .ok_or("missing owner amount")?
            .amount;
        assert_eq!(
            second.items[0].fields[0].value,
            IndexValue::Decimal(owner_amount)
        );
        assert_ids_ordered(second, &[a], 2);

        writer
            .execute_unprepared(&format!(
                "UPDATE channels SET is_active = FALSE WHERE id = '{CHANNEL_A_ID}'"
            ))
            .await?;
        assert_ids_ordered(port.execute_query(query.clone()).await?, &[], 0);
        writer.execute_unprepared(&format!(
            "UPDATE channels SET is_active = TRUE, slug = 'alpha-renamed' WHERE id = '{CHANNEL_A_ID}'"
        )).await?;
        assert_ids_ordered(port.execute_query(query.clone()).await?, &[], 0);
        writer
            .execute_unprepared(&format!(
                "UPDATE channels SET slug = 'alpha' WHERE id = '{CHANNEL_A_ID}'"
            ))
            .await?;
        assert_ids_ordered(port.execute_query(query).await?, &[b], 2);
        Ok(())
    }

    async fn exercise_index_price_refresh(database: &TestDatabase) -> TestResult<()> {
        use rustok_distribution::pricing_index::{
            BasePriceIndexRefreshError, BasePriceIndexRefreshReport,
            apply_base_price_index_snapshot, base_price_index_entity_id, base_price_index_schema,
            refresh_pending_base_price_index_batch,
        };

        let manager = SchemaManager::new(&database.migration);
        for step in rustok_region::migrations::migrations()
            .into_iter()
            .chain(rustok_pricing::migrations::migrations())
        {
            step.up(&manager).await?;
        }
        provision_price_index_storage(&database.mutation, PRICE_INDEX_STORAGE_ID).await?;
        let writer = &database.writer;
        let db = &database.mutation;
        let usd_id = Uuid::from_u128(715);
        let eur_id = Uuid::from_u128(716);
        writer
            .execute_unprepared(&format!(
                "INSERT INTO prices (id, variant_id, currency_code, amount, amount_decimal)
             VALUES ('{usd_id}', '{VARIANT_A_ID}', 'USD', 2000, 20.00),
                    ('{eur_id}', '{VARIANT_A_ID}', 'EUR', 1500, 15.00)"
            ))
            .await?;
        let pricing = PricingService::new(
            database.source.clone(),
            TransactionalEventBus::new(Arc::new(MemoryTransport::new())),
        );
        let context = PortContext::new(
            TENANT_ID.to_string(),
            PortActor::service("m8-pricing-proof"),
            "en",
            "m8-pricing-proof",
        )
        .with_claim(STOREFRONT_CARD_PRICE_READ_CLAIM)
        .with_channel("alpha")
        .with_deadline(Duration::from_secs(10));
        let snapshot = |currency: &str| {
            pricing.read_storefront_variant_base_price_snapshot(
                context.clone(),
                vec![PRODUCT_A_ID],
                currency.to_owned(),
            )
        };
        let usd = snapshot("usd").await?;
        let eur = snapshot("EUR").await?;
        assert_eq!(usd.tenant_id(), TENANT_ID);
        assert_eq!(usd.channel_id(), CHANNEL_A_ID);
        assert_eq!((usd.channel_slug(), usd.currency_code()), ("alpha", "USD"));
        assert_eq!(
            apply_base_price_index_snapshot(db, &usd).await?,
            [MutationApplyOutcome::Applied { source_version: 3 }]
        );
        assert_eq!(
            apply_base_price_index_snapshot(db, &eur).await?,
            [MutationApplyOutcome::Applied { source_version: 3 }]
        );
        assert_eq!(
            apply_base_price_index_snapshot(db, &usd).await?,
            [MutationApplyOutcome::Duplicate { source_version: 3 }]
        );

        let schema = base_price_index_schema()?;
        let mut registry = SchemaRegistry::new();
        registry.register_batch([schema.clone()])?;
        let port = PostgresIndexQueryPort::new(database.query.clone(), Arc::new(registry));
        let amount = FieldPath::new(FieldName::new("amount")?);
        let query = IndexQuery {
            scope: IndexQueryScope {
                tenant_id: TENANT_ID,
                locale: None,
            },
            schema: schema.reference,
            fields: vec![amount.clone()],
            filter: None,
            order_by: vec![],
            pagination: Pagination::Offset {
                limit: 10,
                offset: 0,
            },
            include_exact_count: true,
        };
        let key =
            |currency| base_price_index_entity_id(VARIANT_A_ID, CHANNEL_A_ID, "alpha", currency);
        let page = port.execute_query(query.clone()).await?;
        assert_ids_unordered(page.clone(), &[key("EUR"), key("USD")], 2);

        writer
            .execute_unprepared(&format!(
                "UPDATE prices SET amount = 2300, amount_decimal = 23.00 WHERE id = '{usd_id}'"
            ))
            .await?;
        let undelivered = snapshot("USD").await?;
        writer
            .execute_unprepared(&format!("DELETE FROM prices WHERE id = '{usd_id}'"))
            .await?;
        let absent = snapshot("USD").await?;
        assert!(absent.items()[0].item.price.is_none());
        assert_eq!(
            apply_base_price_index_snapshot(db, &absent).await?,
            [MutationApplyOutcome::Applied { source_version: 5 }]
        );
        assert_eq!(
            apply_base_price_index_snapshot(db, &undelivered).await?,
            [MutationApplyOutcome::StaleIgnored {
                incoming_source_version: 4,
                current_source_version: 5
            }]
        );
        let page = port.execute_query(query.clone()).await?;
        assert_ids_unordered(page.clone(), &[key("EUR")], 1);
        assert_eq!(
            page.items[0].fields[0].value,
            IndexValue::Decimal(Decimal::new(1500, 2))
        );
        // The scope-limited apply cannot acknowledge work for every configured context.
        assert_eq!(
            pending_revision(&database.source, VARIANT_A_ID).await?,
            Some(5)
        );

        writer
            .execute_unprepared(&format!(
                "INSERT INTO prices (id, variant_id, currency_code, amount, amount_decimal)
             VALUES ('{usd_id}', '{VARIANT_A_ID}', 'USD', 2400, 24.00)"
            ))
            .await?;
        assert_eq!(
            apply_base_price_index_snapshot(db, &snapshot("USD").await?).await?,
            [MutationApplyOutcome::Applied { source_version: 6 }]
        );
        let page = port.execute_query(query.clone()).await?;
        assert_ids_unordered(page.clone(), &[key("EUR"), key("USD")], 2);
        let updated = page
            .items
            .iter()
            .find(|item| item.entity_id == key("USD"))
            .ok_or("missing republished USD price")?;
        assert_eq!(
            updated.fields[0].value,
            IndexValue::Decimal(Decimal::new(2400, 2))
        );
        let refresh = || {
            refresh_pending_base_price_index_batch(
                db,
                &pricing,
                vec![PRODUCT_A_ID],
                vec![
                    (context.clone(), "USD".to_owned()),
                    (context.clone(), "EUR".to_owned()),
                ],
            )
        };
        assert!(matches!(
            refresh().await,
            Err(BasePriceIndexRefreshError::Configuration(_))
        ));
        let config_id = Uuid::from_u128(717);
        let scope_set = serde_json::json!([
            [CHANNEL_A_ID.to_string(), "alpha", "EUR"],
            [CHANNEL_A_ID.to_string(), "alpha", "USD"],
        ]);
        writer.execute_raw(Statement::from_sql_and_values(
            DbBackend::Postgres,
            "INSERT INTO pricing_base_price_refresh_config (tenant_id, configuration_id, scopes, index_storage_id)
             VALUES ($1, $2, $3, $4)",
            [TENANT_ID.into(), config_id.into(), scope_set.into(), PRICE_INDEX_STORAGE_ID.into()],
        )).await?;
        let subset = refresh_pending_base_price_index_batch(
            db,
            &pricing,
            vec![PRODUCT_A_ID],
            vec![(context.clone(), "USD".to_owned())],
        )
        .await;
        assert!(matches!(
            subset,
            Err(BasePriceIndexRefreshError::Configuration(_))
        ));
        assert_eq!(
            pending_revision(&database.source, VARIANT_A_ID).await?,
            Some(6)
        );

        let duplicate_scope = refresh_pending_base_price_index_batch(
            db,
            &pricing,
            vec![PRODUCT_A_ID],
            vec![
                (context.clone(), "USD".to_owned()),
                (context.clone(), "usd".to_owned()),
            ],
        )
        .await;
        assert!(matches!(
            duplicate_scope,
            Err(BasePriceIndexRefreshError::InvalidScope)
        ));
        assert_eq!(
            pending_revision(&database.source, VARIANT_A_ID).await?,
            Some(6)
        );

        writer
            .execute_unprepared(&format!(
                "UPDATE prices SET amount = 2700, amount_decimal = 27.00 WHERE id = '{usd_id}'"
            ))
            .await?;
        // Force the second scope to fail after the first Index mutation commits.
        let eur_key = key("EUR");
        writer
            .execute_unprepared(&format!(
                r#"
            CREATE FUNCTION fail_eur_price_refresh() RETURNS trigger LANGUAGE plpgsql AS $$
            BEGIN
                IF NEW.entity_id = '{eur_key}' THEN
                    RAISE EXCEPTION 'injected EUR Index failure';
                END IF;
                RETURN NEW;
            END;
            $$;
            CREATE TRIGGER fail_eur_price_refresh BEFORE INSERT OR UPDATE ON index_entities
                FOR EACH ROW EXECUTE FUNCTION fail_eur_price_refresh();
        "#
            ))
            .await?;
        assert!(matches!(
            refresh().await,
            Err(BasePriceIndexRefreshError::Apply(_))
        ));
        assert_eq!(
            pending_revision(&database.source, VARIANT_A_ID).await?,
            Some(7)
        );
        let page = port.execute_query(query.clone()).await?;
        let applied_usd = page
            .items
            .iter()
            .find(|item| item.entity_id == key("USD"))
            .ok_or("missing USD")?;
        assert_eq!(
            applied_usd.fields[0].value,
            IndexValue::Decimal(Decimal::new(2700, 2))
        );

        writer.execute_unprepared(
            "DROP TRIGGER fail_eur_price_refresh ON index_entities; DROP FUNCTION fail_eur_price_refresh()"
        ).await?;
        assert_eq!(
            refresh().await?,
            BasePriceIndexRefreshReport {
                candidates: 1,
                completed: 1
            }
        );
        assert_eq!(
            pending_revision(&database.source, VARIANT_A_ID).await?,
            None
        );
        assert_eq!(
            refresh().await?,
            BasePriceIndexRefreshReport {
                candidates: 0,
                completed: 0
            }
        );

        writer
            .execute_unprepared(&format!("DELETE FROM prices WHERE id = '{usd_id}'"))
            .await?;
        assert_eq!(
            refresh().await?,
            BasePriceIndexRefreshReport {
                candidates: 1,
                completed: 1
            }
        );
        let page = port.execute_query(query).await?;
        assert_ids_unordered(page, &[key("EUR")], 1);
        assert_eq!(
            pending_revision(&database.source, VARIANT_A_ID).await?,
            None
        );
        // Replace the configuration identity after a price projection has committed,
        // but before the older pass completes. The older pass must not clear work.
        let next_configuration = Uuid::from_u128(718);
        writer
            .execute_unprepared(&format!(
                r#"
            CREATE FUNCTION replace_price_configuration() RETURNS trigger LANGUAGE plpgsql AS $$
            BEGIN
                IF NEW.entity_id = '{eur_key}' THEN
                    UPDATE pricing_base_price_refresh_config
                    SET configuration_id = '{next_configuration}'
                    WHERE tenant_id = '{TENANT_ID}';
                END IF;
                RETURN NEW;
            END;
            $$;
            CREATE TRIGGER replace_price_configuration BEFORE INSERT OR UPDATE ON index_entities
                FOR EACH ROW EXECUTE FUNCTION replace_price_configuration();
            UPDATE prices SET amount = 1700, amount_decimal = 17.00 WHERE id = '{eur_id}';
        "#
            ))
            .await?;
        assert!(matches!(
            refresh().await,
            Err(BasePriceIndexRefreshError::Checkpoint(_))
        ));
        assert_eq!(
            pending_revision(&database.source, VARIANT_A_ID).await?,
            Some(9)
        );
        writer.execute_unprepared(
            "DROP TRIGGER replace_price_configuration ON index_entities; DROP FUNCTION replace_price_configuration()"
        ).await?;
        assert_eq!(
            refresh().await?,
            BasePriceIndexRefreshReport {
                candidates: 1,
                completed: 1
            }
        );
        assert_eq!(
            pending_revision(&database.source, VARIANT_A_ID).await?,
            None
        );
        Ok(())
    }

    #[tokio::test]
    #[ignore = "requires an isolated PostgreSQL database"]
    async fn pricing_discovers_pending_work_through_the_tenant_product_scan() -> TestResult<()> {
        let Some(database) = TestDatabase::setup().await? else {
            return Ok(());
        };
        let result = exercise_price_discovery(&database).await;
        let cleanup = database.cleanup().await;
        result?;
        cleanup
    }

    async fn exercise_price_discovery(database: &TestDatabase) -> TestResult<()> {
        use rustok_pricing::PendingBasePriceRefresh;
        use rustok_product::{
            PRODUCT_VARIANT_REPLAY_READ_CLAIM, PostgresProductVariantReplay,
            ProductVariantReplayScan,
        };

        let manager = SchemaManager::new(&database.migration);
        for step in rustok_region::migrations::migrations()
            .into_iter()
            .chain(rustok_pricing::migrations::migrations())
        {
            step.up(&manager).await?;
        }
        let pricing = PricingService::new(
            database.source.clone(),
            TransactionalEventBus::new(Arc::new(MemoryTransport::new())),
        );
        let product = PostgresProductVariantReplay::new(database.query.clone());
        let context = PortContext::new(
            TENANT_ID.to_string(),
            PortActor::service("m8-discovery-proof"),
            "en",
            "m8-discovery-proof",
        )
        .with_claim(STOREFRONT_CARD_PRICE_READ_CLAIM)
        .with_claim(PRODUCT_VARIANT_REPLAY_READ_CLAIM)
        .with_deadline(Duration::from_secs(10));
        let discover = |after_variant_id| {
            pricing.discover_pending_base_price_refreshes(
                &product,
                context.clone(),
                ProductVariantReplayScan {
                    after_variant_id,
                    limit: 1,
                },
            )
        };
        assert_eq!(
            discover(None).await.unwrap_err().code,
            "pricing.base_price_discovery_unconfigured"
        );

        let writer = &database.writer;
        let foreign_tenant = Uuid::from_u128(800);
        let foreign_product = Uuid::from_u128(801);
        let foreign_variant = Uuid::from_u128(802);
        writer
            .execute_unprepared(&format!(
                r#"
            INSERT INTO tenants (id) VALUES ('{foreign_tenant}');
            INSERT INTO products (id, tenant_id) VALUES ('{foreign_product}', '{foreign_tenant}');
            INSERT INTO product_variants (id, product_id, tenant_id, sku)
              VALUES ('{foreign_variant}', '{foreign_product}', '{foreign_tenant}', 'foreign');
            INSERT INTO prices (id, variant_id, currency_code, amount, amount_decimal)
              VALUES ('{}', '{VARIANT_B_ID}', 'USD', 1200, 12.00),
                     ('{}', '{foreign_variant}', 'USD', 3300, 33.00);
        "#,
                Uuid::from_u128(803),
                Uuid::from_u128(804)
            ))
            .await?;
        let installed = serde_json::json!([[CHANNEL_B_ID.to_string(), "beta", "USD"]]);
        writer.execute_raw(Statement::from_sql_and_values(
            DbBackend::Postgres,
            "INSERT INTO pricing_base_price_refresh_config (tenant_id, configuration_id, scopes)
             VALUES ($1, $2, $3)",
            [TENANT_ID.into(), Uuid::from_u128(805).into(), installed.into()],
        )).await?;

        let page = discover(None).await?;
        assert!(page.items.is_empty(), "Variant A has no price work");
        assert_eq!(page.next_after_variant_id, Some(VARIANT_A_ID));
        let next = discover(page.next_after_variant_id).await?;
        assert_eq!(
            next.items,
            [PendingBasePriceRefresh {
                variant_id: VARIANT_B_ID,
                product_id: Some(PRODUCT_B_ID),
                base_price_revision: 2,
            }]
        );
        assert_eq!(
            next.next_after_variant_id, None,
            "a foreign SKU must not be paged"
        );
        assert_eq!(
            pending_revision(&database.source, foreign_variant).await?,
            Some(2)
        );

        writer
            .execute_unprepared(&format!("DELETE FROM products WHERE id = '{PRODUCT_B_ID}'"))
            .await?;
        let deleted = discover(Some(VARIANT_A_ID)).await?;
        assert_eq!(
            deleted.items,
            [PendingBasePriceRefresh {
                variant_id: VARIANT_B_ID,
                product_id: None,
                base_price_revision: 3,
            }]
        );
        assert_eq!(deleted.next_after_variant_id, None);
        assert_eq!(
            pending_revision(&database.source, VARIANT_B_ID).await?,
            Some(3)
        );
        Ok(())
    }

    #[tokio::test]
    #[ignore = "requires an isolated PostgreSQL database"]
    async fn pricing_processes_exact_discovered_live_and_deleted_revisions() -> TestResult<()> {
        let Some(database) = TestDatabase::setup().await? else {
            return Ok(());
        };
        let result = exercise_discovered_price_refresh(&database).await;
        let cleanup = database.cleanup().await;
        result?;
        cleanup
    }

    async fn exercise_discovered_price_refresh(database: &TestDatabase) -> TestResult<()> {
        use rustok_distribution::pricing_index::{
            BasePriceIndexDiscoveryRequest, BasePriceIndexRefreshError,
            BasePriceIndexRefreshReport, apply_base_price_index_snapshot,
            base_price_index_entity_id, base_price_index_schema,
            refresh_discovered_base_price_index_page,
        };
        use rustok_pricing::PendingBasePriceRefresh;
        use rustok_product::{
            PRODUCT_VARIANT_REPLAY_READ_CLAIM, PostgresProductVariantReplay,
            ProductVariantReplayScan,
        };

        seed_m8_variant_and_translation(&database.writer).await?;
        let manager = SchemaManager::new(&database.migration);
        for step in rustok_region::migrations::migrations()
            .into_iter()
            .chain(rustok_pricing::migrations::migrations())
        {
            step.up(&manager).await?;
        }
        let pricing = PricingService::new(
            database.source.clone(),
            TransactionalEventBus::new(Arc::new(MemoryTransport::new())),
        );
        let product = PostgresProductVariantReplay::new(database.query.clone());
        let context = PortContext::new(
            TENANT_ID.to_string(),
            PortActor::service("m8-discovered-refresh"),
            "en",
            "m8-discovered-refresh",
        )
        .with_claim(STOREFRONT_CARD_PRICE_READ_CLAIM)
        .with_claim(PRODUCT_VARIANT_REPLAY_READ_CLAIM)
        .with_channel("alpha")
        .with_deadline(Duration::from_secs(10));

        let request = |after_variant_id| BasePriceIndexDiscoveryRequest {
            context: context.clone(),
            scan: ProductVariantReplayScan {
                after_variant_id,
                limit: 1,
            },
            scopes: vec![(context.clone(), "USD".to_owned())],
        };
        let refresh = |cursor| {
            refresh_discovered_base_price_index_page(
                &database.mutation,
                &pricing,
                &product,
                request(cursor),
            )
        };
        provision_price_index_storage(&database.mutation, PRICE_INDEX_STORAGE_ID).await?;
        let writer = &database.writer;
        writer
            .execute_unprepared(&format!(
                "INSERT INTO prices (id, variant_id, currency_code, amount, amount_decimal)
             VALUES ('{}', '{VARIANT_A_ID}', 'USD', 1900, 19.00),
                    ('{}', '{EXTRA_VARIANT_ID}', 'USD', 2400, 24.00)",
                Uuid::from_u128(820),
                Uuid::from_u128(821),
            ))
            .await?;
        writer.execute_raw(Statement::from_sql_and_values(
            DbBackend::Postgres,
            "INSERT INTO pricing_base_price_refresh_config (tenant_id, configuration_id, scopes, index_storage_id)
             VALUES ($1, $2, $3, $4)",
            [TENANT_ID.into(), Uuid::from_u128(822).into(),
             serde_json::json!([[CHANNEL_A_ID.to_string(), "alpha", "USD"]]).into(), PRICE_INDEX_STORAGE_ID.into()],
        )).await?;

        let mut wrong_tenant = request(None);
        wrong_tenant.scopes[0].0.tenant_id = Uuid::from_u128(823).to_string();
        assert!(matches!(
            refresh_discovered_base_price_index_page(
                &database.mutation,
                &pricing,
                &product,
                wrong_tenant
            )
            .await,
            Err(BasePriceIndexRefreshError::InconsistentScopes)
        ));
        assert_eq!(
            pending_revision(&database.source, VARIANT_A_ID).await?,
            Some(2)
        );

        // Pause the first scope lookup after discovery but before its Pricing snapshot.
        // The second price revision becomes visible before this pass can read amounts.
        let writer_tx = writer.begin().await?;
        writer_tx
            .execute_unprepared("LOCK TABLE channels IN ACCESS EXCLUSIVE MODE")
            .await?;
        writer_tx.execute_unprepared(&format!(
            "UPDATE prices SET amount = 2100, amount_decimal = 21.00 WHERE variant_id = '{VARIANT_A_ID}'"
        )).await?;
        let release_channel = async {
            tokio::time::timeout(Duration::from_secs(5), async {
                for _ in 0..500 {
                    let row = writer_tx.query_one_raw(Statement::from_string(
                        DbBackend::Postgres,
                        "SELECT EXISTS (SELECT 1 FROM pg_locks WHERE relation = 'channels'::regclass AND NOT granted) AS waiting",
                    )).await?.ok_or("missing channel lock probe")?;
                    if row.try_get::<bool>("", "waiting")? {
                        return Ok::<_, Box<dyn Error + Send + Sync>>(());
                    }
                    tokio::time::sleep(Duration::from_millis(10)).await;
                }
                Err("refresh did not reach the channel scope lock".into())
            }).await??;
            writer_tx.commit().await?;
            Ok::<_, Box<dyn Error + Send + Sync>>(())
        };
        let (raced, ()) = tokio::try_join!(
            async { Ok::<_, Box<dyn Error + Send + Sync>>(refresh(None).await?) },
            release_channel,
        )?;
        assert_eq!(
            raced.refresh,
            BasePriceIndexRefreshReport {
                candidates: 0,
                completed: 0
            }
        );
        assert_eq!(raced.deferred, 1);
        assert_eq!(
            pending_revision(&database.source, VARIANT_A_ID).await?,
            Some(3)
        );

        let first = refresh(None).await?;
        assert_eq!(
            first.refresh,
            BasePriceIndexRefreshReport {
                candidates: 1,
                completed: 1
            }
        );
        assert_eq!(first.deferred, 0);
        assert!(first.retained_deletions.is_empty());
        assert_eq!(first.next_after_variant_id, Some(VARIANT_A_ID));
        assert_eq!(
            pending_revision(&database.source, VARIANT_A_ID).await?,
            None
        );
        assert_eq!(
            pending_revision(&database.source, EXTRA_VARIANT_ID).await?,
            Some(2)
        );

        let schema = base_price_index_schema()?;
        let mut registry = SchemaRegistry::new();
        registry.register_batch([schema.clone()])?;
        let port = PostgresIndexQueryPort::new(database.query.clone(), Arc::new(registry));
        let query = IndexQuery {
            scope: IndexQueryScope {
                tenant_id: TENANT_ID,
                locale: None,
            },
            schema: schema.reference,
            fields: vec![FieldPath::new(FieldName::new("amount")?)],
            filter: None,
            order_by: vec![],
            pagination: Pagination::Offset {
                limit: 10,
                offset: 0,
            },
            include_exact_count: true,
        };
        let key = |variant| base_price_index_entity_id(variant, CHANNEL_A_ID, "alpha", "USD");
        assert_ids_unordered(
            port.execute_query(query.clone()).await?,
            &[key(VARIANT_A_ID)],
            1,
        );

        let empty = refresh(first.next_after_variant_id).await?;
        assert_eq!(
            empty.refresh,
            BasePriceIndexRefreshReport {
                candidates: 0,
                completed: 0
            }
        );
        assert_eq!(empty.next_after_variant_id, Some(VARIANT_B_ID));
        let sibling = refresh(empty.next_after_variant_id).await?;
        assert_eq!(
            sibling.refresh,
            BasePriceIndexRefreshReport {
                candidates: 1,
                completed: 1
            }
        );
        assert_eq!(sibling.next_after_variant_id, None);
        assert_ids_unordered(
            port.execute_query(query.clone()).await?,
            &[key(VARIANT_A_ID), key(EXTRA_VARIANT_ID)],
            2,
        );

        writer.execute_unprepared(&format!(
            "UPDATE prices SET amount = 2600, amount_decimal = 26.00 WHERE variant_id = '{EXTRA_VARIANT_ID}'"
        )).await?;
        let stale = pricing
            .read_storefront_variant_base_price_snapshot(
                context.clone(),
                vec![PRODUCT_A_ID],
                "USD".to_owned(),
            )
            .await?;
        let expected_live = BTreeMap::from([(EXTRA_VARIANT_ID, 3)]);
        let not_deleted = pricing
            .prove_deleted_base_price_refreshes(&product, context.clone(), &expected_live)
            .await?;
        assert!(
            pricing
                .read_storefront_variant_base_price_refresh_snapshot(
                    context.clone(),
                    vec![],
                    "USD".to_owned(),
                    &not_deleted,
                )
                .await?
                .deleted_revisions()
                .is_empty()
        );
        assert_eq!(
            pending_revision(&database.source, EXTRA_VARIANT_ID).await?,
            Some(3)
        );

        // Model a selected remote Product owner whose tombstone is already
        // visible while the independently stored Pricing base row still exists.
        use rustok_product::{
            ProductVariantReplayEntry, ProductVariantReplayPage, ProductVariantReplayPort,
            ProductVariantReplayState,
        };
        struct RemoteDeletion;
        #[async_trait::async_trait]
        impl ProductVariantReplayPort for RemoteDeletion {
            async fn scan_variant_replay(
                &self,
                _: PortContext,
                _: ProductVariantReplayScan,
            ) -> Result<ProductVariantReplayPage, rustok_api::PortError> {
                unreachable!("the exact deletion check must use a keyed read")
            }

            async fn load_variant_replay(
                &self,
                _: PortContext,
                ids: Vec<Uuid>,
            ) -> Result<Vec<ProductVariantReplayEntry>, rustok_api::PortError> {
                assert_eq!(ids, [EXTRA_VARIANT_ID]);
                Ok(vec![ProductVariantReplayEntry {
                    tenant_id: TENANT_ID,
                    variant_id: EXTRA_VARIANT_ID,
                    source_version: 100,
                    state: ProductVariantReplayState::Deleted,
                }])
            }
        }
        let delayed_price = pricing
            .prove_deleted_base_price_refreshes(&RemoteDeletion, context.clone(), &expected_live)
            .await?;
        let delayed_price_scope = pricing
            .read_storefront_variant_base_price_refresh_snapshot(
                context.clone(),
                vec![],
                "USD".to_owned(),
                &delayed_price,
            )
            .await?;
        assert!(delayed_price_scope.deleted_revisions().is_empty());

        writer
            .execute_unprepared(&format!(
                "DELETE FROM product_variants WHERE id = '{EXTRA_VARIANT_ID}'"
            ))
            .await?;
        let deletion_proof = pricing
            .prove_deleted_base_price_refreshes(
                &product,
                context.clone(),
                &BTreeMap::from([(EXTRA_VARIANT_ID, 4)]),
            )
            .await?;
        let mixed_snapshot = pricing
            .read_storefront_variant_base_price_refresh_snapshot(
                context.clone(),
                vec![PRODUCT_A_ID],
                "USD".to_owned(),
                &deletion_proof,
            )
            .await?;
        assert_eq!(
            mixed_snapshot.deleted_revisions(),
            &BTreeMap::from([(EXTRA_VARIANT_ID, 4)])
        );
        let links = rustok_distribution::pricing_index::plan_base_price_index_links(&mixed_snapshot)?;
        assert_eq!(links.variants().len(), 1);
        assert_eq!(links.variants()[0].variant_id, VARIANT_A_ID);
        assert!(links.variants()[0].target.is_some());

        let deleted = refresh(Some(VARIANT_B_ID)).await?;
        assert_eq!(
            deleted.refresh,
            BasePriceIndexRefreshReport {
                candidates: 1,
                completed: 1
            }
        );
        assert_eq!(deleted.deferred, 0);
        assert_eq!(
            deleted.retained_deletions,
            [PendingBasePriceRefresh {
                variant_id: EXTRA_VARIANT_ID,
                product_id: None,
                base_price_revision: 4,
            }]
        );
        assert_eq!(
            pending_revision(&database.source, EXTRA_VARIANT_ID).await?,
            None
        );
        let retry = refresh(Some(VARIANT_B_ID)).await?;
        assert_eq!(
            retry.refresh,
            BasePriceIndexRefreshReport {
                candidates: 0,
                completed: 0
            }
        );
        let old_delivery = apply_base_price_index_snapshot(&database.mutation, &stale).await?;
        assert!(old_delivery.contains(&MutationApplyOutcome::StaleIgnored {
            incoming_source_version: 3,
            current_source_version: 4,
        }));
        assert_ids_unordered(port.execute_query(query).await?, &[key(VARIANT_A_ID)], 1);
        Ok(())
    }

    #[tokio::test]
    #[ignore = "requires an isolated PostgreSQL database"]
    async fn pricing_refresh_refuses_unbound_wrong_and_shadow_index_storage() -> TestResult<()> {
        let Some(database) = TestDatabase::setup().await? else {
            return Ok(());
        };
        let Some(other) = TestDatabase::setup_with_product(false).await? else {
            database.cleanup().await?;
            return Err("second isolated Index namespace missing".into());
        };
        let result = exercise_price_storage_identity(&database, &other).await;
        let other_cleanup = other.cleanup().await;
        let cleanup = database.cleanup().await;
        result?;
        other_cleanup?;
        cleanup
    }

    async fn exercise_price_storage_identity(
        database: &TestDatabase,
        other: &TestDatabase,
    ) -> TestResult<()> {
        use rustok_distribution::pricing_index::{
            BasePriceIndexApplyError, BasePriceIndexRefreshError, BasePriceIndexRefreshReport,
            refresh_pending_base_price_index_batch,
        };

        let manager = SchemaManager::new(&database.migration);
        for step in rustok_region::migrations::migrations()
            .into_iter()
            .chain(rustok_pricing::migrations::migrations())
        {
            step.up(&manager).await?;
        }
        let writer = &database.writer;
        writer
            .execute_unprepared(&format!(
                "INSERT INTO prices (id, variant_id, currency_code, amount, amount_decimal)
             VALUES ('{}', '{VARIANT_A_ID}', 'USD', 1800, 18.00)",
                Uuid::from_u128(902),
            ))
            .await?;
        writer.execute_raw(Statement::from_sql_and_values(
            DbBackend::Postgres,
            "INSERT INTO pricing_base_price_refresh_config (tenant_id, configuration_id, scopes)
             VALUES ($1, $2, $3)",
            [TENANT_ID.into(), Uuid::from_u128(903).into(),
             serde_json::json!([[CHANNEL_A_ID.to_string(), "alpha", "USD"]]).into()],
        )).await?;
        provision_price_index_storage(&database.mutation, PRICE_INDEX_STORAGE_ID).await?;
        provision_price_index_storage(&other.mutation, Uuid::from_u128(904)).await?;
        let pricing = PricingService::new(
            database.source.clone(),
            TransactionalEventBus::new(Arc::new(MemoryTransport::new())),
        );
        let context = PortContext::new(
            TENANT_ID.to_string(),
            PortActor::service("m8-storage-proof"),
            "en",
            "m8-storage-proof",
        )
        .with_claim(STOREFRONT_CARD_PRICE_READ_CLAIM)
        .with_channel("alpha")
        .with_deadline(Duration::from_secs(10));
        let scope = || vec![(context.clone(), "USD".to_owned())];
        assert!(matches!(
            refresh_pending_base_price_index_batch(
                &database.mutation,
                &pricing,
                vec![PRODUCT_A_ID],
                scope()
            )
            .await,
            Err(BasePriceIndexRefreshError::Configuration(_))
        ));
        writer.execute_raw(Statement::from_sql_and_values(
            DbBackend::Postgres,
            "UPDATE pricing_base_price_refresh_config SET index_storage_id = $1 WHERE tenant_id = $2",
            [PRICE_INDEX_STORAGE_ID.into(), TENANT_ID.into()],
        )).await?;
        assert!(matches!(
            refresh_pending_base_price_index_batch(
                &other.mutation,
                &pricing,
                vec![PRODUCT_A_ID],
                scope()
            )
            .await,
            Err(BasePriceIndexRefreshError::Apply(
                BasePriceIndexApplyError::Destination(_)
            ))
        ));
        let wrong_namespace_rows = other
            .query
            .query_one_raw(Statement::from_string(
                DbBackend::Postgres,
                "SELECT COUNT(*) FROM index_schemas",
            ))
            .await?
            .ok_or("missing Index schema count")?
            .try_get::<i64>("", "count")?;
        assert_eq!(wrong_namespace_rows, 0);
        assert_eq!(
            pending_revision(&database.source, VARIANT_A_ID).await?,
            Some(2)
        );

        // The correct UUID is not sufficient if the write tables would resolve
        // outside the storage identity's schema.
        database
            .mutation
            .execute_unprepared("CREATE TEMP TABLE index_inbox (wrong INTEGER)")
            .await?;
        assert!(matches!(
            refresh_pending_base_price_index_batch(
                &database.mutation,
                &pricing,
                vec![PRODUCT_A_ID],
                scope()
            )
            .await,
            Err(BasePriceIndexRefreshError::Apply(
                BasePriceIndexApplyError::Destination(_)
            ))
        ));
        database
            .mutation
            .execute_unprepared("DROP TABLE pg_temp.index_inbox")
            .await?;
        assert_eq!(
            pending_revision(&database.source, VARIANT_A_ID).await?,
            Some(2)
        );
        assert_eq!(
            refresh_pending_base_price_index_batch(
                &database.mutation,
                &pricing,
                vec![PRODUCT_A_ID],
                scope()
            )
            .await?,
            BasePriceIndexRefreshReport {
                candidates: 1,
                completed: 1
            }
        );
        assert_eq!(
            pending_revision(&database.source, VARIANT_A_ID).await?,
            None
        );
        Ok(())
    }

    #[tokio::test]
    #[ignore = "requires an isolated PostgreSQL database"]
    async fn pricing_sweep_is_opt_in_and_resumes_a_leased_cursor() -> TestResult<()> {
        let Some(database) = TestDatabase::setup().await? else {
            return Ok(());
        };
        let result = exercise_price_background_sweep(&database).await;
        let cleanup = database.cleanup().await;
        result?;
        cleanup
    }

    async fn exercise_price_background_sweep(database: &TestDatabase) -> TestResult<()> {
        use std::sync::atomic::{AtomicBool, Ordering};

        use rustok_distribution::pricing_index::{
            BasePriceSweepContexts, register_base_price_sweep_worker,
        };
        use rustok_product::{PRODUCT_VARIANT_REPLAY_READ_CLAIM, PostgresProductVariantReplay};

        const PAUSED_TENANT_ID: Uuid = Uuid::from_u128(2);

        struct FixtureAuthority {
            admitted: AtomicBool,
            resumed_tenant_seen: AtomicBool,
        }

        #[async_trait::async_trait]
        impl BasePriceSweepContexts for FixtureAuthority {
            async fn current_contexts(
                &self,
                tenant: Uuid,
                correlation: Uuid,
                budget: Duration,
            ) -> Result<(PortContext, Vec<(PortContext, String)>), rustok_api::PortError>
            {
                if tenant == PAUSED_TENANT_ID {
                    self.resumed_tenant_seen.store(true, Ordering::Relaxed);
                    return Err(rustok_api::PortError::forbidden(
                        "test.no_worker_grant",
                        "resumed tenant still needs its own worker grant",
                    ));
                }
                assert_eq!(tenant, TENANT_ID);
                if !self.admitted.load(Ordering::Relaxed) {
                    return Err(rustok_api::PortError::forbidden(
                        "test.no_worker_grant",
                        "missing worker grant",
                    ));
                }
                let context = PortContext::new(
                    tenant.to_string(),
                    PortActor::service("m8-sweep-proof"),
                    "en",
                    correlation.to_string(),
                )
                .with_claim(STOREFRONT_CARD_PRICE_READ_CLAIM)
                .with_claim(PRODUCT_VARIANT_REPLAY_READ_CLAIM)
                .with_channel("alpha")
                .with_deadline(budget);
                Ok((context.clone(), vec![(context, "USD".to_owned())]))
            }
        }

        let manager = SchemaManager::new(&database.migration);
        for step in rustok_region::migrations::migrations()
            .into_iter()
            .chain(rustok_pricing::migrations::migrations())
        {
            step.up(&manager).await?;
        }
        let writer = &database.writer;
        provision_price_index_storage(&database.mutation, PRICE_INDEX_STORAGE_ID).await?;
        writer.execute_unprepared(&format!(r#"
            UPDATE products SET metadata = '{{"channel_visibility":{{"allowed_channel_slugs":["alpha"]}}}}'
                WHERE id = '{PRODUCT_B_ID}';
            INSERT INTO prices (id, variant_id, currency_code, amount, amount_decimal)
            VALUES ('{}', '{VARIANT_A_ID}', 'USD', 1800, 18.00),
                   ('{}', '{VARIANT_B_ID}', 'USD', 2100, 21.00);
        "#, Uuid::from_u128(920), Uuid::from_u128(921))).await?;
        writer.execute_raw(Statement::from_sql_and_values(
            DbBackend::Postgres,
            "INSERT INTO pricing_base_price_refresh_config (tenant_id, configuration_id, scopes, index_storage_id)
             VALUES ($1, $2, $3, $4)",
            [TENANT_ID.into(), Uuid::from_u128(922).into(),
            serde_json::json!([[CHANNEL_A_ID.to_string(), "alpha", "USD"]]).into(), PRICE_INDEX_STORAGE_ID.into()],
        )).await?;

        // The paused company is due earlier, but should never take this turn.
        let paused_cursor = Uuid::from_u128(925);
        writer
            .execute_raw(Statement::from_sql_and_values(
                DbBackend::Postgres,
                "INSERT INTO tenants (id, is_active) VALUES ($1, false)",
                [PAUSED_TENANT_ID.into()],
            ))
            .await?;
        writer
            .execute_raw(Statement::from_sql_and_values(
                DbBackend::Postgres,
                "INSERT INTO pricing_base_price_refresh_config
                     (tenant_id, configuration_id, scopes, index_storage_id, sweep_due_at, sweep_after_variant_id)
                 VALUES ($1, $2, $3, $4, TIMESTAMPTZ '2000-01-01 00:00:00+00', $5)",
                [
                    PAUSED_TENANT_ID.into(),
                    Uuid::from_u128(923).into(),
                    serde_json::json!([[Uuid::from_u128(924), "alpha", "USD"]]).into(),
                    PRICE_INDEX_STORAGE_ID.into(),
                    paused_cursor.into(),
                ],
            ))
            .await?;

        let pricing = Arc::new(PricingService::new(
            database.source.clone(),
            TransactionalEventBus::new(Arc::new(MemoryTransport::new())),
        ));
        let authority = Arc::new(FixtureAuthority {
            admitted: AtomicBool::new(false),
            resumed_tenant_seen: AtomicBool::new(false),
        });
        let scheduler = ModuleWorkScheduler::new();
        register_base_price_sweep_worker(
            &scheduler,
            database.mutation.clone(),
            pricing.clone(),
            Arc::new(PostgresProductVariantReplay::new(database.query.clone())),
            authority.clone(),
            rustok_tenant::TenantService::new(database.source.clone()),
            vec![TENANT_ID, PAUSED_TENANT_ID],
        )
        .await?;
        assert_eq!(scheduler.run_once().await?, 0);
        assert!(pricing.base_price_sweep_scopes(TENANT_ID).await.is_err());
        let due_now = || {
            writer.execute_raw(Statement::from_sql_and_values(
                DbBackend::Postgres,
                "UPDATE pricing_base_price_refresh_config SET sweep_due_at = clock_timestamp()
                 WHERE tenant_id = $1",
                [TENANT_ID.into()],
            ))
        };
        due_now().await?;
        assert_eq!(
            pricing.base_price_sweep_scopes(TENANT_ID).await?,
            [("alpha".to_owned(), "USD".to_owned())]
        );
        let first = pricing
            .claim_base_price_sweep(&[TENANT_ID])
            .await?
            .ok_or("first sweep is missing")?;
        assert!(
            pricing
                .claim_base_price_sweep(&[TENANT_ID])
                .await?
                .is_none(),
            "the active lease cannot be claimed twice"
        );
        // Persist a continuation as if the preceding process had walked Variant A.
        assert!(
            pricing
                .finish_base_price_sweep(&first, Some(VARIANT_A_ID), true)
                .await?
        );
        due_now().await?;
        let abandoned = pricing
            .claim_base_price_sweep(&[TENANT_ID])
            .await?
            .ok_or("continued sweep is missing")?;
        assert_eq!(abandoned.after_variant_id, Some(VARIANT_A_ID));
        let expired = writer.execute_raw(Statement::from_sql_and_values(
            DbBackend::Postgres,
            "UPDATE pricing_base_price_refresh_config
             SET sweep_lease_until = clock_timestamp() - INTERVAL '1 second'
             WHERE tenant_id = $1 AND sweep_lease_id = $2",
            [TENANT_ID.into(), abandoned.lease_id.into()],
        )).await?;
        assert_eq!(expired.rows_affected(), 1);
        assert!(
            !pricing
                .finish_base_price_sweep(&abandoned, None, true)
                .await?
        );
        assert_eq!(scheduler.run_once().await?, 1); // rejected by current authority; cursor stays put
        assert_eq!(
            pending_revision(&database.source, VARIANT_B_ID).await?,
            Some(2)
        );
        assert_eq!(scheduler.run_once().await?, 0); // failed page backs off

        authority.admitted.store(true, Ordering::Relaxed);
        due_now().await?;
        assert_eq!(scheduler.run_once().await?, 1);
        assert_eq!(
            pending_revision(&database.source, VARIANT_A_ID).await?,
            Some(2)
        );
        assert_eq!(
            pending_revision(&database.source, VARIANT_B_ID).await?,
            None
        );
        assert_eq!(scheduler.run_once().await?, 0); // sweep ended, scheduled for later
        due_now().await?;
        assert_eq!(scheduler.run_once().await?, 1);
        assert_eq!(
            pending_revision(&database.source, VARIANT_A_ID).await?,
            None
        );
        assert!(!authority.resumed_tenant_seen.load(Ordering::Relaxed));
        let paused = writer
            .query_one_raw(Statement::from_sql_and_values(
                DbBackend::Postgres,
                "SELECT sweep_due_at = TIMESTAMPTZ '2000-01-01 00:00:00+00'
                    AND sweep_after_variant_id = $2
                    AND sweep_lease_id IS NULL AND sweep_lease_until IS NULL AS unchanged
             FROM pricing_base_price_refresh_config WHERE tenant_id = $1",
                [PAUSED_TENANT_ID.into(), paused_cursor.into()],
            ))
            .await?
            .ok_or("paused sweep state is missing")?;
        assert!(paused.try_get::<bool>("", "unchanged")?);

        writer
            .execute_raw(Statement::from_sql_and_values(
                DbBackend::Postgres,
                "UPDATE tenants SET is_active = true WHERE id = $1",
                [PAUSED_TENANT_ID.into()],
            ))
            .await?;
        assert_eq!(scheduler.run_once().await?, 1);
        assert!(authority.resumed_tenant_seen.load(Ordering::Relaxed));
        let resumed = writer
            .query_one_raw(Statement::from_sql_and_values(
                DbBackend::Postgres,
                "SELECT sweep_due_at > TIMESTAMPTZ '2000-01-01 00:00:00+00'
                    AND sweep_after_variant_id = $2
                    AND sweep_lease_id IS NULL AND sweep_lease_until IS NULL AS deferred
                 FROM pricing_base_price_refresh_config WHERE tenant_id = $1",
                [PAUSED_TENANT_ID.into(), paused_cursor.into()],
            ))
            .await?
            .ok_or("resumed sweep state is missing")?;
        assert!(resumed.try_get::<bool>("", "deferred")?);
        Ok(())
    }

    async fn exercise(database: &TestDatabase) -> TestResult<()> {
        seed_m8_variant_and_translation(&database.writer).await?;
        let manager = SchemaManager::new(&database.migration);
        for step in rustok_region::migrations::migrations()
            .into_iter()
            .chain(rustok_pricing::migrations::migrations())
        {
            step.up(&manager).await?;
        }
        // Both Products belong to the admitted alpha-channel candidate batch.
        database.writer.execute_unprepared(&format!(r#"
            UPDATE products SET metadata = '{{"channel_visibility":{{"allowed_channel_slugs":["alpha"]}}}}'
            WHERE tenant_id = '{TENANT_ID}' AND id = '{PRODUCT_B_ID}';
            INSERT INTO prices (id, variant_id, currency_code, amount, amount_decimal, channel_id, channel_slug) VALUES
                ('{}', '{VARIANT_A_ID}', 'USD', 2000, 20.00, NULL, NULL),
                ('{}', '{VARIANT_A_ID}', 'USD', 2250, 22.50, '{CHANNEL_A_ID}', 'alpha'),
                ('{}', '{VARIANT_A_ID}', 'USD', 2, 0.02, '{CHANNEL_B_ID}', 'beta'),
                ('{}', '{VARIANT_A_ID}', 'EUR', 1, 0.01, NULL, NULL),
                ('{}', '{VARIANT_B_ID}', 'USD', 1525, 15.25, NULL, NULL),
                ('{}', '{EXTRA_VARIANT_ID}', 'USD', 100, 1.00, NULL, NULL);
        "#, Uuid::from_u128(701), Uuid::from_u128(702), Uuid::from_u128(703),
            Uuid::from_u128(704), Uuid::from_u128(705), Uuid::from_u128(706))).await?;
        let service = PricingService::new(
            database.source.clone(),
            TransactionalEventBus::new(Arc::new(MemoryTransport::new())),
        );
        let context = PortContext::new(
            TENANT_ID.to_string(),
            PortActor::service("m8-pricing-proof"),
            "en",
            "m8-pricing-proof",
        )
        .with_claim(STOREFRONT_CARD_PRICE_READ_CLAIM)
        .with_channel("alpha")
        .with_deadline(Duration::from_secs(10));
        let read_versioned = || {
            service.read_versioned_storefront_variant_base_prices(
                context.clone(),
                vec![PRODUCT_A_ID, PRODUCT_B_ID],
                "USD".to_owned(),
            )
        };
        let prices = read_versioned().await?;
        assert_eq!(prices.len(), 3);
        assert!(prices.iter().all(|row| {
            row.item
                .price
                .as_ref()
                .is_some_and(|price| price.currency_code == "USD")
        }));
        let scoped_price_id = Uuid::from_u128(702);
        let writer = database.writer.begin().await?;
        writer
            .execute_unprepared("LOCK TABLE pricing_base_price_revisions IN ACCESS EXCLUSIVE MODE")
            .await?;
        writer.execute_unprepared(&format!(
            "UPDATE prices SET amount = 2450, amount_decimal = 24.50 WHERE id = '{scoped_price_id}'"
        )).await?;

        // The plain Pricing read must not acquire a lock on the version table.
        let plain = service
            .read_storefront_variant_base_prices(
                context.clone(),
                vec![PRODUCT_A_ID, PRODUCT_B_ID],
                "USD".to_owned(),
            )
            .await?;
        assert!(plain.iter().eq(prices.iter().map(|row| &row.item)));

        // Wait for the reader to finish its amount query and reach the blocked revision
        // query, then commit. READ COMMITTED would incorrectly pair 22.50 with revision 6.
        let release = async {
            tokio::time::timeout(Duration::from_secs(5), async {
                for _ in 0..500 {
                    let waiting = writer.query_one_raw(Statement::from_string(
                        DbBackend::Postgres,
                        "SELECT EXISTS (SELECT 1 FROM pg_locks WHERE relation = 'pricing_base_price_revisions'::regclass AND NOT granted) AS waiting",
                    )).await?.ok_or("missing PostgreSQL lock probe")?;
                    if waiting.try_get::<bool>("", "waiting")? {
                        return Ok::<_, Box<dyn Error + Send + Sync>>(());
                    }
                    tokio::time::sleep(Duration::from_millis(10)).await;
                }
                Err("Pricing revision read never reached the expected lock".into())
            }).await??;
            writer.commit().await?;
            Ok::<_, Box<dyn Error + Send + Sync>>(())
        };
        let (during_commit, ()) = tokio::try_join!(
            async { Ok::<_, Box<dyn Error + Send + Sync>>(read_versioned().await?) },
            release,
        )?;
        assert_eq!(during_commit, prices);
        let after_commit = read_versioned().await?;
        let sku_a =
            |rows: &[rustok_pricing::VersionedStorefrontVariantBasePriceItem]| -> TestResult<_> {
                let row = rows
                    .iter()
                    .find(|row| row.item.variant_id == VARIANT_A_ID)
                    .ok_or("missing verified SKU")?;
                Ok((
                    row.item.price.as_ref().map(|price| price.amount),
                    row.base_price_revision,
                ))
            };
        assert_eq!(sku_a(&prices)?, (Some(Decimal::new(2250, 2)), 5));
        assert_eq!(sku_a(&after_commit)?, (Some(Decimal::new(2450, 2)), 6));

        database
            .writer
            .execute_unprepared(&format!(
                "DELETE FROM prices WHERE variant_id = '{VARIANT_A_ID}'"
            ))
            .await?;
        let after_delete = read_versioned().await?;
        assert_eq!(sku_a(&after_delete)?, (None, 10));

        // Disposable schema for one frozen channel/currency. Do not add these
        // fields to Product's records or publish an unversioned live source.
        let schema = |entity| -> TestResult<SchemaRef> {
            Ok(SchemaRef {
                module: ModuleName::new("m8-pricing-proof")?,
                entity: EntityName::new(entity)?,
                version: SchemaVersion::INITIAL,
            })
        };
        let product_schema = schema("product")?;
        let variant_schema = schema("variant")?;
        let id = FieldName::new("id")?;
        let amount = FieldName::new("amount")?;
        let variants = LinkName::new("variants")?;
        let field = |name, value_type, nullable| IndexField {
            name,
            value_type,
            nullable,
            cardinality: FieldCardinality::One,
            selectable: true,
            filterable: true,
            sortable: true,
        };
        let schemas = [
            IndexSchema {
                reference: product_schema.clone(),
                locale_mode: LocaleMode::None,
                fields: vec![field(id.clone(), IndexValueType::Uuid, false)],
                links: vec![IndexLink {
                    name: variants.clone(),
                    source_fields: vec![id.clone()],
                    target_schema: variant_schema.clone(),
                    target_fields: vec![id.clone()],
                    cardinality: LinkCardinality::Many,
                }],
            },
            IndexSchema {
                reference: variant_schema.clone(),
                locale_mode: LocaleMode::None,
                fields: vec![
                    field(id.clone(), IndexValueType::Uuid, false),
                    field(amount.clone(), IndexValueType::Decimal, true),
                ],
                links: vec![],
            },
        ];
        let mut registry = SchemaRegistry::new();
        registry.register_batch(schemas.clone())?;
        let registry = Arc::new(registry);
        let registration = PostgresSchemaRegistrationStore::new(database.mutation.clone());
        for schema in &schemas {
            registration.register(TENANT_ID, schema).await?;
        }
        let mutation_store = PostgresMutationStore::new(database.mutation.clone());
        let key = |schema: &SchemaRef, entity_id| EntityKey {
            schema: schema.clone(),
            tenant_id: TENANT_ID,
            entity_id,
            locale: None,
        };
        let rows = prices
            .iter()
            .map(|row| IndexRecord {
                key: key(&variant_schema, row.item.variant_id),
                source_version: u64::try_from(row.base_price_revision)
                    .expect("positive Pricing revision"),
                fields: BTreeMap::from([
                    (id.clone(), IndexValue::Uuid(row.item.variant_id)),
                    (
                        amount.clone(),
                        row.item
                            .price
                            .as_ref()
                            .map_or(IndexValue::Null, |price| IndexValue::Decimal(price.amount)),
                    ),
                ]),
                links: vec![],
            })
            .chain(
                [PRODUCT_A_ID, PRODUCT_B_ID]
                    .into_iter()
                    .map(|product_id| IndexRecord {
                        key: key(&product_schema, product_id),
                        source_version: 1,
                        fields: BTreeMap::from([(id.clone(), IndexValue::Uuid(product_id))]),
                        links: vec![IndexLinkValue {
                            name: variants.clone(),
                            targets: prices
                                .iter()
                                .filter(|row| row.item.product_id == product_id)
                                .map(|row| LinkedEntityKey {
                                    schema: variant_schema.clone(),
                                    entity_id: row.item.variant_id,
                                    locale: None,
                                })
                                .collect(),
                        }],
                    }),
            );
        for record in rows {
            mutation_store
                .apply(
                    &registry,
                    &MutationDelivery::from_event(
                        "m8-frozen-pricing-proof",
                        IndexMutation::Upsert {
                            event_id: Uuid::new_v4(),
                            record,
                        },
                    )?,
                )
                .await?;
        }

        let port = PostgresIndexQueryPort::new(database.query.clone(), Arc::clone(&registry));
        let linked_id = FieldPath::linked([variants.clone()], id.clone());
        let linked_amount = FieldPath::linked([variants.clone()], amount);
        let mut query = IndexQuery {
            scope: IndexQueryScope {
                tenant_id: TENANT_ID,
                locale: None,
            },
            schema: product_schema,
            fields: vec![FieldPath::new(id), linked_id.clone(), linked_amount.clone()],
            filter: Some(FilterExpr::AnyLinked {
                link: variants,
                predicate: Box::new(FilterExpr::In(
                    linked_id,
                    vec![
                        IndexValue::Uuid(VARIANT_A_ID),
                        IndexValue::Uuid(VARIANT_B_ID),
                    ],
                )),
            }),
            order_by: vec![OrderExpr {
                field: linked_amount.clone(),
                direction: OrderDirection::MinAsc,
            }],
            pagination: Pagination::Cursor {
                first: 1,
                after: None,
            },
            include_exact_count: true,
        };
        let mut unscoped = query.clone();
        unscoped.filter = None;
        assert_ids_ordered(port.execute_query(unscoped).await?, &[PRODUCT_A_ID], 2);
        let first = port.execute_query(query.clone()).await?;
        let token = first
            .next_cursor
            .clone()
            .ok_or("expected the second priced Product")?;
        assert_ids_ordered(first, &[PRODUCT_B_ID], 2);
        assert_eq!(
            CursorCodec::decode_scoped_for_query(&token, &query, &registry)?.order_values,
            [IndexValue::Decimal(Decimal::new(1525, 2))]
        );
        query.pagination = Pagination::Cursor {
            first: 1,
            after: Some(token),
        };
        let second = port.execute_query(query).await?;
        assert!(!second.has_more);
        assert_ids_ordered(second.clone(), &[PRODUCT_A_ID], 2);
        let projection = &second.items[0].nested_relations[0];
        let amounts = projection
            .items
            .iter()
            .flat_map(|row| &row.fields)
            .filter(|field| field.path == linked_amount)
            .filter_map(|field| match field.value {
                IndexValue::Decimal(value) => Some(value),
                _ => None,
            })
            .collect::<BTreeSet<_>>();
        assert_eq!(
            amounts,
            BTreeSet::from([Decimal::new(2250, 2), Decimal::ONE])
        );
        Ok(())
    }
}

async fn run_scenarios(database: &TestDatabase) -> TestResult<()> {
    let runtime = build_runtime(database).await?;
    run_scheduler_until_idle(&runtime.scheduler, 40).await?;

    for product_id in [PRODUCT_A_ID, PRODUCT_B_ID] {
        materialize_current(&runtime, PRODUCT_SOURCE, product_key(product_id)?).await?;
    }
    let variant_a_materialized =
        materialize_current(&runtime, PRODUCT_VARIANT_SOURCE, variant_key(VARIANT_A_ID)?).await?;
    materialize_current(&runtime, PRODUCT_VARIANT_SOURCE, variant_key(VARIANT_B_ID)?).await?;
    let channel_a_materialized =
        materialize_current(&runtime, SALES_CHANNEL_SOURCE, channel_key(CHANNEL_A_ID)?).await?;
    materialize_current(&runtime, SALES_CHANNEL_SOURCE, channel_key(CHANNEL_B_ID)?).await?;

    assert_ids_unordered(
        runtime
            .query
            .execute_query(variant_stale_match_query()?)
            .await?,
        &[PRODUCT_A_ID, PRODUCT_B_ID],
        2,
    );
    assert_ids_ordered(
        runtime.query.execute_query(variant_order_query()?).await?,
        &[PRODUCT_A_ID, PRODUCT_B_ID],
        2,
    );
    assert_ids_unordered(
        runtime
            .query
            .execute_query(channel_stale_match_query()?)
            .await?,
        &[PRODUCT_A_ID, PRODUCT_B_ID],
        2,
    );
    assert_ids_ordered(
        runtime.query.execute_query(channel_order_query()?).await?,
        &[PRODUCT_A_ID, PRODUCT_B_ID],
        2,
    );

    // A target-only ProductVariant update changes target source_version but not Product link membership
    // or Product projection. Keep the old Variant mutation physically materialized.
    update_variant_a_sku(&database.writer).await?;
    let variant_a_current = live_variant_revision(&database.writer, VARIANT_A_ID).await?;
    assert!(variant_a_current > variant_a_materialized);
    assert_eq!(
        materialized_target_version(
            &database.mutation,
            "rustok-product",
            "product_variant",
            2,
            VARIANT_A_ID,
        )
        .await?,
        variant_a_materialized
    );

    // The stale old SKU must not leak through linked filtering. Product B remains fully authoritative,
    // so page and exact count contain only B rather than hiding the whole query result.
    assert_ids_unordered(
        runtime
            .query
            .execute_query(variant_stale_match_query()?)
            .await?,
        &[PRODUCT_B_ID],
        1,
    );
    assert_ids_ordered(
        runtime.query.execute_query(variant_order_query()?).await?,
        &[PRODUCT_B_ID],
        1,
    );

    // Recompose the immutable query runtime on a fresh PostgreSQL session while the target is stale.
    // The same availability boundary must survive runtime restart without owner-specific recovery state.
    let restarted_query = database.fresh_query_runtime().await?;
    let combined = combined_link_query()?;
    assert_link_filter_cursor(&restarted_query, combined.clone(), &[PRODUCT_B_ID]).await?;
    assert_combined_link_offsets(&restarted_query, combined.clone(), &[PRODUCT_B_ID]).await?;
    assert_ids_unordered(
        restarted_query
            .execute_query(variant_stale_match_query()?)
            .await?,
        &[PRODUCT_B_ID],
        1,
    );
    assert_ids_ordered(
        restarted_query
            .execute_query(variant_order_query()?)
            .await?,
        &[PRODUCT_B_ID],
        1,
    );

    assert_ids_unordered(
        restarted_query.execute_query(base_product_query()?).await?,
        &[PRODUCT_A_ID, PRODUCT_B_ID],
        2,
    );
    assert_link_filter_cursor(
        &restarted_query,
        variant_stale_match_query()?,
        &[PRODUCT_B_ID],
    )
    .await?;

    let applied_variant =
        materialize_current(&runtime, PRODUCT_VARIANT_SOURCE, variant_key(VARIANT_A_ID)?).await?;
    assert_eq!(applied_variant, variant_a_current);
    assert_ids_unordered(
        runtime
            .query
            .execute_query(variant_current_match_query()?)
            .await?,
        &[PRODUCT_A_ID, PRODUCT_B_ID],
        2,
    );
    assert_ids_ordered(
        runtime.query.execute_query(variant_order_query()?).await?,
        &[PRODUCT_A_ID, PRODUCT_B_ID],
        2,
    );
    assert_ids_unordered(
        restarted_query
            .execute_query(variant_current_match_query()?)
            .await?,
        &[PRODUCT_A_ID, PRODUCT_B_ID],
        2,
    );

    assert_link_filter_cursor(
        &restarted_query,
        variant_current_match_query()?,
        &[PRODUCT_A_ID, PRODUCT_B_ID],
    )
    .await?;

    // Channel name changes bump SalesChannel index_revision but deliberately do not bump Channel
    // identity generation, so Product owner/relation freshness stays current. Availability alone must
    // fence the stale target payload.
    let generation_before_name_update = channel_generation(&database.writer).await?;
    update_channel_a_name(&database.writer).await?;
    let generation_after_name_update = channel_generation(&database.writer).await?;
    assert_eq!(generation_after_name_update, generation_before_name_update);
    let channel_a_current = live_channel_revision(&database.writer, CHANNEL_A_ID).await?;
    assert!(channel_a_current > channel_a_materialized);
    assert_eq!(
        materialized_target_version(
            &database.mutation,
            "rustok-channel",
            "sales_channel",
            1,
            CHANNEL_A_ID,
        )
        .await?,
        channel_a_materialized
    );

    assert_ids_unordered(
        runtime
            .query
            .execute_query(channel_stale_match_query()?)
            .await?,
        &[PRODUCT_B_ID],
        1,
    );
    assert_ids_ordered(
        runtime.query.execute_query(channel_order_query()?).await?,
        &[PRODUCT_B_ID],
        1,
    );

    assert_ids_unordered(
        runtime.query.execute_query(base_product_query()?).await?,
        &[PRODUCT_A_ID, PRODUCT_B_ID],
        2,
    );
    assert_link_filter_cursor(
        &runtime.query,
        channel_stale_match_query()?,
        &[PRODUCT_B_ID],
    )
    .await?;

    assert_link_filter_cursor(&restarted_query, combined.clone(), &[PRODUCT_B_ID]).await?;
    assert_combined_link_offsets(&restarted_query, combined.clone(), &[PRODUCT_B_ID]).await?;
    let applied_channel =
        materialize_current(&runtime, SALES_CHANNEL_SOURCE, channel_key(CHANNEL_A_ID)?).await?;
    assert_eq!(applied_channel, channel_a_current);
    assert_ids_unordered(
        runtime
            .query
            .execute_query(channel_current_match_query()?)
            .await?,
        &[PRODUCT_A_ID, PRODUCT_B_ID],
        2,
    );
    assert_ids_ordered(
        runtime.query.execute_query(channel_order_query()?).await?,
        &[PRODUCT_A_ID, PRODUCT_B_ID],
        2,
    );
    assert_link_filter_cursor(
        &runtime.query,
        channel_current_match_query()?,
        &[PRODUCT_A_ID, PRODUCT_B_ID],
    )
    .await?;
    assert_link_filter_cursor(
        &restarted_query,
        combined.clone(),
        &[PRODUCT_A_ID, PRODUCT_B_ID],
    )
    .await?;
    assert_combined_link_offsets(
        &restarted_query,
        combined.clone(),
        &[PRODUCT_B_ID, PRODUCT_A_ID],
    )
    .await?;
    let page = restarted_query.execute_query(combined.clone()).await?;
    assert_eq!(page, runtime.query.execute_query(combined).await?);
    let product = page
        .items
        .iter()
        .find(|item| item.entity_id == PRODUCT_A_ID)
        .ok_or("refreshed Product A missing from the combined graph")?;
    let linked_fields = product
        .nested_relations
        .iter()
        .flat_map(|relation| &relation.items)
        .flat_map(|item| &item.fields);
    for (path, expected) in [
        (variants_sku_path()?, VARIANT_A_CURRENT_SKU),
        (sales_channels_name_path()?, CHANNEL_A_CURRENT_NAME),
    ] {
        assert!(
            linked_fields.clone().any(|field| {
                field.path == path && field.value == IndexValue::String(expected.to_owned())
            }),
            "missing refreshed linked value: {path:?}"
        );
    }
    assert_product_channel_change(database, &runtime, &restarted_query, variant_a_current).await
}

async fn assert_product_channel_change(
    database: &TestDatabase,
    runtime: &Runtime,
    query_runtime: &SharedIndexQueryRuntime,
    variant_revision: u64,
) -> TestResult<()> {
    // Channel membership belongs to Product, not ProductVariant. The same SKU
    // should move between channel-scoped results without replaying the Variant.
    let query_for_channel = |name: &str| -> TestResult<IndexQuery> {
        let mut query = base_product_query()?;
        query.filter = Some(FilterExpr::And(vec![
            FilterExpr::Eq(
                variants_sku_path()?,
                IndexValue::String(VARIANT_A_CURRENT_SKU.to_owned()),
            ),
            FilterExpr::Eq(
                sales_channels_name_path()?,
                IndexValue::String(name.to_owned()),
            ),
        ]));
        Ok(query)
    };
    let old_channel = query_for_channel(CHANNEL_A_CURRENT_NAME)?;
    let new_channel = query_for_channel(CHANNEL_B_NAME)?;
    assert_ids_ordered(
        query_runtime.execute_query(old_channel.clone()).await?,
        &[PRODUCT_A_ID],
        1,
    );
    assert_ids_ordered(
        query_runtime.execute_query(new_channel.clone()).await?,
        &[],
        0,
    );

    let change = database.writer.execute_raw(Statement::from_sql_and_values(
        DbBackend::Postgres,
        r#"UPDATE products
           SET metadata = jsonb_set(metadata, '{channel_visibility,allowed_channel_slugs}', '["beta"]'::jsonb)
           WHERE tenant_id = $1 AND id = $2"#,
        vec![TENANT_ID.into(), PRODUCT_A_ID.into()],
    )).await?;
    assert_eq!(change.rows_affected(), 1);
    assert_ids_ordered(
        query_runtime.execute_query(old_channel.clone()).await?,
        &[],
        0,
    );
    assert_ids_ordered(
        query_runtime.execute_query(new_channel.clone()).await?,
        &[],
        0,
    );

    assert!(run_scheduler_until_idle(&runtime.scheduler, 12).await? > 0);
    assert_ids_ordered(
        query_runtime.execute_query(old_channel.clone()).await?,
        &[],
        0,
    );
    assert_ids_ordered(
        query_runtime.execute_query(new_channel.clone()).await?,
        &[],
        0,
    );

    materialize_current(runtime, PRODUCT_SOURCE, product_key(PRODUCT_A_ID)?).await?;
    assert_ids_ordered(query_runtime.execute_query(old_channel).await?, &[], 0);
    assert_ids_ordered(
        query_runtime.execute_query(new_channel).await?,
        &[PRODUCT_A_ID],
        1,
    );
    assert_eq!(
        live_variant_revision(&database.writer, VARIANT_A_ID).await?,
        variant_revision
    );
    Ok(())
}

async fn build_runtime(database: &TestDatabase) -> TestResult<Runtime> {
    let registry = ModuleRegistry::new()
        .register(IndexModule)
        .register(rustok_channel::ChannelModule)
        .register(rustok_product::ProductModule);
    let mut extensions = rustok_distribution::build_runtime_extensions(&registry)?;
    let schemas = extensions
        .get::<SharedIndexSchemaRegistry>()
        .cloned()
        .ok_or_else(|| std::io::Error::other("Index schema registry is missing"))?;
    let schema_store = PostgresSchemaRegistrationStore::new(database.query.clone());
    for registered in schemas.registry().iter() {
        schema_store.register(TENANT_ID, &registered.schema).await?;
    }
    materialize_postgres_index_sources(&mut extensions, database.source.clone())?;
    let sources = materialize_index_source_registry(&extensions)?
        .ok_or_else(|| std::io::Error::other("Index source registry is missing"))?;
    let query = materialize_postgres_index_query_runtime(&mut extensions, database.query.clone())?
        .ok_or_else(|| std::io::Error::other("Index query runtime is missing"))?;
    let registrations = extensions
        .get::<ModuleWorkRegistrations>()
        .cloned()
        .ok_or_else(|| std::io::Error::other("Product convergence work is missing"))?;
    let scheduler = ModuleWorkScheduler::new();
    registrations
        .register_all(&HostRuntimeContext::new(database.work.clone()), &scheduler)
        .await?;
    Ok(Runtime {
        sources,
        schemas,
        query,
        mutations: PostgresMutationStore::new(database.mutation.clone()),
        scheduler,
    })
}

async fn run_scheduler_until_idle(
    scheduler: &ModuleWorkScheduler,
    maximum_iterations: usize,
) -> TestResult<usize> {
    let mut executed = 0;
    for _ in 0..maximum_iterations {
        let current = scheduler.run_once().await?;
        if current == 0 {
            return Ok(executed);
        }
        executed += current;
    }
    Err(std::io::Error::other(format!(
        "ModuleWork scheduler did not become idle after {maximum_iterations} bounded iterations"
    ))
    .into())
}

async fn materialize_current(
    runtime: &Runtime,
    source_name: &str,
    key: EntityKey,
) -> TestResult<u64> {
    let request = IndexSourceLoadRequest::new(vec![key])?;
    let mut mutations = runtime.sources.load(request).await?.into_mutations();
    if mutations.len() != 1 {
        return Err(std::io::Error::other(format!(
            "expected one mutation from {source_name}, got {}",
            mutations.len()
        ))
        .into());
    }
    let mutation: IndexMutation = mutations.remove(0);
    let source_version = mutation.source_version();
    let delivery = MutationDelivery::from_event(source_name, mutation)?;
    let outcome = runtime
        .mutations
        .apply(runtime.schemas.registry(), &delivery)
        .await?;
    match outcome {
        MutationApplyOutcome::Applied {
            source_version: applied,
        } if applied == source_version => Ok(source_version),
        other => Err(std::io::Error::other(format!(
            "expected {source_name} mutation {source_version} to apply, got {other:?}"
        ))
        .into()),
    }
}

fn product_key(product_id: Uuid) -> TestResult<EntityKey> {
    Ok(EntityKey {
        tenant_id: TENANT_ID,
        schema: product_schema_ref()?,
        entity_id: product_id,
        locale: Some(LocaleKey::new("en")?),
    })
}

fn variant_key(variant_id: Uuid) -> TestResult<EntityKey> {
    Ok(EntityKey {
        tenant_id: TENANT_ID,
        schema: variant_schema_ref()?,
        entity_id: variant_id,
        locale: None,
    })
}

fn channel_key(channel_id: Uuid) -> TestResult<EntityKey> {
    Ok(EntityKey {
        tenant_id: TENANT_ID,
        schema: channel_schema_ref()?,
        entity_id: channel_id,
        locale: None,
    })
}

fn product_schema_ref() -> TestResult<SchemaRef> {
    Ok(SchemaRef {
        module: ModuleName::new("rustok-product")?,
        entity: EntityName::new("product")?,
        version: SchemaVersion::new(4),
    })
}

fn variant_schema_ref() -> TestResult<SchemaRef> {
    Ok(SchemaRef {
        module: ModuleName::new("rustok-product")?,
        entity: EntityName::new("product_variant")?,
        version: SchemaVersion::new(2),
    })
}

fn channel_schema_ref() -> TestResult<SchemaRef> {
    Ok(SchemaRef {
        module: ModuleName::new("rustok-channel")?,
        entity: EntityName::new("sales_channel")?,
        version: SchemaVersion::INITIAL,
    })
}

fn variants_sku_path() -> TestResult<FieldPath> {
    Ok(FieldPath::linked(
        [LinkName::new("variants")?],
        FieldName::new("sku")?,
    ))
}

fn sales_channels_name_path() -> TestResult<FieldPath> {
    Ok(FieldPath::linked(
        [LinkName::new("sales_channels")?],
        FieldName::new("name")?,
    ))
}

fn base_product_query() -> TestResult<IndexQuery> {
    Ok(IndexQuery {
        scope: IndexQueryScope {
            tenant_id: TENANT_ID,
            locale: Some(LocaleKey::new("en")?),
        },
        schema: product_schema_ref()?,
        fields: vec![
            FieldPath::new(FieldName::new("id")?),
            FieldPath::new(FieldName::new("title")?),
        ],
        filter: None,
        order_by: Vec::new(),
        pagination: Pagination::Offset {
            limit: 10,
            offset: 0,
        },
        include_exact_count: true,
    })
}

fn variant_stale_match_query() -> TestResult<IndexQuery> {
    let mut query = base_product_query()?;
    query.filter = Some(FilterExpr::In(
        variants_sku_path()?,
        vec![
            IndexValue::String(VARIANT_A_OLD_SKU.to_owned()),
            IndexValue::String(VARIANT_B_SKU.to_owned()),
        ],
    ));
    Ok(query)
}

fn variant_current_match_query() -> TestResult<IndexQuery> {
    let mut query = base_product_query()?;
    query.filter = Some(FilterExpr::In(
        variants_sku_path()?,
        vec![
            IndexValue::String(VARIANT_A_CURRENT_SKU.to_owned()),
            IndexValue::String(VARIANT_B_SKU.to_owned()),
        ],
    ));
    Ok(query)
}

fn variant_order_query() -> TestResult<IndexQuery> {
    let mut query = base_product_query()?;
    query.order_by = vec![OrderExpr {
        field: variants_sku_path()?,
        direction: OrderDirection::MinAsc,
    }];
    Ok(query)
}

fn channel_stale_match_query() -> TestResult<IndexQuery> {
    let mut query = base_product_query()?;
    query.filter = Some(FilterExpr::In(
        sales_channels_name_path()?,
        vec![
            IndexValue::String(CHANNEL_A_OLD_NAME.to_owned()),
            IndexValue::String(CHANNEL_B_NAME.to_owned()),
        ],
    ));
    Ok(query)
}

fn channel_current_match_query() -> TestResult<IndexQuery> {
    let mut query = base_product_query()?;
    query.filter = Some(FilterExpr::In(
        sales_channels_name_path()?,
        vec![
            IndexValue::String(CHANNEL_A_CURRENT_NAME.to_owned()),
            IndexValue::String(CHANNEL_B_NAME.to_owned()),
        ],
    ));
    Ok(query)
}

fn channel_order_query() -> TestResult<IndexQuery> {
    let mut query = base_product_query()?;
    query.order_by = vec![OrderExpr {
        field: sales_channels_name_path()?,
        direction: OrderDirection::MinAsc,
    }];
    Ok(query)
}

fn combined_link_query() -> TestResult<IndexQuery> {
    let mut query = base_product_query()?;
    let variant = variants_sku_path()?;
    let channel = sales_channels_name_path()?;
    query.fields.extend([variant.clone(), channel.clone()]);
    // Include both old and new values so the test isolates the availability
    // check rather than letting the filter itself eliminate stale records.
    let values = |values: [&str; 3]| {
        values
            .into_iter()
            .map(|value| IndexValue::String(value.to_owned()))
            .collect()
    };
    query.filter = Some(FilterExpr::And(vec![
        FilterExpr::In(
            variant,
            values([VARIANT_A_OLD_SKU, VARIANT_A_CURRENT_SKU, VARIANT_B_SKU]),
        ),
        FilterExpr::In(
            channel,
            values([CHANNEL_A_OLD_NAME, CHANNEL_A_CURRENT_NAME, CHANNEL_B_NAME]),
        ),
    ]));
    Ok(query)
}

async fn assert_link_filter_cursor(
    runtime: &SharedIndexQueryRuntime,
    mut query: IndexQuery,
    expected: &[Uuid],
) -> TestResult<()> {
    // Use supported root ordering; the many-link aggregate ordering checks use offsets.
    query.order_by = vec![OrderExpr {
        field: FieldPath::new(FieldName::new("title")?),
        direction: OrderDirection::Asc,
    }];
    let mut after = None;
    for (position, &id) in expected.iter().enumerate() {
        query.pagination = Pagination::Cursor { first: 1, after };
        let page = runtime.execute_query(query.clone()).await?;
        let has_more = position + 1 < expected.len();
        assert_eq!(page.has_more, has_more);
        assert_eq!(page.next_cursor.is_some(), has_more);
        after = page.next_cursor.clone();
        assert_ids_ordered(page, &[id], expected.len() as u64);
    }
    Ok(())
}

async fn assert_combined_link_offsets(
    runtime: &SharedIndexQueryRuntime,
    mut query: IndexQuery,
    expected: &[Uuid],
) -> TestResult<()> {
    // Descending Channel names put B before A, reversing both the root title
    // and the entity ID order. Keep both linked filters and projected fields.
    query.order_by = vec![OrderExpr {
        field: sales_channels_name_path()?,
        direction: OrderDirection::MaxDesc,
    }];
    for offset in 0..=expected.len() {
        query.pagination = Pagination::Offset {
            limit: 1,
            offset: offset as u64,
        };
        let page = runtime.execute_query(query.clone()).await?;
        assert_eq!(page.has_more, offset + 1 < expected.len());
        assert!(page.next_cursor.is_none());
        // Even the empty page after the last row still reports the full count.
        let expected_page = expected.get(offset..=offset).unwrap_or(&[]);
        assert_ids_ordered(page, expected_page, expected.len() as u64);
    }
    Ok(())
}

fn assert_ids_unordered(page: IndexQueryPage, expected: &[Uuid], exact_count: u64) {
    let actual = page
        .items
        .iter()
        .map(|item| item.entity_id)
        .collect::<BTreeSet<_>>();
    let expected = expected.iter().copied().collect::<BTreeSet<_>>();
    assert_eq!(actual, expected);
    assert_eq!(page.exact_count, Some(exact_count));
}

fn assert_ids_ordered(page: IndexQueryPage, expected: &[Uuid], exact_count: u64) {
    let actual = page
        .items
        .iter()
        .map(|item| item.entity_id)
        .collect::<Vec<_>>();
    assert_eq!(actual, expected);
    assert_eq!(page.exact_count, Some(exact_count));
}

async fn update_variant_a_sku(db: &DatabaseConnection) -> TestResult<()> {
    let result = db
        .execute_raw(Statement::from_sql_and_values(
            DbBackend::Postgres,
            "UPDATE product_variants SET sku = $3 WHERE tenant_id = $1 AND id = $2",
            vec![
                TENANT_ID.into(),
                VARIANT_A_ID.into(),
                VARIANT_A_CURRENT_SKU.to_owned().into(),
            ],
        ))
        .await?;
    assert_eq!(result.rows_affected(), 1);
    Ok(())
}

async fn update_channel_a_name(db: &DatabaseConnection) -> TestResult<()> {
    let result = db
        .execute_raw(Statement::from_sql_and_values(
            DbBackend::Postgres,
            "WITH renamed AS (
                UPDATE channel_translations SET name = $3
                WHERE tenant_id = $1 AND channel_id = $2 AND locale = 'en'
                RETURNING tenant_id, channel_id
            )
            UPDATE channels AS channel SET updated_at = CURRENT_TIMESTAMP
            FROM renamed WHERE channel.tenant_id = renamed.tenant_id AND channel.id = renamed.channel_id",
            vec![
                TENANT_ID.into(),
                CHANNEL_A_ID.into(),
                CHANNEL_A_CURRENT_NAME.to_owned().into(),
            ],
        ))
        .await?;
    assert_eq!(result.rows_affected(), 1);
    Ok(())
}

async fn live_variant_revision(db: &DatabaseConnection, variant_id: Uuid) -> TestResult<u64> {
    live_revision(
        db,
        "SELECT index_revision FROM product_variants WHERE tenant_id = $1 AND id = $2",
        variant_id,
        "ProductVariant",
    )
    .await
}

async fn live_channel_revision(db: &DatabaseConnection, channel_id: Uuid) -> TestResult<u64> {
    live_revision(
        db,
        "SELECT index_revision FROM channels WHERE tenant_id = $1 AND id = $2",
        channel_id,
        "SalesChannel",
    )
    .await
}

async fn live_revision(
    db: &DatabaseConnection,
    sql: &str,
    entity_id: Uuid,
    label: &str,
) -> TestResult<u64> {
    let row = db
        .query_one_raw(Statement::from_sql_and_values(
            DbBackend::Postgres,
            sql,
            vec![TENANT_ID.into(), entity_id.into()],
        ))
        .await?
        .ok_or_else(|| std::io::Error::other(format!("{label} owner row is missing")))?;
    let revision: i64 = row.try_get("", "index_revision")?;
    Ok(u64::try_from(revision)?)
}

async fn channel_generation(db: &DatabaseConnection) -> TestResult<u64> {
    let row = db
        .query_one_raw(Statement::from_sql_and_values(
            DbBackend::Postgres,
            "SELECT generation FROM channel_index_identity_generations WHERE tenant_id = $1",
            vec![TENANT_ID.into()],
        ))
        .await?
        .ok_or_else(|| std::io::Error::other("Channel identity generation is missing"))?;
    let generation: i64 = row.try_get("", "generation")?;
    Ok(u64::try_from(generation)?)
}

async fn materialized_target_version(
    db: &DatabaseConnection,
    module_name: &str,
    entity_name: &str,
    schema_version: i64,
    entity_id: Uuid,
) -> TestResult<u64> {
    let row = db
        .query_one_raw(Statement::from_sql_and_values(
            DbBackend::Postgres,
            r#"
SELECT CAST(source_version AS TEXT) AS source_version_text
FROM index_entities
WHERE tenant_id = $1
  AND module_name = $2
  AND entity_name = $3
  AND schema_version = $4
  AND entity_id = $5
  AND is_deleted = FALSE
"#,
            vec![
                TENANT_ID.into(),
                module_name.to_owned().into(),
                entity_name.to_owned().into(),
                schema_version.into(),
                entity_id.into(),
            ],
        ))
        .await?
        .ok_or_else(|| {
            std::io::Error::other(format!(
                "materialized {module_name}/{entity_name} row is missing"
            ))
        })?;
    let value: String = row.try_get("", "source_version_text")?;
    Ok(value.parse()?)
}

async fn create_migration_prerequisites(db: &DatabaseConnection) -> TestResult<()> {
    db.execute_unprepared(
        r#"
CREATE TABLE tenants (
    id UUID PRIMARY KEY,
    is_active BOOLEAN NOT NULL DEFAULT true,
    default_locale VARCHAR(32) NOT NULL DEFAULT 'en'
);
CREATE TABLE oauth_apps (
    id UUID PRIMARY KEY,
    tenant_id UUID NOT NULL,
    UNIQUE (tenant_id, id)
);
"#,
    )
    .await?;
    let manager = SchemaManager::new(db);
    for migration in rustok_taxonomy::migrations::migrations() {
        migration.up(&manager).await?;
    }
    flex::cache_generation::create_field_definition_cache_generation_table(&manager).await?;
    Ok(())
}

async fn seed_owner_rows(db: &DatabaseConnection) -> TestResult<()> {
    db.execute_unprepared(&format!(
        r#"
INSERT INTO tenants (id) VALUES ('{TENANT_ID}');

INSERT INTO channels (id, tenant_id, slug) VALUES
    ('{CHANNEL_A_ID}', '{TENANT_ID}', 'alpha'),
    ('{CHANNEL_B_ID}', '{TENANT_ID}', 'beta');
INSERT INTO channel_translations (tenant_id, channel_id, locale, name) VALUES
    ('{TENANT_ID}', '{CHANNEL_A_ID}', 'en', '{CHANNEL_A_OLD_NAME}'),
    ('{TENANT_ID}', '{CHANNEL_B_ID}', 'en', '{CHANNEL_B_NAME}');

INSERT INTO products (id, tenant_id, metadata) VALUES
    ('{PRODUCT_A_ID}', '{TENANT_ID}', '{{"channel_visibility":{{"allowed_channel_slugs":["alpha"]}}}}'::jsonb),
    ('{PRODUCT_B_ID}', '{TENANT_ID}', '{{"channel_visibility":{{"allowed_channel_slugs":["beta"]}}}}'::jsonb);

INSERT INTO product_translations (id, product_id, tenant_id, locale, title, handle) VALUES
    ('{PRODUCT_A_TRANSLATION_ID}', '{PRODUCT_A_ID}', '{TENANT_ID}', 'en', 'Product A', 'product-a'),
    ('{PRODUCT_B_TRANSLATION_ID}', '{PRODUCT_B_ID}', '{TENANT_ID}', 'en', 'Product B', 'product-b');

INSERT INTO product_variants (id, product_id, tenant_id, sku) VALUES
    ('{VARIANT_A_ID}', '{PRODUCT_A_ID}', '{TENANT_ID}', '{VARIANT_A_OLD_SKU}'),
    ('{VARIANT_B_ID}', '{PRODUCT_B_ID}', '{TENANT_ID}', '{VARIANT_B_SKU}');
"#
    ))
    .await?;
    Ok(())
}

fn database_url() -> Option<String> {
    env::var(DATABASE_ENV)
        .or_else(|_| env::var("DATABASE_URL"))
        .ok()
        .filter(|url| url.starts_with("postgres://") || url.starts_with("postgresql://"))
}

async fn connect(database_url: &str) -> TestResult<DatabaseConnection> {
    let mut options = ConnectOptions::new(database_url.to_owned());
    options
        .max_connections(1)
        .min_connections(1)
        .sqlx_logging(false);
    Ok(Database::connect(options).await?)
}

async fn scoped_connection(
    database_url: &str,
    schema_name: &str,
    application_name: &str,
) -> TestResult<DatabaseConnection> {
    let db = connect(database_url).await?;
    db.execute_unprepared(&format!(r#"SET search_path TO "{schema_name}""#))
        .await?;
    db.execute_unprepared(&format!("SET application_name TO '{application_name}'"))
        .await?;
    Ok(db)
}
