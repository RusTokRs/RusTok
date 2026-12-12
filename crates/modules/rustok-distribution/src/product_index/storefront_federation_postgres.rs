//! First M8 independent-store case: display-only Product tags on a fixed Index page.
use std::sync::Mutex;

use rustok_api::{PortError, PortErrorKind};
use rustok_core::ModuleRuntimeExtensions;
use rustok_product::{CatalogService, ProductStorefrontTagReadPort};
use rustok_product_ports::{
    ProductStorefrontTagHydration, ProductStorefrontTagHydrationRequest,
    grpc::{
        GrpcProductCatalogReadProvider, ProductCatalogGrpcBearerInterceptor,
        ProductCatalogGrpcService,
        proto::product_catalog_read_service_server::ProductCatalogReadServiceServer,
    },
};
use rustok_test_utils::{
    connect_postgres, create_postgres_database, drop_postgres_database_if_exists,
    postgres_database_url, unique_postgres_database_name,
};
use sea_orm::TransactionTrait;
use tokio_stream::wrappers::TcpListenerStream;
use tonic::transport::{Endpoint, Server};

use super::super::ProductStorefrontIndexTagHydrationError;
use super::*;

const FEDERATION_DATABASE_ENV: &str = "RUSTOK_INDEX_TEST_DATABASE_URL";
const TERM: Uuid = Uuid::from_u128(0x5901);
const TERM_TRANSLATION: Uuid = Uuid::from_u128(0x5902);
const READ_TOKEN: &str = "m8-separate-store-tag-fixture";

type TagCall = (String, Option<String>, String, Vec<Uuid>, String);

struct RecordedCatalog {
    owner: Arc<CatalogService>,
    calls: Mutex<Vec<TagCall>>,
}

#[async_trait::async_trait]
impl ProductStorefrontTagReadPort for RecordedCatalog {
    async fn hydrate_storefront_product_tags(
        &self,
        context: PortContext,
        request: ProductStorefrontTagHydrationRequest,
    ) -> Result<ProductStorefrontTagHydration, PortError> {
        self.calls.lock().expect("tag calls").push((
            context.tenant_id.clone(),
            context.channel.clone(),
            context.locale.clone(),
            request.product_ids.clone(),
            request.fallback_locale.clone(),
        ));
        self.owner
            .hydrate_storefront_product_tags(context, request)
            .await
    }
}

#[tokio::test]
#[ignore = "requires disposable PostgreSQL with CREATE DATABASE; included by the M8 evidence runner"]
async fn postgres_federates_display_tags_over_separate_databases() -> TestResult<()> {
    let admin_url = env::var(FEDERATION_DATABASE_ENV)?;
    if !(admin_url.starts_with("postgres://") || admin_url.starts_with("postgresql://")) {
        return Err("M8 federation requires explicit disposable PostgreSQL".into());
    }
    let admin = connect_postgres(&admin_url).await?;
    let owner_db = unique_postgres_database_name("m8_federation_product");
    let index_db = unique_postgres_database_name("m8_federation_index");
    create_postgres_database(&admin, &owner_db).await?;
    let outcome = async {
        create_postgres_database(&admin, &index_db).await?;
        let owner_url = postgres_database_url(&admin_url, &owner_db);
        let owner = connect(&owner_url).await?;
        let index = connect(&postgres_database_url(&admin_url, &index_db)).await?;
        let result = exercise(&owner_url, &owner, &index).await;
        owner.close().await?;
        index.close().await?;
        result
    }
    .await;
    let index_cleanup = drop_postgres_database_if_exists(&admin, &index_db).await;
    let owner_cleanup = drop_postgres_database_if_exists(&admin, &owner_db).await;
    outcome?;
    index_cleanup?;
    owner_cleanup?;
    Ok(())
}

async fn exercise(
    owner_url: &str,
    owner: &DatabaseConnection,
    index: &DatabaseConnection,
) -> TestResult<()> {
    create_migration_prerequisites(owner).await?;
    ProductMigrator::up(owner, None).await?;
    seed_products(owner).await?;
    owner
        .execute_unprepared(&format!(
        "INSERT INTO taxonomy_terms (id, tenant_id, kind, scope_type, scope_value, canonical_key)
         VALUES ('{TERM}', '{TENANT_ID}', 'tag', 'module', 'product', 'sale');
         INSERT INTO taxonomy_term_translations (id, term_id, tenant_id, locale, name, slug)
         VALUES ('{TERM_TRANSLATION}', '{TERM}', '{TENANT_ID}', 'en', 'Sale', 'sale');
         INSERT INTO product_tags (product_id, term_id, tenant_id)
         VALUES ('{PRODUCT_A}', '{TERM}', '{TENANT_ID}');"
    ))
        .await?;
    let resolver = embedded_relation_resolver(owner.clone());
    for id in [PRODUCT_A, PRODUCT_B, PRODUCT_C] {
        resolver.reconcile_product(TENANT_ID, id).await?;
    }

    index
        .execute_unprepared(&format!(
            "CREATE TABLE tenants (id UUID PRIMARY KEY);
         INSERT INTO tenants (id) VALUES ('{TENANT_ID}');"
        ))
        .await?;
    let index_schema = SchemaManager::new(index);
    for migration in IndexModule.migrations() {
        migration.up(&index_schema).await?;
    }
    assert!(!index_schema.has_table("products").await?);
    assert!(!index_schema.has_table("product_tags").await?);
    assert!(!index_schema.has_table("taxonomy_terms").await?);
    assert!(
        !SchemaManager::new(owner)
            .has_table("index_entities")
            .await?
    );

    let registry = ModuleRegistry::new()
        .register(IndexModule)
        .register(rustok_channel::ChannelModule)
        .register(rustok_product::ProductModule);
    let mut owner_extensions = crate::build_runtime_extensions(&registry)?;
    materialize_postgres_index_sources(&mut owner_extensions, owner.clone())?;
    let sources = materialize_index_source_registry(&owner_extensions)?
        .ok_or("missing Product owner source")?;
    let schemas = owner_extensions
        .get::<SharedIndexSchemaRegistry>()
        .cloned()
        .ok_or("missing Product schema registry")?;
    let schema_store = PostgresSchemaRegistrationStore::new(index.clone());
    for registered in schemas.registry().iter() {
        schema_store.register(TENANT_ID, &registered.schema).await?;
    }
    // This fixed evidence page is not a serving route. The Index reader has
    // no embedded Product visibility SQL and must not be mounted as such.
    let mut isolated = ModuleRuntimeExtensions::default();
    isolated.insert(schemas.clone());
    let query = materialize_postgres_index_query_runtime(&mut isolated, index.clone())?
        .ok_or("missing Index query runtime")?;
    let runtime = EvidenceRuntime {
        sources,
        schemas,
        query,
        mutations: PostgresMutationStore::new(index.clone()),
    };
    materialize_products(&runtime).await?;

    let catalog = Arc::new(
        CatalogService::new(
            owner.clone(),
            TransactionalEventBus::new(Arc::new(OutboxTransport::new(owner.clone()))),
        )
        .with_taxonomy_port(crate::in_process_product_taxonomy_port(owner.clone())),
    );
    let recording = Arc::new(RecordedCatalog {
        owner: Arc::clone(&catalog),
        calls: Mutex::new(Vec::new()),
    });
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await?;
    let address = listener.local_addr()?;
    let service = ProductCatalogReadServiceServer::with_interceptor(
        ProductCatalogGrpcService::new(catalog).with_storefront_tag_read_port(recording.clone()),
        ProductCatalogGrpcBearerInterceptor::from_bearer_token(
            READ_TOKEN,
            PortActor::service("m8-federation"),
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
        .with_bearer_token(READ_TOKEN)?,
    );
    let executor = ProductStorefrontIndexShadowExecutor::new(
        ProductCatalogReadRuntime::external(remote.clone()).with_storefront_tag_read_port(remote),
        runtime.query.clone(),
    );

    let index_page = |page| {
        executor.execute_projected(
            port_context(),
            "en".into(),
            Some("online".into()),
            Some(CHANNEL_ID),
            storefront_query(None, StorefrontProductSortDirection::Asc, page, 2)
                .expect("valid fixture"),
        )
    };
    let first = index_page(1).await?;
    let second = index_page(2).await?;
    assert_eq!(first.exact_count, Some(3));
    assert_eq!(second.exact_count, Some(3));
    assert!(first.has_more);
    assert!(!second.has_more);
    let first_tags = executor
        .hydrate_projected_tags(port_context(), "en".into(), &first)
        .await?;
    let second_tags = executor
        .hydrate_projected_tags(port_context(), "en".into(), &second)
        .await?;
    assert_eq!(
        first_tags
            .items
            .iter()
            .map(|item| item.product_id)
            .collect::<Vec<_>>(),
        [PRODUCT_A, PRODUCT_B]
    );
    assert_eq!(first_tags.items[0].tags, ["Sale"]);
    assert!(first_tags.items[1].tags.is_empty());
    assert_eq!(second_tags.items[0].product_id, PRODUCT_C);
    {
        let calls = recording.calls.lock().expect("recorded Product calls");
        assert_eq!(
            calls.as_slice(),
            [
                (
                    TENANT_ID.to_string(),
                    Some("online".into()),
                    "fi".into(),
                    vec![PRODUCT_A, PRODUCT_B],
                    "en".into()
                ),
                (
                    TENANT_ID.to_string(),
                    Some("online".into()),
                    "fi".into(),
                    vec![PRODUCT_C],
                    "en".into()
                ),
            ]
        );
    }

    owner.execute_unprepared(&format!(
        "UPDATE taxonomy_term_translations SET name = 'Current sale' WHERE id = '{TERM_TRANSLATION}'"
    )).await?;
    assert_eq!(
        executor
            .hydrate_projected_tags(port_context(), "en".into(), &first)
            .await?
            .items[0]
            .tags,
        ["Current sale"]
    );
    assert_eq!(index_page(1).await?, first);

    // Real owner SQL blockage must not be converted into a successful empty
    // batch or affect either already-selected Index page.
    let blocker = connect(owner_url).await?;
    let locked = blocker.begin().await?;
    locked
        .execute_unprepared("LOCK TABLE product_tags IN ACCESS EXCLUSIVE MODE")
        .await?;
    let locked_error = tokio::time::timeout(
        Duration::from_secs(3),
        executor.hydrate_projected_tags(
            port_context().with_deadline(Duration::from_millis(400)),
            "en".into(),
            &first,
        ),
    )
    .await?
    .expect_err("blocked owner must not return partial tags");
    assert!(
        matches!(locked_error, ProductStorefrontIndexTagHydrationError::Owner(error)
        if error.kind == PortErrorKind::Timeout)
    );
    assert_eq!(index_page(1).await?, first);
    // A transport timeout alone is not evidence of cancellation. Check that
    // Product's PostgreSQL wait is gone while our exclusive lock is still held.
    tokio::time::timeout(Duration::from_secs(2), async {
        loop {
            locked
                .execute_unprepared("SELECT pg_stat_clear_snapshot()")
                .await?;
            let blocked = locked
                .query_one_raw(Statement::from_string(
                    DbBackend::Postgres,
                    "SELECT EXISTS (SELECT 1 FROM pg_stat_activity
                  WHERE datname = current_database() AND pid <> pg_backend_pid()
                    AND wait_event_type = 'Lock' AND query LIKE '%product_tags%') AS waiting",
                ))
                .await?
                .ok_or("missing owner wait observation")?
                .try_get::<bool>("", "waiting")?;
            if !blocked {
                return Ok::<_, Box<dyn Error + Send + Sync>>(());
            }
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
    })
    .await??;
    locked.rollback().await?;
    blocker.close().await?;
    assert_eq!(
        executor
            .hydrate_projected_tags(port_context(), "en".into(), &first)
            .await?
            .items[0]
            .tags,
        ["Current sale"]
    );

    // Product no longer admits B, while its immutable stand Index page still
    // has A and B. Do not manufacture an apparently complete batch with only A.
    owner
        .execute_unprepared(&format!(
            "UPDATE products SET status = 'draft', published_at = NULL WHERE id = '{PRODUCT_B}'"
        ))
        .await?;
    let partial = executor
        .hydrate_projected_tags(port_context(), "en".into(), &first)
        .await
        .expect_err("one withdrawn Product must reject the batch");
    assert!(
        matches!(partial, ProductStorefrontIndexTagHydrationError::Owner(error)
        if error.kind == PortErrorKind::NotFound && error.code == "product.storefront_tag_scope_changed")
    );
    assert_eq!(index_page(1).await?, first);
    assert_eq!(index_page(2).await?, second);

    let _ = stop.send(());
    tokio::time::timeout(Duration::from_secs(3), server).await???;
    let disconnected = tokio::time::timeout(
        Duration::from_secs(3),
        executor.hydrate_projected_tags(
            port_context().with_deadline(Duration::from_millis(500)),
            "en".into(),
            &second,
        ),
    )
    .await?
    .expect_err("stopped Product must not synthesize tags");
    assert!(
        matches!(disconnected, ProductStorefrontIndexTagHydrationError::Owner(error)
        if matches!(error.kind, PortErrorKind::Unavailable | PortErrorKind::Timeout))
    );
    assert_eq!(index_page(2).await?, second);
    Ok(())
}
