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
use rustok_test_utils::postgres_fixture::PostgresDatabase;
use sea_orm::{
    ConnectOptions, ConnectionTrait, Database, DatabaseConnection, DbBackend, Statement,
};
use sea_orm_migration::SchemaManager;
use uuid::Uuid;

#[cfg(all(
    feature = "mod-commerce",
    feature = "mod-product_bundles",
    feature = "mod-product_relations"
))]
#[path = "product_linked_target_availability_equivalence_postgres/product_dependent_lifecycle.rs"]
mod product_dependent_lifecycle;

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
    // Present only for the independent-store comparison. Schema-only
    // fixtures retain their previous external database contract.
    owned_fixture: Option<PostgresDatabase>,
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
        Self::setup_in_database(database_url, include_product, None)
            .await
            .map(Some)
    }

    #[cfg(all(
        feature = "mod-pricing",
        feature = "mod-region",
        feature = "mod-inventory"
    ))]
    async fn setup_owned(fixture: &PostgresDatabase) -> TestResult<Self> {
        Self::setup_in_database(fixture.url().to_owned(), false, Some(fixture.clone())).await
    }

    async fn setup_in_database(
        database_url: String,
        include_product: bool,
        owned_fixture: Option<PostgresDatabase>,
    ) -> TestResult<Self> {
        let control = match &owned_fixture {
            Some(fixture) => fixture.connect_single_session().await?,
            None => connect(&database_url).await?,
        };
        let suffix = Uuid::new_v4().simple().to_string();
        let schema_name = format!("rustok_index_link_availability_{suffix}");
        control
            .execute_unprepared(&format!(r#"CREATE SCHEMA "{schema_name}""#))
            .await?;
        let migration = scoped_fixture_connection(
            owned_fixture.as_ref(),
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

        Ok(Self {
            control,
            migration,
            work: scoped_fixture_connection(
                owned_fixture.as_ref(),
                &database_url,
                &schema_name,
                &format!("idx_link_availability_work_{suffix}"),
            )
            .await?,
            source: scoped_fixture_connection(
                owned_fixture.as_ref(),
                &database_url,
                &schema_name,
                &format!("idx_link_availability_source_{suffix}"),
            )
            .await?,
            mutation: scoped_fixture_connection(
                owned_fixture.as_ref(),
                &database_url,
                &schema_name,
                &format!("idx_link_availability_mutation_{suffix}"),
            )
            .await?,
            query: scoped_fixture_connection(
                owned_fixture.as_ref(),
                &database_url,
                &schema_name,
                &format!("idx_link_availability_query_{suffix}"),
            )
            .await?,
            writer: scoped_fixture_connection(
                owned_fixture.as_ref(),
                &database_url,
                &schema_name,
                &format!("idx_link_availability_writer_{suffix}"),
            )
            .await?,
            database_url,
            schema_name,
            owned_fixture,
        })
    }

    async fn fresh_query_runtime(&self) -> TestResult<SharedIndexQueryRuntime> {
        let suffix = Uuid::new_v4().simple().to_string();
        let query = scoped_fixture_connection(
            self.owned_fixture.as_ref(),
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

#[tokio::test]
#[ignore = "requires an isolated RUSTOK_INDEX_TEST_DATABASE_URL PostgreSQL database"]
async fn postgres_product_search_axis_assignments_match_index_in_one_snapshot() -> TestResult<()> {
    let database = TestDatabase::setup()
        .await?
        .ok_or("explicit test database required")?;
    let result = verify_postgres_axis_assignment_parity(&database).await;
    let cleanup = database.cleanup().await;
    result?;
    cleanup
}

async fn verify_postgres_axis_assignment_parity(database: &TestDatabase) -> TestResult<()> {
    use rustok_product::{CatalogService, index_projection::PRODUCT_VARIANT_AXIS_ASSIGNMENTS_FROM};
    use sea_orm::{AccessMode, DatabaseTransaction, IsolationLevel, TransactionTrait};

    type Assignment = (Uuid, Uuid, Uuid);

    async fn assert_parity_in(
        txn: &DatabaseTransaction,
        catalog: &CatalogService,
        expected: &[Assignment],
        translated: (Uuid, Uuid),
        fallback: (Uuid, Uuid),
    ) -> TestResult<()> {
        let index = txn
            .query_all_raw(Statement::from_sql_and_values(
                DbBackend::Postgres,
                format!(
                    "SELECT pv.id AS variant_id, pvav.attribute_id, pvao.option_id
                     {PRODUCT_VARIANT_AXIS_ASSIGNMENTS_FROM}
                     WHERE pv.tenant_id = $1 AND pv.product_id = $2
                     ORDER BY pv.id, pvav.attribute_id, pvao.option_id"
                ),
                [TENANT_ID.into(), PRODUCT_A_ID.into()],
            ))
            .await?
            .into_iter()
            .map(|row| -> Result<Assignment, sea_orm::DbErr> {
                Ok((
                    row.try_get("", "variant_id")?,
                    row.try_get("", "attribute_id")?,
                    row.try_get("", "option_id")?,
                ))
            })
            .collect::<Result<Vec<_>, _>>()?;
        assert_eq!(index, expected);
        let facts = catalog
            .project_search_variant_axes_in(txn, TENANT_ID, PRODUCT_A_ID, "fr", "en", Some("alpha"))
            .await?
            .ok_or("missing published Product axis facts")?;
        let mut assignments = Vec::new();
        let mut labels = std::collections::BTreeMap::new();
        for variant in facts.variants {
            for axis in variant.axis_values {
                assignments.push((variant.variant_id, axis.attribute_id, axis.option_id));
                labels.insert((axis.attribute_id, axis.option_id), axis.label);
            }
        }
        assignments.sort_unstable();
        assert_eq!(assignments, index);
        assert_eq!(
            labels.get(&translated).and_then(|label| label.as_deref()),
            Some("Rouge"),
        );
        assert_eq!(
            labels.get(&fallback).and_then(|label| label.as_deref()),
            Some("Blue"),
        );
        Ok(())
    }

    let [color, size, red, blue, _, small, large, _, _] =
        seed_sparse_axis_fixture(database).await?;
    database
        .writer
        .execute_raw(Statement::from_sql_and_values(
            DbBackend::Postgres,
            "UPDATE products SET status = 'active', published_at = now()
             WHERE tenant_id = $1 AND id = $2",
            [TENANT_ID.into(), PRODUCT_A_ID.into()],
        ))
        .await?;
    database
        .writer
        .execute_raw(Statement::from_sql_and_values(
            DbBackend::Postgres,
            "INSERT INTO product_attribute_option_translations (id, option_id, locale, label)
             VALUES (gen_random_uuid(), $1, 'fr', 'Rouge'), (gen_random_uuid(), $1, 'en', 'Red'),
                    (gen_random_uuid(), $2, 'en', 'Blue')",
            [red.into(), blue.into()],
        ))
        .await?;
    let catalog = CatalogService::new(
        database.query.clone(),
        rustok_core::events::TransactionalEventBus::read_only(),
    )
    .with_taxonomy_port(rustok_distribution::in_process_product_taxonomy_port(
        database.query.clone(),
    ));
    let before = [
        (VARIANT_A_ID, size, small),
        (VARIANT_A_ID, color, red),
        (EXTRA_VARIANT_ID, size, large),
        (EXTRA_VARIANT_ID, color, blue),
    ];
    let held = database
        .query
        .begin_with_config(
            Some(IsolationLevel::RepeatableRead),
            Some(AccessMode::ReadOnly),
        )
        .await?;
    assert_parity_in(&held, &catalog, &before, (color, red), (color, blue)).await?;
    reassign_fixture_axis_option(&database.writer, Uuid::from_u128(508), large, small).await?;
    assert_parity_in(&held, &catalog, &before, (color, red), (color, blue)).await?;
    held.rollback().await?;

    let fresh = database
        .query
        .begin_with_config(
            Some(IsolationLevel::RepeatableRead),
            Some(AccessMode::ReadOnly),
        )
        .await?;
    let mut after = before;
    after[2] = (EXTRA_VARIANT_ID, size, small);
    assert_parity_in(&fresh, &catalog, &after, (color, red), (color, blue)).await?;
    fresh.rollback().await?;
    Ok(())
}

async fn run_axis_terms_scenario(database: &TestDatabase) -> TestResult<()> {
    use rustok_distribution::product_index::attribute_terms::variant_axis_scope;
    use rustok_product_ports::{ProductVariantAxisSelection, VariantAxisValueInput};

    let [
        color,
        size,
        red,
        blue,
        green,
        small,
        large,
        color_binding,
        _,
    ] = seed_sparse_axis_fixture(database).await?;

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
    let admissions = extensions
        .get::<PostgresIndexQueryAdmissionCatalog>()
        .cloned()
        .ok_or("missing Product Index admissions")?;
    let port = PostgresIndexQueryPort::with_admissions(
        database.query.clone(),
        runtime.schemas.shared(),
        admissions,
    );
    let catalog = Arc::new(
        rustok_product::CatalogService::new(
            database.query.clone(),
            rustok_core::events::TransactionalEventBus::read_only(),
        )
        .with_taxonomy_port(rustok_distribution::in_process_product_taxonomy_port(
            database.query.clone(),
        )),
    );
    let pair = |attribute_id, option_id| VariantAxisValueInput {
        attribute_id,
        option_id,
    };
    for (pairs, expected) in [
        (vec![pair(color, red), pair(size, small)], true),
        (vec![pair(color, blue), pair(size, large)], true),
        (vec![pair(color, red), pair(size, large)], false),
        (vec![pair(color, green)], false),
        (vec![pair(color, red), pair(color, blue)], true),
    ] {
        let selection = ProductVariantAxisSelection::try_from(pairs)?;
        let mut query = base_product_query()?;
        query.pagination = Pagination::Offset {
            limit: 1,
            offset: 0,
        };
        let ids: &[Uuid] = if expected { &[PRODUCT_A_ID] } else { &[] };
        assert_ids_ordered(
            execute_axis_query_in_snapshot(&port, catalog.clone(), query, selection, None).await?,
            ids,
            u64::from(expected),
        );
    }

    let red_small =
        ProductVariantAxisSelection::try_from(vec![pair(color, red), pair(size, small)])?;
    let before = live_variant_revision(&database.writer, VARIANT_A_ID).await?;
    // Commit a category policy change from a separate connection AFTER owner
    // admission, but BEFORE the Index page and count statements. The in-flight
    // request must keep its original read snapshot, and the next request must
    // observe the withdrawal even though the Variant terms are unchanged.
    assert_ids_ordered(
        execute_axis_query_in_snapshot(
            &port,
            catalog.clone(),
            base_product_query()?,
            red_small.clone(),
            Some((database.writer.clone(), color_binding)),
        )
        .await?,
        &[PRODUCT_A_ID],
        1,
    );
    assert_ids_ordered(
        execute_axis_query_in_snapshot(
            &port,
            catalog.clone(),
            base_product_query()?,
            red_small.clone(),
            None,
        )
        .await?,
        &[],
        0,
    );
    assert_eq!(
        live_variant_revision(&database.writer, VARIANT_A_ID).await?,
        before
    );
    database.writer.execute_raw(Statement::from_sql_and_values(
        DbBackend::Postgres,
        "UPDATE category_attributes SET visibility_overrides = '{}'::jsonb WHERE tenant_id = $1 AND id = $2",
        [TENANT_ID.into(), color_binding.into()],
    )).await?;
    assert_ids_ordered(
        execute_axis_query_in_snapshot(
            &port,
            catalog.clone(),
            base_product_query()?,
            red_small.clone(),
            None,
        )
        .await?,
        &[PRODUCT_A_ID],
        1,
    );

    // Globally invalid dictionary choices are errors, not legitimate empty
    // populations. Do not return a previously materialized matching result.
    for filterable in [false, true] {
        database
            .writer
            .execute_raw(Statement::from_sql_and_values(
                DbBackend::Postgres,
                "UPDATE product_attributes SET is_filterable = $3 WHERE tenant_id = $1 AND id = $2",
                [TENANT_ID.into(), color.into(), filterable.into()],
            ))
            .await?;
        let result = execute_axis_query_in_snapshot(
            &port,
            catalog.clone(),
            base_product_query()?,
            red_small.clone(),
            None,
        )
        .await;
        if filterable {
            assert_ids_ordered(result?, &[PRODUCT_A_ID], 1);
        } else {
            assert!(matches!(
                result,
                Err(rustok_index::IndexQueryExecutionError::Storage {
                    operation: "owner read",
                    ..
                })
            ));
        }
    }
    assert_eq!(
        live_variant_revision(&database.writer, VARIANT_A_ID).await?,
        before
    );

    // Reassign the existing Blue SKU from Large to Small without changing
    // its identity. The old materialized tuple must immediately cease to
    // qualify, even before replay delivers the new revision.
    let blue_large =
        ProductVariantAxisSelection::try_from(vec![pair(color, blue), pair(size, large)])?;
    let blue_small =
        ProductVariantAxisSelection::try_from(vec![pair(color, blue), pair(size, small)])?;
    let old = load_axis_variant_delivery(&runtime, EXTRA_VARIANT_ID).await?;
    let old_revision = old.mutation().source_version();
    reassign_fixture_axis_option(&database.writer, Uuid::from_u128(508), large, small).await?;
    let current = load_axis_variant_delivery(&runtime, EXTRA_VARIANT_ID).await?;
    let current_revision = current.mutation().source_version();
    assert!(current_revision > old_revision);
    // Linked admission requires the full current Variant set. A matching,
    // unchanged Red SKU cannot make an incomplete Product result exact.
    for selection in [blue_large.clone(), blue_small.clone(), red_small.clone()] {
        assert_ids_ordered(
            execute_axis_query_in_snapshot(
                &port,
                catalog.clone(),
                base_product_query()?,
                selection,
                None,
            )
            .await?,
            &[],
            0,
        );
    }

    assert_eq!(
        runtime
            .mutations
            .apply(runtime.schemas.registry(), &current)
            .await?,
        MutationApplyOutcome::Applied {
            source_version: current_revision
        },
    );
    assert_eq!(
        runtime
            .mutations
            .apply(runtime.schemas.registry(), &current)
            .await?,
        MutationApplyOutcome::Duplicate {
            source_version: current_revision
        },
    );
    // A retry of the already delivered old event cannot restore Large.
    assert_eq!(
        runtime
            .mutations
            .apply(runtime.schemas.registry(), &old)
            .await?,
        MutationApplyOutcome::Duplicate {
            source_version: old_revision
        },
    );
    assert_ids_ordered(
        execute_axis_query_in_snapshot(
            &port,
            catalog.clone(),
            base_product_query()?,
            blue_large.clone(),
            None,
        )
        .await?,
        &[],
        0,
    );
    assert_ids_ordered(
        execute_axis_query_in_snapshot(
            &port,
            catalog.clone(),
            base_product_query()?,
            blue_small.clone(),
            None,
        )
        .await?,
        &[PRODUCT_A_ID],
        1,
    );
    assert_ids_ordered(
        execute_axis_query_in_snapshot(
            &port,
            catalog.clone(),
            base_product_query()?,
            red_small,
            None,
        )
        .await?,
        &[PRODUCT_A_ID],
        1,
    );
    let small_only = ProductVariantAxisSelection::try_from(vec![pair(size, small)])?;
    // Both SKUs now match Small; root count and identity must still be one.
    assert_ids_ordered(
        execute_axis_query_in_snapshot(
            &port,
            catalog.clone(),
            base_product_query()?,
            small_only,
            None,
        )
        .await?,
        &[PRODUCT_A_ID],
        1,
    );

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
        runtime
            .mutations
            .apply(runtime.schemas.registry(), &restored)
            .await?,
        MutationApplyOutcome::Applied {
            source_version: restored_revision
        },
    );
    assert_eq!(
        runtime
            .mutations
            .apply(runtime.schemas.registry(), &delayed)
            .await?,
        MutationApplyOutcome::StaleIgnored {
            incoming_source_version: delayed_revision,
            current_source_version: restored_revision,
        },
    );
    assert_ids_ordered(
        execute_axis_query_in_snapshot(
            &port,
            catalog.clone(),
            base_product_query()?,
            blue_large,
            None,
        )
        .await?,
        &[],
        0,
    );
    assert_ids_ordered(
        execute_axis_query_in_snapshot(
            &port,
            catalog.clone(),
            base_product_query()?,
            blue_small,
            None,
        )
        .await?,
        &[PRODUCT_A_ID],
        1,
    );

    // A selection that exceeds the entire Query Graph complexity budget must
    // fail admission rather than be silently truncated to a smaller selection.
    let oversized = ProductVariantAxisSelection::try_from(
        (1..=8u128)
            .flat_map(|attribute| {
                (1..=20u128).map(move |option| {
                    pair(Uuid::from_u128(attribute), Uuid::from_u128(option + 100))
                })
            })
            .collect::<Vec<_>>(),
    )?;
    let mut query = base_product_query()?;
    query.filter = variant_axis_scope(&oversized)?;
    assert!(matches!(
        query.validate_shape(),
        Err(rustok_index::DomainError::FilterTooComplex)
    ));
    Ok(())
}

async fn seed_sparse_axis_fixture(database: &TestDatabase) -> TestResult<[Uuid; 9]> {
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
    seed_axis_query_category(
        database,
        category,
        category_mode,
        color_binding,
        size_binding,
        color,
        size,
    )
    .await?;
    Ok([
        color,
        size,
        red,
        blue,
        green,
        small,
        large,
        color_binding,
        category,
    ])
}

#[cfg(all(
    feature = "mod-pricing",
    feature = "mod-inventory",
    feature = "mod-region"
))]
#[tokio::test]
#[ignore = "requires an isolated RUSTOK_INDEX_TEST_DATABASE_URL PostgreSQL database"]
async fn product_search_rebuild_and_events_use_real_catalog_facts() -> TestResult<()> {
    let database = TestDatabase::setup()
        .await?
        .ok_or("explicit test database required")?;
    let outcome =
        run_product_search_catalog_evidence(&database, SearchCatalogFixture::Regression).await;
    let cleanup = database.cleanup().await;
    outcome?;
    cleanup
}

#[cfg(all(
    feature = "mod-pricing",
    feature = "mod-inventory",
    feature = "mod-region"
))]
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
#[ignore = "local load probe; requires an isolated RUSTOK_INDEX_TEST_DATABASE_URL"]
async fn named_product_search_local_load() -> TestResult<()> {
    let database = TestDatabase::setup()
        .await?
        .ok_or("explicit test database required")?;
    let outcome =
        run_product_search_catalog_evidence(&database, SearchCatalogFixture::SparseLoad).await;
    let cleanup = database.cleanup().await;
    outcome?;
    cleanup
}

#[cfg(all(
    feature = "mod-pricing",
    feature = "mod-inventory",
    feature = "mod-region"
))]
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
#[ignore = "local dense load probe; requires an isolated RUSTOK_INDEX_TEST_DATABASE_URL"]
async fn named_product_search_dense_effective_price_load() -> TestResult<()> {
    let database = TestDatabase::setup()
        .await?
        .ok_or("explicit test database required")?;
    let outcome =
        run_product_search_catalog_evidence(&database, SearchCatalogFixture::DenseLoad).await;
    let cleanup = database.cleanup().await;
    outcome?;
    cleanup
}

#[cfg(all(
    feature = "mod-pricing",
    feature = "mod-inventory",
    feature = "mod-region"
))]
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
#[ignore = "extended dense load probe; requires an isolated RUSTOK_INDEX_TEST_DATABASE_URL"]
async fn named_product_search_extended_dense_effective_price_load() -> TestResult<()> {
    let database = TestDatabase::setup()
        .await?
        .ok_or("explicit test database required")?;
    let outcome =
        run_product_search_catalog_evidence(&database, SearchCatalogFixture::ExtendedDenseLoad)
            .await;
    let cleanup = database.cleanup().await;
    outcome?;
    cleanup
}

#[cfg(all(
    feature = "mod-pricing",
    feature = "mod-inventory",
    feature = "mod-region"
))]
#[derive(Clone, Copy, PartialEq, Eq)]
enum SearchCatalogFixture {
    Regression,
    SparseLoad,
    DenseLoad,
    ExtendedDenseLoad,
}

#[cfg(all(
    feature = "mod-pricing",
    feature = "mod-inventory",
    feature = "mod-region"
))]
impl SearchCatalogFixture {
    fn is_dense(self) -> bool {
        matches!(self, Self::DenseLoad | Self::ExtendedDenseLoad)
    }

    fn filler_count(self) -> u32 {
        match self {
            Self::Regression => 96,
            Self::SparseLoad | Self::DenseLoad => 493,
            Self::ExtendedDenseLoad => 1005,
        }
    }
}

#[cfg(all(
    feature = "mod-pricing",
    feature = "mod-inventory",
    feature = "mod-region"
))]
async fn run_product_search_catalog_evidence(
    database: &TestDatabase,
    fixture: SearchCatalogFixture,
) -> TestResult<()> {
    let load_probe = fixture != SearchCatalogFixture::Regression;
    use rustok_api::{PortActor, PortContext, PortErrorKind};
    use rustok_channel_ports::{CHANNEL_ACTIVE_SELECTION_CLAIM, ChannelSelection};
    use rustok_core::{
        ModuleEventListenerContext, ModuleEventListenerRegistry, ModuleRuntimeExtensions,
        RusToKModule,
    };
    use rustok_events::{DomainEvent, EventEnvelope};
    use rustok_product::{InitialPrice, ProductCatalogReadRuntime, ProductModule};
    use rustok_search::pg_engine::NamedProductSearchError;
    use rustok_search::{
        PgSearchEngine, SearchAttributeFilter, SearchAudienceDocumentScope, SearchEngine,
        SearchModule, SearchNativeProjectionScopes, SearchQuery, SearchRankingProfile,
    };
    use sea_orm::{AccessMode, IsolationLevel, TransactionTrait};
    use serde_json::Value;
    use std::{collections::BTreeMap, sync::Arc};

    let [color, size, red, blue, green, small, large, _, category] =
        seed_sparse_axis_fixture(database).await?;
    let weight = Uuid::from_u128(701);
    let root_color = Uuid::from_u128(705);
    database.writer.execute_unprepared(&format!(r#"
        UPDATE products SET status = 'active', published_at = now(), metadata = '{{}}'::jsonb
        WHERE tenant_id = '{TENANT_ID}';
        -- Product A alone crosses the owner source's 16-copy page size.
        INSERT INTO product_translations (id, product_id, tenant_id, locale, title, handle)
        SELECT gen_random_uuid(), '{PRODUCT_A_ID}', '{TENANT_ID}', locale,
               'Localized Product A', CONCAT('product-a-', locale)
        FROM unnest(ARRAY['ar','cs','da','de','el','es','fi','fr','he','hi','ja','ko','nl','pl','pt']) locale;
        INSERT INTO product_attributes
            (id, tenant_id, code, value_type, scope, is_filterable, is_sortable)
        VALUES ('{weight}', '{TENANT_ID}', 'weight', 'integer', 'product', TRUE, TRUE);
        INSERT INTO category_attributes (id, tenant_id, category_id, attribute_id)
        VALUES ('00000000-0000-0000-0000-000000000702', '{TENANT_ID}', '{category}', '{weight}');
        INSERT INTO product_attribute_values (id, tenant_id, product_id, attribute_id, value_integer)
        VALUES ('00000000-0000-0000-0000-000000000703', '{TENANT_ID}', '{PRODUCT_A_ID}', '{weight}', 10),
               ('00000000-0000-0000-0000-000000000704', '{TENANT_ID}', '{PRODUCT_B_ID}', '{weight}', 2);
        INSERT INTO product_attribute_values (id, tenant_id, product_id, attribute_id)
        VALUES ('{root_color}', '{TENANT_ID}', '{PRODUCT_A_ID}', '{color}');
        INSERT INTO product_attribute_value_options (tenant_id, value_id, option_id)
        VALUES ('{TENANT_ID}', '{root_color}', '{green}');
    "#)).await?;

    // Search uses pg_trgm from the disposable database, not from the tenant fixture schema.
    database
        .control
        .execute_unprepared("CREATE EXTENSION IF NOT EXISTS pg_trgm WITH SCHEMA public")
        .await?;
    database
        .migration
        .execute_unprepared(&format!(
            r#"SET search_path TO "{}", public"#,
            database.schema_name
        ))
        .await?;
    let manager = SchemaManager::new(&database.migration);
    for migration in rustok_region::migrations::migrations()
        .into_iter()
        .chain(rustok_pricing::migrations::migrations())
        // This catalog-only profile needs the real stock tables and their
        // tenant invariants, not Order-dependent checkout triggers.
        .chain(
            rustok_inventory::migrations::migrations()
                .into_iter()
                .take_while(|step| {
                    step.name() != "m20260713_000019_reserve_checkout_order_inventory"
                }),
        )
        // The regression uses the real Inventory quantity writer. Its
        // source-history tables must exist even in pre-baseline mode.
        .chain(
            rustok_inventory::migrations::migrations()
                .into_iter()
                .filter(|step| {
                    !load_probe && step.name() == "m20261101_000027_create_inventory_source_history"
                }),
        )
        .chain(rustok_outbox::OutboxModule.migrations())
        .chain(SearchModule.migrations())
    {
        migration
            .up(&manager)
            .await
            .map_err(|error| std::io::Error::other(format!("{}: {error}", migration.name())))?;
    }
    database
        .query
        .execute_unprepared(&format!(
            r#"SET search_path TO "{}", public"#,
            database.schema_name
        ))
        .await?;

    // Host composition uses the work connection for both owner projection
    // and ranking. Its isolated schema must also expose public pg_trgm.
    database
        .work
        .execute_unprepared(&format!(
            r#"SET search_path TO "{}", public"#,
            database.schema_name,
        ))
        .await?;

    let retired = database
        .query
        .query_one_raw(Statement::from_string(
            DbBackend::Postgres,
            "SELECT to_regclass('index_product_categories') IS NULL
            AND to_regclass('index_product_attribute_values') IS NULL AS absent",
        ))
        .await?
        .ok_or("missing schema proof")?;
    assert!(retired.try_get::<bool>("", "absent")?);

    let events = rustok_core::events::TransactionalEventBus::new(Arc::new(
        rustok_outbox::OutboxTransport::new(database.work.clone()),
    ));
    let pricing = rustok_pricing::in_process_product_pricing_port(
        Some(rustok_product::in_process_product_variant_pricing_reference_port()),
        events.clone(),
        Some(rustok_distribution::in_process_pricing_channel_runtime(
            database.work.clone(),
        )),
    );
    let inventory = rustok_inventory::in_process_product_inventory_port(
        rustok_inventory::InventoryProductAvailabilityRuntime::from_native_transaction(
            rustok_product::in_process_product_variant_inventory_transaction_port(),
        ),
        database.work.clone(),
        events.clone(),
    );
    let taxonomy = rustok_distribution::in_process_product_taxonomy_port(database.work.clone());
    let txn = database.writer.begin().await?;
    pricing
        .create_initial_prices_in_tx(
            &txn,
            TENANT_ID,
            Uuid::from_u128(710),
            vec![
                InitialPrice {
                    variant_id: VARIANT_A_ID,
                    channel_id: None,
                    channel_slug: None,
                    currency_code: "USD".into(),
                    amount: rust_decimal::Decimal::from(25),
                    compare_at_amount: None,
                },
                InitialPrice {
                    variant_id: VARIANT_A_ID,
                    channel_id: Some(CHANNEL_A_ID),
                    channel_slug: Some("alpha".into()),
                    currency_code: "USD".into(),
                    amount: rust_decimal::Decimal::from(19),
                    compare_at_amount: None,
                },
            ],
        )
        .await?;
    txn.commit().await?;
    let [location, item, level] = [711, 712, 713].map(Uuid::from_u128);
    database
        .writer
        .execute_unprepared(&format!(
            r#"
        INSERT INTO stock_locations (id, tenant_id, code)
        VALUES ('{location}', '{TENANT_ID}', 'default');
        INSERT INTO inventory_items (id, variant_id)
        VALUES ('{item}', '{VARIANT_A_ID}');
        INSERT INTO inventory_levels (id, inventory_item_id, location_id, stocked_quantity)
        VALUES ('{level}', '{item}', '{location}', 5);
    "#
        ))
        .await?;
    let mut extensions = ModuleRuntimeExtensions::default();
    ProductModule.register_runtime_extensions(&mut extensions)?;
    extensions.insert(SearchNativeProjectionScopes {
        content: false,
        product: true,
    });
    extensions.insert(ProductCatalogReadRuntime::in_process_with_collaborators(
        database.work.clone(),
        events,
        Some(pricing.clone()),
        Some(inventory.clone()),
        Some(taxonomy),
    ));
    let mut listeners = ModuleEventListenerRegistry::new();
    SearchModule.register_event_listeners(
        &mut listeners,
        &ModuleEventListenerContext {
            db: database.work.clone(),
            extensions: &extensions,
        },
    );
    let handler = listeners
        .into_handlers()
        .into_iter()
        .next()
        .ok_or("Search listener missing")?;
    let envelope = |event| EventEnvelope::new(TENANT_ID, None, event);
    let rebuild = envelope(DomainEvent::ReindexRequested {
        target_type: "source:commerce".into(),
        target_id: None,
    });
    assert!(handler.handles(&rebuild.event));
    handler.handle(&rebuild).await?;

    let engine = PgSearchEngine::new(database.query.clone());
    let query = SearchQuery {
        tenant_id: Some(TENANT_ID),
        locale: Some("en".into()),
        channel_id: None,
        original_query: "Product".into(),
        query: "Product".into(),
        ranking_profile: SearchRankingProfile::Catalog,
        preset_key: None,
        limit: 1,
        offset: 0,
        published_only: true,
        entity_types: vec!["product".into()],
        source_modules: vec!["commerce".into()],
        statuses: Vec::new(),
        category_ids: Vec::new(),
        tag: None,
        attribute_filters: Vec::new(),
        sort_attribute_code: Some("weight".into()),
        sort_desc: false,
    };
    let first = engine.search(query.clone()).await?;
    assert_eq!(first.total, 2);
    assert_eq!(first.items[0].id, PRODUCT_B_ID);
    let second = engine
        .search(SearchQuery {
            offset: 1,
            ..query.clone()
        })
        .await?;
    assert_eq!(second.total, 2);
    assert_eq!(second.items[0].id, PRODUCT_A_ID);
    let scoped = SearchQuery {
        category_ids: vec![category],
        attribute_filters: vec![SearchAttributeFilter {
            attribute_code: "weight".into(),
            values: Vec::new(),
            min: Some("9".into()),
            max: Some("12".into()),
        }],
        ..query.clone()
    };
    let selected = engine.search(scoped.clone()).await?;
    assert_eq!(selected.total, 1);
    assert_eq!(selected.items[0].id, PRODUCT_A_ID);
    let payload = &selected.items[0].payload;
    assert_eq!(payload["price_min"], "25");
    assert_eq!(payload["in_stock"], true);
    let commerce = payload["variant_commerce"]
        .as_array()
        .ok_or("missing SKU commerce facts")?;
    let in_stock = commerce
        .iter()
        .filter(|facts| facts["has_channel_stock"] == true)
        .map(|facts| facts["variant_id"].as_str().unwrap())
        .collect::<Vec<_>>();
    assert_eq!(in_stock, [VARIANT_A_ID.to_string()]);
    let values = payload["attribute_values"]
        .as_array()
        .ok_or("missing Product values")?;
    let option_key =
        |attribute, option| rustok_product::product_attribute_option_term(attribute, option);
    let red_key = option_key(color, red)?;
    let blue_key = option_key(color, blue)?;
    let green_key = option_key(color, green)?;
    let small_key = option_key(size, small)?;
    let large_key = option_key(size, large)?;
    let terms = |values: &[Value], variant: Uuid| {
        let variant = variant.to_string();
        values
            .iter()
            .filter(|value| value["variant_id"].as_str() == Some(variant.as_str()))
            .filter_map(|value| value["value_key"].as_str().map(str::to_owned))
            .collect::<BTreeSet<_>>()
    };
    assert_eq!(
        terms(values, VARIANT_A_ID),
        BTreeSet::from([red_key.clone(), small_key.clone()])
    );
    assert_eq!(
        terms(values, EXTRA_VARIANT_ID),
        BTreeSet::from([blue_key.clone(), large_key.clone()])
    );
    assert!(values.iter().any(|value| value["variant_id"].is_null()
        && value["value_key"].as_str() == Some(green_key.as_str())));
    let color_facet = selected
        .facets
        .iter()
        .find(|facet| facet.name == "attr:color")
        .ok_or("missing Product-level color facet")?;
    assert_eq!(color_facet.buckets.len(), 1);
    assert_eq!(color_facet.buckets[0].value, green_key);
    assert!(
        !selected
            .facets
            .iter()
            .any(|facet| facet.name == "attr:size")
    );
    let root_filter = |attribute_code: &str, key: String| SearchAttributeFilter {
        attribute_code: attribute_code.into(),
        values: vec![key],
        min: None,
        max: None,
    };
    // The unscoped filter is for Product fields, not for variant axes. A
    // separate variant contract must correlate both axes to one SKU.
    let root_color_query = SearchQuery {
        attribute_filters: vec![root_filter("color", green_key)],
        ..query.clone()
    };
    assert_eq!(engine.search(root_color_query.clone()).await?.total, 1);
    let impossible_unscoped = SearchQuery {
        attribute_filters: vec![
            root_filter("color", red_key),
            root_filter("size", large_key),
        ],
        ..query.clone()
    };
    assert_eq!(engine.search(impossible_unscoped).await?.total, 0);
    assert!(selected.facets.iter().any(|facet| {
        facet.name == "attr:weight"
            && facet
                .buckets
                .iter()
                .any(|bucket| bucket.label.as_deref() == Some("10") && bucket.count == 1)
    }));

    let admitted = SearchAudienceDocumentScope::new(
        vec!["commerce".into()],
        vec![
            ("commerce".into(), PRODUCT_A_ID),
            ("commerce".into(), PRODUCT_B_ID),
        ],
    )?;
    let denied = SearchAudienceDocumentScope::new(vec!["commerce".into()], Vec::new())?;
    let axis_catalog = Arc::new(
        rustok_product::CatalogService::new(
            database.query.clone(),
            rustok_core::events::TransactionalEventBus::read_only(),
        )
        .with_pricing_port(pricing.clone())
        .with_inventory_port(inventory)
        .with_taxonomy_port(rustok_distribution::in_process_product_taxonomy_port(
            database.query.clone(),
        )),
    );
    let red_small = [(color, red), (size, small)];
    let blue_large = [(color, blue), (size, large)];
    let blue_small = [(color, blue), (size, small)];
    for (pairs, expected) in [
        (&[(color, red), (size, large)][..], 0),
        (&red_small[..], 1),
        (&blue_large[..], 1),
        (&[(color, green)][..], 0),
        (&[(color, red), (color, blue), (color, red)][..], 1),
    ] {
        let result =
            search_catalog_axes(&engine, &axis_catalog, scoped.clone(), &admitted, pairs).await?;
        assert_eq!(result.total, expected, "axis pairs {pairs:?}");
        assert_eq!(result.items.len() as u64, expected);
        if expected == 1 {
            assert_eq!(result.items[0].id, PRODUCT_A_ID);
            assert_eq!(result.facets, selected.facets);
        }
    }
    let paged = search_catalog_axes(
        &engine,
        &axis_catalog,
        SearchQuery {
            offset: 1,
            ..query.clone()
        },
        &admitted,
        &[(color, red), (color, blue)],
    )
    .await?;
    assert_eq!(paged.total, 1);
    assert!(paged.items.is_empty());
    let typo = search_catalog_axes(
        &engine,
        &axis_catalog,
        SearchQuery {
            query: "Prodduct".into(),
            original_query: "Prodduct".into(),
            ..query.clone()
        },
        &admitted,
        &red_small,
    )
    .await?;
    assert_eq!(typo.total, 1);
    assert_eq!(typo.items[0].id, PRODUCT_A_ID);
    assert_eq!(
        search_catalog_axes(&engine, &axis_catalog, query.clone(), &denied, &red_small)
            .await?
            .total,
        0
    );
    assert!(
        search_catalog_axes(
            &engine,
            &axis_catalog,
            query.clone(),
            &SearchAudienceDocumentScope::default(),
            &red_small
        )
        .await
        .is_err()
    );
    assert!(
        search_catalog_axes(
            &engine,
            &axis_catalog,
            SearchQuery {
                channel_id: Some(CHANNEL_A_ID),
                ..query.clone()
            },
            &admitted,
            &red_small
        )
        .await
        .is_err()
    );

    let empty = search_catalog_axes(&engine, &axis_catalog, query.clone(), &admitted, &[]).await?;
    assert_eq!(empty.total, 2);
    let unknown = search_catalog_axes(
        &engine,
        &axis_catalog,
        query.clone(),
        &admitted,
        &[(color, Uuid::from_u128(9999))],
    )
    .await
    .expect_err("an unknown option is an invalid selection, not an empty page");
    assert!(matches!(
        unknown.downcast_ref::<rustok_core::Error>(),
        Some(rustok_core::Error::Validation(_)),
    ));

    let red_facets = search_catalog_axis_facets(
        &engine,
        &axis_catalog,
        root_color_query.clone(),
        &admitted,
        &[(color, red)],
        &[size, color],
    )
    .await?;
    assert_eq!(red_facets.total, 1); // Product root Green is independent of Variant Red.
    assert_eq!(
        axis_buckets(&red_facets, color),
        BTreeSet::from([(red, 1), (blue, 1)])
    );
    assert_eq!(
        axis_buckets(&red_facets, size),
        BTreeSet::from([(small, 1)])
    );
    assert!(
        red_facets
            .facets
            .iter()
            .any(|group| group.name == "attr:color")
    );

    // Each impossible branch becomes useful by removing only that axis.
    // Facets still work when the fully filtered page has no products.
    let impossible = search_catalog_axis_facets(
        &engine,
        &axis_catalog,
        scoped.clone(),
        &admitted,
        &[(color, red), (size, large)],
        &[color, size],
    )
    .await?;
    assert_eq!(impossible.total, 0);
    assert!(impossible.items.is_empty());
    assert_eq!(
        axis_buckets(&impossible, color),
        BTreeSet::from([(blue, 1)])
    );
    assert_eq!(
        axis_buckets(&impossible, size),
        BTreeSet::from([(small, 1)])
    );

    let denied_facets = search_catalog_axis_facets(
        &engine,
        &axis_catalog,
        scoped.clone(),
        &denied,
        &[],
        &[color, size],
    )
    .await?;
    assert!(axis_buckets(&denied_facets, color).is_empty());
    assert!(axis_buckets(&denied_facets, size).is_empty());
    let no_root_match = search_catalog_axis_facets(
        &engine,
        &axis_catalog,
        SearchQuery {
            attribute_filters: vec![root_filter("color", option_key(color, red)?)],
            ..query.clone()
        },
        &admitted,
        &[],
        &[color, size],
    )
    .await?;
    assert_eq!(no_root_match.total, 0);
    assert!(axis_buckets(&no_root_match, color).is_empty());
    assert!(axis_buckets(&no_root_match, size).is_empty());

    let invalid_axis = search_catalog_axis_facets(
        &engine,
        &axis_catalog,
        scoped.clone(),
        &admitted,
        &[],
        &[Uuid::from_u128(9999)],
    )
    .await
    .expect_err("an unknown facet axis is not an empty group");
    assert!(matches!(
        invalid_axis.downcast_ref::<rustok_core::Error>(),
        Some(rustok_core::Error::Validation(_))
    ));

    // Revoke the effective category flag without telling Search. The indexed
    // tuple still exists but current owner admission must withdraw it.
    let color_binding = Uuid::from_u128(613);
    for (visibility, expected) in [(r#"{"is_filterable":false}"#, 0), ("{}", 1)] {
        database.writer.execute_raw(Statement::from_sql_and_values(
            DbBackend::Postgres,
            "UPDATE category_attributes SET visibility_overrides = $3::jsonb WHERE tenant_id = $1 AND id = $2",
            [TENANT_ID.into(), color_binding.into(), visibility.into()],
        )).await?;
        assert_eq!(
            search_catalog_axes(&engine, &axis_catalog, query.clone(), &admitted, &red_small)
                .await?
                .total,
            expected
        );
        let facets = search_catalog_axis_facets(
            &engine,
            &axis_catalog,
            query.clone(),
            &admitted,
            &[],
            &[color, size],
        )
        .await?;
        assert_eq!(axis_buckets(&facets, color).len() as u64, expected * 2);
        assert_eq!(axis_buckets(&facets, size).len(), 2);
    }

    // A grant need not increment SKU revisions. Rebuild while Color is
    // forbidden, then restore the policy without notifying Search. The live
    // Red assignment exists again but the old snapshot lacks its pair.
    for (visibility, rebuild_now) in [(r#"{"is_filterable":false}"#, true), ("{}", false)] {
        database.writer.execute_raw(Statement::from_sql_and_values(
            DbBackend::Postgres,
            "UPDATE category_attributes SET visibility_overrides = $3::jsonb WHERE tenant_id = $1 AND id = $2",
            [TENANT_ID.into(), color_binding.into(), visibility.into()],
        )).await?;
        if rebuild_now {
            handler.handle(&rebuild).await?;
        }
    }
    let missing_pair =
        search_catalog_axes(&engine, &axis_catalog, query.clone(), &admitted, &red_small)
            .await
            .expect_err("restored schema permission needs current projected assignments");
    assert!(
        matches!(missing_pair.downcast_ref::<rustok_core::Error>(), Some(rustok_core::Error::External(message))
        if message.contains("SKU projection is stale or incomplete"))
    );
    handler.handle(&rebuild).await?;
    assert_eq!(
        search_catalog_axes(&engine, &axis_catalog, query.clone(), &admitted, &red_small)
            .await?
            .total,
        1
    );

    let old_variant_notice = envelope(DomainEvent::VariantUpdated {
        variant_id: EXTRA_VARIANT_ID,
        product_id: PRODUCT_A_ID,
    });
    reassign_fixture_axis_option(&database.writer, Uuid::from_u128(508), large, small).await?;
    // The old indexed tuple must not answer while a current SKU revision
    // is missing. This is a retryable failure, not an empty exact result.
    let stale = search_catalog_axis_facets(
        &engine,
        &axis_catalog,
        scoped.clone(),
        &admitted,
        &blue_large,
        &[size],
    )
    .await
    .expect_err("stale SKU coverage must not produce counts or facets");
    assert!(
        matches!(stale.downcast_ref::<rustok_core::Error>(), Some(rustok_core::Error::External(message))
        if message.contains("SKU projection is stale or incomplete"))
    );
    let new_variant_notice = envelope(old_variant_notice.event.clone());
    for message in [
        &new_variant_notice,
        &old_variant_notice,
        &old_variant_notice,
    ] {
        assert!(handler.handles(&message.event));
        handler.handle(message).await?;
    }
    assert_eq!(
        search_catalog_axes(
            &engine,
            &axis_catalog,
            query.clone(),
            &admitted,
            &blue_large
        )
        .await?
        .total,
        0
    );
    assert_eq!(
        search_catalog_axes(
            &engine,
            &axis_catalog,
            query.clone(),
            &admitted,
            &blue_small
        )
        .await?
        .total,
        1
    );
    let repeated_size = search_catalog_axis_facets(
        &engine,
        &axis_catalog,
        SearchQuery {
            offset: 1,
            ..scoped.clone()
        },
        &admitted,
        &[],
        &[size],
    )
    .await?;
    assert!(repeated_size.items.is_empty());
    assert_eq!(
        axis_buckets(&repeated_size, size),
        BTreeSet::from([(small, 1)])
    );

    let updated = engine.search(scoped.clone()).await?;
    let updated_values = updated.items[0].payload["attribute_values"]
        .as_array()
        .ok_or("missing updated values")?;
    assert_eq!(
        terms(updated_values, EXTRA_VARIANT_ID),
        BTreeSet::from([blue_key, small_key])
    );
    handler.handle(&rebuild).await?;
    assert_eq!(
        engine.search(scoped.clone()).await?.items[0].payload,
        updated.items[0].payload
    );

    database
        .writer
        .execute_raw(Statement::from_sql_and_values(
            DbBackend::Postgres,
            "UPDATE products SET published_at = NULL WHERE tenant_id = $1 AND id = $2",
            [TENANT_ID.into(), PRODUCT_A_ID.into()],
        ))
        .await?;
    let withdrawal = envelope(DomainEvent::ProductDeleted {
        product_id: PRODUCT_A_ID,
    });
    handler.handle(&withdrawal).await?;
    assert_eq!(engine.search(scoped.clone()).await?.total, 0);
    assert_eq!(
        search_catalog_axes(
            &engine,
            &axis_catalog,
            query.clone(),
            &admitted,
            &blue_small
        )
        .await?
        .total,
        0
    );
    database
        .writer
        .execute_raw(Statement::from_sql_and_values(
            DbBackend::Postgres,
            "UPDATE products SET published_at = now() WHERE tenant_id = $1 AND id = $2",
            [TENANT_ID.into(), PRODUCT_A_ID.into()],
        ))
        .await?;
    handler.handle(&withdrawal).await?;
    assert_eq!(engine.search(scoped).await?.total, 1);
    let channel_scope = rustok_search_ports::embedded::ProductAxisReadScope {
        tenant_id: TENANT_ID,
        locale: "en".into(),
        products: vec![PRODUCT_A_ID],
    };
    database.writer.execute_unprepared(&format!(r#"
        UPDATE products SET metadata = '{{"channel_visibility":{{"allowed_channel_slugs":["alpha","beta"]}}}}'::jsonb
            WHERE tenant_id = '{TENANT_ID}' AND id = '{PRODUCT_A_ID}';
        UPDATE stock_locations SET metadata = '{{"channel_visibility":{{"allowed_channel_slugs":["alpha"]}}}}'::jsonb
            WHERE tenant_id = '{TENANT_ID}' AND id = '{location}';
    "#)).await?;
    // The old neutral projection still exists, but the owner's current
    // allowlist takes effect before ranking, totals, and facet self-exclusion.
    let withheld = search_catalog_axis_facets(
        &engine,
        &axis_catalog,
        query.clone(),
        &admitted,
        &blue_small,
        &[size],
    )
    .await?;
    assert_eq!(withheld.total, 0);
    assert!(axis_buckets(&withheld, size).is_empty());
    let old_projection_exists = engine.search(query.clone()).await?.total;
    assert_eq!(old_projection_exists, 2);

    let channel_owner = rustok_channel::ChannelService::new(database.writer.clone());
    let module_read = rustok_channel::in_process_active_identity_transaction_read_port();
    let context = |tenant: Uuid| {
        PortContext::new(
            tenant.to_string(),
            PortActor::service("search"),
            "en",
            "axis-evidence",
        )
        .with_claim(CHANNEL_ACTIVE_SELECTION_CLAIM)
        .with_deadline(std::time::Duration::from_secs(2))
    };
    let module = |id: Uuid, slug: &str| ChannelSelection::IdAndSlug {
        id,
        slug: slug.into(),
    };
    let reindex = |id, channel: &str, locale: &str| {
        let mut scoped = context(TENANT_ID).with_channel(channel);
        scoped.locale = locale.into();
        rustok_distribution::product_search::reindex_named_product_search_batch(
            &database.work,
            axis_catalog.clone(),
            module_read.clone(),
            scoped,
            id,
            &[PRODUCT_A_ID],
        )
    };
    let stored = |channel_id: Uuid, locale: &str| {
        database.query.query_one_raw(Statement::from_sql_and_values(
            DbBackend::Postgres,
            "SELECT document, channel_slug FROM search_product_channel_documents
             WHERE tenant_id = $1 AND channel_id = $2 AND locale = $3 AND product_id = $4",
            [
                TENANT_ID.into(),
                sea_orm::Value::from(channel_id),
                locale.to_owned().into(),
                PRODUCT_A_ID.into(),
            ],
        ))
    };
    for (id, channel, locale) in [
        (CHANNEL_A_ID, "alpha", "en"),
        (CHANNEL_A_ID, "alpha", "fr"),
        (CHANNEL_B_ID, "beta", "en"),
        (CHANNEL_B_ID, "beta", "fr"),
    ] {
        assert_eq!(reindex(id, channel, locale).await?.present, 1);
        let row = stored(id, locale)
            .await?
            .ok_or("named copy was not persisted")?;
        assert_eq!(row.try_get::<String>("", "channel_slug")?, channel);
        let doc: Value = row.try_get("", "document")?;
        assert_eq!(doc["locale"], locale);
        assert_eq!(doc["is_public"], false);
        assert_eq!(doc["payload"]["in_stock"], channel == "alpha");
    }
    assert_eq!(reindex(CHANNEL_B_ID, "beta", "ja-JP").await?.absent, 1);
    assert!(stored(CHANNEL_B_ID, "ja-JP").await?.is_none());
    assert_eq!(reindex(CHANNEL_B_ID, "beta", "en").await?.present, 1);

    use rustok_search::product_channel_projection::{
        ProductChannelProjectionScope, reindex_product_channel_batch,
    };
    let scope = ProductChannelProjectionScope {
        tenant_id: TENANT_ID,
        channel_id: CHANNEL_B_ID,
        channel_slug: "beta".into(),
        locale: "en".into(),
    };
    let fault = reindex_product_channel_batch(
        &database.work,
        &scope,
        &[PRODUCT_A_ID, PRODUCT_B_ID],
        |_, product_id| {
            Box::pin(async move {
                if product_id == PRODUCT_A_ID {
                    Ok(None)
                } else {
                    Err(rustok_core::Error::External(
                        "fixture owner unavailable".into(),
                    ))
                }
            })
        },
    )
    .await;
    assert!(matches!(fault, Err(rustok_core::Error::External(_))));
    assert!(stored(CHANNEL_B_ID, "en").await?.is_some());

    // An obsolete request slug must not erase a valid copy for the UUID.
    assert_eq!(reindex(CHANNEL_B_ID, "old-beta", "en").await?.absent, 1);
    assert!(stored(CHANNEL_B_ID, "en").await?.is_some());

    // Force the concurrent remover to hold the same scope fence. A contender
    // that took its snapshot while blocked cannot restore the winning deletion.
    let winner = database.writer.begin().await?;
    let winner_pid = winner
        .query_one_raw(Statement::from_string(
            DbBackend::Postgres,
            "SELECT pg_backend_pid() AS pid",
        ))
        .await?
        .ok_or("missing fixture backend PID")?
        .try_get::<i32>("", "pid")?;
    for sql in [
        "UPDATE search_product_channel_scopes SET generation = generation + 1
         WHERE tenant_id = $1 AND channel_id = $2 AND locale = 'en'",
        "DELETE FROM search_product_channel_documents
         WHERE tenant_id = $1 AND channel_id = $2 AND locale = 'en' AND product_id = $3",
    ] {
        let mut values = vec![TENANT_ID.into(), CHANNEL_B_ID.into()];
        if sql.starts_with("DELETE") {
            values.push(PRODUCT_A_ID.into());
        }
        winner
            .execute_raw(Statement::from_sql_and_values(
                DbBackend::Postgres,
                sql,
                values,
            ))
            .await?;
    }
    let contender_db = database.work.clone();
    let contender_scope = scope.clone();
    let contender = tokio::spawn(async move {
        reindex_product_channel_batch(&contender_db, &contender_scope, &[PRODUCT_A_ID], |_, _| {
            Box::pin(async { panic!("a stale contender must fail before reading the owner") })
        })
        .await
    });
    tokio::time::timeout(std::time::Duration::from_secs(5), async {
        loop {
            let row = database.control.query_one_raw(Statement::from_sql_and_values(
                DbBackend::Postgres,
                "SELECT EXISTS (SELECT 1 FROM pg_stat_activity
                   WHERE datname = current_database() AND pid <> $1 AND $1 = ANY(pg_blocking_pids(pid))) AS waiting",
                [winner_pid.into()],
            )).await?.ok_or("missing fixture wait state")?;
            if row.try_get::<bool>("", "waiting")? {
                return Ok::<_, Box<dyn std::error::Error + Send + Sync>>(());
            }
            tokio::time::sleep(std::time::Duration::from_millis(20)).await;
        }
    }).await??;
    winner.commit().await?;
    use rustok_core::resilience::retry::PostgresTransactionConflict;
    let conflict = contender
        .await?
        .expect_err("concurrent refresh requires a fresh snapshot");
    assert!(matches!(conflict, rustok_core::Error::Database(error)
        if PostgresTransactionConflict::classify(DbBackend::Postgres, &error)
            == Some(PostgresTransactionConflict::Serialization)));
    assert!(stored(CHANNEL_B_ID, "en").await?.is_none());
    assert_eq!(reindex(CHANNEL_B_ID, "beta", "en").await?.present, 1);

    let owner_snapshot = database
        .query
        .begin_with_config(
            Some(IsolationLevel::RepeatableRead),
            Some(AccessMode::ReadOnly),
        )
        .await?;
    // Pin the Product snapshot before changing Channel on a different connection.
    assert_eq!(
        axis_catalog
            .read_search_axis_witnesses_in(&owner_snapshot, &channel_scope, Some("alpha"))
            .await?
            .len(),
        1
    );
    channel_owner
        .set_channel_active(TENANT_ID, CHANNEL_A_ID, false)
        .await?;
    let mut named_keys = BTreeSet::new();
    for (id, channel, expected_stock, expected_price, locale) in [
        (CHANNEL_A_ID, "alpha", true, "19", "en"),
        (CHANNEL_A_ID, "alpha", true, "19", "fr"),
        (CHANNEL_B_ID, "beta", false, "25", "en"),
        (CHANNEL_B_ID, "beta", false, "25", "fr"),
    ] {
        let mut request = context(TENANT_ID).with_channel(channel);
        request.locale = locale.into();
        let copy = axis_catalog
            .project_channel_search_copy_in(
                &owner_snapshot,
                &*module_read,
                request,
                PRODUCT_A_ID,
                id,
            )
            .await?
            .ok_or("named-channel Product copy should be eligible")?;
        assert_eq!((copy.channel_id(), copy.channel_slug()), (id, channel));
        let document = copy.document();
        assert!(named_keys.insert(document.document_key.clone()));
        assert_eq!(
            document.document_key,
            format!("commerce:product-channel:{TENANT_ID}:{PRODUCT_A_ID}:{id}:{locale}")
        );
        assert_eq!(document.locale, locale);
        assert!(!document.is_public);
        if locale == "fr" {
            assert_eq!(document.title, "Localized Product A");
        }
        let sku = document.payload["variant_commerce"]
            .as_array()
            .unwrap()
            .iter()
            .find(|sku| sku["variant_id"] == serde_json::json!(VARIANT_A_ID))
            .ok_or("missing SKU in channel-specific document")?;
        assert_eq!(sku["has_channel_stock"], expected_stock);
        let amount: rust_decimal::Decimal =
            serde_json::from_value(sku["channel_base_prices"][0]["amount"].clone())?;
        assert_eq!(amount.normalize().to_string(), expected_price);
    }
    let mut absent_locale = context(TENANT_ID).with_channel("beta");
    absent_locale.locale = "ja-JP".into(); // Only "ja" exists; no translated copy may be fabricated.
    assert!(
        axis_catalog
            .project_channel_search_copy_in(
                &owner_snapshot,
                &*module_read,
                absent_locale,
                PRODUCT_A_ID,
                CHANNEL_B_ID,
            )
            .await?
            .is_none()
    );
    owner_snapshot.rollback().await?;

    let latest_snapshot = database
        .query
        .begin_with_config(
            Some(IsolationLevel::RepeatableRead),
            Some(AccessMode::ReadOnly),
        )
        .await?;
    assert!(
        module_read
            .is_active_identity_in(
                &latest_snapshot,
                context(TENANT_ID),
                module(CHANNEL_B_ID, "beta")
            )
            .await?
    );
    assert_eq!(
        module_read
            .current_active_channel_slug_in(&latest_snapshot, context(TENANT_ID), CHANNEL_B_ID, 1)
            .await?
            .as_deref(),
        Some("beta")
    );
    assert_eq!(
        module_read
            .current_active_channel_slug_in(&latest_snapshot, context(TENANT_ID), CHANNEL_A_ID, 1)
            .await?,
        None
    );
    assert_eq!(
        module_read
            .current_active_channel_slug_in(
                &latest_snapshot,
                context(TENANT_ID),
                CHANNEL_B_ID,
                i64::MAX as u64
            )
            .await
            .unwrap_err()
            .kind,
        PortErrorKind::Unavailable
    );
    for (tenant, id, slug) in [
        (TENANT_ID, CHANNEL_A_ID, "alpha"),     // Inactive channel.
        (TENANT_ID, CHANNEL_B_ID, "alpha"),     // Foreign slug for this ID.
        (Uuid::new_v4(), CHANNEL_B_ID, "beta"), // Foreign tenant.
    ] {
        assert!(
            axis_catalog
                .project_channel_search_copy_in(
                    &latest_snapshot,
                    &*module_read,
                    context(tenant).with_channel(slug),
                    PRODUCT_A_ID,
                    id,
                )
                .await?
                .is_none()
        );
    }
    let mut ungranted = context(TENANT_ID);
    ungranted.claims.clear();
    assert_eq!(
        module_read
            .is_active_identity_in(&latest_snapshot, ungranted, module(CHANNEL_B_ID, "beta"))
            .await
            .expect_err("Channel accepts only the granted service")
            .kind,
        PortErrorKind::Forbidden,
    );
    let mut unbounded = context(TENANT_ID);
    unbounded.deadline_ms = None;
    assert_eq!(
        module_read
            .is_active_identity_in(&latest_snapshot, unbounded, module(CHANNEL_B_ID, "beta"))
            .await
            .expect_err("Channel requires a bounded deadline")
            .kind,
        PortErrorKind::Timeout,
    );
    latest_snapshot.rollback().await?;
    for _ in 0..2 {
        assert_eq!(reindex(CHANNEL_A_ID, "alpha", "en").await?.absent, 1);
        assert!(stored(CHANNEL_A_ID, "en").await?.is_none());
    }
    assert!(stored(CHANNEL_A_ID, "fr").await?.is_some());
    assert!(stored(CHANNEL_B_ID, "en").await?.is_some());
    channel_owner
        .set_channel_active(TENANT_ID, CHANNEL_B_ID, false)
        .await?;
    let latest_snapshot = database
        .query
        .begin_with_config(
            Some(IsolationLevel::RepeatableRead),
            Some(AccessMode::ReadOnly),
        )
        .await?;
    assert!(
        !module_read
            .is_active_identity_in(
                &latest_snapshot,
                context(TENANT_ID),
                module(CHANNEL_B_ID, "beta")
            )
            .await?
    );
    latest_snapshot.rollback().await?;
    channel_owner
        .set_channel_active(TENANT_ID, CHANNEL_B_ID, true)
        .await?;

    database.writer.execute_unprepared(&format!(r#"
        UPDATE products SET metadata = '{{"channel_visibility":{{"allowed_channel_slugs":["alpha"]}}}}'::jsonb
            WHERE tenant_id = '{TENANT_ID}' AND id = '{PRODUCT_A_ID}';
    "#)).await?;
    let owner_snapshot = database.query.begin().await?;
    assert!(
        axis_catalog
            .read_search_axis_witnesses_in(&owner_snapshot, &channel_scope, Some("alpha"))
            .await?
            .contains_key(&PRODUCT_A_ID)
    );
    assert!(
        axis_catalog
            .read_search_axis_witnesses_in(&owner_snapshot, &channel_scope, Some("beta"))
            .await?
            .is_empty()
    );
    assert!(
        axis_catalog
            .project_channel_search_copy_in(
                &owner_snapshot,
                &*module_read,
                context(TENANT_ID).with_channel("beta"),
                PRODUCT_A_ID,
                CHANNEL_B_ID,
            )
            .await?
            .is_none()
    ); // Channel is active; Product's own allowlist still denies this document.
    owner_snapshot.rollback().await?;
    assert_eq!(reindex(CHANNEL_B_ID, "beta", "en").await?.absent, 1);
    assert!(stored(CHANNEL_B_ID, "en").await?.is_none());
    assert!(stored(CHANNEL_B_ID, "fr").await?.is_some());
    database
        .writer
        .execute_unprepared(&format!(
            r#"
        UPDATE products SET metadata = '{{}}'::jsonb
            WHERE tenant_id = '{TENANT_ID}' AND id = '{PRODUCT_A_ID}';
        UPDATE stock_locations SET metadata = '{{}}'::jsonb
            WHERE tenant_id = '{TENANT_ID}' AND id = '{location}';
    "#
        ))
        .await?;
    database
        .writer
        .execute_raw(Statement::from_sql_and_values(
            DbBackend::Postgres,
            "DELETE FROM search_documents WHERE tenant_id = $1 AND document_key = $2",
            [
                TENANT_ID.into(),
                format!("commerce:product:{PRODUCT_B_ID}:en").into(),
            ],
        ))
        .await?;
    assert!(matches!(
        search_catalog_axes(&engine, &axis_catalog, query.clone(), &admitted, &[]).await
            .expect_err("a visible candidate with missing projection must not become a false exact count")
            .downcast_ref::<rustok_core::Error>(),
        Some(rustok_core::Error::External(message)) if message.contains("SKU projection is stale or incomplete")
    ));
    handler.handle(&rebuild).await?;
    assert_eq!(
        search_catalog_axes(
            &engine,
            &axis_catalog,
            query.clone(),
            &admitted,
            &blue_small
        )
        .await?
        .total,
        1
    );
    let coverage =
        rustok_search::SearchDiagnosticsService::snapshot(&database.query, TENANT_ID, &extensions)
            .await?;
    assert_eq!(
        (
            coverage.product_documents,
            coverage.missing_documents,
            coverage.orphaned_documents
        ),
        (18, 0, 0)
    );
    let named_rows = database
        .query
        .query_one_raw(Statement::from_sql_and_values(
            DbBackend::Postgres,
            "SELECT count(*) AS copies FROM search_documents
         WHERE tenant_id = $1 AND document_key LIKE 'commerce:product-channel:%'",
            [TENANT_ID.into()],
        ))
        .await?
        .ok_or("missing Search count")?;
    assert_eq!(named_rows.try_get::<i64>("", "copies")?, 0);
    assert!(stored(CHANNEL_A_ID, "fr").await?.is_some());
    assert!(stored(CHANNEL_B_ID, "fr").await?.is_some());

    // Add enough Beta-only Products to cross the 16-ID owner page boundary.
    let late = Uuid::from_u128(0x816);
    let late_axis = Uuid::from_u128(820);
    let late_value = Uuid::from_u128(821);
    database
        .writer
        .execute_unprepared(&format!(
            r#"
        WITH extras AS (
            INSERT INTO products (id, tenant_id, status, published_at, metadata)
            SELECT ('00000000-0000-0000-0000-' || lpad(n::text, 12, '0'))::uuid,
                   '{TENANT_ID}', 'active', now(),
                   '{{"channel_visibility":{{"allowed_channel_slugs":["beta"]}}}}'::jsonb
            FROM generate_series(800, 816) n
            RETURNING id, tenant_id
        )
        INSERT INTO product_translations (id, tenant_id, product_id, locale, title, handle)
        SELECT gen_random_uuid(), tenant_id, id, 'en',
               CASE WHEN id = '{late}' THEN 'Page boundary product specialneedle'
                    ELSE 'Page boundary product' END, id::text
        FROM extras;
        INSERT INTO product_variants (id, product_id, tenant_id, sku)
        SELECT gen_random_uuid(), id, tenant_id, id::text FROM products
        WHERE tenant_id = '{TENANT_ID}'
          AND id BETWEEN '00000000-0000-0000-0000-000000000800'
                     AND '00000000-0000-0000-0000-000000000816';
        BEGIN;
        UPDATE products SET primary_category_id = '{category}' WHERE id = '{late}';
        INSERT INTO product_variant_axes (id, tenant_id, product_id, attribute_id, position)
            VALUES ('{late_axis}', '{TENANT_ID}', '{late}', '{color}', 0);
        INSERT INTO product_variant_axis_values (id, tenant_id, axis_id, option_id, position)
            VALUES (gen_random_uuid(), '{TENANT_ID}', '{late_axis}', '{red}', 0);
        INSERT INTO product_variant_attribute_values (id, tenant_id, variant_id, attribute_id)
            SELECT '{late_value}', '{TENANT_ID}', id, '{color}'
            FROM product_variants WHERE product_id = '{late}';
        INSERT INTO product_variant_attribute_value_options (tenant_id, value_id, option_id)
            VALUES ('{TENANT_ID}', '{late_value}', '{red}');
        COMMIT;
    "#
        ))
        .await?;
    let rebuild_named = |slug: &str, locale: &str| {
        let mut request = context(TENANT_ID).with_channel(slug);
        request.locale = locale.into();
        rustok_distribution::product_search::rebuild_named_product_search_scope(
            &database.work,
            axis_catalog.clone(),
            module_read.clone(),
            request,
            CHANNEL_B_ID,
        )
    };
    let beta_en_count = || async {
        let row = database
            .query
            .query_one_raw(Statement::from_sql_and_values(
                DbBackend::Postgres,
                "SELECT count(*) AS copies FROM search_product_channel_documents
             WHERE tenant_id = $1 AND channel_id = $2 AND locale = 'en'",
                [TENANT_ID.into(), CHANNEL_B_ID.into()],
            ))
            .await?
            .ok_or("missing Beta document count")?;
        Ok::<_, Box<dyn std::error::Error + Send + Sync>>(row.try_get::<i64>("", "copies")?)
    };
    let pilot_scope = rustok_search::product_channel_projection::ProductChannelProjectionScope {
        tenant_id: TENANT_ID,
        channel_id: CHANNEL_B_ID,
        channel_slug: "beta".into(),
        locale: "en".into(),
    };
    use rustok_distribution::product_search::{
        ProductCatalogPilotEnrollment, configure_product_catalog_pilot,
    };
    use rustok_search::product_channel_projection::{
        NamedProductSearchEventListener, is_product_channel_scope_enrolled,
    };
    use rustok_search::storefront_product_catalog::SharedStorefrontProductCatalogSearch;
    let mut host_pilot = ModuleRuntimeExtensions::default();
    let mut public_audience = rustok_search::SearchAudienceRegistry::new();
    public_audience.declare_public("commerce")?;
    host_pilot.insert(public_audience);
    host_pilot.insert(Some(module_read.clone()));
    assert!(
        configure_product_catalog_pilot(&mut host_pilot, &database.work, pilot_scope.clone())
            .is_err()
    );
    host_pilot.insert(
        extensions
            .get::<ProductCatalogReadRuntime>()
            .unwrap()
            .clone(),
    );
    // Explicit native withdrawal must win even over a legacy bare Channel provider.
    host_pilot.insert(module_read.clone());
    host_pilot.insert(
        None::<
            Arc<
                dyn rustok_channel_ports::ChannelActiveIdentityTransactionReadPort<
                        sea_orm::DatabaseTransaction,
                    >,
            >,
        >,
    );
    assert!(
        configure_product_catalog_pilot(&mut host_pilot, &database.work, pilot_scope.clone())
            .is_err()
    );
    host_pilot.insert(Some(module_read.clone()));
    configure_product_catalog_pilot(&mut host_pilot, &database.work, pilot_scope.clone())?;
    assert!(host_pilot.contains::<NamedProductSearchEventListener>());
    assert!(
        configure_product_catalog_pilot(&mut host_pilot, &database.work, pilot_scope.clone())
            .is_err()
    );
    let enrollment = host_pilot
        .get::<Arc<ProductCatalogPilotEnrollment>>()
        .unwrap();
    assert!(!is_product_channel_scope_enrolled(&database.query, &pilot_scope).await?);
    enrollment.ensure_enrolled().await?;
    assert!(is_product_channel_scope_enrolled(&database.query, &pilot_scope).await?);
    let generation = || async {
        let row = database.query.query_one_raw(Statement::from_sql_and_values(
            DbBackend::Postgres, "SELECT generation FROM search_product_channel_scopes WHERE tenant_id = $1 AND channel_id = $2 AND locale = 'en'",
            [TENANT_ID.into(), CHANNEL_B_ID.into()],
        )).await?.ok_or("missing Beta generation")?;
        Ok::<_, Box<dyn std::error::Error + Send + Sync>>(row.try_get::<i64>("", "generation")?)
    };
    let first_generation = generation().await?;
    enrollment.ensure_enrolled().await?;
    assert_eq!(generation().await?, first_generation);
    let provider = host_pilot
        .get::<SharedStorefrontProductCatalogSearch>()
        .unwrap()
        .clone();
    assert_eq!(beta_en_count().await?, 19);
    let complete_budgeted = |terms: &str, offset, limit, commerce, candidates| {
        search_named_product_catalog(
            &engine,
            rustok_distribution::product_search::NamedProductSearchBinding::new(
                axis_catalog.clone(),
                Some(rustok_product::in_process_product_variant_pricing_reference_port()),
            ),
            module_read.clone(),
            context(TENANT_ID)
                .with_channel("beta")
                .with_deadline(std::time::Duration::from_secs(10)),
            CHANNEL_B_ID,
            NamedProductSearchInput {
                query: SearchQuery {
                    channel_id: Some(CHANNEL_B_ID),
                    query: terms.into(),
                    original_query: terms.into(),
                    offset,
                    limit,
                    sort_attribute_code: None,
                    ..query.clone()
                },
                candidates,
                axis_pairs: vec![],
                facet_axes: vec![color],
            },
            commerce,
        )
    };
    let complete_with = |terms: &str, offset, limit, commerce| {
        complete_budgeted(
            terms,
            offset,
            limit,
            commerce,
            NamedProductSearchCandidates::CompleteScope,
        )
    };
    let complete = |terms: &str, offset, limit| {
        complete_with(terms, offset, limit, NamedProductCommerceFilter::default())
    };
    use rustok_distribution::product_search::{
        ProductSearchPilotQuery, StorefrontProductSearchUnavailable, search_pilot_product_catalog,
        search_storefront_product_pilot,
    };
    let pilot_request = rustok_api::RequestContext {
        tenant_id: TENANT_ID,
        user_id: None,
        channel_id: Some(CHANNEL_B_ID),
        channel_slug: Some("beta".into()),
        channel_resolution_source: None,
        locale: "en".into(),
        correlation_id: "named-search-pilot".into(),
    };
    let pilot_input = |text: &str, offset| ProductSearchPilotQuery {
        text: text.into(),
        offset,
        limit: 1,
        axis_pairs: vec![],
        facet_axes: vec![color],
        in_stock_only: false,
        base_price: None,
    };
    let mut registry = rustok_search::SearchAudienceRegistry::new();
    registry.declare_public("commerce")?;
    let storefront = |registry: Option<&rustok_search::SearchAudienceRegistry>, text, offset| {
        let registry = registry.cloned();
        let input = pilot_input(text, offset);
        let engine = &engine;
        let channel = module_read.clone();
        let catalog = axis_catalog.clone();
        let scope = &pilot_scope;
        let request = &pilot_request;
        async move {
            search_storefront_product_pilot(
                engine,
                catalog,
                channel,
                registry.as_ref(),
                Some(scope),
                request,
                input,
            )
            .await
        }
    };
    let pilot = |enabled: bool, request: rustok_api::RequestContext, text: &str, offset| {
        let scope = enabled.then_some(&pilot_scope);
        let engine = &engine;
        let axis_catalog = axis_catalog.clone();
        let module_read = module_read.clone();
        let input = pilot_input(text, offset);
        async move {
            search_pilot_product_catalog(engine, axis_catalog, module_read, scope, &request, input)
                .await
        }
    };
    let denied = |result| {
        matches!(
            result,
            Err(NamedProductSearchError::Other(
                rustok_core::Error::Forbidden(_)
            ))
        )
    };
    assert!(denied(
        pilot(false, pilot_request.clone(), "specialneedle", 0).await
    ));
    for rejected in [
        rustok_api::RequestContext {
            tenant_id: Uuid::new_v4(),
            ..pilot_request.clone()
        },
        rustok_api::RequestContext {
            channel_id: Some(CHANNEL_A_ID),
            ..pilot_request.clone()
        },
        rustok_api::RequestContext {
            channel_slug: Some("former-beta".into()),
            ..pilot_request.clone()
        },
        rustok_api::RequestContext {
            channel_slug: None,
            ..pilot_request.clone()
        },
        rustok_api::RequestContext {
            locale: "fr".into(),
            ..pilot_request.clone()
        },
    ] {
        assert!(denied(pilot(true, rejected, "specialneedle", 0).await));
    }
    let rehearsal = pilot(true, pilot_request.clone(), "specialneedle", 0).await?;
    assert_eq!((rehearsal.total, rehearsal.items[0].id), (1, late));
    assert_eq!(axis_buckets(&rehearsal, color), BTreeSet::from([(red, 1)]));
    assert_eq!(
        pilot(true, pilot_request.clone(), "not-in-the-catalog", 0)
            .await?
            .total,
        0
    );

    assert!(matches!(
        storefront(None, "specialneedle", 0).await,
        Err(StorefrontProductSearchUnavailable)
    ));
    let safe = storefront(Some(&registry), "specialneedle", 0)
        .await
        .map_err(|error| std::io::Error::other(format!("storefront pilot hit: {error}")))?;
    assert_eq!((safe.total, safe.items[0].id), (1, late));
    assert_eq!(safe.items[0].url, format!("/store/products/{late}"));
    assert_eq!(safe.axis_facets.len(), 1);
    assert_eq!(safe.axis_facets[0].name, format!("axis:{color}"));
    assert_eq!(safe.axis_facets[0].buckets[0].value, red.to_string());
    assert_eq!(safe.axis_facets[0].buckets[0].count, 1);
    let serialized = serde_json::to_value(safe)?;
    assert_eq!(serialized["items"][0].as_object().unwrap().len(), 3);
    assert_eq!(
        storefront(Some(&registry), "not-in-the-catalog", 0)
            .await?
            .total,
        0
    );

    // Exercise the actual GraphQL field with the composed PostgreSQL provider.
    // Supply the same effective module policy port used by a serving host.
    use async_graphql::{EmptyMutation, EmptySubscription, Schema};
    use rustok_api::module_policy::{
        ModuleEffectivePolicyReader, ModuleEffectivePolicyReaderError,
        SharedModuleEffectivePolicyReader,
    };
    use rustok_search::graphql::SearchQueryRoot;
    struct PilotTestPolicy(bool);
    #[async_trait::async_trait]
    impl ModuleEffectivePolicyReader for PilotTestPolicy {
        async fn resolve(
            &self,
            tenant_id: Uuid,
        ) -> Result<rustok_api::ModuleEffectivePolicyView, ModuleEffectivePolicyReaderError>
        {
            assert_eq!(tenant_id, TENANT_ID);
            Ok(rustok_api::ModuleEffectivePolicyView {
                policy_revision: "catalog-test".into(),
                // The storefront Search surface explicitly requires these three
                // selected modules, not just the Search owner's policy decision.
                decisions: ["search", "commerce", "product"]
                    .into_iter()
                    .map(|slug| rustok_api::ModuleEffectivePolicyDecisionView {
                        module_slug: slug.into(),
                        enabled: self.0,
                        selection_source: if self.0 {
                            rustok_api::ModuleEffectivePolicySelectionSource::ManifestDefault
                        } else {
                            rustok_api::ModuleEffectivePolicySelectionSource::Disabled
                        },
                        policy_revision: "catalog-test".into(),
                        denial_reasons: vec![],
                    })
                    .collect(),
            })
        }
    }
    struct PilotTestLimiter(bool);
    #[async_trait::async_trait]
    impl rustok_search::storefront_rate_limit::SearchRateLimiter for PilotTestLimiter {
        fn namespace(&self) -> &str {
            "search-catalog-test"
        }

        async fn check_rate_limit(
            &self,
            key: &str,
        ) -> Result<(), rustok_search::storefront_rate_limit::SearchRateLimitError> {
            assert_eq!(
                key,
                format!("tenant:{TENANT_ID}:storefront_search:anonymous")
            );
            use rustok_search::storefront_rate_limit::{
                SearchRateLimitError, SearchRateLimitExceeded,
            };
            if self.0 {
                Ok(())
            } else {
                Err(SearchRateLimitError::Exceeded(SearchRateLimitExceeded {
                    limit: 1,
                    retry_after: 5,
                }))
            }
        }
    }
    let pilot_tenant = rustok_api::TenantContext {
        id: TENANT_ID,
        name: "Catalog".into(),
        slug: "catalog".into(),
        domain: None,
        settings: serde_json::json!({}),
        default_locale: "en".into(),
        is_active: true,
    };
    let native_host = rustok_api::HostRuntimeContext::new(database.query.clone())
        .with_shared_value(provider.clone())
        .with_shared_value(SharedModuleEffectivePolicyReader(Arc::new(
            PilotTestPolicy(true),
        )))
        .with_shared_value(
            rustok_search::storefront_rate_limit::SearchRateLimiterHandle(Arc::new(
                PilotTestLimiter(true),
            )),
        )
        .with_shared_value(registry.clone());
    let native = |terms: &str, offset| {
        let input = rustok_search::storefront_product_catalog::normalize_catalog_query(
            terms.into(),
            Some(12),
            Some(offset),
            vec![],
            vec![color.to_string()],
            false,
        )
        .unwrap();
        rustok_search::storefront_product_catalog::execute_native_catalog_search(
            &native_host,
            &pilot_tenant,
            &pilot_request,
            None,
            input,
        )
    };
    let graphql = |installed: bool, enabled: bool, quota: Option<bool>| {
        let mut extensions = rustok_core::ModuleRuntimeExtensions::default();
        if installed {
            extensions.insert(provider.clone());
        }
        let host = rustok_api::HostRuntimeContext::new(database.query.clone()).with_shared_value(
            SharedModuleEffectivePolicyReader(Arc::new(PilotTestPolicy(enabled))),
        );
        let mut schema = Schema::build(SearchQueryRoot, EmptyMutation, EmptySubscription)
            .data(Arc::new(extensions))
            .data(rustok_api::graphql::GraphqlRuntimeInputs::new(host))
            .data(registry.clone())
            .data(pilot_tenant.clone())
            .data(pilot_request.clone());
        if let Some(allow) = quota {
            schema = schema.data(
                rustok_search::storefront_rate_limit::SearchRateLimiterHandle(Arc::new(
                    PilotTestLimiter(allow),
                )),
            );
        }
        schema.finish()
    };
    let catalog_operation = |text: &str, offset| {
        format!(
            r#"{{ storefrontProductCatalogSearch(input: {{query: "{text}", offset: {offset}, facetAxes: ["{color}"]}}) {{
            total items {{ id title url }} axisFacets {{ name buckets {{ value count }} }}
        }} }}"#
        )
    };
    let no_partial = |scenario: &str, response: async_graphql::Response| {
        assert_eq!(response.errors.len(), 1, "{scenario}: {:?}", response.data);
        assert!(response.data.into_json().unwrap()["storefrontProductCatalogSearch"].is_null());
    };
    no_partial(
        "provider absent",
        graphql(false, true, Some(true))
            .execute(catalog_operation("specialneedle", 0))
            .await,
    );
    no_partial(
        "module disabled",
        graphql(true, false, Some(true))
            .execute(catalog_operation("specialneedle", 0))
            .await,
    );
    no_partial(
        "limiter absent",
        graphql(true, true, None)
            .execute(catalog_operation("specialneedle", 0))
            .await,
    );
    no_partial(
        "quota exceeded",
        graphql(true, true, Some(false))
            .execute(catalog_operation("specialneedle", 0))
            .await,
    );
    let catalog_schema = graphql(true, true, Some(true));
    let response = catalog_schema
        .execute(catalog_operation("specialneedle", 0))
        .await;
    assert!(response.errors.is_empty(), "{:?}", response.errors);
    let data = response.data.into_json()?;
    let page = &data["storefrontProductCatalogSearch"];
    assert_eq!(page["total"], 1);
    assert_eq!(page["items"][0]["id"], late.to_string());
    assert_eq!(page["items"][0]["url"], format!("/store/products/{late}"));
    assert_eq!(
        page["axisFacets"][0]["buckets"][0]["value"],
        red.to_string()
    );
    assert_eq!(page["axisFacets"][0]["buckets"][0]["count"], 1);
    let native_page = native("specialneedle", 0)
        .await
        .map_err(|error| std::io::Error::other(format!("composed native hit: {error}")))?;
    assert_eq!(native_page.total, page["total"].as_u64().unwrap());
    assert_eq!(native_page.items[0].id.to_string(), page["items"][0]["id"]);
    assert_eq!(native_page.items[0].url, page["items"][0]["url"]);
    assert_eq!(
        native_page.axis_facets[0].buckets[0].value,
        page["axisFacets"][0]["buckets"][0]["value"]
    );
    assert_eq!(
        native("not-in-the-catalog", 0)
            .await
            .map_err(|error| std::io::Error::other(format!("composed native zero: {error}")))?
            .total,
        0
    );
    let response = catalog_schema
        .execute(catalog_operation("not-in-the-catalog", 0))
        .await;
    assert!(response.errors.is_empty(), "{:?}", response.errors);
    assert_eq!(
        response.data.into_json()?["storefrontProductCatalogSearch"]["total"],
        0
    );
    no_partial(
        "negative offset",
        catalog_schema
            .execute(catalog_operation("specialneedle", -1))
            .await,
    );

    let unique = complete("specialneedle", 0, 1).await?;
    assert_eq!(unique.total, 1);
    assert_eq!(unique.items[0].id, late);
    assert_eq!(axis_buckets(&unique, color), BTreeSet::from([(red, 1)]));
    let page = complete("boundary", 0, 50).await?;
    assert_eq!((page.total, page.items.len()), (17, 17));
    assert_eq!(axis_buckets(&page, color), BTreeSet::from([(red, 1)]));
    for (offset, index) in [(0, 0), (1, 1), (16, 16)] {
        let partial = complete("boundary", offset, 1).await?;
        assert_eq!(partial.total, 17);
        assert_eq!(partial.items[0].id, page.items[index].id);
        assert_eq!(axis_buckets(&partial, color), axis_buckets(&page, color));
    }
    assert!(complete("boundary", 17, 1).await?.items.is_empty());

    // A deep copy-only change is not an owner revision or an identity change.
    // Even a query with no matching text must refuse the corrupted corpus.
    for (path, changed) in [
        ("{payload,variant_commerce,0,has_channel_stock}", "true"),
        // PostgreSQL JSONB considers 1 and 1.0 equal; the canonical Rust check does not.
        ("{payload,variant_count}", "1.0"),
        ("{facets,unexpected_bucket}", "1"),
        ("{subtitle}", "\"unexpected\""),
    ] {
        let change = database
            .writer
            .execute_raw(Statement::from_sql_and_values(
                DbBackend::Postgres,
                "UPDATE search_product_channel_documents
             SET document = jsonb_set(document, $4::text::text[], $5::text::jsonb)
             WHERE tenant_id = $1 AND channel_id = $2 AND locale = 'en' AND product_id = $3",
                [
                    TENANT_ID.into(),
                    CHANNEL_B_ID.into(),
                    late.into(),
                    path.into(),
                    changed.into(),
                ],
            ))
            .await?;
        assert_eq!(change.rows_affected(), 1);
        assert!(matches!(
            complete("not-in-the-catalog", 0, 1).await,
            Err(NamedProductSearchError::ProjectionNotCurrent)
        ));
        assert_eq!(
            rustok_distribution::product_search::reindex_named_product_search_batch(
                &database.work,
                axis_catalog.clone(),
                module_read.clone(),
                context(TENANT_ID).with_channel("beta"),
                CHANNEL_B_ID,
                &[late],
            )
            .await?
            .present,
            1
        );
    }
    assert_eq!(complete("not-in-the-catalog", 0, 1).await?.total, 0);

    // A late missing copy must fail closed, even when other rows look current.
    database
        .writer
        .execute_raw(Statement::from_sql_and_values(
            DbBackend::Postgres,
            "DELETE FROM search_product_channel_documents
         WHERE tenant_id = $1 AND channel_id = $2 AND locale = 'en' AND product_id = $3",
            [TENANT_ID.into(), CHANNEL_B_ID.into(), late.into()],
        ))
        .await?;
    assert!(matches!(
        complete("specialneedle", 0, 1).await,
        Err(NamedProductSearchError::ProjectionNotCurrent)
    ));
    assert!(matches!(
        pilot(true, pilot_request.clone(), "specialneedle", 0).await,
        Err(NamedProductSearchError::ProjectionNotCurrent)
    ));
    assert!(matches!(
        storefront(Some(&registry), "specialneedle", 0).await,
        Err(StorefrontProductSearchUnavailable)
    ));
    no_partial(
        "missing copy",
        catalog_schema
            .execute(catalog_operation("specialneedle", 0))
            .await,
    );
    assert!(matches!(
        native("specialneedle", 0).await,
        Err(StorefrontProductSearchUnavailable)
    ));
    assert_eq!(
        rustok_distribution::product_search::reindex_named_product_search_batch(
            &database.work,
            axis_catalog.clone(),
            module_read.clone(),
            context(TENANT_ID).with_channel("beta"),
            CHANNEL_B_ID,
            &[late],
        )
        .await?
        .present,
        1
    );

    // Put the only matching SKU and its Price in the second Product admission
    // batch. Fillers also participate in the global count for a broader query.
    let filler_count = fixture.filler_count();
    let filler_start = if load_probe { 1600 } else { 600 };
    let filler_end = filler_start + filler_count - 1;
    database.writer.execute_unprepared(&format!(r#"
        WITH filler AS (
            INSERT INTO products (id, tenant_id, status, published_at)
            SELECT ('00000000-0000-0000-0000-' || lpad(n::text, 12, '0'))::uuid,
                   '{TENANT_ID}', 'active', now() FROM generate_series({filler_start}, {filler_end}) n
            RETURNING id, tenant_id
        ), translations AS (
            INSERT INTO product_translations (id, product_id, tenant_id, locale, title, handle)
            SELECT gen_random_uuid(), id, tenant_id, 'en', 'Page boundary bulk product', id::text
            FROM filler
        )
        INSERT INTO product_variants (id, product_id, tenant_id, sku)
        SELECT gen_random_uuid(), id, tenant_id, id::text FROM filler;
        INSERT INTO prices (id, variant_id, currency_code, amount, amount_decimal)
        SELECT gen_random_uuid(), id, 'USD', 300, 3 FROM product_variants
        WHERE tenant_id = '{TENANT_ID}' AND product_id = '{late}';
    "#)).await?;
    let [alpha_stock, beta_stock, late_item] = std::array::from_fn(|_| Uuid::new_v4());
    if !load_probe {
        database.writer.execute_unprepared(&format!(r#"
            INSERT INTO stock_locations (id, tenant_id, metadata) VALUES
                ('{alpha_stock}', '{TENANT_ID}', '{{"channel_visibility":{{"allowed_channel_slugs":["alpha"]}}}}'::jsonb),
                ('{beta_stock}', '{TENANT_ID}', '{{"channel_visibility":{{"allowed_channel_slugs":["beta"]}}}}'::jsonb);
            INSERT INTO inventory_items (id, variant_id)
            SELECT '{late_item}', id FROM product_variants
            WHERE tenant_id = '{TENANT_ID}' AND product_id = '{late}';
            INSERT INTO inventory_levels (id, inventory_item_id, location_id, stocked_quantity) VALUES
                (gen_random_uuid(), '{late_item}', '{alpha_stock}', 9),
                (gen_random_uuid(), '{late_item}', '{beta_stock}', 2);
        "#)).await?;
    }
    if fixture.is_dense() {
        seed_dense_search_load_fields(
            database,
            category,
            late,
            filler_start..=filler_end,
            if fixture == SearchCatalogFixture::ExtendedDenseLoad {
                128
            } else {
                64
            },
        )
        .await?;
    }
    let rebuild_started = std::time::Instant::now();
    assert_eq!(
        rebuild_named("beta", "en").await?.present,
        (19 + filler_count) as usize
    );
    if fixture.is_dense() {
        #[allow(clippy::print_stderr)]
        {
            eprintln!(
                "dense named Search rebuild: {} products, elapsed_ms={}",
                19 + filler_count,
                rebuild_started.elapsed().as_millis()
            );
        }
    }
    if load_probe {
        if fixture.is_dense() {
            database
                .writer
                .execute_unprepared("ANALYZE search_product_channel_documents")
                .await?;
        }
        let mut scoped_query = query.clone();
        scoped_query.channel_id = Some(CHANNEL_B_ID);
        scoped_query.query = "boundary".into();
        scoped_query.original_query = scoped_query.query.clone();
        scoped_query.limit = 10;
        scoped_query.sort_attribute_code = None;
        return measure_named_search_load(
            database,
            axis_catalog.clone(),
            module_read.clone(),
            context(TENANT_ID)
                .with_channel("beta")
                .with_deadline(std::time::Duration::from_secs(30)),
            scoped_query,
            (color, red),
            fixture,
        )
        .await;
    }
    let global = complete("boundary", 100, 10).await?;
    assert_eq!((global.total, global.items.len()), (113, 10));
    assert_eq!(axis_buckets(&global, color), BTreeSet::from([(red, 1)]));
    let affordable = |in_stock_only| {
        complete_with(
            "boundary",
            0,
            1,
            NamedProductCommerceFilter {
                in_stock_only,
                price: Some(NamedProductPriceFilter::Effective {
                    region_id: None,
                    price_list_id: None,
                    quantity: 1,
                    bounds: NamedProductPriceBounds {
                        currency_code: "USD".into(),
                        minimum_minor: Some(300),
                        maximum_minor: Some(300),
                    },
                }),
            },
        )
    };
    let available = affordable(true).await?;
    assert_eq!((available.total, available.items[0].id), (1, late));
    assert_eq!(axis_buckets(&available, color), BTreeSet::from([(red, 1)]));
    // Withdrawing just Beta's location must not borrow Alpha stock, even
    // though both locations point to the same SKU in the second Search batch.
    database
        .writer
        .execute_raw(Statement::from_sql_and_values(
            DbBackend::Postgres,
            "UPDATE inventory_levels SET stocked_quantity = 0 WHERE location_id = $1",
            [beta_stock.into()],
        ))
        .await?;
    assert!(matches!(
        affordable(true).await,
        Err(NamedProductSearchError::ProjectionNotCurrent)
    ));
    assert_eq!(
        rustok_distribution::product_search::reindex_named_product_search_batch(
            &database.work,
            axis_catalog.clone(),
            module_read.clone(),
            context(TENANT_ID).with_channel("beta"),
            CHANNEL_B_ID,
            &[late],
        )
        .await?
        .present,
        1
    );
    assert_eq!(affordable(true).await?.total, 0);
    assert_eq!(affordable(false).await?.total, 1);
    let late_sku = database
        .writer
        .query_one_raw(Statement::from_sql_and_values(
            DbBackend::Postgres,
            "SELECT id FROM product_variants WHERE tenant_id = $1 AND product_id = $2",
            [TENANT_ID.into(), late.into()],
        ))
        .await?
        .ok_or("missing late SKU")?
        .try_get::<Uuid>("", "id")?;
    let txn = database.writer.begin().await?;
    assert!(matches!(
        pricing
            .load_storefront_base_prices_batch_in_tx(
                &txn,
                TENANT_ID,
                &std::collections::HashMap::from([
                    (VARIANT_A_ID, PRODUCT_A_ID),
                    (late_sku, PRODUCT_A_ID)
                ]),
                Some("beta"),
            )
            .await,
        Err(rustok_product_ports::ProductPricingFailure::Conflict(_))
    ));
    txn.rollback().await?;

    let base_exact = |currency: &str, minor| {
        complete_with(
            "boundary",
            0,
            1,
            NamedProductCommerceFilter {
                in_stock_only: false,
                price: Some(NamedProductPriceFilter::Base(NamedProductPriceBounds {
                    currency_code: currency.into(),
                    minimum_minor: Some(minor),
                    maximum_minor: Some(minor),
                })),
            },
        )
    };
    assert_eq!(base_exact("USD", 300).await?.total, 1);
    database.writer.execute_raw(Statement::from_sql_and_values(
        DbBackend::Postgres,
        "INSERT INTO prices (id, variant_id, currency_code, amount, amount_decimal, channel_id, channel_slug)
         VALUES (gen_random_uuid(), $1, 'USD', 400, 4, $2, 'beta'),
                (gen_random_uuid(), $1, 'EUR', 500, 5, NULL, NULL)",
        [late_sku.into(), CHANNEL_B_ID.into()],
    )).await?;
    assert!(matches!(
        base_exact("USD", 400).await,
        Err(NamedProductSearchError::ProjectionNotCurrent)
    ));
    assert_eq!(
        rustok_distribution::product_search::reindex_named_product_search_batch(
            &database.work,
            axis_catalog.clone(),
            module_read.clone(),
            context(TENANT_ID).with_channel("beta"),
            CHANNEL_B_ID,
            &[late],
        )
        .await?
        .present,
        1
    );
    assert_eq!(base_exact("USD", 300).await?.total, 0);
    for (currency, amount) in [("USD", 400), ("EUR", 500)] {
        let result = base_exact(currency, amount).await?;
        assert_eq!((result.total, result.items[0].id), (1, late));
    }

    // The explicit category on a different Product must not leak across the
    // batch. Do not change its primary category or its axis schema.
    let member = Uuid::from_u128(0x600);
    database
        .writer
        .execute_raw(Statement::from_sql_and_values(
            DbBackend::Postgres,
            "INSERT INTO product_categories (tenant_id, product_id, category_id, assignment_kind)
         VALUES ($1, $2, $3, 'navigation')",
            [TENANT_ID.into(), member.into(), category.into()],
        ))
        .await?;
    assert!(matches!(
        complete("boundary", 0, 1).await,
        Err(NamedProductSearchError::ProjectionNotCurrent)
    ));
    assert_eq!(
        rustok_distribution::product_search::reindex_named_product_search_batch(
            &database.work,
            axis_catalog.clone(),
            module_read.clone(),
            context(TENANT_ID).with_channel("beta"),
            CHANNEL_B_ID,
            &[member],
        )
        .await?
        .present,
        1
    );
    let category_search = || {
        search_named_product_catalog(
            &engine,
            rustok_distribution::product_search::NamedProductSearchBinding::new(
                axis_catalog.clone(),
                Some(rustok_product::in_process_product_variant_pricing_reference_port()),
            ),
            module_read.clone(),
            context(TENANT_ID)
                .with_channel("beta")
                .with_deadline(std::time::Duration::from_secs(10)),
            CHANNEL_B_ID,
            NamedProductSearchInput {
                query: SearchQuery {
                    category_ids: vec![category],
                    channel_id: Some(CHANNEL_B_ID),
                    query: "boundary".into(),
                    original_query: "boundary".into(),
                    limit: 10,
                    sort_attribute_code: None,
                    ..query.clone()
                },
                candidates: NamedProductSearchCandidates::CompleteScope,
                axis_pairs: vec![],
                facet_axes: vec![color],
            },
            NamedProductCommerceFilter::default(),
        )
    };
    let category_matches = category_search().await?;
    assert_eq!(category_matches.total, 2);
    assert_eq!(
        category_matches
            .items
            .iter()
            .map(|hit| hit.id)
            .collect::<BTreeSet<_>>(),
        BTreeSet::from([late, member])
    );
    // Same definition, different owner value IDs. The late Product's form
    // admits the field through its primary category; the other is uncategorized
    // for form resolution even though it has a navigation assignment.
    let [finish, member_finish, late_finish] = std::array::from_fn(|_| Uuid::new_v4());
    database.writer.execute_unprepared(&format!(r#"
        INSERT INTO product_attributes (id, tenant_id, code, value_type, scope, is_localized, is_filterable)
        VALUES ('{finish}', '{TENANT_ID}', 'finish', 'text', 'product', TRUE, TRUE);
        INSERT INTO category_attributes (id, tenant_id, category_id, attribute_id)
        VALUES (gen_random_uuid(), '{TENANT_ID}', '{category}', '{finish}');
        INSERT INTO product_attribute_translations (id, attribute_id, locale, label, facet_label)
        VALUES (gen_random_uuid(), '{finish}', 'en', 'Finish', 'Surface finish');
        INSERT INTO product_attribute_values (id, tenant_id, product_id, attribute_id)
        VALUES ('{member_finish}', '{TENANT_ID}', '{member}', '{finish}'),
               ('{late_finish}', '{TENANT_ID}', '{late}', '{finish}');
        INSERT INTO product_attribute_value_translations (id, value_id, locale, value_text)
        VALUES (gen_random_uuid(), '{member_finish}', 'en', 'Matte'),
               (gen_random_uuid(), '{member_finish}', 'fr', 'Mat'),
               (gen_random_uuid(), '{late_finish}', 'en', 'Gloss');
    "#)).await?;
    assert!(matches!(
        category_search().await,
        Err(NamedProductSearchError::ProjectionNotCurrent)
    ));
    let refresh_finish = |ids: &[Uuid]| {
        let catalog = axis_catalog.clone();
        let channel = module_read.clone();
        let ids = ids.to_vec();
        let database = &database.work;
        let request = context(TENANT_ID).with_channel("beta");
        async move {
            rustok_distribution::product_search::reindex_named_product_search_batch(
                database,
                catalog,
                channel,
                request,
                CHANNEL_B_ID,
                &ids,
            )
            .await
        }
    };
    let read_finishes = || async {
        let result = category_search().await?;
        assert_eq!(result.total as usize, result.items.len());
        let mut finishes = BTreeMap::new();
        for hit in result.items {
            let attributes = hit.payload["attribute_values"]
                .as_array()
                .ok_or("missing Search attribute terms")?;
            assert!(
                !attributes
                    .iter()
                    .any(|term| term["attribute_code"] == "unbound_finish")
            );
            let term = attributes
                .iter()
                .find(|term| term["attribute_code"] == "finish")
                .ok_or("missing localized Surface finish")?;
            assert_eq!(term["attribute_label"], "Surface finish");
            assert!(term["variant_id"].is_null());
            finishes.insert(
                hit.id,
                term["value_label"]
                    .as_str()
                    .ok_or("missing finish label")?
                    .to_owned(),
            );
        }
        Ok::<_, Box<dyn std::error::Error + Send + Sync>>(finishes)
    };
    assert_eq!(refresh_finish(&[member, late]).await?.present, 2);
    assert_eq!(
        read_finishes().await?,
        BTreeMap::from([(member, "Matte".to_owned()), (late, "Gloss".to_owned())])
    );
    database
        .writer
        .execute_raw(Statement::from_sql_and_values(
            DbBackend::Postgres,
            "UPDATE product_attribute_value_translations SET value_text = 'Satin'
         WHERE value_id = $1 AND locale = 'en'",
            [member_finish.into()],
        ))
        .await?;
    assert!(matches!(
        category_search().await,
        Err(NamedProductSearchError::ProjectionNotCurrent)
    ));
    assert_eq!(refresh_finish(&[member]).await?.present, 1);
    assert_eq!(
        read_finishes().await?,
        BTreeMap::from([(member, "Satin".to_owned()), (late, "Gloss".to_owned())])
    );
    // Two Products in the same owner batch now share one category form
    // but have different values and different unbound attributes.
    let companion = Uuid::from_u128(0x601);
    let [companion_finish, unbound] = std::array::from_fn(|_| Uuid::new_v4());
    database.writer.execute_unprepared(&format!(r#"
        UPDATE products SET primary_category_id = '{category}' WHERE tenant_id = '{TENANT_ID}'
           AND id IN ('{member}', '{companion}');
        INSERT INTO product_attributes (id, tenant_id, code, value_type, scope, is_filterable)
        VALUES ('{unbound}', '{TENANT_ID}', 'unbound_finish', 'text', 'product', TRUE);
        INSERT INTO product_attribute_values (id, tenant_id, product_id, attribute_id, value_text)
        VALUES ('{companion_finish}', '{TENANT_ID}', '{companion}', '{finish}', NULL),
               (gen_random_uuid(), '{TENANT_ID}', '{companion}', '{unbound}', 'Not in the category form');
        INSERT INTO product_attribute_value_translations (id, value_id, locale, value_text)
        VALUES (gen_random_uuid(), '{companion_finish}', 'en', 'Brushed');
    "#)).await?;
    assert_eq!(refresh_finish(&[member, companion]).await?.present, 2);
    assert_eq!(
        read_finishes().await?,
        BTreeMap::from([
            (member, "Satin".to_owned()),
            (companion, "Brushed".to_owned()),
            (late, "Gloss".to_owned()),
        ])
    );

    // The shared dictionary is snapshot-local. Changing only its locale
    // label invalidates all copies without editing each Product or its values.
    database
        .writer
        .execute_raw(Statement::from_sql_and_values(
            DbBackend::Postgres,
            "UPDATE product_attribute_translations SET facet_label = 'New finish label'
         WHERE attribute_id = $1 AND locale = 'en'",
            [finish.into()],
        ))
        .await?;
    assert!(matches!(
        category_search().await,
        Err(NamedProductSearchError::ProjectionNotCurrent)
    ));
    assert_eq!(refresh_finish(&[member, companion, late]).await?.present, 3);
    let relabeled = category_search().await?;
    assert_eq!((relabeled.total, relabeled.items.len()), (3, 3));
    for hit in &relabeled.items {
        let terms = hit.payload["attribute_values"]
            .as_array()
            .ok_or("missing Search attribute terms")?;
        let term = terms
            .iter()
            .find(|term| term["attribute_code"] == "finish")
            .ok_or("missing finish term after relabel")?;
        assert_eq!(term["attribute_label"], "New finish label");
    }

    // A new snapshot must see the category binding change for every Product.
    database.writer.execute_raw(Statement::from_sql_and_values(
        DbBackend::Postgres,
        "UPDATE category_attributes SET visibility_overrides = '{\"is_filterable\":false}'::jsonb
         WHERE tenant_id = $1 AND category_id = $2 AND attribute_id = $3",
        [TENANT_ID.into(), category.into(), finish.into()],
    )).await?;
    assert!(matches!(
        category_search().await,
        Err(NamedProductSearchError::ProjectionNotCurrent)
    ));
    assert_eq!(refresh_finish(&[member, companion, late]).await?.present, 3);
    let suppressed = category_search().await?;
    assert_eq!((suppressed.total, suppressed.items.len()), (3, 3));
    assert!(
        !suppressed
            .facets
            .iter()
            .any(|facet| facet.name == "attr:finish")
    );
    for hit in suppressed.items {
        let terms = hit.payload["attribute_values"]
            .as_array()
            .ok_or("missing Search attribute terms")?;
        assert!(
            !terms.iter().any(|term| term["attribute_code"] == "finish"
                || term["attribute_code"] == "unbound_finish")
        );
    }
    database.writer.execute_raw(Statement::from_sql_and_values(
        DbBackend::Postgres,
        "UPDATE product_translations SET title = 'New second batch title specialneedle' WHERE product_id = $1 AND locale = 'en'",
        [late.into()],
    )).await?;
    assert!(matches!(
        complete("boundary", 0, 1).await,
        Err(NamedProductSearchError::ProjectionNotCurrent)
    ));
    database
        .writer
        .execute_unprepared(&format!(
            r#"
        DELETE FROM products WHERE tenant_id = '{TENANT_ID}'
          AND id BETWEEN '00000000-0000-0000-0000-000000000600'
                     AND '00000000-0000-0000-0000-000000000695';
    "#
        ))
        .await?;
    assert_eq!(rebuild_named("beta", "en").await?.present, 19);

    // The tenant has 513 published, translated candidates, but 494 are
    // initially Alpha-only. They cannot spend Beta's budget or leak a match.
    let other_channel_range = format!(
        "tenant_id = '{TENANT_ID}' AND id BETWEEN \
         '00000000-0000-0000-0000-000000000900' AND '00000000-0000-0000-0000-000000001393'",
    );
    database
        .writer
        .execute_unprepared(&format!(
            r#"
        WITH overflow AS (
            INSERT INTO products (id, tenant_id, status, published_at, metadata)
            SELECT ('00000000-0000-0000-0000-' || lpad(n::text, 12, '0'))::uuid,
                   '{TENANT_ID}', 'active', now(),
                   '{{"channel_visibility":{{"allowed_channel_slugs":["alpha"]}}}}'::jsonb
            FROM generate_series(900, 1393) n
            RETURNING id, tenant_id
        )
        INSERT INTO product_translations (id, tenant_id, product_id, locale, title, handle)
        SELECT gen_random_uuid(), tenant_id, id, 'en', 'specialneedle', id::text FROM overflow;
    "#
        ))
        .await?;
    let still_exact = complete("specialneedle", 0, 1).await?;
    assert_eq!((still_exact.total, still_exact.items[0].id), (1, late));
    assert_eq!(
        axis_buckets(&still_exact, color),
        BTreeSet::from([(red, 1)])
    );

    // A live grant enters Beta immediately, making its missing copy an error
    // instead of counting only documents that happened to be indexed.
    let granted = Uuid::from_u128(0x1393);
    database
        .writer
        .execute_raw(Statement::from_sql_and_values(
            DbBackend::Postgres,
            "INSERT INTO product_variants (id, tenant_id, product_id, sku)
         VALUES (gen_random_uuid(), $1, $2, 'named-scope-grant-sku')",
            [TENANT_ID.into(), granted.into()],
        ))
        .await?;
    let set_visibility = |metadata: Value| {
        database.writer.execute_raw(Statement::from_sql_and_values(
            DbBackend::Postgres,
            "UPDATE products SET metadata = $3 WHERE tenant_id = $1 AND id = $2",
            [TENANT_ID.into(), granted.into(), metadata.into()],
        ))
    };
    set_visibility(
        serde_json::json!({"channel_visibility":{"allowed_channel_slugs":["alpha","beta"]}}),
    )
    .await?;
    assert!(matches!(
        complete("specialneedle", 0, 1).await,
        Err(NamedProductSearchError::ProjectionNotCurrent)
    ));
    assert_eq!(refresh_finish(&[granted]).await?.present, 1);
    let first = complete("specialneedle", 0, 1).await?;
    let second = complete("specialneedle", 1, 1).await?;
    assert_eq!((first.total, second.total), (2, 2));
    assert_eq!(
        BTreeSet::from([first.items[0].id, second.items[0].id]),
        BTreeSet::from([late, granted])
    );
    assert_eq!(axis_buckets(&first, color), BTreeSet::from([(red, 1)]));
    assert_eq!(axis_buckets(&second, color), axis_buckets(&first, color));
    set_visibility(serde_json::json!({"channel_visibility":{"allowed_channel_slugs":["alpha"]}}))
        .await?;
    assert_eq!(complete("specialneedle", 0, 1).await?.total, 1);
    assert_eq!(refresh_finish(&[granted]).await?.absent, 1);

    // The same 513 candidates now all qualify as visible on Beta. Retain
    // refusal at the limit rather than truncating to the first 512.
    database
        .writer
        .execute_unprepared(&format!(
            "UPDATE products SET metadata = '{{}}'::jsonb WHERE {other_channel_range}",
        ))
        .await?;
    for (terms, offset) in [("specialneedle", 0), ("not-in-the-catalog", 50)] {
        assert!(matches!(
            complete(terms, offset, 1).await,
            Err(NamedProductSearchError::ProductBudgetExceeded)
        ));
    }
    assert!(matches!(
        pilot(true, pilot_request.clone(), "not-in-the-catalog", 50).await,
        Err(NamedProductSearchError::ProductBudgetExceeded)
    ));
    assert!(matches!(
        storefront(Some(&registry), "not-in-the-catalog", 50).await,
        Err(StorefrontProductSearchUnavailable)
    ));
    no_partial(
        "product budget",
        catalog_schema
            .execute(catalog_operation("not-in-the-catalog", 50))
            .await,
    );
    assert!(matches!(
        native("not-in-the-catalog", 50).await,
        Err(StorefrontProductSearchUnavailable)
    ));
    // Simulate a first enrollment attempt for this exact over-budget scope.
    // Existing batch copies are not an enrollment proof and must survive rollback.
    let set_managed_slug = |slug: Option<String>| {
        database.writer.execute_raw(Statement::from_sql_and_values(
            DbBackend::Postgres,
            "UPDATE search_product_channel_scopes SET managed_slug = $3
         WHERE tenant_id = $1 AND channel_id = $2 AND locale = 'en'",
            [TENANT_ID.into(), CHANNEL_B_ID.into(), slug.into()],
        ))
    };
    let before_overflow = beta_en_count().await?;
    let before_generation = generation().await?;
    set_managed_slug(None).await?;
    let overflow = enrollment
        .ensure_enrolled()
        .await
        .expect_err("overflow cannot enroll a partial corpus");
    assert!(
        matches!(&overflow, rustok_core::Error::Validation(message) if message.contains("512")),
        "{overflow:?}"
    );
    assert!(!is_product_channel_scope_enrolled(&database.query, &pilot_scope).await?);
    assert_eq!(beta_en_count().await?, before_overflow);
    assert_eq!(generation().await?, before_generation);
    set_managed_slug(Some("beta".into())).await?;

    // Extend the already-visible 513 Products to exactly 1,024. The default
    // still refuses; the explicit internal budget must verify all 11 batches.
    let extended_range = other_channel_range.replace("000000001393", "000000001905");
    let last_extended = Uuid::from_u128(0x1904);
    database.writer.execute_unprepared(&format!(r#"
        WITH products_added AS (
            INSERT INTO products (id, tenant_id, status, published_at)
            SELECT ('00000000-0000-0000-0000-' || lpad(n::text, 12, '0'))::uuid,
                   '{TENANT_ID}', 'active', now()
            FROM generate_series(1394, 1904) n
            RETURNING id, tenant_id
        )
        INSERT INTO product_translations (id, tenant_id, product_id, locale, title, handle)
        SELECT gen_random_uuid(), tenant_id, id, 'en', 'specialneedle', id::text FROM products_added;
        INSERT INTO product_variants (id, tenant_id, product_id, sku)
        SELECT gen_random_uuid(), tenant_id, id, id::text FROM products p
        WHERE {extended_range} AND NOT EXISTS (
            SELECT 1 FROM product_variants v WHERE v.tenant_id = p.tenant_id AND v.product_id = p.id
        );
        INSERT INTO prices (id, variant_id, currency_code, channel_id, channel_slug,
                            min_quantity, amount, amount_decimal)
        SELECT gen_random_uuid(), id, 'USD', '{CHANNEL_B_ID}', 'beta', 3, 17000, 170
        FROM product_variants WHERE tenant_id = '{TENANT_ID}' AND product_id = '{last_extended}';
    "#)).await?;
    assert_eq!(rebuild_named("beta", "en").await?.present, 1024);
    let extended = |offset, limit, commerce| {
        complete_budgeted(
            "specialneedle",
            offset,
            limit,
            commerce,
            NamedProductSearchCandidates::ExtendedCompleteScope,
        )
    };
    let early = extended(0, 1, NamedProductCommerceFilter::default()).await?;
    let final_page = extended(1005, 1, NamedProductCommerceFilter::default()).await?;
    assert_eq!((early.total, final_page.total), (1006, 1006));
    assert_ne!(early.items[0].id, final_page.items[0].id);
    assert_eq!(axis_buckets(&early, color), BTreeSet::from([(red, 1)]));
    assert_eq!(
        axis_buckets(&final_page, color),
        axis_buckets(&early, color)
    );

    let only_last_at_quantity = |quantity| NamedProductCommerceFilter {
        in_stock_only: false,
        price: Some(NamedProductPriceFilter::Effective {
            quantity,
            price_list_id: None,
            region_id: None,
            bounds: NamedProductPriceBounds {
                currency_code: "USD".into(),
                minimum_minor: Some(17000),
                maximum_minor: Some(17000),
            },
        }),
    };
    let quoted = extended(0, 1, only_last_at_quantity(3)).await?;
    assert_eq!((quoted.total, quoted.items[0].id), (1, last_extended));
    assert_eq!(extended(0, 1, only_last_at_quantity(1)).await?.total, 0);

    // Omission from the last witness batch is an error, not smaller totals.
    database
        .writer
        .execute_raw(Statement::from_sql_and_values(
            DbBackend::Postgres,
            "DELETE FROM search_product_channel_documents
         WHERE tenant_id = $1 AND channel_id = $2 AND locale = 'en' AND product_id = $3",
            [TENANT_ID.into(), CHANNEL_B_ID.into(), last_extended.into()],
        ))
        .await?;
    assert!(matches!(
        extended(0, 1, NamedProductCommerceFilter::default()).await,
        Err(NamedProductSearchError::ProjectionNotCurrent)
    ));

    let beyond_extended = Uuid::from_u128(0x1905);
    database
        .writer
        .execute_unprepared(&format!(
            r#"
        INSERT INTO products (id, tenant_id, status, published_at)
        VALUES ('{beyond_extended}', '{TENANT_ID}', 'active', now());
        INSERT INTO product_translations (id, tenant_id, product_id, locale, title, handle)
        VALUES (gen_random_uuid(), '{TENANT_ID}', '{beyond_extended}', 'en',
                'specialneedle', '{beyond_extended}');
    "#
        ))
        .await?;
    assert!(matches!(
        extended(0, 1, NamedProductCommerceFilter::default()).await,
        Err(NamedProductSearchError::ProductBudgetExceeded)
    ));
    database
        .writer
        .execute_unprepared(&format!("DELETE FROM products WHERE {extended_range}"))
        .await?;
    assert_eq!(rebuild_named("beta", "en").await?.present, 19);
    let failed_rebuild = rustok_search::product_channel_projection::rebuild_product_channel_scope(
        &database.work,
        &scope,
        |_, after| {
            Box::pin(async move {
                if after.is_none() {
                    Ok((888..904).map(Uuid::from_u128).collect())
                } else {
                    Err(rustok_core::Error::External(
                        "fixture second owner page unavailable".into(),
                    ))
                }
            })
        },
        |_, _| Box::pin(async { Ok(None) }),
    )
    .await;
    assert!(matches!(
        failed_rebuild,
        Err(rustok_core::Error::External(_))
    ));
    assert_eq!(beta_en_count().await?, 19); // Nothing disappeared after the failed second page.
    assert!(rebuild_named("old-beta", "en").await.is_err());
    assert_eq!(beta_en_count().await?, 19);
    assert_eq!(rebuild_named("beta", "fr").await?.present, 1);
    let fr_generation = || async {
        let row = database.query.query_one_raw(Statement::from_sql_and_values(
            DbBackend::Postgres, "SELECT generation FROM search_product_channel_scopes WHERE tenant_id = $1 AND channel_id = $2 AND locale = 'fr'",
            [TENANT_ID.into(), CHANNEL_B_ID.into()],
        )).await?.ok_or("missing French generation")?;
        Ok::<_, Box<dyn std::error::Error + Send + Sync>>(row.try_get::<i64>("", "generation")?)
    };
    let en_before = generation().await?;
    let fr_before = fr_generation().await?;
    host_pilot
        .get::<NamedProductSearchEventListener>()
        .unwrap()
        .0
        .handle(&envelope(DomainEvent::ProductUpdated {
            product_id: PRODUCT_A_ID,
        }))
        .await?;
    assert!(generation().await? > en_before);
    assert_eq!(fr_generation().await?, fr_before);
    let beta_ranked = |minimum_minor| {
        search_named_product_catalog(
            &engine,
            rustok_distribution::product_search::NamedProductSearchBinding::new(
                axis_catalog.clone(),
                Some(rustok_product::in_process_product_variant_pricing_reference_port()),
            ),
            module_read.clone(),
            context(TENANT_ID).with_channel("beta"),
            CHANNEL_B_ID,
            NamedProductSearchInput {
                query: SearchQuery {
                    channel_id: Some(CHANNEL_B_ID),
                    sort_attribute_code: None,
                    ..query.clone()
                },
                candidates: NamedProductSearchCandidates::Cohort(vec![PRODUCT_A_ID]),
                axis_pairs: vec![(color, red)],
                facet_axes: vec![],
            },
            NamedProductCommerceFilter {
                in_stock_only: false,
                price: Some(NamedProductPriceFilter::Base(NamedProductPriceBounds {
                    currency_code: "USD".into(),
                    minimum_minor: Some(minimum_minor),
                    maximum_minor: Some(2500),
                })),
            },
        )
    };
    // Beta uses USD 25 fallback versus Alpha's channel-specific USD 19.
    assert_eq!(beta_ranked(2500).await?.total, 1);
    database.writer.execute_unprepared(
        "DELETE FROM product_translations WHERE product_id = '00000000-0000-0000-0000-000000000816'",
    ).await?;
    assert_eq!(rebuild_named("beta", "en").await?.present, 18);
    assert_eq!(beta_en_count().await?, 18);

    extensions.insert(
        rustok_distribution::product_search::named_product_search_event_listener(
            database.work.clone(),
            axis_catalog.clone(),
            module_read.clone(),
        ),
    );
    let mut listeners = ModuleEventListenerRegistry::new();
    SearchModule.register_event_listeners(
        &mut listeners,
        &ModuleEventListenerContext {
            db: database.work.clone(),
            extensions: &extensions,
        },
    );
    let named = listeners
        .into_handlers()
        .into_iter()
        .find(|listener| listener.name() == "search_named_product_projection")
        .ok_or("selected named Search event listener missing")?;
    database
        .writer
        .execute_raw(Statement::from_sql_and_values(
            DbBackend::Postgres,
            "UPDATE product_translations SET title = 'Refreshed named Product'
         WHERE tenant_id = $1 AND product_id = $2 AND locale = 'en'",
            [TENANT_ID.into(), PRODUCT_A_ID.into()],
        ))
        .await?;
    let change = envelope(DomainEvent::ProductUpdated {
        product_id: PRODUCT_A_ID,
    });
    let delayed_deletion = envelope(DomainEvent::ProductDeleted {
        product_id: PRODUCT_A_ID,
    });
    assert!(named.handles(&change.event));
    named.handle(&change).await?;
    named.handle(&delayed_deletion).await?;
    let beta_en: Value = stored(CHANNEL_B_ID, "en")
        .await?
        .ok_or("late deletion removed a current Product")?
        .try_get("", "document")?;
    let beta_fr: Value = stored(CHANNEL_B_ID, "fr")
        .await?
        .ok_or("localized copy disappeared")?
        .try_get("", "document")?;
    assert_eq!(beta_en["title"], "Refreshed named Product");
    assert_eq!(beta_fr["title"], "Localized Product A");
    assert_eq!(beta_en_count().await?, 18);

    database
        .writer
        .execute_raw(Statement::from_sql_and_values(
            DbBackend::Postgres,
            "UPDATE products SET published_at = NULL WHERE tenant_id = $1 AND id = $2",
            [TENANT_ID.into(), PRODUCT_A_ID.into()],
        ))
        .await?;
    named.handle(&delayed_deletion).await?;
    named.handle(&change).await?;
    assert!(stored(CHANNEL_B_ID, "en").await?.is_none());
    assert!(stored(CHANNEL_B_ID, "fr").await?.is_none());
    assert!(stored(CHANNEL_A_ID, "fr").await?.is_some()); // Not enrolled.
    assert_eq!(beta_en_count().await?, 17);

    use rustok_core::events::{
        AcknowledgedModuleDelivery, EventBus, EventDispatcher, EventTransport,
    };
    use rustok_events::{ContractEventEnvelope, SalesChannelIndexRefreshEvent};
    let bus = EventBus::new();
    let mut dispatcher = EventDispatcher::new(bus.clone());
    dispatcher.register_boxed(named.clone());
    let channel_dispatcher = dispatcher.start_with_contract_delivery()?;
    let target = Arc::new(AcknowledgedModuleDelivery::new(bus)?);
    let relay = rustok_outbox::OutboxRelay::new(database.source.clone(), target.clone());
    let owner = rustok_channel::ChannelService::new(database.writer.clone()).with_index_events(
        rustok_core::events::TransactionalEventBus::new(Arc::new(
            rustok_outbox::OutboxTransport::new(database.work.clone()),
        )),
    );
    let refresh = |source_version| {
        ContractEventEnvelope::new(
            TENANT_ID,
            None,
            SalesChannelIndexRefreshEvent {
                channel_id: CHANNEL_B_ID,
                source_version,
            },
        )
    };
    assert!(
        target
            .publish_contract(refresh(i64::MAX as u64)?)
            .await
            .is_err()
    );
    assert_eq!(beta_en_count().await?, 17);

    let revision = || async {
        let row = database
            .query
            .query_one_raw(Statement::from_sql_and_values(
                DbBackend::Postgres,
                "SELECT index_revision FROM channels WHERE tenant_id = $1 AND id = $2",
                [TENANT_ID.into(), CHANNEL_B_ID.into()],
            ))
            .await?
            .ok_or("missing Beta revision")?;
        Ok::<_, Box<dyn std::error::Error + Send + Sync>>(row.try_get::<i64>("", "index_revision")?)
    };
    let refreshes = || async {
        let row = database
            .query
            .query_one_raw(Statement::from_sql_and_values(
                DbBackend::Postgres,
                "SELECT count(*) AS total, count(dispatched_at) AS delivered FROM sys_events
             WHERE tenant_id = $1 AND event_type = $2",
                [
                    TENANT_ID.into(),
                    rustok_events::SALES_CHANNEL_INDEX_REFRESH_EVENT_TYPE.into(),
                ],
            ))
            .await?
            .ok_or("missing SalesChannel outbox count")?;
        Ok::<_, Box<dyn std::error::Error + Send + Sync>>((
            row.try_get::<i64>("", "total")?,
            row.try_get::<i64>("", "delivered")?,
        ))
    };
    let start_revision = revision().await?;
    owner
        .set_channel_active(TENANT_ID, CHANNEL_B_ID, true)
        .await?;
    assert_eq!(revision().await?, start_revision);
    assert_eq!(refreshes().await?, (0, 0));

    let unavailable_writer = rustok_channel::ChannelService::new(database.writer.clone())
        .with_index_events(rustok_core::events::TransactionalEventBus::read_only());
    assert!(
        unavailable_writer
            .set_channel_active(TENANT_ID, CHANNEL_B_ID, false)
            .await
            .is_err()
    );
    assert_eq!(revision().await?, start_revision);
    assert_eq!(refreshes().await?, (0, 0));
    assert_eq!(beta_en_count().await?, 17);

    owner
        .set_channel_active(TENANT_ID, CHANNEL_B_ID, false)
        .await?;
    let inactive_revision = revision().await?;
    assert!(inactive_revision > start_revision);
    owner
        .set_channel_active(TENANT_ID, CHANNEL_B_ID, false)
        .await?;
    assert_eq!(revision().await?, inactive_revision);
    assert_eq!(refreshes().await?, (1, 0));
    assert!(relay.process_pending_once(Some(100)).await? > 0);
    assert_eq!(refreshes().await?, (1, 1));
    assert_eq!(beta_en_count().await?, 0);
    target
        .publish_contract(refresh(u64::try_from(start_revision)?)?)
        .await?;
    assert_eq!(beta_en_count().await?, 0);
    assert!(stored(CHANNEL_A_ID, "fr").await?.is_some());

    assert!(
        unavailable_writer
            .set_channel_active(TENANT_ID, CHANNEL_B_ID, true)
            .await
            .is_err()
    );
    assert_eq!(revision().await?, inactive_revision);
    assert_eq!(refreshes().await?, (1, 1));
    drop(relay);
    owner
        .set_channel_active(TENANT_ID, CHANNEL_B_ID, true)
        .await?;
    assert!(revision().await? > inactive_revision);
    let relay = rustok_outbox::OutboxRelay::new(database.source.clone(), target.clone());
    assert_eq!(refreshes().await?, (2, 1));
    assert!(relay.process_pending_once(Some(100)).await? > 0);
    assert_eq!(refreshes().await?, (2, 2));
    assert_eq!(beta_en_count().await?, 17);
    target
        .publish_contract(refresh(u64::try_from(inactive_revision)?)?)
        .await?;
    assert_eq!(beta_en_count().await?, 17);

    // Public Channel commands keep slugs immutable. Model an operator repair
    // of the stored route and deliver its authoritative Channel revision.
    let repair = database
        .writer
        .query_one_raw(Statement::from_sql_and_values(
            DbBackend::Postgres,
            "UPDATE channels SET slug = 'beta-corrected' WHERE tenant_id = $1 AND id = $2
         RETURNING index_revision",
            [TENANT_ID.into(), CHANNEL_B_ID.into()],
        ))
        .await?
        .ok_or("missing corrected Channel")?;
    let repaired_version = u64::try_from(repair.try_get::<i64>("", "index_revision")?)?;
    target.publish_contract(refresh(repaired_version)?).await?;
    // Existing Product allowlists are not rewritten to the new slug.
    assert_eq!(beta_en_count().await?, 1);
    let corrected = database
        .query
        .query_one_raw(Statement::from_sql_and_values(
            DbBackend::Postgres,
            "SELECT channel_slug FROM search_product_channel_documents
         WHERE tenant_id = $1 AND channel_id = $2 AND locale = 'en' AND product_id = $3",
            [TENANT_ID.into(), CHANNEL_B_ID.into(), PRODUCT_B_ID.into()],
        ))
        .await?
        .ok_or("missing rebuilt copy after slug repair")?;
    assert_eq!(
        corrected.try_get::<String>("", "channel_slug")?,
        "beta-corrected"
    );

    owner.delete_channel(TENANT_ID, CHANNEL_B_ID).await?;
    assert!(relay.process_pending_once(Some(100)).await? > 0);
    target.publish_contract(refresh(repaired_version)?).await?;
    assert_eq!(beta_en_count().await?, 0);
    assert!(stored(CHANNEL_A_ID, "fr").await?.is_some());

    // Alpha had only a bounded copy, not an enrollment. Pin a first rebuild
    // after observing a live Product, then commit its withdrawal. A delivery
    // racing that snapshot must wait for enrollment, not acknowledge an empty fanout.
    channel_owner
        .set_channel_active(TENANT_ID, CHANNEL_A_ID, true)
        .await?;
    let set_published = |published| {
        database.writer.execute_raw(Statement::from_sql_and_values(
            DbBackend::Postgres,
            "UPDATE products SET published_at = CASE WHEN $3 THEN now() ELSE NULL END
         WHERE tenant_id = $1 AND id = $2",
            [TENANT_ID.into(), PRODUCT_A_ID.into(), published],
        ))
    };
    set_published(true.into()).await?;
    let alpha = rustok_search::product_channel_projection::ProductChannelProjectionScope {
        tenant_id: TENANT_ID,
        channel_id: CHANNEL_A_ID,
        channel_slug: "alpha".into(),
        locale: "fr".into(),
    };
    let (snapshot_tx, snapshot_rx) = tokio::sync::oneshot::channel();
    let (commit_tx, commit_rx) = tokio::sync::oneshot::channel();
    let rebuild_db = scoped_connection(
        &database.database_url,
        &database.schema_name,
        "product_enrollment_rebuild",
    )
    .await?;
    let catalog = axis_catalog.clone();
    let channel = module_read.clone();
    let mut request = context(TENANT_ID).with_channel("alpha");
    request.locale = "fr".into();
    let rebuilding = tokio::spawn(async move {
        let mut pause = Some((snapshot_tx, commit_rx));
        rustok_search::product_channel_projection::rebuild_product_channel_scope(
            &rebuild_db,
            &alpha,
            |_, _| Box::pin(async { Ok(vec![PRODUCT_A_ID]) }),
            move |tx, product_id| {
                let (catalog, channel, request, pause) = (
                    catalog.clone(),
                    channel.clone(),
                    request.clone(),
                    pause.take().expect("fixture projects one Product"),
                );
                Box::pin(async move {
                    let document = catalog
                        .project_channel_search_copy_in(
                            tx,
                            &*channel,
                            request,
                            product_id,
                            CHANNEL_A_ID,
                        )
                        .await?
                        .ok_or_else(|| {
                            rustok_core::Error::Internal(
                                "rebuild snapshot must still see the published Product".into(),
                            )
                        })?;
                    let pid = tx
                        .query_one_raw(Statement::from_string(
                            DbBackend::Postgres,
                            "SELECT pg_backend_pid() AS pid",
                        ))
                        .await
                        .map_err(rustok_core::Error::Database)?
                        .expect("PostgreSQL returns its PID")
                        .try_get::<i32>("", "pid")
                        .map_err(rustok_core::Error::Database)?;
                    pause
                        .0
                        .send(pid)
                        .expect("fixture watches the active rebuild");
                    pause.1.await.map_err(|_| {
                        rustok_core::Error::Internal("fixture did not release the rebuild".into())
                    })?;
                    Ok(Some(document.into_document()))
                })
            },
        )
        .await
    });
    let rebuild_pid =
        tokio::time::timeout(std::time::Duration::from_secs(10), snapshot_rx).await??;
    set_published(false.into()).await?;
    let delivering = tokio::spawn(async move { named.handle(&delayed_deletion).await });
    wait_for_product_search_blocker(&database.control, rebuild_pid)
        .await
        .map_err(|error| {
            std::io::Error::other(format!("delivery did not wait for enrollment: {error}"))
        })?;
    commit_tx
        .send(())
        .map_err(|_| "fixture rebuild ended before release")?;
    assert_eq!(rebuilding.await??.present, 1);
    delivering.await??;
    assert!(stored(CHANNEL_A_ID, "fr").await?.is_none());

    // In the opposite order a rebuild with an older PostgreSQL snapshot must
    // fail before owner reads, not publish a new scope from stale facts.
    let event_fence = database.writer.begin().await?;
    let event_pid = event_fence
        .query_one_raw(Statement::from_string(
            DbBackend::Postgres,
            "SELECT pg_backend_pid() AS pid",
        ))
        .await?
        .ok_or("missing event fixture backend")?
        .try_get::<i32>("", "pid")?;
    event_fence
        .execute_raw(Statement::from_sql_and_values(
            DbBackend::Postgres,
            "UPDATE search_product_enrollment_fences SET generation = generation + 1
         WHERE tenant_id = $1",
            [TENANT_ID.into()],
        ))
        .await?;
    let contender_db = database.work.clone();
    let contender = tokio::spawn(async move {
        let contender_scope =
            rustok_search::product_channel_projection::ProductChannelProjectionScope {
                tenant_id: TENANT_ID,
                channel_id: CHANNEL_A_ID,
                channel_slug: "alpha".into(),
                locale: "en".into(),
            };
        rustok_search::product_channel_projection::rebuild_product_channel_scope(
            &contender_db,
            &contender_scope,
            |_, _| Box::pin(async { panic!("stale enrollment must not read the owner") }),
            |_, _| Box::pin(async { panic!("stale enrollment must not project a Product") }),
        )
        .await
    });
    wait_for_product_search_blocker(&database.control, event_pid)
        .await
        .map_err(|error| {
            std::io::Error::other(format!("rebuild did not wait for delivery: {error}"))
        })?;
    event_fence.commit().await?;
    let error = contender
        .await?
        .expect_err("stale enrollment needs a fresh snapshot");
    assert!(matches!(error, rustok_core::Error::Database(error)
        if PostgresTransactionConflict::classify(DbBackend::Postgres, &error)
            == Some(PostgresTransactionConflict::Serialization)));
    let mut request = context(TENANT_ID).with_channel("alpha");
    request.locale = "en".into();
    rustok_distribution::product_search::rebuild_named_product_search_scope(
        &database.work,
        axis_catalog.clone(),
        module_read.clone(),
        request,
        CHANNEL_A_ID,
    )
    .await?;
    assert!(stored(CHANNEL_A_ID, "en").await?.is_none());

    // Put the cheaper price on the SKU that has no stock. Channel alpha has
    // stock only for the red SKU, and its channel base price is USD 19.
    use rustok_distribution::product_search::{
        NamedProductCommerceFilter, NamedProductPriceBounds, NamedProductPriceFilter,
        search_named_product_catalog,
    };
    use rustok_search::pg_engine::{NamedProductSearchCandidates, NamedProductSearchInput};
    set_published(true.into()).await?;
    let price_tx = database.writer.begin().await?;
    pricing
        .create_initial_prices_in_tx(
            &price_tx,
            TENANT_ID,
            Uuid::from_u128(710),
            vec![InitialPrice {
                variant_id: EXTRA_VARIANT_ID,
                channel_id: None,
                channel_slug: None,
                currency_code: "USD".into(),
                amount: rust_decimal::Decimal::from(10),
                compare_at_amount: None,
            }],
        )
        .await?;
    price_tx.commit().await?;
    let alpha = context(TENANT_ID).with_channel("alpha");
    rustok_distribution::product_search::rebuild_named_product_search_scope(
        &database.work,
        axis_catalog.clone(),
        module_read.clone(),
        alpha.clone(),
        CHANNEL_A_ID,
    )
    .await?;
    let ranked = |pairs: Vec<(Uuid, Uuid)>, max, in_stock_only, offset, currency: &str| {
        search_named_product_catalog(
            &engine,
            rustok_distribution::product_search::NamedProductSearchBinding::new(
                axis_catalog.clone(),
                Some(rustok_product::in_process_product_variant_pricing_reference_port()),
            ),
            module_read.clone(),
            alpha.clone(),
            CHANNEL_A_ID,
            NamedProductSearchInput {
                query: SearchQuery {
                    channel_id: Some(CHANNEL_A_ID),
                    offset,
                    sort_attribute_code: None,
                    ..query.clone()
                },
                candidates: NamedProductSearchCandidates::Cohort(vec![PRODUCT_A_ID]),
                axis_pairs: pairs,
                facet_axes: vec![color, size],
            },
            NamedProductCommerceFilter {
                in_stock_only,
                price: Some(NamedProductPriceFilter::Base(NamedProductPriceBounds {
                    currency_code: currency.into(),
                    minimum_minor: None,
                    maximum_minor: Some(max),
                })),
            },
        )
    };
    let red_only = ranked(vec![(color, red)], 1900, true, 0, "USD").await?;
    assert_eq!((red_only.total, red_only.items.len()), (1, 1));
    assert_eq!(red_only.items[0].id, PRODUCT_A_ID);
    assert_eq!(axis_buckets(&red_only, color), BTreeSet::from([(red, 1)]));
    assert_eq!(
        ranked(vec![(color, blue)], 1000, false, 0, "USD")
            .await?
            .total,
        1
    );
    assert_eq!(
        ranked(vec![(color, blue)], 1900, true, 0, "USD")
            .await?
            .total,
        0
    );
    assert_eq!(ranked(vec![], 1000, true, 0, "USD").await?.total, 0);
    assert_eq!(ranked(vec![], 1900, false, 0, "USD").await?.total, 1); // Two eligible SKUs, one Product.
    assert_eq!(ranked(vec![], 1900, true, 0, "EUR").await?.total, 0);
    let next_page = ranked(vec![(color, red)], 1900, true, 1, "USD").await?;
    assert_eq!((next_page.total, next_page.items.len()), (1, 0));
    assert_eq!(
        axis_buckets(&next_page, color),
        axis_buckets(&red_only, color)
    );

    // An authorized promotion changes quote eligibility immediately, without
    // rewriting or storing its contextual prices in the named Search copy.
    use rust_decimal::Decimal;
    use rustok_pricing::{
        CreatePriceListOwnerInput, PriceListOwnerService, PriceListOwnerTranslationInput,
        PriceResolutionContext, PricingService,
    };
    let pricing_owner = embedded_pricing_service(
        database.writer.clone(),
        rustok_core::events::TransactionalEventBus::new(Arc::new(
            rustok_outbox::OutboxTransport::new(database.work.clone()),
        )),
    )
    .with_channel_runtime(Some(
        rustok_distribution::in_process_pricing_channel_runtime(database.writer.clone()),
    ));
    let sale = PriceListOwnerService::new(database.writer.clone())
        .with_channel_runtime(Some(
            rustok_distribution::in_process_pricing_channel_runtime(database.writer.clone()),
        ))
        .create_price_list(
            TENANT_ID,
            CreatePriceListOwnerInput {
                translations: vec![PriceListOwnerTranslationInput {
                    locale: "en".into(),
                    name: "Named Search sale".into(),
                    description: None,
                }],
                list_type: "sale".into(),
                status: "active".into(),
                channel_id: Some(CHANNEL_A_ID),
                channel_slug: Some("alpha".into()),
                starts_at: None,
                ends_at: None,
            },
        )
        .await?;
    let actor = Uuid::from_u128(710);
    pricing_owner
        .set_price_list_percentage_rule(TENANT_ID, actor, sale.id, Some(Decimal::from(50)))
        .await?;
    let missing_pricing_reference = search_named_product_catalog(
        &engine,
        rustok_distribution::product_search::NamedProductSearchBinding::new(
            axis_catalog.clone(),
            None,
        ),
        module_read.clone(),
        alpha.clone(),
        CHANNEL_A_ID,
        NamedProductSearchInput {
            query: SearchQuery {
                channel_id: Some(CHANNEL_A_ID),
                offset: 0,
                sort_attribute_code: None,
                ..query.clone()
            },
            candidates: NamedProductSearchCandidates::Cohort(vec![PRODUCT_A_ID]),
            axis_pairs: vec![],
            facet_axes: vec![],
        },
        NamedProductCommerceFilter {
            in_stock_only: false,
            price: Some(NamedProductPriceFilter::Effective {
                region_id: None,
                price_list_id: None,
                quantity: 1,
                bounds: NamedProductPriceBounds {
                    currency_code: "USD".into(),
                    minimum_minor: None,
                    maximum_minor: None,
                },
            }),
        },
    )
    .await
    .unwrap_err();
    assert!(
        missing_pricing_reference
            .to_string()
            .contains("Named Product Pricing reference is unavailable")
    );
    let contextual =
        |region_id, currency: &str, list_id, quantity, min, max, in_stock_only, pairs, offset| {
            search_named_product_catalog(
                &engine,
                rustok_distribution::product_search::NamedProductSearchBinding::new(
                    axis_catalog.clone(),
                    Some(rustok_product::in_process_product_variant_pricing_reference_port()),
                ),
                module_read.clone(),
                alpha.clone(),
                CHANNEL_A_ID,
                NamedProductSearchInput {
                    query: SearchQuery {
                        channel_id: Some(CHANNEL_A_ID),
                        offset,
                        sort_attribute_code: None,
                        ..query.clone()
                    },
                    candidates: NamedProductSearchCandidates::Cohort(vec![PRODUCT_A_ID]),
                    axis_pairs: pairs,
                    facet_axes: vec![color],
                },
                NamedProductCommerceFilter {
                    in_stock_only,
                    price: Some(NamedProductPriceFilter::Effective {
                        region_id,
                        price_list_id: list_id,
                        quantity,
                        bounds: NamedProductPriceBounds {
                            currency_code: currency.into(),
                            minimum_minor: Some(min),
                            maximum_minor: Some(max),
                        },
                    }),
                },
            )
        };
    let quoted = |list_id, quantity, min, max, in_stock_only, pairs, offset| {
        contextual(
            None,
            "USD",
            list_id,
            quantity,
            min,
            max,
            in_stock_only,
            pairs,
            offset,
        )
    };
    let discounted = quoted(Some(sale.id), 1, 950, 950, true, vec![(color, red)], 0).await?;
    assert_eq!((discounted.total, discounted.items.len()), (1, 1));
    assert_eq!(
        quoted(None, 1, 950, 950, true, vec![(color, red)], 0)
            .await?
            .total,
        0
    );
    assert_eq!(
        quoted(Some(sale.id), 1, 500, 500, false, vec![(color, blue)], 0)
            .await?
            .total,
        1
    );
    assert_eq!(
        quoted(Some(sale.id), 1, 500, 500, true, vec![], 0)
            .await?
            .total,
        0
    );
    let discounted_page = quoted(Some(sale.id), 1, 950, 950, true, vec![(color, red)], 1).await?;
    assert_eq!((discounted_page.total, discounted_page.items.len()), (1, 0));
    assert_eq!(
        axis_buckets(&discounted_page, color),
        BTreeSet::from([(red, 1)])
    );

    pricing_owner
        .set_price_list_tier_with_channel(
            TENANT_ID,
            actor,
            VARIANT_A_ID,
            sale.id,
            "USD",
            Decimal::from(7),
            None,
            Some(CHANNEL_A_ID),
            Some("alpha".into()),
            Some(3),
            None,
        )
        .await?;
    assert_eq!(
        quoted(Some(sale.id), 2, 700, 700, true, vec![], 0)
            .await?
            .total,
        0
    );
    assert_eq!(
        quoted(Some(sale.id), 3, 700, 700, true, vec![], 0)
            .await?
            .total,
        1
    );

    // A Pricing update committed during a held read changes only new snapshots.
    let quote_tx = database
        .query
        .begin_with_config(
            Some(IsolationLevel::RepeatableRead),
            Some(AccessMode::ReadOnly),
        )
        .await?;
    let quote_context = PriceResolutionContext {
        currency_code: "USD".into(),
        region_id: None,
        price_list_id: Some(sale.id),
        channel_id: Some(CHANNEL_A_ID),
        channel_slug: Some("alpha".into()),
        quantity: Some(1),
    };
    let product_reference = rustok_product::in_process_product_variant_pricing_reference_port();
    let held_quote = || {
        PricingService::resolve_admitted_catalog_prices_in(
            &quote_tx,
            &alpha,
            vec![VARIANT_A_ID],
            quote_context.clone(),
            Some(product_reference.as_ref()),
            None,
        )
    };
    let mut no_deadline = alpha.clone();
    no_deadline.deadline_ms = None;
    assert_eq!(
        PricingService::resolve_admitted_catalog_prices_in(
            &quote_tx,
            &no_deadline,
            vec![VARIANT_A_ID],
            quote_context.clone(),
            Some(product_reference.as_ref()),
            None,
        )
        .await
        .expect_err("embedded pricing still requires a deadline")
        .code,
        "port.deadline_required"
    );
    let wrong_channel = alpha.clone().with_channel("beta");
    assert_eq!(
        PricingService::resolve_admitted_catalog_prices_in(
            &quote_tx,
            &wrong_channel,
            vec![VARIANT_A_ID],
            quote_context.clone(),
            Some(product_reference.as_ref()),
            None,
        )
        .await
        .expect_err("quote cannot borrow a different Channel scope")
        .code,
        "pricing.catalog_quote_scope_invalid"
    );
    assert_eq!(
        PricingService::resolve_admitted_catalog_prices_in(
            &quote_tx,
            &alpha,
            vec![VARIANT_A_ID],
            quote_context.clone(),
            None,
            None,
        )
        .await
        .expect_err("catalog quote cannot reconstruct an absent Product participant")
        .code,
        "pricing.product_reference_capability_unavailable"
    );
    let first = held_quote().await?;
    pricing_owner
        .set_price_list_percentage_rule(TENANT_ID, actor, sale.id, Some(Decimal::from(30)))
        .await?;
    let still_held = held_quote().await?;
    assert_eq!(first, still_held);
    assert_eq!(
        still_held[&VARIANT_A_ID].as_ref().unwrap().amount,
        Decimal::new(950, 2)
    );
    quote_tx.rollback().await?;
    assert_eq!(
        quoted(Some(sale.id), 1, 950, 950, true, vec![], 0)
            .await?
            .total,
        0
    );
    assert_eq!(
        quoted(Some(sale.id), 1, 1330, 1330, true, vec![], 0)
            .await?
            .total,
        1
    );

    database
        .writer
        .execute_raw(Statement::from_sql_and_values(
            DbBackend::Postgres,
            "UPDATE price_lists SET ends_at = now() - interval '1 minute' WHERE id = $1",
            [sale.id.into()],
        ))
        .await?;
    assert!(
        matches!(quoted(Some(sale.id), 1, 0, 1900, true, vec![], 0).await,
        Err(NamedProductSearchError::Other(rustok_core::Error::External(message))) if message.contains("Named Product Pricing quote failed"))
    );

    // The accepted quote context and the source row's scope are distinct.
    // Seed contextual rows not authored by the current admin price commands.
    use rustok_region::{
        CreateRegionInput, RegionService, RegionTranslationInput, UpdateRegionInput,
    };
    let foreign_tenant = Uuid::from_u128(723);
    let price_id = Uuid::from_u128(724);
    database
        .writer
        .execute_raw(Statement::from_sql_and_values(
            DbBackend::Postgres,
            "INSERT INTO tenants (id) VALUES ($1)",
            [foreign_tenant.into()],
        ))
        .await?;
    let region_owner = RegionService::new(database.writer.clone());
    let create_region = |tenant_id, country: &str| {
        region_owner.create_region(
            tenant_id,
            CreateRegionInput {
                translations: vec![RegionTranslationInput {
                    locale: "en".into(),
                    name: country.into(),
                }],
                currency_code: "USD".into(),
                tax_provider_id: None,
                tax_rate: Decimal::ZERO,
                tax_included: false,
                country_tax_policies: None,
                countries: vec![country.into()],
                metadata: serde_json::json!({}),
            },
        )
    };
    let region = create_region(TENANT_ID, "US").await?.id;
    let other_region = create_region(TENANT_ID, "CA").await?.id;
    let foreign_region = create_region(foreign_tenant, "US").await?.id;
    database.writer.execute_unprepared(&format!(r#"
        INSERT INTO prices (id, variant_id, currency_code, region_id,
                            channel_id, channel_slug, amount, amount_decimal) VALUES
            ('{price_id}', '{VARIANT_A_ID}', 'USD', '{region}', '{CHANNEL_A_ID}', 'alpha', 1400, 14),
            (gen_random_uuid(), '{VARIANT_A_ID}', 'USD', '{other_region}', '{CHANNEL_A_ID}', 'alpha', 300, 3),
            (gen_random_uuid(), '{EXTRA_VARIANT_ID}', 'USD', '{region}', '{CHANNEL_A_ID}', 'alpha', 600, 6);
    "#)).await?;
    let regional = |min, max, in_stock_only, pairs, offset| {
        contextual(
            Some(region),
            "USD",
            None,
            1,
            min,
            max,
            in_stock_only,
            pairs,
            offset,
        )
    };
    let regional_red = regional(1400, 1400, true, vec![(color, red)], 0).await?;
    assert_eq!(
        (regional_red.total, regional_red.items[0].id),
        (1, PRODUCT_A_ID)
    );
    assert_eq!(
        regional(1400, 1400, true, vec![(color, blue)], 0)
            .await?
            .total,
        0
    );
    assert_eq!(
        regional(600, 600, false, vec![(color, blue)], 0)
            .await?
            .total,
        1
    );
    assert_eq!(regional(600, 600, true, vec![], 0).await?.total, 0);
    assert_eq!(regional(300, 300, true, vec![], 0).await?.total, 0);
    assert_eq!(regional(1900, 1900, true, vec![], 0).await?.total, 0);
    let regional_page = regional(1400, 1400, true, vec![(color, red)], 1).await?;
    assert_eq!((regional_page.total, regional_page.items.len()), (1, 0));
    assert_eq!(
        axis_buckets(&regional_page, color),
        BTreeSet::from([(red, 1)])
    );

    use rustok_pricing::{PricingReadPort, ResolveProductPricesRequest};
    let ordinary = PricingService::new_with_product_catalog_read_runtime(
        database.work.clone(),
        rustok_core::events::TransactionalEventBus::new(Arc::new(
            rustok_outbox::OutboxTransport::new(database.work.clone()),
        )),
        extensions
            .get::<ProductCatalogReadRuntime>()
            .ok_or("fixture Product runtime missing")?
            .clone(),
    )
    .with_channel_runtime(Some(
        rustok_distribution::in_process_pricing_channel_runtime(database.work.clone()),
    ))
    .with_region_read_port(Some(rustok_region::in_process_region_read_port(
        database.work.clone(),
    )));
    let regional_context = PriceResolutionContext {
        region_id: Some(region),
        price_list_id: None,
        ..quote_context.clone()
    };
    let ordinary_quote = |id| {
        ordinary.resolve_product_prices(
            alpha.clone(),
            ResolveProductPricesRequest {
                product_id: Some(PRODUCT_A_ID),
                variant_ids: vec![VARIANT_A_ID],
                pricing: PriceResolutionContext {
                    region_id: Some(id),
                    ..regional_context.clone()
                },
            },
        )
    };
    // Hold a separate pool so Search can acquire its own PostgreSQL connection.
    let snapshot = database
        .source
        .begin_with_config(
            Some(IsolationLevel::RepeatableRead),
            Some(AccessMode::ReadOnly),
        )
        .await?;
    let read_held_region = || {
        PricingService::resolve_admitted_catalog_prices_in(
            &snapshot,
            &alpha,
            vec![VARIANT_A_ID],
            regional_context.clone(),
            Some(product_reference.as_ref()),
            Some(rustok_region::read_region_currency_projection_in_tx),
        )
    };
    let before = ordinary_quote(region).await?;
    assert_eq!(before.context.region_id, Some(region));
    assert_eq!(
        before.items[0].price.as_ref().unwrap().region_id,
        Some(region)
    );
    let held = read_held_region().await?;
    assert_eq!(held[&VARIANT_A_ID], before.items[0].price);
    database
        .writer
        .execute_raw(Statement::from_sql_and_values(
            DbBackend::Postgres,
            "DELETE FROM prices WHERE id = $1",
            [price_id.into()],
        ))
        .await?;
    let fallback = ordinary_quote(region).await?;
    assert_eq!(fallback.context.region_id, Some(region));
    let price = fallback.items[0].price.as_ref().unwrap();
    assert_eq!((price.region_id, price.amount), (None, Decimal::from(19)));
    assert_eq!(regional(1400, 1400, true, vec![], 0).await?.total, 0);
    assert_eq!(
        regional(1900, 1900, true, vec![(color, red)], 0)
            .await?
            .total,
        1
    );
    database
        .writer
        .execute_raw(Statement::from_sql_and_values(
            DbBackend::Postgres,
            "DELETE FROM prices WHERE region_id = $1",
            [region.into()],
        ))
        .await?;
    region_owner
        .update_region(
            TENANT_ID,
            region,
            UpdateRegionInput {
                currency_code: Some("EUR".into()),
                ..Default::default()
            },
        )
        .await?;
    assert_eq!(read_held_region().await?, held);
    snapshot.rollback().await?;
    for (id, expected) in [
        (region, "pricing.region_currency_mismatch"),
        (foreign_region, "pricing.region_invalid"),
        (Uuid::from_u128(725), "pricing.region_invalid"),
    ] {
        assert!(matches!(
            contextual(Some(id), "USD", None, 1, 0, 1900, true, vec![], 0).await,
            Err(NamedProductSearchError::Other(rustok_core::Error::External(message))) if message.ends_with(expected)
        ));
        assert_eq!(
            ordinary_quote(id)
                .await
                .expect_err("invalid quote region")
                .code,
            expected
        );
    }

    // Exercise the real lifecycle command, durable PostgreSQL outbox and
    // acknowledged listener, not just a synthetic event and a SQL update.
    // Drain earlier fixture notifications before stopping the receiver.
    let start_delivery = || {
        let mut listeners = ModuleEventListenerRegistry::new();
        SearchModule.register_event_listeners(
            &mut listeners,
            &ModuleEventListenerContext {
                db: database.work.clone(),
                extensions: &extensions,
            },
        );
        let named = listeners
            .into_handlers()
            .into_iter()
            .find(|listener| listener.name() == "search_named_product_projection")
            .ok_or_else(|| {
                rustok_core::Error::Internal("named Search listener missing after restart".into())
            })?;
        let bus = EventBus::new();
        let mut dispatcher = EventDispatcher::new(bus.clone());
        dispatcher.register_boxed(named);
        let running = dispatcher.start_with_contract_delivery()?;
        let target = Arc::new(AcknowledgedModuleDelivery::new(bus)?);
        Ok::<_, rustok_core::Error>((running, target))
    };
    let make_relay = |target: Arc<AcknowledgedModuleDelivery>| {
        rustok_outbox::OutboxRelay::new(database.source.clone(), target)
    };
    drop(relay);
    drop(target);
    channel_dispatcher.stop().await?;
    let (receiver, target) = start_delivery()?;
    let relay = make_relay(target.clone());
    relay.process_pending_once(Some(100)).await?;
    assert_eq!(relay.process_pending_once(Some(100)).await?, 0);
    let en_before = stored(CHANNEL_A_ID, "en")
        .await?
        .ok_or("missing enrolled English copy")?;
    let fr_before = stored(CHANNEL_A_ID, "fr")
        .await?
        .ok_or("missing enrolled French copy")?;
    let (en_before, fr_before): (Value, Value) = (
        en_before.try_get("", "document")?,
        fr_before.try_get("", "document")?,
    );
    assert_eq!(ranked(vec![], 1900, false, 0, "USD").await?.total, 1);

    let writer = rustok_core::events::TransactionalEventBus::new(Arc::new(
        rustok_outbox::OutboxTransport::new(database.work.clone()),
    ));
    let lifecycle = rustok_product::CatalogService::new(database.writer.clone(), writer.clone())
        .with_pricing_port(pricing.clone())
        .with_inventory_port(rustok_inventory::in_process_product_inventory_port(
            rustok_inventory::InventoryProductAvailabilityRuntime::from_native_transaction(
                rustok_product::in_process_product_variant_inventory_transaction_port(),
            ),
            database.work.clone(),
            writer,
        ))
        .with_taxonomy_port(rustok_distribution::in_process_product_taxonomy_port(
            database.writer.clone(),
        ));
    let lifecycle_actor = Uuid::new_v4();
    let outbox = |event_type: &'static str, actor: Uuid| async move {
        let rows = database
            .query
            .query_all_raw(Statement::from_sql_and_values(
                DbBackend::Postgres,
                "SELECT id, payload, dispatched_at IS NOT NULL AS delivered, retry_count,
                    next_attempt_at IS NOT NULL AS scheduled
             FROM sys_events WHERE tenant_id = $1 AND event_type = $2
               AND payload ->> 'actor_id' = $3",
                [
                    TENANT_ID.into(),
                    event_type.into(),
                    actor.to_string().into(),
                ],
            ))
            .await?;
        assert_eq!(rows.len(), 1, "{event_type} must be recorded exactly once");
        let row = &rows[0];
        let event: EventEnvelope = serde_json::from_value(row.try_get("", "payload")?)?;
        assert_eq!(event.id, row.try_get::<Uuid>("", "id")?);
        assert_eq!(event.tenant_id, TENANT_ID);
        assert_eq!(event.actor_id, Some(actor));
        assert_eq!(event.event_type, event_type);
        Ok::<_, Box<dyn std::error::Error + Send + Sync>>((
            event,
            row.try_get::<bool>("", "delivered")?,
            row.try_get::<i32>("", "retry_count")?,
            row.try_get::<bool>("", "scheduled")?,
        ))
    };

    receiver.stop().await?;
    for _ in 0..2 {
        lifecycle
            .unpublish_product(TENANT_ID, lifecycle_actor, PRODUCT_A_ID)
            .await?;
    }
    let (withdrawal, delivered, retries, scheduled) =
        outbox("product.unpublished", lifecycle_actor).await?;
    assert!(
        matches!(withdrawal.event, DomainEvent::ProductUnpublished { product_id } if product_id == PRODUCT_A_ID)
    );
    assert_eq!((delivered, retries, scheduled), (false, 0, false));
    assert_eq!(ranked(vec![], 1900, false, 0, "USD").await?.total, 0);
    assert_eq!(relay.process_pending_once(Some(1)).await?, 1);
    let (_, delivered, retries, scheduled) = outbox("product.unpublished", lifecycle_actor).await?;
    assert_eq!((delivered, retries, scheduled), (false, 1, true));
    for (locale, prior) in [("en", en_before), ("fr", fr_before)] {
        let indexed: Value = stored(CHANNEL_A_ID, locale)
            .await?
            .ok_or("failed delivery touched a copy")?
            .try_get("", "document")?;
        assert_eq!(indexed, prior);
    }

    drop(relay);
    drop(target);
    let (receiver, target) = start_delivery()?;
    let relay = make_relay(target.clone());
    tokio::time::timeout(std::time::Duration::from_secs(10), async {
        while !outbox("product.unpublished", lifecycle_actor).await?.1 {
            relay.process_pending_once(Some(1)).await?;
            tokio::time::sleep(std::time::Duration::from_millis(25)).await;
        }
        Ok::<_, Box<dyn std::error::Error + Send + Sync>>(())
    })
    .await??;
    assert!(stored(CHANNEL_A_ID, "en").await?.is_none());
    assert!(stored(CHANNEL_A_ID, "fr").await?.is_none());
    assert_eq!(beta_en_count().await?, 0);

    receiver.stop().await?;
    drop(relay);
    drop(target);
    for _ in 0..2 {
        lifecycle
            .publish_product(TENANT_ID, lifecycle_actor, PRODUCT_A_ID)
            .await?;
    }
    let (_, delivered, retries, scheduled) = outbox("product.published", lifecycle_actor).await?;
    assert_eq!((delivered, retries, scheduled), (false, 0, false));
    assert!(matches!(
        ranked(vec![], 1900, false, 0, "USD").await,
        Err(NamedProductSearchError::ProjectionNotCurrent)
    ));

    let (receiver, target) = start_delivery()?;
    let relay = make_relay(target.clone());
    assert_eq!(relay.process_pending_once(Some(1)).await?, 1);
    let (publication, delivered, ..) = outbox("product.published", lifecycle_actor).await?;
    assert!(delivered);
    assert!(
        matches!(publication.event, DomainEvent::ProductPublished { product_id } if product_id == PRODUCT_A_ID)
    );
    // The actual earlier Outbox envelope may be redelivered after publication.
    target.publish(withdrawal).await?;
    assert_eq!(ranked(vec![], 1900, false, 0, "USD").await?.total, 1);
    let fr: Value = stored(CHANNEL_A_ID, "fr")
        .await?
        .ok_or("replayed withdrawal removed the republished French copy")?
        .try_get("", "document")?;
    assert_eq!(fr["title"], "Localized Product A");
    assert_eq!(beta_en_count().await?, 0);
    assert_eq!(relay.process_pending_once(Some(1)).await?, 0);
    receiver.stop().await?;

    // Inventory changes do not advance Product or SKU revisions. A real owner
    // write must still make old named copies unusable until durable delivery.
    let revisions = || async {
        let row = database
            .query
            .query_one_raw(Statement::from_sql_and_values(
                DbBackend::Postgres,
                "SELECT p.revision AS product_revision, v.revision AS variant_revision
             FROM products p JOIN product_variants v ON v.product_id = p.id
             WHERE p.tenant_id = $1 AND p.id = $2 AND v.id = $3",
                [TENANT_ID.into(), PRODUCT_A_ID.into(), VARIANT_A_ID.into()],
            ))
            .await?
            .ok_or("missing Product/SKU revisions")?;
        Ok::<_, Box<dyn std::error::Error + Send + Sync>>((
            row.try_get::<i32>("", "product_revision")?,
            row.try_get::<i64>("", "variant_revision")?,
        ))
    };
    let stock_copy = |locale: &'static str| async move {
        let document: Value = stored(CHANNEL_A_ID, locale)
            .await?
            .ok_or("missing enrolled stock copy")?
            .try_get("", "document")?;
        let variants = document["payload"]["variant_commerce"]
            .as_array()
            .ok_or("missing SKU facts")?;
        let wanted = VARIANT_A_ID.to_string();
        variants
            .iter()
            .find(|sku| sku["variant_id"] == wanted.as_str())
            .and_then(|sku| sku["has_channel_stock"].as_bool())
            .ok_or_else(|| {
                Box::<dyn std::error::Error + Send + Sync>::from("missing SKU stock fact")
            })
    };
    let unchanged = revisions().await?;
    assert_eq!(
        ranked(vec![(color, red)], 1900, true, 0, "USD")
            .await?
            .total,
        1
    );
    assert!(stock_copy("en").await? && stock_copy("fr").await?);
    drop(relay);
    drop(target);

    let inventory_owner = rustok_inventory::InventoryService::new(
        rustok_inventory::InventoryProductAvailabilityRuntime::from_native_ports(
            rustok_product::in_process_product_inventory_reference_ports(
                &(database.writer.clone()),
            ),
        ),
        database.writer.clone(),
        rustok_core::events::TransactionalEventBus::new(Arc::new(
            rustok_outbox::OutboxTransport::new(database.work.clone()),
        )),
    );
    let stockout_actor = Uuid::new_v4();
    for _ in 0..2 {
        assert_eq!(
            inventory_owner
                .set_inventory(TENANT_ID, stockout_actor, VARIANT_A_ID, 0)
                .await?,
            0
        );
    }
    let (stockout, delivered, retries, scheduled) =
        outbox("inventory.updated", stockout_actor).await?;
    assert_eq!((delivered, retries, scheduled), (false, 0, false));
    assert!(matches!(stockout.event, DomainEvent::InventoryUpdated {
        product_id: PRODUCT_A_ID, variant_id: VARIANT_A_ID, location_id, old_quantity: 5, new_quantity: 0,
    } if location_id == location));
    assert_eq!(revisions().await?, unchanged);
    assert!(stock_copy("en").await? && stock_copy("fr").await?);
    assert!(matches!(
        ranked(vec![(color, red)], 1900, true, 0, "USD").await,
        Err(NamedProductSearchError::ProjectionNotCurrent)
    ));

    // Refuse the French copy after the earlier English scope has committed.
    // Fanout is atomic per scope, not across locales; ACK must wait for both.
    database
        .writer
        .execute_unprepared(&format!(
            r#"
        CREATE FUNCTION refuse_inventory_search_fr_copy() RETURNS trigger
        LANGUAGE plpgsql AS $$
        BEGIN
            RAISE EXCEPTION 'fixture refused Inventory Search French copy';
        END;
        $$;
        CREATE TRIGGER refuse_inventory_search_fr_copy
        BEFORE INSERT OR UPDATE ON search_product_channel_documents
        FOR EACH ROW WHEN (
            NEW.tenant_id = '{TENANT_ID}' AND NEW.channel_id = '{CHANNEL_A_ID}'
            AND NEW.product_id = '{PRODUCT_A_ID}' AND NEW.locale = 'fr'
        ) EXECUTE FUNCTION refuse_inventory_search_fr_copy();
            "#
        ))
        .await?;
    let (receiver, target) = start_delivery()?;
    let relay = make_relay(target.clone());
    assert_eq!(relay.process_pending_once(Some(1)).await?, 1);
    let (pending, delivered, retries, scheduled) =
        outbox("inventory.updated", stockout_actor).await?;
    assert_eq!(pending.id, stockout.id);
    assert_eq!((delivered, retries, scheduled), (false, 1, true));
    assert!(!stock_copy("en").await?);
    assert!(stock_copy("fr").await?);

    receiver.stop().await?;
    drop(relay);
    drop(target);
    database
        .writer
        .execute_unprepared(
            "DROP TRIGGER refuse_inventory_search_fr_copy ON search_product_channel_documents;
             DROP FUNCTION refuse_inventory_search_fr_copy()",
        )
        .await?;

    let (receiver, target) = start_delivery()?;
    let relay = make_relay(target.clone());
    tokio::time::timeout(std::time::Duration::from_secs(10), async {
        while !outbox("inventory.updated", stockout_actor).await?.1 {
            relay.process_pending_once(Some(1)).await?;
            tokio::time::sleep(std::time::Duration::from_millis(25)).await;
        }
        Ok::<_, Box<dyn std::error::Error + Send + Sync>>(())
    })
    .await??;
    let (recovered, delivered, retries, scheduled) =
        outbox("inventory.updated", stockout_actor).await?;
    assert_eq!(recovered.id, stockout.id);
    assert_eq!((delivered, retries, scheduled), (true, 1, false));
    assert!(!stock_copy("en").await? && !stock_copy("fr").await?);
    let empty = ranked(vec![(color, red)], 1900, true, 0, "USD").await?;
    assert_eq!(empty.total, 0);
    assert!(axis_buckets(&empty, color).is_empty());
    assert_eq!(
        ranked(vec![(color, red)], 1900, false, 0, "USD")
            .await?
            .total,
        1
    );

    let restock_actor = Uuid::new_v4();
    assert_eq!(
        inventory_owner
            .set_inventory(TENANT_ID, restock_actor, VARIANT_A_ID, 7)
            .await?,
        7
    );
    assert!(relay.process_pending_once(Some(100)).await? > 0);
    assert!(outbox("inventory.updated", restock_actor).await?.1);
    for _ in 0..2 {
        target.publish(stockout.clone()).await?;
        assert!(stock_copy("en").await? && stock_copy("fr").await?);
    }
    assert_eq!(relay.process_pending_once(Some(100)).await?, 0);
    let restored = ranked(vec![(color, red)], 1900, true, 0, "USD").await?;
    assert_eq!((restored.total, restored.items[0].id), (1, PRODUCT_A_ID));
    assert_eq!(axis_buckets(&restored, color), BTreeSet::from([(red, 1)]));
    assert_eq!(revisions().await?, unchanged);
    assert_eq!(beta_en_count().await?, 0);
    receiver.stop().await?;
    drop(relay);
    drop(target);

    let stored_price = |locale: &'static str| async move {
        let document: Value = stored(CHANNEL_A_ID, locale)
            .await?
            .ok_or("missing enrolled price copy")?
            .try_get("", "document")?;
        let variants = document["payload"]["variant_commerce"]
            .as_array()
            .ok_or("missing SKU facts")?;
        let wanted = VARIANT_A_ID.to_string();
        let price = variants
            .iter()
            .find(|sku| sku["variant_id"] == wanted.as_str())
            .and_then(|sku| sku["channel_base_prices"].as_array())
            .and_then(|prices| prices.iter().find(|price| price["currency_code"] == "USD"))
            .ok_or("missing SKU base price")?;
        Ok::<_, Box<dyn std::error::Error + Send + Sync>>(serde_json::from_value::<Decimal>(
            price["amount"].clone(),
        )?)
    };
    let global_price =
        || async {
            let row = database.query.query_one_raw(Statement::from_sql_and_values(
            DbBackend::Postgres,
            "SELECT amount_decimal FROM prices WHERE variant_id = $1 AND currency_code = 'USD'
               AND channel_id IS NULL AND channel_slug IS NULL AND price_list_id IS NULL
               AND region_id IS NULL AND min_quantity IS NULL AND max_quantity IS NULL",
            [VARIANT_A_ID.into()],
        )).await?.ok_or("missing unscoped USD base price")?;
            Ok::<_, Box<dyn std::error::Error + Send + Sync>>(
                row.try_get::<Decimal>("", "amount_decimal")?,
            )
        };

    for locale in ["en", "fr"] {
        assert_eq!(stored_price(locale).await?, Decimal::from(19));
    }
    assert_eq!(global_price().await?, Decimal::from(25));
    let rejected_writer = embedded_pricing_service(
        database.writer.clone(),
        rustok_core::events::TransactionalEventBus::read_only(),
    )
    .with_channel_runtime(Some(
        rustok_distribution::in_process_pricing_channel_runtime(database.writer.clone()),
    ));
    assert!(
        rejected_writer
            .set_price_tier_with_channel(
                TENANT_ID,
                Uuid::new_v4(),
                VARIANT_A_ID,
                "USD",
                Decimal::from(31),
                None,
                Some(CHANNEL_A_ID),
                Some("alpha".into()),
                None,
                None,
            )
            .await
            .is_err()
    );
    assert_eq!(
        ranked(vec![(color, red)], 1900, true, 0, "USD")
            .await?
            .total,
        1
    );

    let raise_actor = Uuid::new_v4();
    pricing_owner
        .set_price_tier_with_channel(
            TENANT_ID,
            raise_actor,
            VARIANT_A_ID,
            "USD",
            Decimal::from(31),
            None,
            Some(CHANNEL_A_ID),
            Some("alpha".into()),
            None,
            None,
        )
        .await?;
    let (raise, delivered, ..) = outbox("price.updated", raise_actor).await?;
    assert!(!delivered);
    assert!(matches!(&raise.event, DomainEvent::PriceUpdated {
        product_id, variant_id, currency, old_amount: Some(1900), new_amount: 3100
    } if *product_id == PRODUCT_A_ID && *variant_id == VARIANT_A_ID && currency == "USD"));
    for locale in ["en", "fr"] {
        assert_eq!(stored_price(locale).await?, Decimal::from(19));
    }
    assert!(matches!(
        ranked(vec![(color, red)], 1900, true, 0, "USD").await,
        Err(NamedProductSearchError::ProjectionNotCurrent)
    ));

    let (receiver, target) = start_delivery()?;
    let relay = make_relay(target.clone());
    assert!(relay.process_pending_once(Some(100)).await? > 0);
    assert!(outbox("price.updated", raise_actor).await?.1);
    for locale in ["en", "fr"] {
        assert_eq!(stored_price(locale).await?, Decimal::from(31));
    }
    // Red cannot borrow the lower price from an unstocked blue SKU.
    assert_eq!(
        ranked(vec![(color, red)], 1900, true, 0, "USD")
            .await?
            .total,
        0
    );
    assert_eq!(
        ranked(vec![(color, blue)], 1900, false, 0, "USD")
            .await?
            .total,
        1
    );
    assert_eq!(
        ranked(vec![(color, red)], 3100, true, 0, "USD")
            .await?
            .total,
        1
    );

    let lower_actor = Uuid::new_v4();
    pricing_owner
        .set_price_tier_with_channel(
            TENANT_ID,
            lower_actor,
            VARIANT_A_ID,
            "USD",
            Decimal::from(17),
            None,
            Some(CHANNEL_A_ID),
            Some("alpha".into()),
            None,
            None,
        )
        .await?;
    assert!(relay.process_pending_once(Some(100)).await? > 0);
    assert!(outbox("price.updated", lower_actor).await?.1);
    target.publish(raise).await?;
    for locale in ["en", "fr"] {
        assert_eq!(stored_price(locale).await?, Decimal::from(17));
    }
    let lowered = ranked(vec![(color, red)], 1900, true, 0, "USD").await?;
    assert_eq!((lowered.total, lowered.items[0].id), (1, PRODUCT_A_ID));
    assert_eq!(axis_buckets(&lowered, color), BTreeSet::from([(red, 1)]));
    assert_eq!(global_price().await?, Decimal::from(25));
    assert_eq!(revisions().await?, unchanged);
    assert_eq!(beta_en_count().await?, 0);
    receiver.stop().await?;
    drop(relay);
    drop(target);

    // Exercise a real SKU axis replacement and its owner revision guard.
    // Both prices and stock remain on their original SKU.
    let sku_terms = |locale: &'static str| async move {
        let document: Value = stored(CHANNEL_A_ID, locale)
            .await?
            .ok_or("missing enrolled variant copy")?
            .try_get("", "document")?;
        let values = document["payload"]["attribute_values"]
            .as_array()
            .ok_or("missing SKU terms")?;
        Ok::<_, Box<dyn std::error::Error + Send + Sync>>(terms(values, VARIANT_A_ID))
    };
    let ranked_size = |option| ranked(vec![(color, red), (size, option)], 1900, true, 0, "USD");
    let input_for_size = |revision: i64, option_id| rustok_product::dto::UpdateVariantInput {
        expected_revision: Some(revision.to_string()),
        axis_values: Some(vec![
            rustok_product_ports::VariantAxisValueInput {
                attribute_id: color,
                option_id: red,
            },
            rustok_product_ports::VariantAxisValueInput {
                attribute_id: size,
                option_id,
            },
        ]),
        ..Default::default()
    };
    let small_terms = BTreeSet::from([option_key(color, red)?, option_key(size, small)?]);
    let large_terms = BTreeSet::from([option_key(color, red)?, option_key(size, large)?]);
    assert_eq!(ranked_size(small).await?.total, 1);
    let actor = Uuid::new_v4();
    lifecycle
        .update_variant(
            TENANT_ID,
            actor,
            VARIANT_A_ID,
            input_for_size(unchanged.1, large),
        )
        .await?;
    let (moved, delivered, ..) = outbox("variant.updated", actor).await?;
    assert!(!delivered);
    assert!(matches!(
        moved.event,
        DomainEvent::VariantUpdated {
            product_id: PRODUCT_A_ID,
            variant_id: VARIANT_A_ID,
        }
    ));
    let next = revisions().await?;
    assert!(next.1 > unchanged.1);
    assert!(
        lifecycle
            .update_variant(
                TENANT_ID,
                Uuid::new_v4(),
                VARIANT_A_ID,
                input_for_size(unchanged.1, small),
            )
            .await
            .is_err()
    );
    assert_eq!(revisions().await?, next);
    for locale in ["en", "fr"] {
        assert_eq!(sku_terms(locale).await?, small_terms);
    }
    assert!(matches!(
        ranked_size(large).await,
        Err(NamedProductSearchError::ProjectionNotCurrent)
    ));

    let (receiver, target) = start_delivery()?;
    let relay = make_relay(target.clone());
    assert!(relay.process_pending_once(Some(100)).await? > 0);
    assert!(outbox("variant.updated", actor).await?.1);
    for locale in ["en", "fr"] {
        assert_eq!(sku_terms(locale).await?, large_terms);
    }
    let old = ranked_size(small).await?;
    assert_eq!(old.total, 0);
    assert_eq!(axis_buckets(&old, size), BTreeSet::from([(large, 1)]));
    let new = ranked_size(large).await?;
    assert_eq!((new.total, new.items[0].id), (1, PRODUCT_A_ID));

    let restore_actor = Uuid::new_v4();
    lifecycle
        .update_variant(
            TENANT_ID,
            restore_actor,
            VARIANT_A_ID,
            input_for_size(next.1, small),
        )
        .await?;
    assert!(relay.process_pending_once(Some(100)).await? > 0);
    assert!(outbox("variant.updated", restore_actor).await?.1);
    target.publish(moved).await?;
    for locale in ["en", "fr"] {
        assert_eq!(sku_terms(locale).await?, small_terms);
    }
    assert_eq!(ranked_size(large).await?.total, 0);
    let restored = ranked_size(small).await?;
    assert_eq!((restored.total, restored.items[0].id), (1, PRODUCT_A_ID));
    assert_eq!(axis_buckets(&restored, size), BTreeSet::from([(small, 1)]));
    assert_eq!(beta_en_count().await?, 0);
    receiver.stop().await?;

    channel_owner
        .set_channel_active(TENANT_ID, CHANNEL_A_ID, false)
        .await?;
    assert!(stored(CHANNEL_A_ID, "en").await?.is_some());
    assert!(matches!(ranked(vec![], 1900, false, 0, "USD").await,
        Err(NamedProductSearchError::Other(rustok_core::Error::Validation(message))) if message.contains("channel is not admitted")));
    Ok(())
}

#[cfg(all(
    feature = "mod-pricing",
    feature = "mod-inventory",
    feature = "mod-region"
))]
fn axis_buckets(result: &rustok_search::SearchResult, attribute: Uuid) -> BTreeSet<(Uuid, u64)> {
    result
        .facets
        .iter()
        .find(|group| group.name == format!("axis:{attribute}"))
        .into_iter()
        .flat_map(|group| &group.buckets)
        .map(|bucket| (Uuid::parse_str(&bucket.value).unwrap(), bucket.count))
        .collect()
}

#[cfg(all(
    feature = "mod-pricing",
    feature = "mod-inventory",
    feature = "mod-region"
))]
async fn seed_dense_search_load_fields(
    database: &TestDatabase,
    category: Uuid,
    late: Uuid,
    fillers: std::ops::RangeInclusive<u32>,
    categorized_count: u32,
) -> TestResult<()> {
    // Each filler owns 12 localized text and 12 select values. Include
    // Products with and without an effective primary category form.
    let first = fillers.start();
    let last = fillers.end();
    let last_categorized = first + categorized_count - 1;
    database.writer.execute_unprepared(&format!(r#"
        INSERT INTO product_attributes
            (id, tenant_id, code, value_type, scope, is_localized, is_filterable, is_searchable)
        SELECT gen_random_uuid(), '{TENANT_ID}', 'load_spec_' || n,
               CASE WHEN n <= 12 THEN 'text' ELSE 'select' END, 'product',
               n <= 12, TRUE, n <= 4
        FROM generate_series(1, 24) n;
        INSERT INTO category_attributes (id, tenant_id, category_id, attribute_id)
        SELECT gen_random_uuid(), tenant_id, '{category}', id
        FROM product_attributes WHERE tenant_id = '{TENANT_ID}' AND code LIKE 'load_spec_%';
        UPDATE products SET primary_category_id = '{category}' WHERE tenant_id = '{TENANT_ID}'
          AND id BETWEEN '00000000-0000-0000-0000-{first:012}'
                     AND '00000000-0000-0000-0000-{last_categorized:012}';
        INSERT INTO product_attribute_translations (id, attribute_id, locale, label, facet_label)
        SELECT gen_random_uuid(), id, 'en', code, 'Load facet ' || code
        FROM product_attributes WHERE tenant_id = '{TENANT_ID}' AND code LIKE 'load_spec_%';
        INSERT INTO product_attribute_options (id, tenant_id, attribute_id, code, position)
        SELECT gen_random_uuid(), tenant_id, id, 'option-' || n, n
        FROM product_attributes CROSS JOIN generate_series(0, 3) n
        WHERE tenant_id = '{TENANT_ID}' AND code LIKE 'load_spec_%' AND value_type = 'select';
        INSERT INTO product_attribute_option_translations (id, option_id, locale, label)
        SELECT gen_random_uuid(), o.id, 'en', 'Finish ' || o.position
        FROM product_attribute_options o JOIN product_attributes a ON a.id = o.attribute_id
        WHERE a.tenant_id = '{TENANT_ID}' AND a.code LIKE 'load_spec_%';
        INSERT INTO product_attribute_values (id, tenant_id, product_id, attribute_id)
        SELECT gen_random_uuid(), p.tenant_id, p.id, a.id FROM products p
        JOIN product_attributes a ON a.tenant_id = p.tenant_id AND a.code LIKE 'load_spec_%'
        WHERE p.tenant_id = '{TENANT_ID}'
          AND p.id BETWEEN '00000000-0000-0000-0000-{first:012}'
                       AND '00000000-0000-0000-0000-{last:012}';
        INSERT INTO product_attribute_value_translations (id, value_id, locale, value_text)
        SELECT gen_random_uuid(), v.id, locale,
               'Series ' || (right(v.product_id::text, 4)::int % 4) || ' ' || locale
        FROM product_attribute_values v JOIN product_attributes a ON a.id = v.attribute_id
        CROSS JOIN unnest(ARRAY['en','fr']) locale
        WHERE a.tenant_id = '{TENANT_ID}' AND a.code LIKE 'load_spec_%' AND a.value_type = 'text';
        INSERT INTO product_attribute_value_options (tenant_id, value_id, option_id)
        SELECT v.tenant_id, v.id, o.id FROM product_attribute_values v
        JOIN product_attribute_options o ON o.attribute_id = v.attribute_id
        JOIN product_attributes a ON a.id = v.attribute_id
        WHERE a.tenant_id = '{TENANT_ID}' AND a.code LIKE 'load_spec_%'
          AND o.position = right(v.product_id::text, 4)::int % 4;

        -- Even-numbered fillers match both the base control and the Beta
        -- quantity tier; the Alpha tier must not make odd fillers eligible.
        WITH filler AS (
            SELECT id, right(product_id::text, 4)::int % 2 = 0 AS eligible
            FROM product_variants WHERE tenant_id = '{TENANT_ID}'
              AND product_id BETWEEN '00000000-0000-0000-0000-{first:012}'
                                 AND '00000000-0000-0000-0000-{last:012}'
        )
        INSERT INTO prices (id, variant_id, currency_code, min_quantity, channel_id,
                            channel_slug, amount, amount_decimal)
        SELECT gen_random_uuid(), id, 'USD', NULL, NULL, NULL,
               CASE WHEN eligible THEN 2500 ELSE 3500 END,
               CASE WHEN eligible THEN 25 ELSE 35 END FROM filler
        UNION ALL
        SELECT gen_random_uuid(), id, 'USD', 3, '{CHANNEL_B_ID}'::uuid, 'beta',
               CASE WHEN eligible THEN 1200 ELSE 2000 END,
               CASE WHEN eligible THEN 12 ELSE 20 END FROM filler
        UNION ALL
        SELECT gen_random_uuid(), id, 'USD', 3, '{CHANNEL_A_ID}'::uuid, 'alpha', 1200, 12 FROM filler;
        INSERT INTO prices (id, variant_id, currency_code, min_quantity, channel_id,
                            channel_slug, amount, amount_decimal)
        SELECT gen_random_uuid(), id, 'USD', 3, '{CHANNEL_B_ID}', 'beta', 1200, 12
        FROM product_variants WHERE tenant_id = '{TENANT_ID}' AND product_id = '{late}';
        ANALYZE products, product_variants, prices, product_attributes, category_attributes,
            product_attribute_translations, product_attribute_values, product_attribute_options,
            product_attribute_option_translations, product_attribute_value_translations,
            product_attribute_value_options;
    "#)).await?;
    Ok(())
}

#[cfg(all(
    feature = "mod-pricing",
    feature = "mod-inventory",
    feature = "mod-region"
))]
async fn measure_named_search_load(
    database: &TestDatabase,
    catalog: std::sync::Arc<rustok_product::CatalogService>,
    channel: std::sync::Arc<
        dyn rustok_channel_ports::ChannelActiveIdentityTransactionReadPort<
                sea_orm::DatabaseTransaction,
            >,
    >,
    context: rustok_api::PortContext,
    query: rustok_search::SearchQuery,
    (color, red): (Uuid, Uuid),
    fixture: SearchCatalogFixture,
) -> TestResult<()> {
    use rustok_api::{PortContext, PortError};
    use rustok_channel_ports::{ChannelActiveIdentityTransactionReadPort, ChannelSelection};
    use rustok_distribution::product_search::{
        NamedProductCommerceFilter, NamedProductPriceBounds, NamedProductPriceFilter,
        search_named_product_catalog,
    };
    use rustok_search::{
        PgSearchEngine,
        pg_engine::{NamedProductSearchCandidates, NamedProductSearchInput},
    };
    use std::{
        collections::BTreeMap,
        sync::{
            Arc, Mutex,
            atomic::{AtomicUsize, Ordering},
        },
        time::Instant,
    };
    use tracing::{
        Event, Subscriber,
        field::{Field, Visit},
        instrument::WithSubscriber,
    };
    use tracing_subscriber::{
        Layer,
        filter::filter_fn,
        layer::{Context, SubscriberExt},
    };

    const PROFILE_FIELDS: [&str; 32] = [
        "search_total_us",
        "enumerate_us",
        "owner_us",
        "quote_us",
        "projection_us",
        "freshness_us",
        "copy_fetch_us",
        "copy_compare_us",
        "ranked_us",
        "count_page_us",
        "root_facets_us",
        "axis_facets_us",
        "copy_decode_us",
        "copy_current_json_us",
        "copy_equality_us",
        "copy_drop_us",
        "copy_full_decodes",
        "product_facts_us",
        "product_document_json_us",
        "product_rows_us",
        "product_axes_us",
        "product_commerce_us",
        "product_category_edges_us",
        "product_category_ancestors_us",
        "product_attributes_us",
        "product_facts_finish_us",
        "root_values_us",
        "root_forms_us",
        "root_dictionary_us",
        "root_texts_us",
        "root_options_us",
        "root_assembly_us",
    ];

    #[derive(Default)]
    struct RequestProfile(BTreeMap<&'static str, (u64, usize)>);

    impl RequestProfile {
        fn time(&self, field: &str) -> u64 {
            self.0[field].0
        }

        fn verify(
            &self,
            result: &rustok_search::SearchResult,
            has_quote: bool,
            owner_batches: usize,
        ) {
            let attempts = self
                .0
                .get("count_page_us")
                .map(|(_, count)| *count)
                .unwrap_or(0);
            assert!((1..=if result.total == 0 { 2 } else { 1 }).contains(&attempts));
            for field in PROFILE_FIELDS {
                let expected = match field {
                    "quote_us"
                    | "projection_us"
                    | "product_facts_us"
                    | "product_document_json_us"
                    | "product_rows_us"
                    | "product_axes_us"
                    | "product_commerce_us"
                    | "product_category_edges_us"
                    | "product_category_ancestors_us"
                    | "product_attributes_us"
                    | "product_facts_finish_us"
                    | "root_values_us"
                    | "root_forms_us"
                    | "root_dictionary_us"
                    | "root_texts_us"
                    | "root_options_us"
                    | "root_assembly_us" => owner_batches,
                    "count_page_us" | "root_facets_us" | "axis_facets_us" => attempts,
                    _ => 1,
                };
                assert_eq!(
                    self.0.get(field).map(|(_, count)| *count),
                    Some(expected),
                    "{field}"
                );
            }
            assert_eq!(self.time("search_total_us") / 1_000, result.took_ms);
            assert_eq!(self.time("quote_us") > 0, has_quote);
            assert!(self.time("owner_us") >= self.time("quote_us") + self.time("projection_us"));
            assert!(
                self.time("projection_us")
                    >= self.time("product_facts_us") + self.time("product_document_json_us")
            );
            assert!(
                self.time("product_facts_us")
                    >= self.time("product_rows_us")
                        + self.time("product_axes_us")
                        + self.time("product_commerce_us")
                        + self.time("product_category_edges_us")
                        + self.time("product_attributes_us")
                        + self.time("product_facts_finish_us")
            );
            assert!(
                self.time("product_facts_finish_us") >= self.time("product_category_ancestors_us")
            );
            assert!(
                self.time("product_attributes_us")
                    >= self.time("root_values_us")
                        + self.time("root_forms_us")
                        + self.time("root_dictionary_us")
                        + self.time("root_texts_us")
                        + self.time("root_options_us")
                        + self.time("root_assembly_us")
            );
            assert!(
                self.time("ranked_us")
                    >= self.time("count_page_us")
                        + self.time("root_facets_us")
                        + self.time("axis_facets_us")
            );
            assert!(
                self.time("freshness_us")
                    >= self.time("copy_fetch_us") + self.time("copy_compare_us")
            );
            assert!(
                self.time("copy_compare_us")
                    >= self.time("copy_decode_us")
                        + self.time("copy_current_json_us")
                        + self.time("copy_equality_us")
                        + self.time("copy_drop_us")
            );
            if result.total > 0 {
                assert!(self.time("copy_decode_us") > 0);
            }
            assert!(
                self.time("search_total_us")
                    >= self.time("enumerate_us")
                        + self.time("owner_us")
                        + self.time("freshness_us")
                        + self.time("ranked_us")
            );
        }
    }

    impl Visit for RequestProfile {
        fn record_u64(&mut self, field: &Field, value: u64) {
            let entry = self.0.entry(field.name()).or_default();
            entry.0 += value;
            entry.1 += 1;
        }

        fn record_debug(&mut self, _: &Field, _: &dyn std::fmt::Debug) {}
    }

    struct CaptureProfile(Arc<Mutex<RequestProfile>>);

    impl<S: Subscriber> Layer<S> for CaptureProfile {
        fn on_event(&self, event: &Event<'_>, _: Context<'_, S>) {
            event.record(&mut *self.0.lock().unwrap());
        }
    }

    struct CountChannel {
        owner: Arc<dyn ChannelActiveIdentityTransactionReadPort<sea_orm::DatabaseTransaction>>,
        reads: AtomicUsize,
    }

    #[async_trait::async_trait]
    impl ChannelActiveIdentityTransactionReadPort<sea_orm::DatabaseTransaction> for CountChannel {
        async fn is_active_identity_in(
            &self,
            tx: &sea_orm::DatabaseTransaction,
            context: PortContext,
            request: ChannelSelection,
        ) -> Result<bool, PortError> {
            self.reads.fetch_add(1, Ordering::Relaxed);
            self.owner.is_active_identity_in(tx, context, request).await
        }
    }

    let mut engines = Vec::new();
    for slot in 0..4 {
        let db = scoped_connection(
            &database.database_url,
            &database.schema_name,
            &format!("named_search_load_{slot}"),
        )
        .await?;
        db.execute_unprepared(&format!(
            r#"SET search_path TO "{}", public"#,
            database.schema_name
        ))
        .await?;
        engines.push(Arc::new(PgSearchEngine::new(db)));
    }
    let dense = fixture.is_dense();
    let extended = fixture == SearchCatalogFixture::ExtendedDenseLoad;
    let fillers = fixture.filler_count();
    let candidates = 19 + fillers;
    let owner_batches = (candidates as usize)
        .div_ceil(rustok_search_ports::embedded::MAX_PRODUCT_AXIS_READ_PRODUCTS);
    let expected_total = if dense {
        u64::from(fillers.div_ceil(2) + 1)
    } else {
        510
    };
    let bounds = |minimum_minor, maximum_minor| NamedProductPriceBounds {
        currency_code: "USD".into(),
        minimum_minor,
        maximum_minor,
    };
    let effective = |quantity| NamedProductCommerceFilter {
        in_stock_only: false,
        price: Some(NamedProductPriceFilter::Effective {
            bounds: bounds(Some(1200), Some(1200)),
            region_id: None,
            price_list_id: None,
            quantity,
        }),
    };
    let cases = if dense {
        vec![
            (
                "dense_base",
                NamedProductCommerceFilter {
                    in_stock_only: false,
                    price: Some(NamedProductPriceFilter::Base(bounds(None, Some(2500)))),
                },
            ),
            ("dense_effective", effective(3)),
        ]
    } else {
        vec![("sparse", NamedProductCommerceFilter::default())]
    };
    let run = |engine: Arc<PgSearchEngine>, commerce: NamedProductCommerceFilter, offset| {
        let (catalog, channel, context, mut query) = (
            catalog.clone(),
            channel.clone(),
            context.clone(),
            query.clone(),
        );
        query.offset = offset;
        async move {
            let counted = Arc::new(CountChannel {
                owner: channel,
                reads: AtomicUsize::new(0),
            });
            let has_quote = matches!(
                &commerce.price,
                Some(NamedProductPriceFilter::Effective { .. })
            );
            // Attach the dispatcher to this future, not to a thread or global
            // process: Tokio may interleave independent requests on a worker.
            let profile = Arc::new(Mutex::new(RequestProfile::default()));
            let subscriber = tracing_subscriber::registry().with(
                CaptureProfile(profile.clone()).with_filter(filter_fn(|meta| {
                    matches!(
                        meta.target(),
                        "rustok_search::named_product_profile"
                            | "rustok_product::search_projection_profile"
                    )
                })),
            );
            let start = Instant::now();
            let result = search_named_product_catalog(
                &engine,
                rustok_distribution::product_search::NamedProductSearchBinding::new(
                    catalog,
                    Some(rustok_product::in_process_product_variant_pricing_reference_port()),
                ),
                counted.clone(),
                context,
                CHANNEL_B_ID,
                NamedProductSearchInput {
                    query,
                    candidates: if extended {
                        NamedProductSearchCandidates::ExtendedCompleteScope
                    } else {
                        NamedProductSearchCandidates::CompleteScope
                    },
                    axis_pairs: vec![],
                    facet_axes: vec![color],
                },
                commerce,
            )
            .with_subscriber(subscriber)
            .await?;
            let elapsed = start.elapsed().as_millis();
            let profile = std::mem::take(&mut *profile.lock().unwrap());
            profile.verify(&result, has_quote, owner_batches);
            let channel_reads = counted.reads.load(Ordering::Relaxed);
            // One live check before enumeration and one for each owner batch
            // of up to 100 Products. Never one additional check per Product.
            assert_eq!(channel_reads, 1 + owner_batches);
            Ok::<_, Box<dyn Error + Send + Sync>>((result, elapsed, channel_reads, profile))
        }
    };
    let verify = move |result: &rustok_search::SearchResult, expected_page_len| {
        assert_eq!(
            (result.total, result.items.len()),
            (expected_total, expected_page_len)
        );
        assert_eq!(axis_buckets(result, color), BTreeSet::from([(red, 1)]));
        if dense {
            let finish = result
                .facets
                .iter()
                .find(|facet| facet.name == "attr:load_spec_13")
                .ok_or("missing localized root option facet")?;
            assert_eq!(
                finish
                    .buckets
                    .iter()
                    .map(|b| (b.label.as_deref(), b.count))
                    .collect::<BTreeSet<_>>(),
                BTreeSet::from([
                    (Some("Finish 0"), u64::from(fillers.div_ceil(4))),
                    (Some("Finish 2"), u64::from((fillers + 1) / 4)),
                ])
            );
            for item in &result.items {
                let suffix = item.id.simple().to_string()[20..].parse::<u32>()?;
                assert!(
                    suffix == 816 || ((1600..1600 + fillers).contains(&suffix) && suffix % 2 == 0)
                );
            }
        }
        Ok::<_, Box<dyn Error + Send + Sync>>(())
    };
    if dense {
        let (without_tier, ..) = run(engines[0].clone(), effective(1), 0).await?;
        assert_eq!(
            without_tier.total, 0,
            "quantity one cannot claim the quantity-three tier"
        );
    }
    let mut baseline_pages = None;
    for (label, commerce) in cases {
        let mut first_page = Vec::new();
        for (index, engine) in engines.iter().enumerate() {
            let (result, ..) = run(engine.clone(), commerce.clone(), 0).await?;
            verify(&result, 10)?;
            if index == 0 {
                first_page = result.items.iter().map(|item| item.id).collect();
            }
        }
        if dense {
            let last_offset = (expected_total - 1) / 10 * 10;
            let (last_page, ..) =
                run(engines[0].clone(), commerce.clone(), last_offset as usize).await?;
            verify(&last_page, (expected_total - last_offset) as usize)?;
            let pages = (
                first_page.clone(),
                last_page
                    .items
                    .iter()
                    .map(|item| item.id)
                    .collect::<Vec<_>>(),
            );
            if let Some(baseline) = &baseline_pages {
                assert_eq!(
                    &pages, baseline,
                    "base control and live quote must rank the same eligible IDs"
                );
            } else {
                baseline_pages = Some(pages);
            }
        }
        for concurrency in [1, 4] {
            let mut samples = Vec::new();
            // Twenty samples per condition in the extended probe. Keep the
            // small legacy probes short, without interpreting their tails.
            let rounds = if extended { 20 / concurrency } else { 3 };
            for _ in 0..rounds {
                let mut batch = tokio::task::JoinSet::new();
                for engine in engines.iter().take(concurrency) {
                    let request = run(engine.clone(), commerce.clone(), 0);
                    let first_page = first_page.clone();
                    batch.spawn(async move {
                        let (result, elapsed, reads, profile) = request.await?;
                        verify(&result, 10)?;
                        assert!(result.items.iter().map(|item| item.id).eq(first_page));
                        Ok::<_, Box<dyn Error + Send + Sync>>((elapsed, reads, profile))
                    });
                }
                while let Some(sample) = batch.join_next().await {
                    samples.push(sample??);
                }
            }
            samples.sort_unstable_by_key(|sample| sample.0);
            let (min, median, max) = (
                samples[0].0,
                samples[samples.len() / 2].0,
                samples[samples.len() - 1].0,
            );
            let max_channel_reads = samples
                .iter()
                .map(|sample| sample.1)
                .max()
                .ok_or("no load samples")?;
            let medians = PROFILE_FIELDS
                .map(|field| {
                    let mut times: Vec<_> =
                        samples.iter().map(|sample| sample.2.time(field)).collect();
                    times.sort_unstable();
                    format!("{field}={}", times[times.len() / 2])
                })
                .join(", ");
            #[allow(clippy::print_stderr)]
            {
                eprintln!(
                    "named search {label}: {candidates} products, concurrency={concurrency}, samples={}, latency_ms(min/median/max)={min}/{median}/{max}, max_channel_reads={max_channel_reads}",
                    samples.len()
                );
                if extended {
                    let p95 = samples[(samples.len() * 95).div_ceil(100) - 1].0;
                    eprintln!(
                        "named search {label}: {candidates} products, concurrency={concurrency}, latency_ms(p95)={p95}"
                    );
                }
                eprintln!(
                    "named search {label} phase medians at concurrency={concurrency}: {medians}"
                );
            }
        }
    }
    Ok(())
}

#[cfg(all(
    feature = "mod-pricing",
    feature = "mod-inventory",
    feature = "mod-region"
))]
async fn wait_for_product_search_blocker(
    db: &DatabaseConnection,
    blocker_pid: i32,
) -> TestResult<()> {
    tokio::time::timeout(std::time::Duration::from_secs(10), async {
        loop {
            let row = db
                .query_one_raw(Statement::from_sql_and_values(
                    DbBackend::Postgres,
                    "SELECT EXISTS (SELECT 1 FROM pg_stat_activity
                   WHERE datname = current_database() AND pid <> $1
                     AND $1 = ANY(pg_blocking_pids(pid))) AS waiting",
                    [blocker_pid.into()],
                ))
                .await?
                .ok_or("missing enrollment wait state")?;
            if row.try_get::<bool>("", "waiting")? {
                return Ok::<_, Box<dyn Error + Send + Sync>>(());
            }
            tokio::time::sleep(std::time::Duration::from_millis(20)).await;
        }
    })
    .await?
}

#[cfg(all(
    feature = "mod-pricing",
    feature = "mod-inventory",
    feature = "mod-region"
))]
async fn search_catalog_axes(
    engine: &rustok_search::PgSearchEngine,
    catalog: &std::sync::Arc<rustok_product::CatalogService>,
    query: rustok_search::SearchQuery,
    audience: &rustok_search::SearchAudienceDocumentScope,
    pairs: &[(Uuid, Uuid)],
) -> TestResult<rustok_search::SearchResult> {
    search_catalog_axis_facets(engine, catalog, query, audience, pairs, &[]).await
}

#[cfg(all(
    feature = "mod-pricing",
    feature = "mod-inventory",
    feature = "mod-region"
))]
async fn search_catalog_axis_facets(
    engine: &rustok_search::PgSearchEngine,
    catalog: &std::sync::Arc<rustok_product::CatalogService>,
    query: rustok_search::SearchQuery,
    audience: &rustok_search::SearchAudienceDocumentScope,
    pairs: &[(Uuid, Uuid)],
    facets: &[Uuid],
) -> TestResult<rustok_search::SearchResult> {
    use rustok_product_ports::{ProductVariantAxisSelection, VariantAxisValueInput};
    let selection = ProductVariantAxisSelection::try_from(
        pairs
            .iter()
            .map(|&(attribute_id, option_id)| VariantAxisValueInput {
                attribute_id,
                option_id,
            })
            .collect::<Vec<_>>(),
    )?;
    let catalog = catalog.clone();
    let requested = facets.to_vec();
    Ok(engine
        .search_admitted_product_axes(query, audience, pairs, facets, move |tx, scope| {
            Box::pin(async move {
                catalog
                    .resolve_search_axis_admission_in(tx, scope, &selection, &requested)
                    .await
                    .map_err(|error| match error {
                        rustok_product::CommerceError::Core(error) => error,
                        rustok_product::CommerceError::Validation(message) => {
                            rustok_core::Error::Validation(message)
                        }
                        other => rustok_core::Error::External(other.to_string()),
                    })
            })
        })
        .await?)
}

async fn load_axis_variant_delivery(
    runtime: &Runtime,
    variant_id: Uuid,
) -> TestResult<MutationDelivery> {
    let mut mutations = runtime
        .sources
        .load(IndexSourceLoadRequest::new(vec![variant_key(variant_id)?])?)
        .await?
        .into_mutations();
    assert_eq!(mutations.len(), 1);
    let mutation = mutations.remove(0);
    assert_eq!(mutation.key().entity_id, variant_id);
    assert!(matches!(&mutation, IndexMutation::Upsert { .. }));
    Ok(MutationDelivery::from_event(
        PRODUCT_VARIANT_SOURCE,
        mutation,
    )?)
}

async fn reassign_fixture_axis_option(
    writer: &DatabaseConnection,
    value_id: Uuid,
    previous: Uuid,
    next: Uuid,
) -> TestResult<()> {
    use sea_orm::TransactionTrait;

    // Replace the selected option atomically. The database's select
    // cardinality guard deliberately refuses adding a second option.
    let txn = writer.begin().await?;
    let removed = txn.execute_raw(Statement::from_sql_and_values(
        DbBackend::Postgres,
        "DELETE FROM product_variant_attribute_value_options WHERE tenant_id = $1 AND value_id = $2 AND option_id = $3",
        [TENANT_ID.into(), value_id.into(), previous.into()],
    )).await?;
    assert_eq!(removed.rows_affected(), 1);
    txn.execute_raw(Statement::from_sql_and_values(
        DbBackend::Postgres,
        "INSERT INTO product_variant_attribute_value_options (tenant_id, value_id, option_id) VALUES ($1, $2, $3)",
        [TENANT_ID.into(), value_id.into(), next.into()],
    )).await?;
    txn.commit().await?;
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
    use rustok_taxonomy::{SyncModuleCategoryInput, sync_module_category_in_tx};
    use sea_orm::TransactionTrait;
    let txn = database.writer.begin().await?;
    sync_module_category_in_tx(
        &txn,
        TENANT_ID,
        SyncModuleCategoryInput {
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
        },
    )
    .await?;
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

    #[tokio::test]
    #[ignore = "requires an isolated PostgreSQL database"]
    async fn selected_pricing_product_revision_preserves_exact_refresh_cause_and_atomic_rollback()
    -> TestResult<()> {
        let database = TestDatabase::setup()
            .await?
            .ok_or("explicit test database required")?;
        let result = exercise_selected_price_revision(&database).await;
        let cleanup = database.cleanup().await;
        result?;
        cleanup
    }

    async fn exercise_selected_price_revision(database: &TestDatabase) -> TestResult<()> {
        use rustok_commerce_foundation::dto::PriceInput;
        use rustok_events::{DomainEvent, EventEnvelope};
        use rustok_outbox_storage::entity as outbox;
        use sea_orm::{ColumnTrait, EntityTrait, PaginatorTrait, QueryFilter};

        let manager = SchemaManager::new(&database.migration);
        for migration in rustok_region::migrations::migrations()
            .into_iter()
            .chain(rustok_pricing::migrations::migrations())
            .chain(rustok_outbox::OutboxModule.migrations())
        {
            migration.up(&manager).await?;
        }
        let writer = &database.writer;
        let events = TransactionalEventBus::new(Arc::new(rustok_outbox::OutboxTransport::new(
            writer.clone(),
        )));
        let product =
            rustok_product::ProductCatalogReadRuntime::in_process(writer.clone(), events.clone());
        let service =
            PricingService::new_with_product_catalog_read_runtime(writer.clone(), events, product)
                .with_channel_runtime(Some(
                    rustok_distribution::in_process_pricing_channel_runtime(writer.clone()),
                ));
        let price = |currency: &str, amount: i64, channel_id: Option<Uuid>| PriceInput {
            currency_code: currency.into(),
            amount: Decimal::from(amount),
            channel_id,
            channel_slug: None,
            compare_at_amount: None,
        };
        let revision = || async { live_variant_revision(writer, VARIANT_A_ID).await };
        let counts = || async {
            let row = writer
                .query_one_raw(Statement::from_string(
                    DbBackend::Postgres,
                    "SELECT (SELECT count(*) FROM product_index_refresh_causes) AS causes,
                        (SELECT count(*) FROM product_variant_index_refresh_ledger) AS targets",
                ))
                .await?
                .ok_or("missing Product refresh counts")?;
            Ok::<_, Box<dyn Error + Send + Sync>>((
                row.try_get::<i64>("", "causes")?,
                row.try_get::<i64>("", "targets")?,
            ))
        };
        let previous = revision().await?;
        let (causes_before, targets_before) = counts().await?;
        let actor = Uuid::new_v4();
        service
            .set_prices(
                TENANT_ID,
                actor,
                VARIANT_A_ID,
                vec![
                    price("USD", 10, None),
                    price("EUR", 20, None),
                    price("USD", 30, Some(CHANNEL_A_ID)),
                ],
            )
            .await?;
        let current = revision().await?;
        assert_eq!(current, previous + 1);
        assert_eq!(counts().await?, (causes_before + 1, targets_before + 1));

        let rows = outbox::Entity::find()
            .filter(outbox::Column::EventType.eq("price.updated"))
            .all(writer)
            .await?;
        assert_eq!(rows.len(), 3);
        let mut expected_event = None;
        for row in rows {
            let envelope: EventEnvelope = serde_json::from_value(row.payload)?;
            assert_eq!(envelope.actor_id, Some(actor));
            if matches!(envelope.event, DomainEvent::PriceUpdated { currency, new_amount: 2000, .. } if currency == "EUR")
            {
                expected_event = Some(envelope.id);
            }
        }
        let expected_event = expected_event.ok_or("unscoped Pricing event missing")?;
        let row = writer
            .query_one_raw(Statement::from_sql_and_values(
                DbBackend::Postgres,
                "SELECT c.root_event_id, c.product_id, c.variant_id, c.actor_id, l.source_version
             FROM product_index_refresh_causes c JOIN product_variant_index_refresh_ledger l
               ON l.root_event_id = c.root_event_id AND l.tenant_id = c.tenant_id
               AND l.product_id = c.product_id AND l.variant_id = c.variant_id
             WHERE c.tenant_id = $1 AND c.actor_id = $2",
                [TENANT_ID.into(), actor.into()],
            ))
            .await?
            .ok_or("missing exact Product cause and target")?;
        assert_eq!(row.try_get::<Uuid>("", "root_event_id")?, expected_event);
        assert_eq!(row.try_get::<Uuid>("", "product_id")?, PRODUCT_A_ID);
        assert_eq!(row.try_get::<Uuid>("", "variant_id")?, VARIANT_A_ID);
        assert_eq!(row.try_get::<Uuid>("", "actor_id")?, actor);
        assert_eq!(row.try_get::<i64>("", "source_version")? as u64, current);

        // Refuse the final Product ledger insertion after the revision and cause
        // were written. All participants must roll back their earlier changes.
        writer
            .execute_unprepared(
                r#"
            CREATE FUNCTION fixture_reject_pricing_refresh() RETURNS trigger
            LANGUAGE plpgsql AS $$ BEGIN RAISE EXCEPTION 'fixture refuses Product refresh'; END; $$;
            CREATE TRIGGER fixture_reject_pricing_refresh BEFORE INSERT
            ON product_variant_index_refresh_ledger FOR EACH ROW
            EXECUTE FUNCTION fixture_reject_pricing_refresh();
        "#,
            )
            .await?;
        assert!(
            service
                .set_prices(
                    TENANT_ID,
                    Uuid::new_v4(),
                    VARIANT_A_ID,
                    vec![price("USD", 11, None), price("GBP", 40, None),]
                )
                .await
                .is_err()
        );
        assert_eq!(revision().await?, current);
        assert_eq!(counts().await?, (causes_before + 1, targets_before + 1));
        assert_eq!(outbox::Entity::find().count(writer).await?, 3);
        assert_eq!(
            service.get_price(TENANT_ID, VARIANT_A_ID, "USD").await?,
            Some(Decimal::from(10))
        );
        assert_eq!(
            service.get_price(TENANT_ID, VARIANT_A_ID, "GBP").await?,
            None
        );
        Ok(())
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
        let service = embedded_pricing_service(
            database.source.clone(),
            TransactionalEventBus::new(Arc::new(MemoryTransport::new())),
        )
        .with_channel_runtime(Some(
            rustok_distribution::in_process_pricing_channel_runtime(database.source.clone()),
        ));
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
        let pricing = embedded_pricing_service(
            database.source.clone(),
            TransactionalEventBus::new(Arc::new(MemoryTransport::new())),
        )
        .with_channel_runtime(Some(
            rustok_distribution::in_process_pricing_channel_runtime(database.source.clone()),
        ));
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
        let pricing = embedded_pricing_service(
            database.source.clone(),
            TransactionalEventBus::new(Arc::new(MemoryTransport::new())),
        )
        .with_channel_runtime(Some(
            rustok_distribution::in_process_pricing_channel_runtime(database.source.clone()),
        ));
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
        // The previous USD scope has a terminal receipt at revision 7.
        // Model a destination that has since advanced independently: the old
        // receipt cannot prove that the configured projection is still current.
        let usd_key = key("USD");
        writer
            .execute_unprepared(&format!(
                "UPDATE index_entities SET source_version = 8 WHERE entity_id = '{usd_key}'"
            ))
            .await?;
        assert!(matches!(
            refresh().await,
            Err(BasePriceIndexRefreshError::NewerIndexRevision)
        ));
        assert_eq!(
            pending_revision(&database.source, VARIANT_A_ID).await?,
            Some(7)
        );
        writer
            .execute_unprepared(&format!(
                "UPDATE index_entities SET source_version = 7 WHERE entity_id = '{usd_key}'"
            ))
            .await?;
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
        let pricing = embedded_pricing_service(
            database.source.clone(),
            TransactionalEventBus::new(Arc::new(MemoryTransport::new())),
        )
        .with_channel_runtime(Some(
            rustok_distribution::in_process_pricing_channel_runtime(database.source.clone()),
        ));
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
        let pricing = embedded_pricing_service(
            database.source.clone(),
            TransactionalEventBus::new(Arc::new(MemoryTransport::new())),
        )
        .with_channel_runtime(Some(
            rustok_distribution::in_process_pricing_channel_runtime(database.source.clone()),
        ));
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
        let links =
            rustok_distribution::pricing_index::plan_base_price_index_links(&mixed_snapshot)?;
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
        let pricing = embedded_pricing_service(
            database.source.clone(),
            TransactionalEventBus::new(Arc::new(MemoryTransport::new())),
        )
        .with_channel_runtime(Some(
            rustok_distribution::in_process_pricing_channel_runtime(database.source.clone()),
        ));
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

        let pricing = Arc::new(
            embedded_pricing_service(
                database.source.clone(),
                TransactionalEventBus::new(Arc::new(MemoryTransport::new())),
            )
            .with_channel_runtime(Some(
                rustok_distribution::in_process_pricing_channel_runtime(database.source.clone()),
            )),
        );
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
        let expired = writer
            .execute_raw(Statement::from_sql_and_values(
                DbBackend::Postgres,
                "UPDATE pricing_base_price_refresh_config
             SET sweep_lease_until = clock_timestamp() - INTERVAL '1 second'
             WHERE tenant_id = $1 AND sweep_lease_id = $2",
                [TENANT_ID.into(), abandoned.lease_id.into()],
            ))
            .await?;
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
        let service = embedded_pricing_service(
            database.source.clone(),
            TransactionalEventBus::new(Arc::new(MemoryTransport::new())),
        )
        .with_channel_runtime(Some(
            rustok_distribution::in_process_pricing_channel_runtime(database.source.clone()),
        ));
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

#[track_caller]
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
    scoped_fixture_connection(None, database_url, schema_name, application_name).await
}

async fn scoped_fixture_connection(
    fixture: Option<&PostgresDatabase>,
    database_url: &str,
    schema_name: &str,
    application_name: &str,
) -> TestResult<DatabaseConnection> {
    let db = match fixture {
        Some(fixture) => fixture.connect_single_session().await?,
        None => connect(database_url).await?,
    };
    db.execute_unprepared(&format!(r#"SET search_path TO "{schema_name}""#))
        .await?;
    db.execute_unprepared(&format!("SET application_name TO '{application_name}'"))
        .await?;
    Ok(db)
}

#[cfg(feature = "mod-pricing")]
fn embedded_pricing_service(
    db: sea_orm::DatabaseConnection,
    events: rustok_core::events::TransactionalEventBus,
) -> rustok_pricing::PricingService {
    let product = rustok_product::ProductCatalogReadRuntime::in_process(db.clone(), events.clone());
    rustok_pricing::PricingService::new_with_product_catalog_read_runtime(db, events, product)
}
