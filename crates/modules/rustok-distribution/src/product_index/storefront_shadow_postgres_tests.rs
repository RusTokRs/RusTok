#[path = "storefront_federation_postgres.rs"]
mod federation;

use std::{env, error::Error, sync::Arc, time::Duration};

use rustok_api::{PortActor, PortContext};
use rustok_core::{MigrationSource, ModuleRegistry};
use rustok_index::{
    EntityKey, EntityName, FieldName, FieldPath, IndexModule, IndexSourceLoadRequest, IndexValue,
    LocaleKey, ModuleName, MutationApplyOutcome, MutationDelivery, PostgresMutationStore,
    PostgresSchemaRegistrationStore, SchemaRef, SchemaVersion, SharedIndexQueryRuntime,
    SharedIndexSchemaRegistry, SharedIndexSourceRegistry, materialize_index_source_registry,
    materialize_postgres_index_query_runtime, materialize_postgres_index_sources,
};
use rustok_outbox::{OutboxTransport, TransactionalEventBus};
use rustok_product::ports::{NoopProductTaxonomyPort, ProductTaxonomyPort};
use rustok_product::{
    ProductCatalogReadRuntime, StorefrontProductListQuery, StorefrontProductListQueryExt,
    StorefrontProductSortDirection,
};
use rustok_taxonomy_ports::TaxonomyTermNamesReadPort;
use sea_orm::{
    ConnectOptions, ConnectionTrait, Database, DatabaseConnection, DbBackend, Statement,
};
use sea_orm_migration::{MigrationTrait, MigratorTrait, SchemaManager};
use uuid::Uuid;

use super::{
    PRODUCT_SCHEMA_ROUTING_KEY, ProductStorefrontIndexBudgetedProjectionExecutor,
    ProductStorefrontIndexServingBudget, ProductStorefrontIndexServingBudgetObservation,
    ProductStorefrontIndexShadowExecutor, channel_relation_resolver::embedded_relation_resolver,
    classify_product_storefront_index_serving_budget,
};

const DATABASE_ENV: &str = "RUSTOK_PRODUCT_STOREFRONT_EQUIVALENCE_DATABASE_URL";
const PRODUCT_SOURCE: &str = "product-postgres-primary";
const TENANT_ID: Uuid = Uuid::from_u128(0x5100);
const CHANNEL_ID: Uuid = Uuid::from_u128(0x5200);
const PRODUCT_A: Uuid = Uuid::from_u128(0x5301);
const PRODUCT_B: Uuid = Uuid::from_u128(0x5302);
const PRODUCT_C: Uuid = Uuid::from_u128(0x5303);
const LOCALIZED_CARD_MEDIA_ID: Uuid = Uuid::from_u128(0x5904);
const FIXED_TIME: &str = "2026-08-08T06:00:00Z";

type TestResult<T> = Result<T, Box<dyn Error + Send + Sync>>;

struct ProductMigrator;

#[async_trait::async_trait]
impl MigratorTrait for ProductMigrator {
    fn migrations() -> Vec<Box<dyn MigrationTrait>> {
        rustok_product::migrations::migrations()
    }
}

struct TestDatabase {
    control: DatabaseConnection,
    source: DatabaseConnection,
    mutation: DatabaseConnection,
    query: DatabaseConnection,
    owner: DatabaseConnection,
    schema_name: String,
}

impl TestDatabase {
    async fn setup() -> TestResult<Option<Self>> {
        let Some(database_url) = database_url() else {
            #[allow(clippy::print_stderr)]
            {
                eprintln!(
                    "{DATABASE_ENV} is not set to a PostgreSQL URL; skipping Product Storefront localized equivalence packet"
                );
            }
            return Ok(None);
        };

        let control = connect(&database_url).await?;
        let suffix = Uuid::new_v4().simple().to_string();
        let schema_name = format!("rustok_product_storefront_eq_{suffix}");
        control
            .execute_unprepared(&format!(r#"CREATE SCHEMA "{schema_name}""#))
            .await?;

        let migration = scoped_connection(
            &database_url,
            &schema_name,
            &format!("product_storefront_eq_migration_{suffix}"),
        )
        .await?;
        create_migration_prerequisites(&migration).await?;
        ProductMigrator::up(&migration, None).await?;
        let manager = SchemaManager::new(&migration);
        for migration_step in IndexModule.migrations() {
            migration_step.up(&manager).await?;
        }
        seed_products(&migration).await?;
        let resolver = embedded_relation_resolver(migration.clone());
        for product_id in [PRODUCT_A, PRODUCT_B, PRODUCT_C] {
            resolver.reconcile_product(TENANT_ID, product_id).await?;
        }
        migration.close().await?;

        Ok(Some(Self {
            control,
            source: scoped_connection(
                &database_url,
                &schema_name,
                &format!("product_storefront_eq_source_{suffix}"),
            )
            .await?,
            mutation: scoped_connection(
                &database_url,
                &schema_name,
                &format!("product_storefront_eq_mutation_{suffix}"),
            )
            .await?,
            query: scoped_connection(
                &database_url,
                &schema_name,
                &format!("product_storefront_eq_query_{suffix}"),
            )
            .await?,
            owner: scoped_connection(
                &database_url,
                &schema_name,
                &format!("product_storefront_eq_owner_{suffix}"),
            )
            .await?,
            schema_name,
        }))
    }

    async fn cleanup(self) -> TestResult<()> {
        self.source.close().await?;
        self.mutation.close().await?;
        self.query.close().await?;
        self.owner.close().await?;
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

struct EvidenceRuntime {
    sources: SharedIndexSourceRegistry,
    schemas: SharedIndexSchemaRegistry,
    query: SharedIndexQueryRuntime,
    mutations: PostgresMutationStore,
}

#[tokio::test]
async fn product_storefront_localized_postgres_retains_owner_shadow_identity_and_projection_evidence()
-> TestResult<()> {
    let Some(database) = TestDatabase::setup().await? else {
        return Ok(());
    };
    let outcome = run_localized_projection_evidence(&database).await;
    let cleanup = database.cleanup().await;
    outcome?;
    cleanup
}

#[tokio::test]
async fn product_storefront_localized_postgres_retains_literal_search_and_equal_timestamp_paging_evidence()
-> TestResult<()> {
    let Some(database) = TestDatabase::setup().await? else {
        return Ok(());
    };
    let outcome = run_literal_search_and_paging_evidence(&database).await;
    let cleanup = database.cleanup().await;
    outcome?;
    cleanup
}

#[cfg(all(feature = "mod-pricing", feature = "mod-region"))]
#[tokio::test]
async fn product_storefront_card_details_match_pricing_owner_for_channel_and_currency()
-> TestResult<()> {
    let Some(database) = TestDatabase::setup().await? else {
        return Ok(());
    };
    let outcome = run_storefront_pricing_card_evidence(&database).await;
    let cleanup = database.cleanup().await;
    outcome?;
    cleanup
}

#[cfg(all(feature = "mod-pricing", feature = "mod-region"))]
async fn seed_storefront_card_prices(
    database: &TestDatabase,
    events: TransactionalEventBus,
) -> TestResult<Arc<rustok_product::ports::NativeProductPricingPort>> {
    use rust_decimal::Decimal;
    use rustok_product::InitialPrice;
    use sea_orm::TransactionTrait;

    let manager = SchemaManager::new(&database.owner);
    for migration in rustok_region::migrations::migrations()
        .into_iter()
        .chain(rustok_pricing::migrations::migrations())
        .chain(rustok_outbox::OutboxModule.migrations())
    {
        migration.up(&manager).await?;
    }
    let variant = Uuid::from_u128(0x5911);
    database.owner.execute_raw(Statement::from_sql_and_values(
        DbBackend::Postgres,
        "INSERT INTO product_variants (id, product_id, tenant_id, sku) VALUES ($1, $2, $3, 'card-price-sku')",
        vec![variant.into(), PRODUCT_A.into(), TENANT_ID.into()],
    )).await?;
    let pricing = rustok_pricing::in_process_product_pricing_port(
        Some(rustok_product::in_process_product_variant_pricing_reference_port()),
        events,
        Some(crate::in_process_pricing_channel_runtime(
            database.owner.clone(),
        )),
    );
    let mut prices = Vec::new();
    for (currency, amount, scoped, compare_at) in [
        ("USD", 9, false, None),
        ("USD", 12, true, Some(15)),
        ("EUR", 7, false, None),
    ] {
        prices.push(InitialPrice {
            variant_id: variant,
            channel_id: scoped.then_some(CHANNEL_ID),
            channel_slug: scoped.then(|| "online".to_owned()),
            currency_code: currency.to_owned(),
            amount: Decimal::from(amount),
            compare_at_amount: compare_at.map(Decimal::from),
        });
    }
    let tx = database.owner.begin().await?;
    pricing
        .create_initial_prices_in_tx(&tx, TENANT_ID, Uuid::from_u128(0x5912), prices)
        .await?;
    tx.commit().await?;
    embedded_relation_resolver(database.owner.clone())
        .reconcile_product(TENANT_ID, PRODUCT_A)
        .await?;
    Ok(pricing)
}

#[cfg(all(feature = "mod-pricing", feature = "mod-region"))]
async fn run_storefront_pricing_card_evidence(database: &TestDatabase) -> TestResult<()> {
    use rust_decimal::Decimal;
    use rustok_product::StorefrontProductCardDetailsRequest;

    let image = Uuid::from_u128(0x5913);
    let media = Uuid::from_u128(0x5914);
    let alt = Uuid::from_u128(0x5915);
    database
        .owner
        .execute_unprepared(&format!(
            r#"
INSERT INTO product_images (id, product_id, media_id, position)
VALUES ('{image}', '{PRODUCT_A}', '{media}', 1);
INSERT INTO product_image_translations (id, image_id, locale, alt_text)
VALUES ('{alt}', '{image}', 'en', 'Card photo');
"#
        ))
        .await?;
    let events = TransactionalEventBus::new(Arc::new(OutboxTransport::new(database.owner.clone())));
    let pricing = seed_storefront_card_prices(database, events.clone()).await?;
    let runtime = index_runtime(database).await?;
    materialize_products(&runtime).await?;
    // Compare the same priced cards through a real Product gRPC boundary. The owner
    // has the existing native Pricing adapter; the Index consumer has no schema port.
    use rustok_product_ports::grpc::{
        GrpcProductCatalogReadProvider, ProductCatalogGrpcBearerInterceptor,
        ProductCatalogGrpcService,
        proto::product_catalog_read_service_server::ProductCatalogReadServiceServer,
    };
    use tokio_stream::wrappers::TcpListenerStream;
    use tonic::transport::{Endpoint, Server};

    let catalog = Arc::new(
        rustok_product::CatalogService::new(database.owner.clone(), events.clone())
            .with_pricing_port(pricing.clone()),
    );
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await?;
    let address = listener.local_addr()?;
    let token = "m7-priced-storefront-fixture";
    let service = ProductCatalogReadServiceServer::with_interceptor(
        ProductCatalogGrpcService::new(catalog.clone()).with_storefront_tag_read_port(catalog),
        ProductCatalogGrpcBearerInterceptor::from_bearer_token(
            token,
            PortActor::service("m7-evidence"),
        )?,
    );
    let (stop, shutdown) = tokio::sync::oneshot::channel::<()>();
    let server = tokio::spawn(async move {
        Server::builder()
            .add_service(service)
            .serve_with_incoming_shutdown(TcpListenerStream::new(listener), async {
                let _ = shutdown.await;
            })
            .await
    });
    let remote = Arc::new(
        GrpcProductCatalogReadProvider::connect(Endpoint::from_shared(format!(
            "http://{address}"
        ))?)
        .await?
        .with_bearer_token(token)?,
    );
    let external = ProductStorefrontIndexShadowExecutor::new(
        ProductCatalogReadRuntime::external(remote.clone()).with_storefront_tag_read_port(remote),
        runtime.query.clone(),
    );

    let owner = ProductCatalogReadRuntime::in_process_with_collaborators(
        database.owner.clone(),
        events,
        Some(pricing),
        None,
        None,
    );
    let executor = ProductStorefrontIndexShadowExecutor::new(owner.clone(), runtime.query.clone());

    for (currency, expected, sale) in [("USD", 12, true), ("EUR", 7, false)] {
        let query = storefront_query(None, StorefrontProductSortDirection::Asc, 1, 1)?
            .with_currency_code(Some(currency.to_owned()))?;
        let execution = executor
            .execute(
                port_context(),
                "en".to_owned(),
                Some("online".to_owned()),
                Some(CHANNEL_ID),
                query,
            )
            .await?;
        assert!(
            execution
                .comparison
                .is_some_and(|comparison| comparison.is_match())
        );
        let details = execution
            .card_details
            .as_ref()
            .ok_or("missing priced card details")?
            .as_ref()
            .map_err(|error| error.to_string())?;
        assert_eq!(details.len(), 1);
        assert_eq!(details[0].product_id, PRODUCT_A);
        let price = details[0].price_from.as_ref().ok_or("missing price")?;
        assert_eq!(price.currency_code, currency);
        assert_eq!(price.amount, Decimal::from(expected));
        assert_eq!(price.on_sale, sale);
        assert_eq!(
            details[0].price_from,
            execution.authoritative.items[0].price_from
        );
        let external_page = external
            .execute(
                port_context(),
                "en".into(),
                Some("online".into()),
                Some(CHANNEL_ID),
                storefront_query(None, StorefrontProductSortDirection::Asc, 1, 1)?
                    .with_currency_code(Some(currency.into()))?,
            )
            .await?;
        assert_eq!(external_page.card_parity, Some(Ok(())));
        let external_details = external_page
            .card_details
            .ok_or("missing gRPC priced card details")??;
        assert_eq!(&external_details, details);
    }
    let mut filtered = storefront_query(None, StorefrontProductSortDirection::Asc, 1, 1)?;
    filtered.category_id = Some(Uuid::from_u128(0x5923));
    let blocked = external
        .execute_projected(
            port_context(),
            "en".into(),
            Some("online".into()),
            Some(CHANNEL_ID),
            filtered,
        )
        .await;
    assert!(matches!(
        blocked,
        Err(super::storefront_shadow_executor::ProductStorefrontIndexShadowProjectionError::CategoryReadPortUnavailable)
    ));
    let _ = stop.send(());
    server.await??;

    verify_product_card_sql_deadlines(database, &owner, executor).await?;

    let read = owner.read_port();
    let request = StorefrontProductCardDetailsRequest {
        product_ids: vec![PRODUCT_A, PRODUCT_A],
        fallback_locale: Some("en".to_owned()),
        public_channel_slug: "online".to_owned(),
        currency_code: None,
    };
    let duplicate = read
        .load_storefront_product_card_details(port_context(), request.clone())
        .await
        .unwrap_err();
    assert_eq!(
        duplicate.code,
        "product.storefront_card_details_request_invalid"
    );
    let foreign = read
        .load_storefront_product_card_details(
            PortContext::new(
                Uuid::from_u128(0x5920).to_string(),
                PortActor::system(),
                "fi",
                "foreign-card",
            )
            .with_deadline(Duration::from_secs(5)),
            StorefrontProductCardDetailsRequest {
                product_ids: vec![PRODUCT_A],
                ..request
            },
        )
        .await
        .unwrap_err();
    assert_eq!(
        foreign.code,
        "product.storefront_card_details_scope_changed"
    );
    Ok(())
}

#[cfg(all(feature = "mod-pricing", feature = "mod-region"))]
async fn verify_product_card_sql_deadlines(
    database: &TestDatabase,
    owner: &ProductCatalogReadRuntime,
    executor: ProductStorefrontIndexShadowExecutor,
) -> TestResult<()> {
    use super::storefront_budgeted_execution::{
        ProductStorefrontIndexBudgetedCardDetailsError, StorefrontBudgetedExecutionParams,
    };
    use rustok_api::PortErrorKind;
    use sea_orm::TransactionTrait;

    let query = storefront_query(None, StorefrontProductSortDirection::Asc, 1, 1)?
        .with_currency_code(Some("USD".to_owned()))?;
    let authoritative = owner
        .read_port()
        .list_filtered_published_products(
            port_context(),
            rustok_product::FilteredPublishedProductsRequest {
                brand_id: None,
                locale: Some("fi".into()),
                fallback_locale: Some("en".into()),
                public_channel_slug: Some("online".into()),
                query: query.clone(),
            },
        )
        .await?;
    let original = &authoritative.items[0];
    assert_eq!(original.id, PRODUCT_A);
    assert_eq!(
        original
            .primary_image
            .as_ref()
            .and_then(|image| image.alt_text.as_deref()),
        Some("Card photo")
    );
    assert!(original.price_from.is_some());

    let budget = ProductStorefrontIndexServingBudget::new(500, 500, 450, 100)?;
    let budgeted = ProductStorefrontIndexBudgetedProjectionExecutor::new(executor);
    let execute = || {
        let context = port_context();
        let decision = classify_product_storefront_index_serving_budget(
            &context,
            Some(budget),
            ProductStorefrontIndexServingBudgetObservation {
                remaining_ms: Some(4_500),
                tag_hydration_available: true,
                card_details_available: true,
            },
        );
        budgeted.execute_after_owner(
            authoritative.clone(),
            StorefrontBudgetedExecutionParams {
                context,
                fallback_locale: "en".into(),
                public_channel_slug: Some("online".into()),
                public_channel_id: Some(CHANNEL_ID),
                query: query.clone(),
                decision,
            },
        )
    };
    let session =
        || async {
            let row = database.owner.query_one_raw(Statement::from_string(
            DbBackend::Postgres,
            "SELECT current_setting('statement_timeout') AS timeout, pg_backend_pid() AS pid",
        )).await?.ok_or("missing Product pool session")?;
            Ok::<_, Box<dyn Error + Send + Sync>>((
                row.try_get::<String>("", "timeout")?,
                row.try_get::<i32>("", "pid")?,
            ))
        };
    let original_session = session().await?;
    for table in [
        "product_images",
        "product_image_translations",
        "product_variants",
        "prices",
    ] {
        let blocker = database.source.begin().await?;
        blocker
            .execute_unprepared(&format!("LOCK TABLE {table} IN ACCESS EXCLUSIVE MODE"))
            .await?;
        let qualified = format!("{}.{}", database.schema_name, table);
        let waiting = || async {
            let row = database
                .control
                .query_one_raw(Statement::from_sql_and_values(
                    DbBackend::Postgres,
                    "SELECT EXISTS (
                    SELECT 1 FROM pg_locks
                    WHERE pid = $1 AND relation = to_regclass($2) AND NOT granted
                ) AS waiting",
                    [original_session.1.into(), qualified.clone().into()],
                ))
                .await?
                .ok_or("missing Product lock observer")?;
            Ok::<_, Box<dyn Error + Send + Sync>>(row.try_get::<bool>("", "waiting")?)
        };
        let observed_sql = async {
            while !waiting().await? {
                tokio::time::sleep(Duration::from_millis(5)).await;
            }
            Ok::<_, Box<dyn Error + Send + Sync>>(())
        };
        let (error, ()) = tokio::time::timeout(Duration::from_secs(4), async {
            tokio::try_join!(
                async {
                    if table == "product_variants" {
                        // Index freshness touches variants too. Probe Product
                        // directly so Index cannot consume the blocker first.
                        let result = owner
                            .read_port()
                            .load_storefront_product_card_details(
                                port_context().with_deadline(Duration::from_millis(450)),
                                rustok_product::StorefrontProductCardDetailsRequest {
                                    product_ids: vec![PRODUCT_A],
                                    fallback_locale: Some("en".into()),
                                    public_channel_slug: "online".into(),
                                    currency_code: Some("USD".into()),
                                },
                            )
                            .await;
                        return Ok::<_, Box<dyn Error + Send + Sync>>(
                            result.expect_err("blocked variant lookup returned cards"),
                        );
                    }
                    let result = execute().await?;
                    assert_eq!(result.authoritative.total, authoritative.total);
                    assert_eq!(
                        result.authoritative.items[0].primary_image,
                        original.primary_image
                    );
                    assert_eq!(
                        result.authoritative.items[0].price_from,
                        original.price_from
                    );
                    match result.card_details {
                        Some(Err(ProductStorefrontIndexBudgetedCardDetailsError::Owner(error))) => {
                            Ok(error)
                        }
                        outcome => Err(format!(
                            "{table}: did not receive a Product SQL timeout: {outcome:?}"
                        )
                        .into()),
                    }
                },
                observed_sql,
            )
        })
        .await
        .map_err(|_| format!("{table}: timed out waiting for Product to reach the SQL lock"))??;
        assert_eq!(error.kind, PortErrorKind::Timeout, "{table}");
        assert_eq!(
            error.code, "product.storefront_card_details_sql_deadline",
            "{table}"
        );
        assert!(
            !waiting().await?,
            "{table}: Product returned while SQL was still blocked"
        );
        assert_eq!(
            tokio::time::timeout(Duration::from_secs(2), session()).await??,
            original_session
        );
        blocker.rollback().await?;
        assert_eq!(execute().await?.card_parity, Some(Ok(())));
    }
    #[allow(clippy::print_stdout)]
    {
        println!(
            "M7 card SQL: four blocked Product/Pricing statements stopped before caller timeout; owner cards and pooled session preserved"
        );
    }
    Ok(())
}

const CATEGORY_FACET: Uuid = Uuid::from_u128(0x5506);

struct FacetSnapshotWriter {
    db: DatabaseConnection,
    fired: std::sync::atomic::AtomicBool,
}

const CATEGORY_ROOT: Uuid = Uuid::from_u128(0x5501);
const CATEGORY_CHILD: Uuid = Uuid::from_u128(0x5502);
const CATEGORY_SIBLING: Uuid = Uuid::from_u128(0x5503);
const CATEGORY_DELETED: Uuid = Uuid::from_u128(0x5504);
const CATEGORY_UNKNOWN: Uuid = Uuid::from_u128(0x5505);

struct CategoryTaxonomyFixture {
    reparented: bool,
    facet_writer: Option<FacetSnapshotWriter>,
}

#[async_trait::async_trait]
impl TaxonomyTermNamesReadPort for CategoryTaxonomyFixture {
    async fn read_term_names(
        &self,
        context: PortContext,
        request: rustok_taxonomy_ports::ReadTaxonomyTermNamesRequest,
    ) -> Result<std::collections::BTreeMap<Uuid, String>, rustok_api::PortError> {
        NoopProductTaxonomyPort
            .read_term_names(context, request)
            .await
    }
}

#[async_trait::async_trait]
impl
    ProductTaxonomyPort<
        sea_orm::DatabaseConnection,
        sea_orm::DatabaseTransaction,
        rustok_product::CommerceError,
        rustok_product::category_image_admin::CategoryImageScope,
    > for CategoryTaxonomyFixture
{
    async fn resolve_term_names_in_tx(
        &self,
        txn: &sea_orm::DatabaseTransaction,
        tenant_id: Uuid,
        term_ids: &[Uuid],
        locale: &str,
        fallback_locale: Option<&str>,
    ) -> Result<std::collections::HashMap<Uuid, String>, rustok_product::CommerceError> {
        NoopProductTaxonomyPort
            .resolve_term_names_in_tx(txn, tenant_id, term_ids, locale, fallback_locale)
            .await
    }

    async fn ensure_product_tags_in_tx(
        &self,
        txn: &sea_orm::DatabaseTransaction,
        tenant_id: Uuid,
        locale: &str,
        tag_names: &[String],
    ) -> Result<Vec<Uuid>, rustok_product::CommerceError> {
        NoopProductTaxonomyPort
            .ensure_product_tags_in_tx(txn, tenant_id, locale, tag_names)
            .await
    }

    async fn sync_category_translation_in_tx(
        &self,
        txn: &sea_orm::DatabaseTransaction,
        tenant_id: Uuid,
        input: rustok_product::ports::ProductTaxonomyCategoryTranslationInput,
    ) -> Result<(), rustok_product::CommerceError> {
        NoopProductTaxonomyPort
            .sync_category_translation_in_tx(txn, tenant_id, input)
            .await
    }

    async fn load_scoped_categories(
        &self,
        _conn: rustok_product::ports::TaxonomyConnection<'_>,
        tenant_id: Uuid,
        category_ids: Option<&[Uuid]>,
        _locale: &str,
        _fallback_locale: Option<&str>,
    ) -> Result<
        Vec<rustok_product::ports::ProductTaxonomyCategorySnapshot>,
        rustok_product::CommerceError,
    > {
        // The Product facet reader already fetched definitions/labels before
        // requesting the subtree. Commit a different facet state right here.
        if let Some(writer) = &self.facet_writer
            && !writer.fired.swap(true, std::sync::atomic::Ordering::SeqCst)
        {
            use sea_orm::TransactionTrait;
            let tx = writer.db.begin().await?;
            tx.execute_unprepared(&format!(r#"
UPDATE product_attribute_translations SET label = 'After' WHERE attribute_id = '{CATEGORY_FACET}';
UPDATE products SET metadata = '{{"channel_visibility":{{"allowed_channel_slugs":["elsewhere"]}}}}'::jsonb
WHERE id = '{PRODUCT_A}';
"#)).await?;
            tx.commit().await?;
        }
        assert_eq!(tenant_id, TENANT_ID);
        Ok(category_ids
            .expect("Product requests bounded category identities")
            .iter()
            .copied()
            .map(|id| {
                let parent_id = match id {
                    CATEGORY_CHILD if self.reparented => Some(CATEGORY_SIBLING),
                    CATEGORY_CHILD | CATEGORY_DELETED => Some(CATEGORY_ROOT),
                    CATEGORY_ROOT | CATEGORY_SIBLING => None,
                    _ => panic!("unexpected category identity {id}"),
                };
                rustok_product::ports::ProductTaxonomyCategorySnapshot {
                    id,
                    parent_id,
                    canonical_key: format!("product-category-{id}"),
                    scope_type: "module".to_owned(),
                    scope_value: Some("product".to_owned()),
                    slug: format!("category-{id}"),
                    name: format!("Category {id}"),
                    description: None,
                    position: 0,
                    available_locales: vec!["en".to_owned()],
                    image_media_id: None,
                }
            })
            .collect())
    }
}

#[tokio::test]
async fn product_storefront_category_subtree_matches_owner_before_and_after_reparenting()
-> TestResult<()> {
    let Some(database) = TestDatabase::setup().await? else {
        return Ok(());
    };
    let outcome = query_storefront_category_subtree(&database).await;
    let cleanup = database.cleanup().await;
    outcome?;
    cleanup
}

async fn seed_category_fixture(database: &TestDatabase) -> TestResult<()> {
    database
        .source
        .execute_unprepared(&format!(
            r#"
INSERT INTO taxonomy_terms (id, tenant_id, kind, scope_type, scope_value, canonical_key) VALUES
    ('{CATEGORY_ROOT}', '{TENANT_ID}', 'category', 'module', 'product', 'product-category-{CATEGORY_ROOT}'),
    ('{CATEGORY_CHILD}', '{TENANT_ID}', 'category', 'module', 'product', 'product-category-{CATEGORY_CHILD}'),
    ('{CATEGORY_SIBLING}', '{TENANT_ID}', 'category', 'module', 'product', 'product-category-{CATEGORY_SIBLING}'),
    ('{CATEGORY_DELETED}', '{TENANT_ID}', 'category', 'module', 'product', 'product-category-{CATEGORY_DELETED}');
INSERT INTO catalog_categories (id, tenant_id, code, path, deleted_at) VALUES
    ('{CATEGORY_ROOT}', '{TENANT_ID}', 'root', 'root', NULL),
    ('{CATEGORY_CHILD}', '{TENANT_ID}', 'child', 'child', NULL),
    ('{CATEGORY_SIBLING}', '{TENANT_ID}', 'sibling', 'sibling', NULL),
    ('{CATEGORY_DELETED}', '{TENANT_ID}', 'deleted', 'deleted', now());
UPDATE products SET primary_category_id = '{CATEGORY_CHILD}' WHERE id = '{PRODUCT_A}';
UPDATE products SET primary_category_id = '{CATEGORY_SIBLING}' WHERE id = '{PRODUCT_B}';
UPDATE products SET primary_category_id = '{CATEGORY_DELETED}' WHERE id = '{PRODUCT_C}';
INSERT INTO product_attributes (id, tenant_id, code, value_type, scope, is_localized, is_filterable)
VALUES ('{CATEGORY_FACET}', '{TENANT_ID}', 'category_featured', 'boolean', 'product', FALSE, TRUE);
INSERT INTO product_attribute_translations (id, attribute_id, locale, label)
VALUES ('00000000-0000-0000-0000-000000005507', '{CATEGORY_FACET}', 'en', 'Before');
INSERT INTO product_attribute_values (id, tenant_id, product_id, attribute_id, value_boolean) VALUES
    ('00000000-0000-0000-0000-000000005508', '{TENANT_ID}', '{PRODUCT_A}', '{CATEGORY_FACET}', TRUE),
    ('00000000-0000-0000-0000-000000005509', '{TENANT_ID}', '{PRODUCT_B}', '{CATEGORY_FACET}', TRUE),
    ('00000000-0000-0000-0000-000000005510', '{TENANT_ID}', '{PRODUCT_C}', '{CATEGORY_FACET}', FALSE);
"#,
        ))
        .await?;
    Ok(())
}

async fn query_storefront_category_subtree(database: &TestDatabase) -> TestResult<()> {
    seed_category_fixture(database).await?;
    let runtime = index_runtime(database).await?;
    materialize_products(&runtime).await?;
    for (reparented, category, expected) in [
        (false, CATEGORY_ROOT, vec![PRODUCT_A]),
        (false, CATEGORY_DELETED, vec![]),
        (false, CATEGORY_UNKNOWN, vec![]),
        (true, CATEGORY_ROOT, vec![]),
        (true, CATEGORY_SIBLING, vec![PRODUCT_B, PRODUCT_A]),
    ] {
        let event_bus =
            TransactionalEventBus::new(Arc::new(OutboxTransport::new(database.owner.clone())));
        let owner = ProductCatalogReadRuntime::in_process_with_collaborators(
            database.owner.clone(),
            event_bus,
            None,
            None,
            Some(Arc::new(CategoryTaxonomyFixture {
                reparented,
                facet_writer: None,
            })),
        );
        let executor =
            ProductStorefrontIndexShadowExecutor::new(owner.clone(), runtime.query.clone());
        let mut query = storefront_query(None, StorefrontProductSortDirection::Desc, 1, 12)?;
        query.category_id = Some(category);
        let facets = owner
            .read_port()
            .load_storefront_catalog_facets(port_context(), category_facet_request(query.clone()))
            .await?;
        assert_eq!(facets.len(), 1);
        let facet = &facets[0];
        assert_eq!(facet.total_products, expected.len() as u64);
        let mut bucket_query = query.clone().with_pagination(1, 1);
        bucket_query
            .attribute_filters
            .push(rustok_product::ProductAttributeFilter {
                code: "category_featured".to_owned(),
                value: "true".to_owned(),
            });
        let bucket = executor
            .execute_projected(
                port_context(),
                "en".to_owned(),
                Some("online".to_owned()),
                Some(CHANNEL_ID),
                bucket_query,
            )
            .await?;
        assert_eq!(bucket.exact_count, Some(facet.total_products));
        if expected.is_empty() {
            assert!(facet.values.is_empty());
        } else {
            assert_eq!(facet.values.len(), 1);
            assert_eq!(facet.values[0].value, "true");
            assert_eq!(facet.values[0].count, facet.total_products);
        }
        // Compare Direct with the complete typed owner response, not only the
        // subset that the materialized comparison is able to reconstruct.
        let owner_context = port_context();
        let owner_input = rustok_product::FilteredPublishedProductsRequest {
            brand_id: None,
            locale: Some(owner_context.locale.clone()),
            fallback_locale: Some("en".to_owned()),
            public_channel_slug: owner_context.channel.clone(),
            query: query.clone(),
        };
        let owner_page = owner
            .read_port()
            .list_filtered_published_products(owner_context, owner_input)
            .await?;
        let execution = executor
            .execute(
                port_context(),
                "en".to_owned(),
                Some("online".to_owned()),
                Some(CHANNEL_ID),
                query,
            )
            .await?;
        assert_eq!(
            execution
                .authoritative
                .items
                .iter()
                .map(|item| item.id)
                .collect::<Vec<_>>(),
            expected,
        );
        assert_eq!(execution.authoritative.total, expected.len() as u64);
        assert_eq!(
            serde_json::to_value(&execution.authoritative)?,
            serde_json::to_value(&owner_page)?,
        );
        assert!(
            execution
                .comparison
                .is_some_and(|comparison| comparison.is_match())
        );
    }
    Ok(())
}

#[tokio::test]
async fn product_storefront_remote_category_subtree_matches_direct_and_fails_closed()
-> TestResult<()> {
    let Some(database) = TestDatabase::setup().await? else {
        return Ok(());
    };
    let outcome = run_remote_category_subtree(&database).await;
    let cleanup = database.cleanup().await;
    outcome?;
    cleanup
}

async fn run_remote_category_subtree(database: &TestDatabase) -> TestResult<()> {
    use rustok_api::PortErrorKind;
    use rustok_product_ports::grpc::{
        GrpcProductCatalogReadProvider, ProductCatalogGrpcBearerInterceptor,
        ProductCatalogGrpcService,
        proto::product_catalog_read_service_server::ProductCatalogReadServiceServer,
    };
    use rustok_product_ports::{ProductCatalogReadPort, ProductStorefrontCategoryReadPort};
    use rustok_taxonomy_ports::grpc::{
        GrpcProductCategoryParentsProvider, ProductCategoryParentsGrpcService,
    };
    use tokio_stream::wrappers::TcpListenerStream;
    use tonic::transport::{Endpoint, Server};

    seed_category_fixture(database).await?;
    database
        .source
        .execute_unprepared(&format!(
            r#"
INSERT INTO taxonomy_category_hierarchy (term_id, tenant_id, parent_term_id, position) VALUES
    ('{CATEGORY_ROOT}', '{TENANT_ID}', NULL, 0),
    ('{CATEGORY_CHILD}', '{TENANT_ID}', '{CATEGORY_ROOT}', 0),
    ('{CATEGORY_SIBLING}', '{TENANT_ID}', NULL, 0),
    ('{CATEGORY_DELETED}', '{TENANT_ID}', '{CATEGORY_ROOT}', 1);
UPDATE product_attribute_values SET value_boolean = FALSE
    WHERE tenant_id = '{TENANT_ID}' AND product_id = '{PRODUCT_B}' AND attribute_id = '{CATEGORY_FACET}'
"#,
        ))
        .await?;
    seed_localized_storefront_card(database).await?;
    let event_bus =
        TransactionalEventBus::new(Arc::new(OutboxTransport::new(database.owner.clone())));
    #[cfg(all(feature = "mod-pricing", feature = "mod-region"))]
    let pricing = seed_storefront_card_prices(database, event_bus.clone()).await?;
    let runtime = index_runtime(database).await?;
    materialize_products(&runtime).await?;

    let taxonomy_listener = tokio::net::TcpListener::bind("127.0.0.1:0").await?;
    let taxonomy_endpoint = format!("http://{}", taxonomy_listener.local_addr()?);
    let taxonomy_token = "storefront-category-taxonomy-test";
    let taxonomy = ProductCategoryParentsGrpcService::new(
        Arc::new(rustok_taxonomy::TaxonomyService::new(
            database.source.clone(),
        )),
        taxonomy_token,
        [TENANT_ID],
    )?
    .into_server();
    let (stop_taxonomy, taxonomy_shutdown) = tokio::sync::oneshot::channel::<()>();
    let taxonomy_task = tokio::spawn(async move {
        Server::builder()
            .add_service(taxonomy)
            .serve_with_incoming_shutdown(TcpListenerStream::new(taxonomy_listener), async {
                let _ = taxonomy_shutdown.await;
            })
            .await
    });
    let taxonomy_provider =
        GrpcProductCategoryParentsProvider::new(&taxonomy_endpoint, taxonomy_token, true, None)?;

    let attribute_owner = Arc::new(rustok_product::ProductCatalogSchemaService::new(
        database.owner.clone(),
        event_bus.clone(),
    ));
    let catalog = rustok_product::CatalogService::new(database.owner.clone(), event_bus)
        .with_category_parents_port(Arc::new(taxonomy_provider))
        .with_taxonomy_port(crate::in_process_product_taxonomy_port(
            database.owner.clone(),
        ));
    #[cfg(all(feature = "mod-pricing", feature = "mod-region"))]
    let catalog = catalog.with_pricing_port(pricing);
    let catalog = Arc::new(catalog);
    let product_listener = tokio::net::TcpListener::bind("127.0.0.1:0").await?;
    let product_endpoint =
        Endpoint::from_shared(format!("http://{}", product_listener.local_addr()?))?;
    let product_token = "storefront-category-product-test";
    let product = ProductCatalogReadServiceServer::with_interceptor(
        ProductCatalogGrpcService::new(catalog.clone())
            .with_storefront_tag_read_port(catalog.clone())
            .with_storefront_category_read_port(catalog)
            .with_storefront_attribute_filter_read_port(attribute_owner),
        ProductCatalogGrpcBearerInterceptor::from_bearer_token(
            product_token,
            PortActor::service("m7-category-evidence"),
        )?,
    );
    let (stop_product, product_shutdown) = tokio::sync::oneshot::channel::<()>();
    let product_task = tokio::spawn(async move {
        Server::builder()
            .add_service(product)
            .serve_with_incoming_shutdown(TcpListenerStream::new(product_listener), async {
                let _ = product_shutdown.await;
            })
            .await
    });
    let remote = Arc::new(
        GrpcProductCatalogReadProvider::connect(product_endpoint.clone())
            .await?
            .with_bearer_token(product_token)?,
    );
    let denied = GrpcProductCatalogReadProvider::connect(product_endpoint)
        .await?
        .with_bearer_token(taxonomy_token)?;
    let error = denied
        .resolve_storefront_category_subtree(port_context(), CATEGORY_ROOT)
        .await
        .expect_err("the Taxonomy credential is not a Product credential");
    assert_eq!(error.kind, PortErrorKind::Forbidden);
    let mut foreign_context = port_context();
    foreign_context.tenant_id = Uuid::new_v4().to_string();
    assert!(
        remote
            .resolve_storefront_category_subtree(foreign_context, CATEGORY_ROOT)
            .await?
            .is_empty()
    );

    let category_only = ProductCatalogReadRuntime::external(remote.clone())
        .with_storefront_category_read_port(remote.clone());
    let missing_attribute =
        ProductStorefrontIndexShadowExecutor::new(category_only.clone(), runtime.query.clone());
    let executor = ProductStorefrontIndexShadowExecutor::new(
        category_only
            .with_storefront_tag_read_port(remote.clone())
            .with_storefront_attribute_filter_read_port(remote.clone()),
        runtime.query,
    );
    let query_root = |category| {
        let mut query = storefront_query(None, StorefrontProductSortDirection::Desc, 1, 12)?;
        query.category_id = Some(category);
        Ok::<_, Box<dyn Error + Send + Sync>>(query)
    };

    for (moved, root, expected) in [
        (false, CATEGORY_ROOT, vec![PRODUCT_A]),
        (false, CATEGORY_DELETED, vec![]),
        (false, CATEGORY_UNKNOWN, vec![]),
        (true, CATEGORY_ROOT, vec![]),
        (true, CATEGORY_SIBLING, vec![PRODUCT_B, PRODUCT_A]),
    ] {
        if moved {
            database.source.execute_unprepared(&format!(
                "UPDATE taxonomy_category_hierarchy SET parent_term_id = '{CATEGORY_SIBLING}' WHERE term_id = '{CATEGORY_CHILD}' AND tenant_id = '{TENANT_ID}'",
            )).await?;
        }
        let execution = executor
            .execute(
                port_context(),
                "en".into(),
                Some("online".into()),
                Some(CHANNEL_ID),
                query_root(root)?,
            )
            .await?;
        assert!(
            execution
                .comparison
                .is_some_and(|comparison| comparison.is_match()),
            "Direct and Index differ for root {root}: {:?}",
            execution.projected
        );
        assert_eq!(
            execution
                .authoritative
                .items
                .iter()
                .map(|item| item.id)
                .collect::<Vec<_>>(),
            expected
        );
    }
    // After the move the sibling subtree matches A and B without attributes.
    // The true/false selections must intersect that subtree, not replace it.
    let combined_query = |root, value: &str| {
        let query = query_root(root)?.with_pagination(1, 1);
        #[cfg(all(feature = "mod-pricing", feature = "mod-region"))]
        let query = query.with_currency_code(Some("USD".to_owned()))?;
        let mut query = query;
        query
            .attribute_filters
            .push(rustok_product::ProductAttributeFilter {
                code: "category_featured".to_owned(),
                value: value.to_owned(),
            });
        Ok::<_, Box<dyn Error + Send + Sync>>(query)
    };

    for (root, value, expected) in [
        (CATEGORY_SIBLING, "true", vec![PRODUCT_A]),
        (CATEGORY_SIBLING, "false", vec![PRODUCT_B]),
        (CATEGORY_ROOT, "true", vec![]),
        (CATEGORY_UNKNOWN, "false", vec![]),
        (CATEGORY_DELETED, "false", vec![]),
    ] {
        let execution = executor
            .execute(
                port_context(),
                "en".into(),
                Some("online".into()),
                Some(CHANNEL_ID),
                combined_query(root, value)?,
            )
            .await?;
        assert!(
            execution
                .comparison
                .is_some_and(|comparison| comparison.is_match()),
            "Direct and Index differ for root {root} and {value}: {:?}",
            execution.projected
        );
        assert_eq!(
            execution
                .authoritative
                .items
                .iter()
                .map(|item| item.id)
                .collect::<Vec<_>>(),
            expected,
        );
        assert_eq!(
            execution.card_parity,
            Some(Ok(())),
            "full card mismatch for root {root} and {value}"
        );
        assert_eq!(
            execution.projected?.exact_count,
            Some(expected.len() as u64)
        );
        for card in &execution.authoritative.items {
            if card.id == PRODUCT_A {
                assert_eq!(
                    (card.title.as_str(), card.handle.as_str()),
                    ("Requested A", "requested-a")
                );
                assert_eq!(card.tags, ["Sale"]);
                let image = card.primary_image.as_ref().ok_or("missing fixture image")?;
                assert_eq!(image.alt_text.as_deref(), Some("Primary image"));
                #[cfg(all(feature = "mod-pricing", feature = "mod-region"))]
                {
                    use rust_decimal::Decimal;

                    let price = card.price_from.as_ref().ok_or("missing fixture price")?;
                    assert_eq!(price.currency_code, "USD");
                    assert_eq!(price.amount, Decimal::from(12));
                    assert_eq!(price.compare_at_amount, Some(Decimal::from(15)));
                    assert!(price.on_sale);
                }
            } else {
                assert_eq!(
                    (card.title.as_str(), card.handle.as_str()),
                    ("NeedleXFR", "fallback-b")
                );
            }
        }
    }

    // A selected facet ignores its own value but keeps the category subtree.
    // Count the unselected and per-value Index queries separately from Product's
    // facet endpoint. A one-card page must not cap these exact counts.
    let facets = remote
        .load_storefront_catalog_facets(
            port_context(),
            category_facet_request(combined_query(CATEGORY_SIBLING, "true")?),
        )
        .await?;
    assert_eq!(facets.len(), 1);
    let facet = &facets[0];
    assert_eq!(facet.code, "category_featured");
    assert_eq!(facet.label, "Before");
    assert_eq!(facet.total_products, 2);
    assert_eq!(facet.values.len(), 2);
    assert!(!facet.is_truncated);
    let category_page = executor
        .execute_projected(
            port_context(),
            "en".into(),
            Some("online".into()),
            Some(CHANNEL_ID),
            query_root(CATEGORY_SIBLING)?.with_pagination(1, 1),
        )
        .await?;
    assert_eq!(category_page.items.len(), 1);
    assert_eq!(category_page.exact_count, Some(facet.total_products));
    for value in ["true", "false"] {
        let bucket = facet
            .values
            .iter()
            .find(|bucket| bucket.value == value)
            .ok_or("missing boolean facet bucket")?;
        let bucket_page = executor
            .execute_projected(
                port_context(),
                "en".into(),
                Some("online".into()),
                Some(CHANNEL_ID),
                combined_query(CATEGORY_SIBLING, value)?,
            )
            .await?;
        assert_eq!(bucket.count, 1);
        assert_eq!(bucket_page.exact_count, Some(bucket.count));
    }
    assert!(matches!(
        missing_attribute.execute_projected(
            port_context(), "en".into(), Some("online".into()), Some(CHANNEL_ID),
            combined_query(CATEGORY_SIBLING, "true")?,
        ).await,
        Err(super::storefront_shadow_executor::ProductStorefrontIndexShadowProjectionError::AttributeFilterReadPortUnavailable)
    ));

    use sea_orm::TransactionTrait;
    let blocker = database.source.begin().await?;
    blocker
        .execute_unprepared("LOCK TABLE catalog_categories IN ACCESS EXCLUSIVE MODE")
        .await?;
    let qualified = format!("{}.catalog_categories", database.schema_name);
    let waiting = || async {
        let row = database.control.query_one_raw(Statement::from_sql_and_values(
            DbBackend::Postgres,
            "SELECT EXISTS (SELECT 1 FROM pg_locks WHERE relation = to_regclass($1) AND NOT granted) AS waiting",
            [qualified.clone().into()],
        )).await?.ok_or("missing Product category lock observation")?;
        Ok::<_, Box<dyn Error + Send + Sync>>(row.try_get::<bool>("", "waiting")?)
    };
    let observed = async {
        while !waiting().await? {
            tokio::time::sleep(Duration::from_millis(5)).await;
        }
        Ok::<_, Box<dyn Error + Send + Sync>>(())
    };
    let (_, error) = tokio::time::timeout(Duration::from_secs(3), async {
        tokio::try_join!(observed, async {
            Ok::<_, Box<dyn Error + Send + Sync>>(
                remote
                    .resolve_storefront_category_subtree(
                        port_context().with_deadline(Duration::from_millis(500)),
                        CATEGORY_SIBLING,
                    )
                    .await
                    .expect_err("blocked Product category lookup unexpectedly succeeded"),
            )
        })
    })
    .await??;
    assert_eq!(error.kind, PortErrorKind::Timeout);
    assert!(
        !waiting().await?,
        "Product SQL must exit while the lock is still held"
    );
    blocker.rollback().await?;
    assert_eq!(
        remote
            .resolve_storefront_category_subtree(port_context(), CATEGORY_SIBLING)
            .await?,
        vec![CATEGORY_SIBLING, CATEGORY_CHILD],
    );

    // Force the second owner predicate to block after category resolution.
    // The source pool hosts Taxonomy, so the blocker must use another pool.
    let blocker = database.mutation.begin().await?;
    blocker
        .execute_unprepared("LOCK TABLE product_attributes IN ACCESS EXCLUSIVE MODE")
        .await?;
    let qualified = format!("{}.product_attributes", database.schema_name);
    let waiting = || async {
        let row = database.control.query_one_raw(Statement::from_sql_and_values(
            DbBackend::Postgres,
            "SELECT EXISTS (SELECT 1 FROM pg_locks WHERE relation = to_regclass($1) AND NOT granted) AS waiting",
            [qualified.clone().into()],
        )).await?.ok_or("missing Product attribute lock observation")?;
        Ok::<_, Box<dyn Error + Send + Sync>>(row.try_get::<bool>("", "waiting")?)
    };
    let observed = async {
        while !waiting().await? {
            tokio::time::sleep(Duration::from_millis(5)).await;
        }
        Ok::<_, Box<dyn Error + Send + Sync>>(())
    };
    let (_, timed_out) = tokio::time::timeout(Duration::from_secs(3), async {
        tokio::try_join!(observed, async {
            Ok::<_, Box<dyn Error + Send + Sync>>(
                executor
                    .execute_projected(
                        port_context().with_deadline(Duration::from_millis(750)),
                        "en".into(),
                        Some("online".into()),
                        Some(CHANNEL_ID),
                        combined_query(CATEGORY_SIBLING, "true")?,
                    )
                    .await
                    .expect_err("blocked attribute read must not produce an Index page"),
            )
        })
    })
    .await??;
    assert!(matches!(timed_out,
        super::storefront_shadow_executor::ProductStorefrontIndexShadowProjectionError::AttributeFilterResolution(error)
            if error.kind == PortErrorKind::Timeout
    ));
    assert!(
        !waiting().await?,
        "attribute SQL must exit while the lock is held"
    );
    blocker.rollback().await?;
    let recovered = executor
        .execute_projected(
            port_context(),
            "en".into(),
            Some("online".into()),
            Some(CHANNEL_ID),
            combined_query(CATEGORY_SIBLING, "true")?,
        )
        .await?;
    assert_eq!(recovered.exact_count, Some(1));
    assert_eq!(
        recovered
            .items
            .iter()
            .map(|item| item.entity_id)
            .collect::<Vec<_>>(),
        vec![PRODUCT_A]
    );

    verify_remote_storefront_facet_sql_deadline(
        database,
        remote.as_ref(),
        category_facet_request(combined_query(CATEGORY_SIBLING, "true")?),
        &facets,
    )
    .await?;

    let _ = stop_taxonomy.send(());
    taxonomy_task.await??;
    let error = executor
        .execute_projected(
            port_context(),
            "en".into(),
            Some("online".into()),
            Some(CHANNEL_ID),
            combined_query(CATEGORY_SIBLING, "true")?,
        )
        .await
        .expect_err("Taxonomy outage must not remove the Index filter");
    assert!(matches!(error,
        super::storefront_shadow_executor::ProductStorefrontIndexShadowProjectionError::CategoryResolution(error)
            if error.kind == PortErrorKind::Unavailable || error.kind == PortErrorKind::Timeout
    ));
    // The embedded Taxonomy collaborator is still reachable in this fixture.
    // A scoped facet must nevertheless fail when its selected remote ancestry is down.
    let facet_error = remote
        .load_storefront_catalog_facets(
            port_context(),
            category_facet_request(combined_query(CATEGORY_SIBLING, "true")?),
        )
        .await
        .expect_err("a category facet must not fall back to embedded ancestry");
    assert!(matches!(
        facet_error.kind,
        PortErrorKind::Unavailable | PortErrorKind::Timeout
    ));

    let mut categoryless = combined_query(CATEGORY_SIBLING, "true")?;
    categoryless.category_id = None;
    let facets = remote
        .load_storefront_catalog_facets(port_context(), category_facet_request(categoryless))
        .await?;
    assert_eq!(facets.len(), 1);
    assert_eq!(facets[0].total_products, 3);
    let _ = stop_product.send(());
    product_task.await??;
    Ok(())
}

async fn verify_remote_storefront_facet_sql_deadline(
    database: &TestDatabase,
    remote: &dyn rustok_product_ports::ProductCatalogReadPort,
    request: rustok_product::StorefrontCatalogFacetsRequest,
    expected: &[rustok_product::StorefrontCatalogFacet],
) -> TestResult<()> {
    use rustok_api::PortErrorKind;
    use sea_orm::TransactionTrait;

    let session = || async {
        let row = database
            .owner
            .query_one_raw(Statement::from_string(
                DbBackend::Postgres,
                "SELECT pg_backend_pid() AS pid, current_setting('statement_timeout') AS timeout",
            ))
            .await?
            .ok_or("missing Product facet session")?;
        Ok::<_, Box<dyn Error + Send + Sync>>((
            row.try_get::<i32>("", "pid")?,
            row.try_get::<String>("", "timeout")?,
        ))
    };
    let original_session = session().await?;
    // Test both the Product category lookup and a later facet-count statement.
    // A distinct pool holds the lock so Product can start its read transaction.
    for table in ["catalog_categories", "product_attribute_values"] {
        let blocker = database.mutation.begin().await?;
        blocker
            .execute_unprepared(&format!("LOCK TABLE {table} IN ACCESS EXCLUSIVE MODE"))
            .await?;
        let relation = format!("{}.{table}", database.schema_name);
        let waiting = || async {
            let row = database
                .control
                .query_one_raw(Statement::from_sql_and_values(
                    DbBackend::Postgres,
                    "SELECT EXISTS (
                        SELECT 1 FROM pg_locks
                        WHERE pid = $1 AND relation = to_regclass($2) AND NOT granted
                    ) AS waiting",
                    [original_session.0.into(), relation.clone().into()],
                ))
                .await?
                .ok_or("missing Product facet lock observation")?;
            Ok::<_, Box<dyn Error + Send + Sync>>(row.try_get::<bool>("", "waiting")?)
        };
        let observed = async {
            while !waiting().await? {
                tokio::time::sleep(Duration::from_millis(5)).await;
            }
            Ok::<_, Box<dyn Error + Send + Sync>>(())
        };
        let (error, ()) = tokio::time::timeout(Duration::from_secs(4), async {
            tokio::try_join!(
                async {
                    let error = remote
                        .load_storefront_catalog_facets(
                            port_context().with_deadline(Duration::from_secs(1)),
                            request.clone(),
                        )
                        .await
                        .expect_err("a blocked facet query must not return counts");
                    Ok::<_, Box<dyn Error + Send + Sync>>(error)
                },
                observed,
            )
        })
        .await
        .map_err(|_| format!("{table}: Product did not reach the facet SQL lock"))??;
        assert_eq!(error.kind, PortErrorKind::Timeout, "{table}");
        assert!(
            !waiting().await?,
            "{table}: Product still waits in PostgreSQL after the timeout"
        );
        assert_eq!(session().await?, original_session, "{table}");
        blocker.rollback().await?;

        let recovered = remote
            .load_storefront_catalog_facets(port_context(), request.clone())
            .await?;
        assert_eq!(
            recovered.as_slice(),
            expected,
            "{table}: facet did not recover"
        );
    }
    Ok(())
}

fn category_facet_request(
    query: StorefrontProductListQuery,
) -> rustok_product::StorefrontCatalogFacetsRequest {
    rustok_product::StorefrontCatalogFacetsRequest {
        brand_id: None,
        locale: Some("fi".to_owned()),
        fallback_locale: Some("en".to_owned()),
        public_channel_slug: Some("online".to_owned()),
        query,
        facet_codes: vec!["category_featured".to_owned()],
    }
}

#[tokio::test]
async fn product_storefront_facets_use_one_owner_snapshot_during_channel_revocation()
-> TestResult<()> {
    let Some(database) = TestDatabase::setup().await? else {
        return Ok(());
    };
    let outcome = run_facet_snapshot_evidence(&database).await;
    let cleanup = database.cleanup().await;
    outcome?;
    cleanup
}

async fn run_facet_snapshot_evidence(database: &TestDatabase) -> TestResult<()> {
    seed_category_fixture(database).await?;
    let product = ProductCatalogReadRuntime::in_process_with_collaborators(
        database.owner.clone(),
        TransactionalEventBus::new(Arc::new(OutboxTransport::new(database.owner.clone()))),
        None,
        None,
        Some(Arc::new(CategoryTaxonomyFixture {
            reparented: false,
            facet_writer: Some(FacetSnapshotWriter {
                db: database.source.clone(),
                fired: std::sync::atomic::AtomicBool::new(false),
            }),
        })),
    );
    let read = product.read_port();
    let mut query = storefront_query(None, StorefrontProductSortDirection::Asc, 1, 12)?;
    query.category_id = Some(CATEGORY_ROOT);
    let before = read
        .load_storefront_catalog_facets(port_context(), category_facet_request(query.clone()))
        .await?;
    let after = read
        .load_storefront_catalog_facets(port_context(), category_facet_request(query))
        .await?;
    assert_eq!(before.len(), 1);
    assert_eq!(after.len(), 1);
    assert_eq!(before[0].label, "Before");
    assert_eq!(
        before[0].total_products, 1,
        "the first response must not mix the old label with the new visibility"
    );
    assert_eq!(before[0].values[0].count, 1);
    assert_eq!(after[0].label, "After");
    assert_eq!(after[0].total_products, 0);
    assert!(after[0].values.is_empty());
    Ok(())
}

#[tokio::test]
async fn product_storefront_list_keeps_count_page_and_translations_in_one_owner_snapshot()
-> TestResult<()> {
    let Some(database) = TestDatabase::setup().await? else {
        return Ok(());
    };
    let outcome = run_catalog_list_snapshot_evidence(&database).await;
    let cleanup = database.cleanup().await;
    outcome?;
    cleanup
}

async fn run_catalog_list_snapshot_evidence(database: &TestDatabase) -> TestResult<()> {
    use sea_orm::TransactionTrait;

    seed_category_fixture(database).await?;
    // This gate is installed only in the isolated fixture schema. Delegate every
    // admission decision to the real Product function; block only the COUNT SQL.
    database
        .source
        .execute_unprepared(&format!(
            r#"
UPDATE products SET status = 'draft', published_at = NULL, primary_category_id = '{CATEGORY_CHILD}'
WHERE id = '{PRODUCT_C}';
ALTER FUNCTION rustok_product_channel_visibility_valid(jsonb) RENAME TO fixture_visibility_original;
CREATE FUNCTION rustok_product_channel_visibility_valid(document jsonb)
RETURNS boolean LANGUAGE plpgsql VOLATILE AS $$
BEGIN
    IF current_query() ~* '^SELECT[[:space:]]+COUNT' THEN
        PERFORM pg_advisory_xact_lock(6301, 728);
    END IF;
    RETURN fixture_visibility_original(document);
END;
$$;
"#
        ))
        .await?;

    let writer = database.source.begin().await?;
    writer
        .execute_unprepared("SELECT pg_advisory_xact_lock(6301, 728)")
        .await?;
    let product = ProductCatalogReadRuntime::in_process_with_collaborators(
        database.owner.clone(),
        TransactionalEventBus::new(Arc::new(OutboxTransport::new(database.owner.clone()))),
        None,
        None,
        Some(Arc::new(CategoryTaxonomyFixture {
            reparented: false,
            facet_writer: None,
        })),
    );
    let catalog = product.read_port();
    let mut query = storefront_query(None, StorefrontProductSortDirection::Asc, 1, 1)?;
    query.category_id = Some(CATEGORY_ROOT);
    let request = rustok_product::FilteredPublishedProductsRequest {
        brand_id: None,
        locale: Some("fi".to_owned()),
        fallback_locale: Some("en".to_owned()),
        public_channel_slug: Some("online".to_owned()),
        query,
    };

    let read = async {
        Ok::<_, Box<dyn Error + Send + Sync>>(
            catalog
                .list_filtered_published_products(port_context(), request.clone())
                .await?,
        )
    };
    let commit_after_count_starts = async {
        // Wait until the real catalog read has reached its count statement.
        // Waiting for a lock, instead of a fixed sleep, makes the race deterministic.
        loop {
            let waiting = database.query.query_one_raw(Statement::from_string(
                DbBackend::Postgres,
                "SELECT EXISTS (SELECT 1 FROM pg_locks WHERE locktype = 'advisory' AND classid = 6301 AND objid = 728 AND objsubid = 2 AND NOT granted) AS waiting",
            )).await?.ok_or("missing lock observer row")?;
            if waiting.try_get::<bool>("", "waiting")? {
                break;
            }
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
        writer.execute_unprepared(&format!(r#"
UPDATE products SET metadata = '{{"channel_visibility":{{"allowed_channel_slugs":["elsewhere"]}}}}'::jsonb
WHERE id = '{PRODUCT_A}';
UPDATE product_translations SET title = 'Changed A' WHERE product_id = '{PRODUCT_A}' AND locale = 'fi';
UPDATE products SET primary_category_id = '{CATEGORY_CHILD}' WHERE id = '{PRODUCT_B}';
UPDATE products SET status = 'active', published_at = '{FIXED_TIME}'::timestamptz WHERE id = '{PRODUCT_C}';
"#)).await?;
        writer.commit().await?;
        Ok::<_, Box<dyn Error + Send + Sync>>(())
    };
    let (before, ()) = tokio::time::timeout(Duration::from_secs(8), async {
        tokio::try_join!(read, commit_after_count_starts)
    })
    .await??;
    let after = catalog
        .list_filtered_published_products(port_context(), request)
        .await?;

    assert_eq!(before.total, 1);
    assert_eq!(
        before.items.iter().map(|item| item.id).collect::<Vec<_>>(),
        vec![PRODUCT_A],
        "the page must not show new membership with the old count"
    );
    assert_eq!(before.items[0].title, "Requested A");
    assert!(!before.has_next);
    assert_eq!(after.total, 2);
    assert_eq!(
        after.items.iter().map(|item| item.id).collect::<Vec<_>>(),
        vec![PRODUCT_B]
    );
    assert!(after.has_next);
    Ok(())
}

#[tokio::test]
async fn storefront_embedded_comparison_rejects_a_concurrent_owner_commit() -> TestResult<()> {
    let Some(database) = TestDatabase::setup().await? else {
        return Ok(());
    };
    let result = run_embedded_comparison_consistency(&database).await;
    let cleanup = database.cleanup().await;
    result?;
    cleanup
}

async fn run_embedded_comparison_consistency(database: &TestDatabase) -> TestResult<()> {
    use super::storefront_embedded_consistency::{
        EmbeddedReadConsistency, EmbeddedStorefrontConsistencyEvidence,
    };
    use super::storefront_projection::ProductStorefrontIndexCardDifference;
    use sea_orm::TransactionTrait;

    let runtime = index_runtime(database).await?;
    materialize_products(&runtime).await?;
    let mut extensions = crate::build_runtime_extensions(
        &ModuleRegistry::new()
            .register(IndexModule)
            .register(rustok_channel::ChannelModule)
            .register(rustok_product::ProductModule),
    )?;
    let evidence =
        EmbeddedStorefrontConsistencyEvidence::new(&mut extensions, database.owner.clone())?;
    let query = storefront_query(None, StorefrontProductSortDirection::Asc, 1, 12)?;
    let evaluate = || {
        evidence.observe(
            port_context(),
            "en".to_owned(),
            "online".to_owned(),
            CHANNEL_ID,
            query.clone(),
        )
    };
    let baseline = evaluate().await?;
    assert_eq!(
        baseline.consistency,
        EmbeddedReadConsistency::StableVisibility
    );
    assert_eq!(baseline.comparable_card_parity(), Some(Ok(())));
    assert_eq!(baseline.execution.authoritative.total, 3);

    // The Product count statement acquires its read snapshot before it reaches
    // this gate. Commit a real owner change while it waits. The later Index
    // query takes a different snapshot and must exclude the revoked Product.
    database
        .source
        .execute_unprepared(
            r#"
ALTER FUNCTION rustok_product_channel_visibility_valid(jsonb) RENAME TO fixture_visibility_original;
CREATE FUNCTION rustok_product_channel_visibility_valid(document jsonb)
RETURNS boolean LANGUAGE plpgsql VOLATILE AS $$
BEGIN
    IF current_query() ~* '^SELECT[[:space:]]+COUNT' THEN
        PERFORM pg_advisory_xact_lock(6301, 729);
    END IF;
    RETURN fixture_visibility_original(document);
END;
$$;
"#,
        )
        .await?;
    let writer = database.source.begin().await?;
    writer
        .execute_unprepared("SELECT pg_advisory_xact_lock(6301, 729)")
        .await?;
    let commit_after_owner_count_starts = async {
        loop {
            let row = database.query.query_one_raw(Statement::from_string(
                DbBackend::Postgres,
                "SELECT EXISTS (SELECT 1 FROM pg_locks WHERE locktype = 'advisory' AND classid = 6301 AND objid = 729 AND objsubid = 2 AND NOT granted) AS waiting",
            )).await?.ok_or("missing lock observer row")?;
            if row.try_get::<bool>("", "waiting")? {
                break;
            }
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
        let changed = writer.execute_raw(Statement::from_sql_and_values(
            DbBackend::Postgres,
            r#"UPDATE products SET metadata = '{"channel_visibility":{"allowed_channel_slugs":["elsewhere"]}}'::jsonb WHERE tenant_id = $1 AND id = $2"#,
            [TENANT_ID.into(), PRODUCT_A.into()],
        )).await?;
        assert_eq!(changed.rows_affected(), 1);
        writer.commit().await?;
        Ok::<_, Box<dyn Error + Send + Sync>>(())
    };
    let (mixed, ()) = tokio::time::timeout(Duration::from_secs(8), async {
        tokio::try_join!(
            async { Ok::<_, Box<dyn Error + Send + Sync>>(evaluate().await?) },
            commit_after_owner_count_starts
        )
    })
    .await??;
    assert_eq!(
        mixed.execution.authoritative.total, 3,
        "the owner result is retained"
    );
    assert_eq!(
        mixed
            .execution
            .projected
            .as_ref()
            .map_err(|err| err.to_string())?
            .exact_count,
        Some(2)
    );
    assert_eq!(
        mixed.execution.card_parity,
        Some(Err(ProductStorefrontIndexCardDifference::PageShape))
    );
    assert_eq!(mixed.consistency, EmbeddedReadConsistency::ConcurrentChange);
    assert_eq!(mixed.comparable_card_parity(), None);

    let stable_again = evaluate().await?;
    assert_eq!(stable_again.execution.authoritative.total, 2);
    assert_eq!(
        stable_again.consistency,
        EmbeddedReadConsistency::StableVisibility
    );
    assert_eq!(stable_again.comparable_card_parity(), Some(Ok(())));

    // A mismatch already present when the observation starts must not be
    // discarded as a concurrent change. No Index delivery has arrived for B.
    database.source.execute_raw(Statement::from_sql_and_values(
        DbBackend::Postgres,
        "UPDATE product_translations SET title = 'New B' WHERE tenant_id = $1 AND product_id = $2 AND locale = 'en'",
        [TENANT_ID.into(), PRODUCT_B.into()],
    )).await?;
    let stable_mismatch = evaluate().await?;
    assert_eq!(
        stable_mismatch.consistency,
        EmbeddedReadConsistency::StableVisibility
    );
    assert_eq!(
        stable_mismatch.comparable_card_parity(),
        Some(Err(ProductStorefrontIndexCardDifference::PageShape))
    );
    Ok(())
}

#[tokio::test]
async fn storefront_card_parity_detects_delayed_locale_and_recovers_after_refresh() -> TestResult<()>
{
    let Some(database) = TestDatabase::setup().await? else {
        return Ok(());
    };
    let outcome = run_storefront_delayed_locale_evidence(&database).await;
    let cleanup = database.cleanup().await;
    outcome?;
    cleanup
}

async fn run_storefront_delayed_locale_evidence(database: &TestDatabase) -> TestResult<()> {
    use super::storefront_projection::ProductStorefrontIndexCardDifference;

    let runtime = index_runtime(database).await?;
    materialize_products(&runtime).await?;
    let executor = shadow_executor(database, runtime.query.clone());
    let query = storefront_query(None, StorefrontProductSortDirection::Asc, 1, 12)?;
    let evaluate = || {
        executor.execute(
            port_context(),
            "en".to_owned(),
            Some("online".to_owned()),
            Some(CHANNEL_ID),
            query.clone(),
        )
    };
    let baseline = evaluate().await?;
    assert_eq!(baseline.card_parity, Some(Ok(())));
    assert_eq!(
        owner_item(&baseline.authoritative, PRODUCT_A)?.title,
        "Requested A"
    );

    // The owner has a new revision immediately, but the Index rows still contain
    // the previous Product revision. Admission must not count or show those rows.
    let changed = database.owner.execute_raw(Statement::from_sql_and_values(
        DbBackend::Postgres,
        "UPDATE product_translations SET title = $3, handle = $4 WHERE tenant_id = $1 AND product_id = $2 AND locale = 'fi'",
        vec![TENANT_ID.into(), PRODUCT_A.into(), "Updated A".to_owned().into(), "updated-a".to_owned().into()],
    )).await?;
    assert_eq!(changed.rows_affected(), 1);
    let before_delivery = evaluate().await?;
    assert_eq!(
        owner_item(&before_delivery.authoritative, PRODUCT_A)?.title,
        "Updated A"
    );
    let raw = before_delivery
        .projected
        .as_ref()
        .map_err(|e| e.to_string())?;
    assert_eq!(raw.exact_count, Some(2));
    assert!(raw.items.iter().all(|index| index.entity_id != PRODUCT_A));
    assert_eq!(
        before_delivery.card_parity,
        Some(Err(ProductStorefrontIndexCardDifference::PageShape))
    );

    // Out-of-order delivery: only the configured fallback arrives. It is live,
    // but cannot count as equivalent to the owner's current requested translation.
    embedded_relation_resolver(database.owner.clone())
        .reconcile_product(TENANT_ID, PRODUCT_A)
        .await?;
    materialize_product_keys(&runtime, vec![product_key(PRODUCT_A, "en")?]).await?;
    let partial = evaluate().await?;
    assert!(
        partial.comparison.is_some_and(|raw| raw.is_match()),
        "shape alone misses this mismatch"
    );
    assert_eq!(
        projected_string(
            index_item(public_for_execution(&partial)?, PRODUCT_A)?,
            "title"
        )?,
        Some("Fallback A")
    );
    assert_eq!(
        partial.card_parity,
        Some(Err(ProductStorefrontIndexCardDifference::ProjectedField {
            entity_id: PRODUCT_A,
            field: "title",
        }))
    );

    materialize_product_keys(&runtime, vec![product_key(PRODUCT_A, "fi")?]).await?;
    let recovered = evaluate().await?;
    assert_eq!(recovered.card_parity, Some(Ok(())));
    assert_eq!(
        projected_string(
            index_item(public_for_execution(&recovered)?, PRODUCT_A)?,
            "handle"
        )?,
        Some("updated-a")
    );

    // Revoking channel visibility without delivering that refresh hides the
    // already-stored Product revision before ordering, counting or hydration.
    let changed = database
        .owner
        .execute_raw(Statement::from_sql_and_values(
            DbBackend::Postgres,
            "UPDATE products SET metadata = $3 WHERE tenant_id = $1 AND id = $2",
            vec![
                TENANT_ID.into(),
                PRODUCT_A.into(),
                serde_json::json!({
                    "channel_visibility": {"allowed_channel_slugs": ["elsewhere"]}
                })
                .into(),
            ],
        ))
        .await?;
    assert_eq!(changed.rows_affected(), 1);
    let revoked = evaluate().await?;
    assert_eq!(revoked.card_parity, Some(Ok(())));
    assert!(
        revoked
            .authoritative
            .items
            .iter()
            .all(|item| item.id != PRODUCT_A)
    );
    let public = public_for_execution(&revoked)?;
    assert_eq!(public.exact_count, Some(2));
    assert!(public.items.iter().all(|item| item.entity_id != PRODUCT_A));
    Ok(())
}

async fn seed_localized_storefront_card(database: &TestDatabase) -> TestResult<()> {
    let image_id = Uuid::from_u128(0x5903);
    let later_image_id = Uuid::from_u128(0x5905);
    let later_media_id = Uuid::from_u128(0x5906);
    let alt_id = Uuid::from_u128(0x5907);
    let later_alt_id = Uuid::from_u128(0x5908);
    database
        .owner
        .execute_unprepared(&format!(
            r#"
INSERT INTO product_images (id, product_id, media_id, position) VALUES
    ('{later_image_id}', '{PRODUCT_A}', '{later_media_id}', 5),
    ('{image_id}', '{PRODUCT_A}', '{LOCALIZED_CARD_MEDIA_ID}', 1);
INSERT INTO product_image_translations (id, image_id, locale, alt_text)
VALUES ('{later_alt_id}', '{image_id}', 'sv', 'Later translation'),
       ('{alt_id}', '{image_id}', 'en', 'Primary image');
"#
        ))
        .await?;
    let tag = Uuid::from_u128(0x5901);
    let tag_translation = Uuid::from_u128(0x5902);
    database.owner.execute_unprepared(&format!(r#"
INSERT INTO taxonomy_terms (id, tenant_id, kind, scope_type, scope_value, canonical_key)
VALUES ('{tag}', '{TENANT_ID}', 'tag', 'module', 'product', 'sale');
INSERT INTO taxonomy_term_translations (id, term_id, tenant_id, locale, name, slug)
VALUES ('{tag_translation}', '{tag}', '{TENANT_ID}', 'en', 'Sale', 'sale');
INSERT INTO product_tags (product_id, term_id, tenant_id) VALUES ('{PRODUCT_A}', '{tag}', '{TENANT_ID}');
"#)).await?;
    embedded_relation_resolver(database.owner.clone())
        .reconcile_product(TENANT_ID, PRODUCT_A)
        .await?;
    Ok(())
}

async fn run_localized_projection_evidence(database: &TestDatabase) -> TestResult<()> {
    seed_localized_storefront_card(database).await?;
    let runtime = index_runtime(database).await?;
    materialize_products(&runtime).await?;
    let product_owner = ProductCatalogReadRuntime::in_process_with_collaborators(
        database.owner.clone(),
        TransactionalEventBus::new(Arc::new(OutboxTransport::new(database.owner.clone()))),
        None,
        None,
        Some(crate::in_process_product_taxonomy_port(
            database.owner.clone(),
        )),
    );
    let executor =
        ProductStorefrontIndexShadowExecutor::new(product_owner.clone(), runtime.query.clone());

    let query = storefront_query(None, StorefrontProductSortDirection::Desc, 1, 12)?;
    let execution = executor
        .execute(
            port_context(),
            "en".to_owned(),
            Some("online".to_owned()),
            Some(CHANNEL_ID),
            query,
        )
        .await?;
    let projected = execution
        .projected
        .as_ref()
        .map_err(|error| std::io::Error::other(format!("shadow projection failed: {error}")))?;
    let comparison = execution
        .comparison
        .ok_or_else(|| std::io::Error::other("successful shadow projection must compare"))?;
    assert!(comparison.is_match());
    assert_eq!(execution.authoritative.total, 3);
    assert_eq!(execution.card_parity, Some(Ok(())));
    assert_eq!(projected.exact_count, Some(3));
    assert_eq!(
        execution
            .authoritative
            .items
            .iter()
            .map(|item| item.id)
            .collect::<Vec<_>>(),
        vec![PRODUCT_C, PRODUCT_B, PRODUCT_A]
    );

    // A has several physical locales; projection still selects the requested locale.
    let owner_a = owner_item(&execution.authoritative, PRODUCT_A)?;
    let index_a = index_item(projected, PRODUCT_A)?;
    assert_eq!(owner_a.title, "Requested A");
    assert_eq!(owner_a.handle, "requested-a");
    assert_eq!(projected_string(index_a, "title")?, Some("Requested A"));
    assert_eq!(projected_string(index_a, "handle")?, Some("requested-a"));

    // B has no requested `fi`, so both owner and Index projection use fallback `en`.
    let owner_b = owner_item(&execution.authoritative, PRODUCT_B)?;
    let index_b = index_item(projected, PRODUCT_B)?;
    assert_eq!(owner_b.title, "NeedleXFR");
    assert_eq!(owner_b.handle, "fallback-b");
    assert_eq!(projected_string(index_b, "title")?, Some("NeedleXFR"));
    assert_eq!(projected_string(index_b, "handle")?, Some("fallback-b"));

    // C has two other translations, but its card must use the site default.
    let owner_c = owner_item(&execution.authoritative, PRODUCT_C)?;
    let index_c = index_item(projected, PRODUCT_C)?;
    assert_eq!(owner_c.title, "Default C");
    assert_eq!(owner_c.handle, "default-c");
    assert_eq!(projected_string(index_c, "title")?, Some("Default C"));
    assert_eq!(projected_string(index_c, "handle")?, Some("default-c"));
    let public = execution
        .public_projected
        .as_ref()
        .ok_or("missing public projection")?
        .as_ref()
        .map_err(|err| err.to_string())?;
    assert_eq!(public, projected);

    // A page with covered locales is still admitted as a public projection.
    let covered = executor
        .execute(
            port_context(),
            "en".to_owned(),
            Some("online".to_owned()),
            Some(CHANNEL_ID),
            storefront_query(None, StorefrontProductSortDirection::Asc, 1, 2)?,
        )
        .await?;
    let public = covered
        .public_projected
        .as_ref()
        .ok_or("missing public projection")?
        .as_ref()
        .map_err(|err| err.to_string())?;
    let raw = covered.projected.as_ref().map_err(|err| err.to_string())?;
    assert_eq!(public, raw);
    assert_eq!(
        public
            .items
            .iter()
            .map(|item| item.entity_id)
            .collect::<Vec<_>>(),
        vec![PRODUCT_A, PRODUCT_B]
    );

    let tag_hydration = execution
        .tag_hydration
        .as_ref()
        .ok_or("missing tag hydration")?
        .as_ref()
        .map_err(|err| err.to_string())?;
    assert_eq!(tag_hydration.items.len(), 3);
    assert_eq!(owner_a.tags, ["Sale"]);
    for owner in &execution.authoritative.items {
        let item = index_item(public_for_execution(&execution)?, owner.id)?;
        for (field, expected) in [
            ("id", IndexValue::Uuid(owner.id)),
            ("status", IndexValue::String(owner.status.to_string())),
            ("title", IndexValue::String(owner.title.clone())),
            ("handle", IndexValue::String(owner.handle.clone())),
            ("seller_id", optional_string(owner.seller_id.as_deref())),
            ("vendor", optional_string(owner.vendor.as_deref())),
            (
                "product_type",
                optional_string(owner.product_type.as_deref()),
            ),
            ("created_at", IndexValue::Timestamp(owner.created_at)),
            (
                "published_at",
                owner
                    .published_at
                    .map_or(IndexValue::Null, IndexValue::Timestamp),
            ),
        ] {
            let path = FieldPath::new(FieldName::new(field)?);
            let actual = item.fields.iter().find(|candidate| candidate.path == path);
            assert_eq!(
                actual.map(|value| &value.value),
                Some(&expected),
                "{field} for {}",
                owner.id
            );
        }
        let hydrated = tag_hydration
            .items
            .iter()
            .find(|item| item.product_id == owner.id)
            .ok_or("missing product in tag hydration")?;
        assert_eq!(hydrated.tags, owner.tags, "tags for {}", owner.id);
    }

    let details = execution
        .card_details
        .as_ref()
        .ok_or("missing card details")?
        .as_ref()
        .map_err(|error| error.to_string())?;
    assert_eq!(details.len(), execution.authoritative.items.len());
    for (card, owner) in details.iter().zip(&execution.authoritative.items) {
        assert_eq!(card.product_id, owner.id);
        assert_eq!(card.primary_image, owner.primary_image);
        assert_eq!(card.price_from, owner.price_from);
    }
    let image = owner_a
        .primary_image
        .as_ref()
        .ok_or("missing primary image")?;
    assert_eq!(image.media_id, LOCALIZED_CARD_MEDIA_ID);
    assert_eq!(image.position, 1);
    assert_eq!(image.alt_text.as_deref(), Some("Primary image"));

    let lexical_alt = product_owner
        .read_port()
        .load_storefront_product_card_details(
            port_context(),
            rustok_product::StorefrontProductCardDetailsRequest {
                product_ids: vec![PRODUCT_A],
                fallback_locale: Some("ja".to_owned()),
                public_channel_slug: "online".to_owned(),
                currency_code: None,
            },
        )
        .await?;
    assert_eq!(
        lexical_alt[0]
            .primary_image
            .as_ref()
            .and_then(|image| image.alt_text.as_deref()),
        Some("Primary image"),
    );

    // Retain the old indexed default row when the owner deletes it. Neither the stale
    // default nor the current unrelated locales may populate the public card.
    let deleted = database.owner.execute_raw(Statement::from_sql_and_values(
        DbBackend::Postgres,
        "DELETE FROM product_translations WHERE tenant_id = $1 AND product_id = $2 AND locale = 'en'",
        vec![TENANT_ID.into(), PRODUCT_C.into()],
    )).await?;
    assert_eq!(deleted.rows_affected(), 1);
    embedded_relation_resolver(database.owner.clone())
        .reconcile_product(TENANT_ID, PRODUCT_C)
        .await?;
    materialize_product_keys(
        &runtime,
        vec![product_key(PRODUCT_C, "sv")?, product_key(PRODUCT_C, "de")?],
    )
    .await?;
    let after_removal = executor
        .execute(
            port_context(),
            "en".to_owned(),
            Some("online".to_owned()),
            Some(CHANNEL_ID),
            storefront_query(None, StorefrontProductSortDirection::Desc, 1, 12)?,
        )
        .await?;
    assert!(
        after_removal
            .comparison
            .is_some_and(|result| result.is_match())
    );
    let raw = after_removal
        .projected
        .as_ref()
        .map_err(|error| error.to_string())?;
    let remaining = index_item(raw, PRODUCT_C)?;
    assert_eq!(projected_string(remaining, "title")?, None);
    assert_eq!(projected_string(remaining, "handle")?, None);
    let expected = owner_item(&after_removal.authoritative, PRODUCT_C)?;
    assert_eq!(expected.title, "Untitled product");
    assert!(expected.handle.is_empty());
    assert!(matches!(
        after_removal.public_projected,
        Some(Err(super::storefront_projection::ProductStorefrontIndexPublicProjectionError::TranslationNotCovered {
            entity_id: PRODUCT_C,
            field: "title",
        }))
    ));
    assert_eq!(
        after_removal.card_parity,
        Some(Err(super::storefront_projection::ProductStorefrontIndexCardDifference::PublicProjectionUnavailable))
    );
    assert!(after_removal.card_details.is_none());

    // A candidate selected earlier must not receive details after losing this channel.
    database
        .owner
        .execute_raw(Statement::from_sql_and_values(
            DbBackend::Postgres,
            "UPDATE products SET metadata = $3 WHERE tenant_id = $1 AND id = $2",
            vec![
                TENANT_ID.into(),
                PRODUCT_A.into(),
                serde_json::json!({"channel_visibility":{"allowed_channel_slugs":["elsewhere"]}})
                    .into(),
            ],
        ))
        .await?;
    let revoked = product_owner
        .read_port()
        .load_storefront_product_card_details(
            port_context(),
            rustok_product::StorefrontProductCardDetailsRequest {
                product_ids: vec![PRODUCT_A, PRODUCT_B],
                fallback_locale: Some("en".to_owned()),
                public_channel_slug: "online".to_owned(),
                currency_code: None,
            },
        )
        .await
        .unwrap_err();
    assert_eq!(
        revoked.code,
        "product.storefront_card_details_scope_changed"
    );
    Ok(())
}

fn optional_string(value: Option<&str>) -> IndexValue {
    value.map_or(IndexValue::Null, |value| {
        IndexValue::String(value.to_owned())
    })
}

fn public_for_execution(
    execution: &super::storefront_shadow_executor::ProductStorefrontIndexShadowExecution,
) -> TestResult<&rustok_index::IndexQueryPage> {
    Ok(execution
        .public_projected
        .as_ref()
        .ok_or("missing public projection")?
        .as_ref()
        .map_err(|error| error.to_string())?)
}

async fn run_literal_search_and_paging_evidence(database: &TestDatabase) -> TestResult<()> {
    let runtime = index_runtime(database).await?;
    materialize_products(&runtime).await?;
    let executor = shadow_executor(database, runtime.query.clone());

    let maximum_escaped = "%".repeat(rustok_product::services::MAX_STOREFRONT_PRODUCT_SEARCH_BYTES);
    for (search, expected) in [
        (" needle_fr ", vec![PRODUCT_A]),
        ("needlexfr", vec![PRODUCT_B]),
        ("%", vec![PRODUCT_A]),
        ("_", vec![PRODUCT_A]),
        ("!", vec![PRODUCT_A]),
        ("\\", vec![PRODUCT_A]),
        ("Ångström", vec![PRODUCT_A]),
        (maximum_escaped.as_str(), vec![]),
    ] {
        let execution = executor
            .execute(
                port_context(),
                "en".to_owned(),
                Some("online".to_owned()),
                Some(CHANNEL_ID),
                storefront_query(Some(search), StorefrontProductSortDirection::Asc, 1, 12)?,
            )
            .await?;
        assert!(execution.card_details.is_none());
        assert_eq!(
            execution
                .authoritative
                .items
                .iter()
                .map(|item| item.id)
                .collect::<Vec<_>>(),
            expected,
            "literal owner result for {search:?}",
        );
        assert_eq!(execution.authoritative.total, expected.len() as u64);
        assert!(matches!(
            execution.projected,
            Err(
                super::ProductStorefrontIndexShadowProjectionError::QueryBuild(
                    super::ProductStorefrontIndexShadowError::TitleSearchOwnerNative
                )
            ),
        ));
        assert!(execution.comparison.is_none());
    }

    // All Products share both owner sort timestamps. DESC therefore proves the Product-ID DESC
    // tie-break and offset/page boundary; ASC proves the opposite identity direction.
    let desc_first = executor
        .execute(
            port_context(),
            "en".to_owned(),
            Some("online".to_owned()),
            Some(CHANNEL_ID),
            storefront_query(None, StorefrontProductSortDirection::Desc, 1, 2)?,
        )
        .await?;
    assert!(
        desc_first
            .comparison
            .ok_or_else(|| std::io::Error::other("DESC page comparison missing"))?
            .is_match()
    );
    assert_eq!(desc_first.authoritative.total, 3);
    assert!(desc_first.authoritative.has_next);
    assert_eq!(
        desc_first
            .authoritative
            .items
            .iter()
            .map(|item| item.id)
            .collect::<Vec<_>>(),
        vec![PRODUCT_C, PRODUCT_B]
    );

    let desc_second = executor
        .execute(
            port_context(),
            "en".to_owned(),
            Some("online".to_owned()),
            Some(CHANNEL_ID),
            storefront_query(None, StorefrontProductSortDirection::Desc, 2, 2)?,
        )
        .await?;
    assert!(
        desc_second
            .comparison
            .ok_or_else(|| std::io::Error::other("DESC second page comparison missing"))?
            .is_match()
    );
    assert_eq!(desc_second.authoritative.total, 3);
    assert!(!desc_second.authoritative.has_next);
    assert_eq!(desc_second.authoritative.items[0].id, PRODUCT_A);

    let asc_first = executor
        .execute(
            port_context(),
            "en".to_owned(),
            Some("online".to_owned()),
            Some(CHANNEL_ID),
            storefront_query(None, StorefrontProductSortDirection::Asc, 1, 2)?,
        )
        .await?;
    assert!(
        asc_first
            .comparison
            .ok_or_else(|| std::io::Error::other("ASC page comparison missing"))?
            .is_match()
    );
    assert_eq!(
        asc_first
            .authoritative
            .items
            .iter()
            .map(|item| item.id)
            .collect::<Vec<_>>(),
        vec![PRODUCT_A, PRODUCT_B]
    );

    Ok(())
}

async fn index_runtime(database: &TestDatabase) -> TestResult<EvidenceRuntime> {
    let registry = ModuleRegistry::new()
        .register(IndexModule)
        .register(rustok_channel::ChannelModule)
        .register(rustok_product::ProductModule);
    let mut extensions = crate::build_runtime_extensions(&registry)?;

    let schemas = extensions
        .get::<SharedIndexSchemaRegistry>()
        .cloned()
        .ok_or_else(|| std::io::Error::other("Product schema registry is missing"))?;
    let schema_store = PostgresSchemaRegistrationStore::new(database.query.clone());
    for registered in schemas.registry().iter() {
        schema_store.register(TENANT_ID, &registered.schema).await?;
    }

    materialize_postgres_index_sources(&mut extensions, database.source.clone())?;
    let sources = materialize_index_source_registry(&extensions)?
        .ok_or_else(|| std::io::Error::other("Product source registry is missing"))?;
    let query = materialize_postgres_index_query_runtime(&mut extensions, database.query.clone())?
        .ok_or_else(|| std::io::Error::other("Product query runtime is missing"))?;

    Ok(EvidenceRuntime {
        sources,
        schemas,
        query,
        mutations: PostgresMutationStore::new(database.mutation.clone()),
    })
}

async fn materialize_products(runtime: &EvidenceRuntime) -> TestResult<()> {
    materialize_product_keys(
        runtime,
        vec![
            product_key(PRODUCT_A, "fi")?,
            product_key(PRODUCT_A, "en")?,
            product_key(PRODUCT_A, "fr")?,
            product_key(PRODUCT_B, "en")?,
            product_key(PRODUCT_C, "sv")?,
            product_key(PRODUCT_C, "de")?,
            product_key(PRODUCT_C, "en")?,
        ],
    )
    .await
}

async fn materialize_product_keys(
    runtime: &EvidenceRuntime,
    keys: Vec<EntityKey>,
) -> TestResult<()> {
    let expected = keys.len();
    let request = IndexSourceLoadRequest::new(keys)?;
    let mutations = runtime.sources.load(request).await?.into_mutations();
    assert_eq!(mutations.len(), expected);
    for mutation in mutations {
        let expected_source_version = mutation.source_version();
        let delivery = MutationDelivery::from_event(PRODUCT_SOURCE, mutation)?;
        let outcome = runtime
            .mutations
            .apply(runtime.schemas.registry(), &delivery)
            .await?;
        assert!(matches!(
            outcome,
            MutationApplyOutcome::Applied { source_version }
                if source_version == expected_source_version
        ));
    }
    Ok(())
}

fn shadow_executor(
    database: &TestDatabase,
    index: SharedIndexQueryRuntime,
) -> ProductStorefrontIndexShadowExecutor {
    let transport = Arc::new(OutboxTransport::new(database.owner.clone()));
    let event_bus = TransactionalEventBus::new(transport);
    let product = ProductCatalogReadRuntime::in_process(database.owner.clone(), event_bus);
    ProductStorefrontIndexShadowExecutor::new(product, index)
}

fn storefront_query(
    search: Option<&str>,
    direction: StorefrontProductSortDirection,
    page: u64,
    per_page: u64,
) -> TestResult<StorefrontProductListQuery> {
    Ok(StorefrontProductListQuery::try_new_with_attribute_filters(
        search.map(ToOwned::to_owned),
        None,
        Some("published_at".to_owned()),
        Some(match direction {
            StorefrontProductSortDirection::Asc => "asc".to_owned(),
            StorefrontProductSortDirection::Desc => "desc".to_owned(),
        }),
        Vec::new(),
    )?
    .with_pagination(page, per_page))
}

fn port_context() -> PortContext {
    PortContext::new(
        TENANT_ID.to_string(),
        PortActor::service("product-storefront-postgres-evidence"),
        "fi",
        Uuid::new_v4().to_string(),
    )
    .with_channel("online")
    .with_deadline(Duration::from_secs(5))
}

fn product_key(product_id: Uuid, locale: &str) -> TestResult<EntityKey> {
    Ok(EntityKey {
        tenant_id: TENANT_ID,
        schema: product_schema_ref()?,
        entity_id: product_id,
        locale: Some(LocaleKey::new(locale)?),
    })
}

fn product_schema_ref() -> TestResult<SchemaRef> {
    Ok(SchemaRef {
        module: ModuleName::new("rustok-product")?,
        entity: EntityName::new("product")?,
        version: SchemaVersion::new(PRODUCT_SCHEMA_ROUTING_KEY),
    })
}

fn owner_item(
    list: &rustok_product::StorefrontProductList,
    product_id: Uuid,
) -> TestResult<&rustok_product::StorefrontProductListItem> {
    list.items
        .iter()
        .find(|item| item.id == product_id)
        .ok_or_else(|| std::io::Error::other(format!("owner Product {product_id} missing")).into())
}

fn index_item(
    page: &rustok_index::IndexQueryPage,
    product_id: Uuid,
) -> TestResult<&rustok_index::IndexQueryItem> {
    page.items
        .iter()
        .find(|item| item.entity_id == product_id)
        .ok_or_else(|| std::io::Error::other(format!("Index Product {product_id} missing")).into())
}

fn projected_string<'a>(
    item: &'a rustok_index::IndexQueryItem,
    field: &str,
) -> TestResult<Option<&'a str>> {
    let path = FieldPath::new(FieldName::new(field)?);
    let projected = item
        .fields
        .iter()
        .find(|projected| projected.path == path)
        .ok_or_else(|| std::io::Error::other(format!("missing projected field {field}")))?;
    match &projected.value {
        IndexValue::String(value) => Ok(Some(value.as_str())),
        IndexValue::Null => Ok(None),
        other => Err(std::io::Error::other(format!(
            "projected field {field} has unexpected value {other:?}"
        ))
        .into()),
    }
}

async fn create_migration_prerequisites(db: &DatabaseConnection) -> TestResult<()> {
    db.execute_unprepared(
        r#"
CREATE TABLE tenants (
    id UUID PRIMARY KEY
);
CREATE TABLE oauth_apps (
    id UUID PRIMARY KEY,
    tenant_id UUID NOT NULL REFERENCES tenants(id) ON DELETE CASCADE,
    UNIQUE (tenant_id, id)
);
"#,
    )
    .await?;
    let manager = SchemaManager::new(db);
    for migration in rustok_taxonomy::migrations::migrations() {
        migration.up(&manager).await?;
    }
    for migration in rustok_channel::migrations::migrations() {
        migration.up(&manager).await?;
    }
    flex::cache_generation::create_field_definition_cache_generation_table(&manager).await?;
    Ok(())
}

async fn seed_products(db: &DatabaseConnection) -> TestResult<()> {
    db.execute_unprepared(&format!(
        r#"
INSERT INTO tenants (id) VALUES ('{TENANT_ID}');
INSERT INTO channels (id, tenant_id, slug) VALUES
    ('{CHANNEL_ID}', '{TENANT_ID}', 'online');
INSERT INTO channel_translations (tenant_id, channel_id, locale, name) VALUES
    ('{TENANT_ID}', '{CHANNEL_ID}', 'en', 'Online');

INSERT INTO products (id, tenant_id) VALUES
    ('{PRODUCT_A}', '{TENANT_ID}'),
    ('{PRODUCT_B}', '{TENANT_ID}'),
    ('{PRODUCT_C}', '{TENANT_ID}');

UPDATE products
SET status = 'active',
    created_at = '{FIXED_TIME}'::timestamptz,
    updated_at = '{FIXED_TIME}'::timestamptz,
    published_at = '{FIXED_TIME}'::timestamptz,
    metadata = '{{}}'::jsonb
WHERE tenant_id = '{TENANT_ID}';

UPDATE products SET vendor = 'Owner fixture', product_type = 'fixture-type' WHERE id = '{PRODUCT_A}';

INSERT INTO product_translations (id, product_id, tenant_id, locale, title, handle) VALUES
    ('00000000-0000-0000-0000-000000005401', '{PRODUCT_A}', '{TENANT_ID}', 'fi', 'Requested A', 'requested-a'),
    ('00000000-0000-0000-0000-000000005402', '{PRODUCT_A}', '{TENANT_ID}', 'en', 'Fallback A', 'fallback-a'),
    ('00000000-0000-0000-0000-000000005403', '{PRODUCT_A}', '{TENANT_ID}', 'fr', 'Needle_FR 50% ! \ Ångström', 'needle-a-fr'),
    ('00000000-0000-0000-0000-000000005404', '{PRODUCT_B}', '{TENANT_ID}', 'en', 'NeedleXFR', 'fallback-b'),
    ('00000000-0000-0000-0000-000000005406', '{PRODUCT_C}', '{TENANT_ID}', 'sv', 'Later C', 'later-c'),
    ('00000000-0000-0000-0000-000000005405', '{PRODUCT_C}', '{TENANT_ID}', 'de', 'NeedleZZ', 'third-c'),
    ('00000000-0000-0000-0000-000000005409', '{PRODUCT_C}', '{TENANT_ID}', 'en', 'Default C', 'default-c');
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

#[tokio::test]
async fn product_storefront_budgeted_projection_executor_initializes_from_shadow_executor()
-> TestResult<()> {
    let Some(database) = TestDatabase::setup().await? else {
        return Ok(());
    };
    let runtime = index_runtime(&database).await?;
    let executor = shadow_executor(&database, runtime.query.clone());
    materialize_products(&runtime).await?;
    let budgeted = ProductStorefrontIndexBudgetedProjectionExecutor::new(executor);
    let budget = ProductStorefrontIndexServingBudget::new(1_500, 1_000, 1_000, 100)?;
    let observation = ProductStorefrontIndexServingBudgetObservation {
        remaining_ms: Some(4_500),
        tag_hydration_available: true,
        card_details_available: true,
    };
    let context = port_context();
    let decision =
        classify_product_storefront_index_serving_budget(&context, Some(budget), observation);
    let query = storefront_query(None, StorefrontProductSortDirection::Asc, 1, 2)?;
    let transport = Arc::new(OutboxTransport::new(database.owner.clone()));
    let owner = ProductCatalogReadRuntime::in_process(
        database.owner.clone(),
        TransactionalEventBus::new(transport),
    );
    let authoritative = owner
        .read_port()
        .list_filtered_published_products(
            context.clone(),
            rustok_product::FilteredPublishedProductsRequest {
                brand_id: None,
                locale: Some("fi".to_owned()),
                fallback_locale: Some("en".to_owned()),
                public_channel_slug: Some("online".to_owned()),
                query: query.clone(),
            },
        )
        .await?;
    let result = budgeted
        .execute_after_owner(
            authoritative,
            super::storefront_budgeted_execution::StorefrontBudgetedExecutionParams {
                context,
                fallback_locale: "en".to_owned(),
                public_channel_slug: Some("online".to_owned()),
                public_channel_id: Some(CHANNEL_ID),
                query,
                decision,
            },
        )
        .await?;
    assert!(
        result
            .comparison
            .is_some_and(|comparison| comparison.is_match())
    );
    let details = result
        .card_details
        .ok_or("missing budgeted card details")??;
    assert_eq!(
        details
            .into_iter()
            .map(|item| item.product_id)
            .collect::<Vec<_>>(),
        vec![PRODUCT_A, PRODUCT_B]
    );
    database.cleanup().await
}

#[tokio::test]
#[ignore = "requires an isolated PostgreSQL evidence database"]
async fn storefront_embedded_latency_and_database_cancellation_profile() -> TestResult<()> {
    // Never select a shared application DATABASE_URL for the lock probe.
    let explicit_url = env::var(DATABASE_ENV)?;
    if !explicit_url.starts_with("postgres://") && !explicit_url.starts_with("postgresql://") {
        return Err("a disposable PostgreSQL evidence URL is required".into());
    }
    let database = TestDatabase::setup()
        .await?
        .ok_or("missing profile fixture")?;
    let result = run_embedded_latency_profile(&database).await;
    let cleanup = database.cleanup().await;
    result?;
    cleanup
}

async fn run_embedded_latency_profile(database: &TestDatabase) -> TestResult<()> {
    use super::storefront_budgeted_execution::{
        ProductStorefrontIndexBudgetedProjectionError, StorefrontBudgetedExecutionParams,
    };
    use sea_orm::TransactionTrait;
    use std::time::Instant;

    const WARMUP: usize = 10;
    const SAMPLES: usize = 100;
    const INDEX_BUDGET_MS: u64 = 250;
    let runtime = index_runtime(database).await?;
    materialize_products(&runtime).await?;
    let budgeted = ProductStorefrontIndexBudgetedProjectionExecutor::new(shadow_executor(
        database,
        runtime.query.clone(),
    ));
    let owner = ProductCatalogReadRuntime::in_process(
        database.owner.clone(),
        TransactionalEventBus::read_only(),
    )
    .read_port();
    let query = storefront_query(None, StorefrontProductSortDirection::Asc, 1, 2)?;
    let read_owner = || {
        owner.list_filtered_published_products(
            port_context(),
            rustok_product::FilteredPublishedProductsRequest {
                brand_id: None,
                locale: Some("fi".to_owned()),
                fallback_locale: Some("en".to_owned()),
                public_channel_slug: Some("online".to_owned()),
                query: query.clone(),
            },
        )
    };
    let policy = ProductStorefrontIndexServingBudget::new(INDEX_BUDGET_MS, 250, 250, 100)?;
    let params = |owner_elapsed: Duration| {
        let context = port_context();
        let remaining_ms =
            5_000_u64.saturating_sub(u64::try_from(owner_elapsed.as_millis()).unwrap_or(u64::MAX));
        let decision = classify_product_storefront_index_serving_budget(
            &context,
            Some(policy),
            ProductStorefrontIndexServingBudgetObservation {
                remaining_ms: Some(remaining_ms),
                tag_hydration_available: true,
                card_details_available: true,
            },
        );
        StorefrontBudgetedExecutionParams {
            context,
            fallback_locale: "en".to_owned(),
            public_channel_slug: Some("online".to_owned()),
            public_channel_id: Some(CHANNEL_ID),
            query: query.clone(),
            decision,
        }
    };

    let mut owner_micros = Vec::with_capacity(SAMPLES);
    let mut comparison_micros = Vec::with_capacity(SAMPLES);
    for sample in 0..WARMUP + SAMPLES {
        let started = Instant::now();
        let authoritative = read_owner().await?;
        let owner_elapsed = started.elapsed();
        let started = Instant::now();
        let result = budgeted
            .execute_after_owner(authoritative, params(owner_elapsed))
            .await?;
        let comparison_elapsed = started.elapsed();
        // Never record timings for an unavailable or nonequivalent projection.
        assert_eq!(result.card_parity, Some(Ok(())));
        if sample >= WARMUP {
            owner_micros.push(owner_elapsed.as_micros());
            comparison_micros.push(comparison_elapsed.as_micros());
        }
    }

    let owner_result = read_owner().await?;
    let pid = database
        .query
        .query_one_raw(Statement::from_string(
            DbBackend::Postgres,
            "SELECT pg_backend_pid() AS pid",
        ))
        .await?
        .ok_or("missing fixture query connection")?
        .try_get::<i32>("", "pid")?;
    let session_timeout = async {
        let row = database
            .query
            .query_one_raw(Statement::from_string(
                DbBackend::Postgres,
                "SHOW statement_timeout",
            ))
            .await?
            .ok_or("missing PostgreSQL session timeout")?;
        Ok::<_, Box<dyn Error + Send + Sync>>(row.try_get::<String>("", "statement_timeout")?)
    };
    let original_session_timeout = session_timeout.await?;
    // The lock is held by a distinct fixture connection. Release it explicitly
    // after observing what the genuine query backend does on caller timeout.
    let blocker = database.source.begin().await?;
    blocker
        .execute_unprepared("LOCK TABLE index_entities IN ACCESS EXCLUSIVE MODE")
        .await?;
    let backend_waits = || async {
        let row = database.control.query_one_raw(Statement::from_sql_and_values(
            DbBackend::Postgres,
            "SELECT EXISTS (SELECT 1 FROM pg_stat_activity WHERE pid = $1 AND state = 'active' AND wait_event_type = 'Lock') AS waiting",
            [pid.into()],
        )).await?.ok_or("missing fixture lock observer")?;
        Ok::<_, Box<dyn Error + Send + Sync>>(row.try_get::<bool>("", "waiting")?)
    };
    let observed_contended_read = async {
        loop {
            if backend_waits().await? {
                return Ok::<_, Box<dyn Error + Send + Sync>>(());
            }
            tokio::time::sleep(Duration::from_millis(5)).await;
        }
    };
    let started = Instant::now();
    let (timed_out, ()) = tokio::time::timeout(Duration::from_secs(4), async {
        tokio::try_join!(
            async {
                Ok::<_, Box<dyn Error + Send + Sync>>(
                    budgeted
                        .execute_after_owner(owner_result, params(Duration::ZERO))
                        .await?,
                )
            },
            observed_contended_read,
        )
    })
    .await??;
    let caller_timeout = started.elapsed().as_millis();
    assert!(
        matches!(
            timed_out.projected,
            Err(ProductStorefrontIndexBudgetedProjectionError::Projection(
                super::ProductStorefrontIndexShadowProjectionError::Index(
                    rustok_index::IndexQueryExecutionError::BudgetExceeded { stage: "page" }
                )
            ))
        ),
        "expected PostgreSQL to time out the page before the caller guard: {:?}",
        timed_out.projected
    );
    assert_eq!(timed_out.authoritative.total, 3);
    assert!(timed_out.tag_hydration.is_none() && timed_out.card_details.is_none());

    // The caller timeout is not accepted as evidence of server-side cancellation.
    tokio::time::sleep(Duration::from_millis(250)).await;
    let backend_still_waiting = backend_waits().await?;
    assert!(
        !backend_still_waiting,
        "PostgreSQL query still waited after the caller returned"
    );
    let restored = tokio::time::timeout(Duration::from_secs(2), async {
        let row = database
            .query
            .query_one_raw(Statement::from_string(
                DbBackend::Postgres,
                "SHOW statement_timeout",
            ))
            .await?
            .ok_or("missing restored session timeout")?;
        Ok::<_, Box<dyn Error + Send + Sync>>(row.try_get::<String>("", "statement_timeout")?)
    })
    .await??;
    assert_eq!(
        restored, original_session_timeout,
        "transaction timeout leaked onto a pooled connection"
    );
    blocker.rollback().await?;
    let recovered = tokio::time::timeout(Duration::from_secs(4), async {
        let owner_result = read_owner().await?;
        Ok::<_, Box<dyn Error + Send + Sync>>(
            budgeted
                .execute_after_owner(owner_result, params(Duration::ZERO))
                .await?,
        )
    })
    .await??;
    assert_eq!(recovered.card_parity, Some(Ok(())));

    #[allow(clippy::print_stdout)]
    {
        println!(
            "M7 embedded profile: warmup={WARMUP} samples={SAMPLES} products=3 page_size=2 owner_us={:?} comparison_us={:?} caller_timeout_ms={caller_timeout} postgres_still_waiting_250ms_after_timeout={backend_still_waiting}",
            latency_percentiles(&mut owner_micros),
            latency_percentiles(&mut comparison_micros),
        );
    }
    Ok(())
}

fn latency_percentiles(samples: &mut [u128]) -> [u128; 3] {
    samples.sort_unstable();
    [50, 95, 99].map(|percentile| samples[(samples.len() * percentile).div_ceil(100) - 1])
}

#[cfg(all(feature = "mod-pricing", feature = "mod-region"))]
#[path = "storefront_lifecycle_evidence.rs"]
mod lifecycle_evidence;
