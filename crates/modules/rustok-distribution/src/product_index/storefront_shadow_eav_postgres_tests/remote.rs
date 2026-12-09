use super::*;

#[tokio::test]
async fn product_storefront_eav_postgres_matches_through_typed_product_grpc() -> TestResult<()> {
    let Some(database) = TestDatabase::setup().await? else {
        return Ok(());
    };
    let outcome = run_remote_attribute_filter_evidence(&database).await;
    let cleanup = database.cleanup().await;
    outcome?;
    cleanup
}

async fn run_remote_attribute_filter_evidence(database: &TestDatabase) -> TestResult<()> {
    use rustok_product::{CatalogService, ProductCatalogSchemaService};
    use rustok_product_ports::grpc::{
        GrpcProductCatalogReadProvider, ProductCatalogGrpcBearerInterceptor,
        ProductCatalogGrpcService,
        proto::product_catalog_read_service_server::ProductCatalogReadServiceServer,
    };
    use tokio_stream::wrappers::TcpListenerStream;
    use tonic::transport::{Endpoint, Server};

    let runtime = index_runtime(database).await?;
    materialize_products(&runtime).await?;
    let events = TransactionalEventBus::new(Arc::new(OutboxTransport::new(database.owner.clone())));
    let catalog = Arc::new(CatalogService::new(database.owner.clone(), events.clone()));
    let schema = Arc::new(ProductCatalogSchemaService::new(
        database.owner.clone(),
        events,
    ));
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await?;
    let address = listener.local_addr()?;
    let token = "m7-product-attribute-filter-fixture";
    let service = ProductCatalogReadServiceServer::with_interceptor(
        ProductCatalogGrpcService::new(catalog.clone())
            .with_storefront_tag_read_port(catalog)
            .with_storefront_attribute_filter_read_port(schema),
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
    let outcome = async {
        let remote = Arc::new(
            GrpcProductCatalogReadProvider::connect(Endpoint::from_shared(format!(
                "http://{address}"
            ))?)
            .await?
            .with_bearer_token(token)?,
        );
        verify_remote_attribute_filter_sql_deadline(database, remote.as_ref()).await?;
        let external = ProductStorefrontIndexShadowExecutor::new(
            ProductCatalogReadRuntime::external(remote.clone())
                .with_storefront_tag_read_port(remote.clone())
                .with_storefront_attribute_filter_read_port(remote),
            runtime.query,
        );
        assert_filter_ids(&external, "weight=7", &[PRODUCT_A], "remote integer").await?;
        assert_filter_ids(
            &external,
            "label=Punainen",
            &[PRODUCT_A],
            "remote requested text",
        )
        .await?;
        assert_filter_ids(&external, "label=Red", &[PRODUCT_B], "remote default text").await?;
        assert_filter_ids(&external, "features=wifi", &[PRODUCT_A], "remote option").await?;
        assert_filter_ids(&external, "color=missing", &[], "remote Never").await?;
        Ok::<_, Box<dyn std::error::Error + Send + Sync>>(())
    }
    .await;
    let _ = stop.send(());
    server.await??;
    outcome
}

async fn verify_remote_attribute_filter_sql_deadline(
    database: &TestDatabase,
    remote: &dyn rustok_product::ProductStorefrontAttributeFilterReadPort,
) -> TestResult<()> {
    use rustok_api::PortErrorKind;
    use rustok_product::{
        ProductAttributeFilter, ProductStorefrontAttributeFilterResolutionRequest,
    };
    use sea_orm::{DbBackend, Statement, TransactionTrait};

    let session =
        || async {
            let row = database.owner.query_one_raw(Statement::from_string(
            DbBackend::Postgres,
            "SELECT pg_backend_pid() AS pid, current_setting('statement_timeout') AS timeout",
        )).await?.ok_or("missing Product owner session")?;
            Ok::<_, Box<dyn Error + Send + Sync>>((
                row.try_get::<i32>("", "pid")?,
                row.try_get::<String>("", "timeout")?,
            ))
        };
    let original = session().await?;
    let blocker = database.source.begin().await?;
    blocker
        .execute_unprepared("LOCK TABLE product_attributes IN ACCESS EXCLUSIVE MODE")
        .await?;
    let table = format!("{}.product_attributes", database.schema_name);
    let waiting = || async {
        let row = database.control.query_one_raw(Statement::from_sql_and_values(
            DbBackend::Postgres,
            "SELECT EXISTS(SELECT 1 FROM pg_locks WHERE pid = $1 AND relation = to_regclass($2) AND NOT granted) AS waiting",
            [original.0.into(), table.clone().into()],
        )).await?.ok_or("missing Product lock observer")?;
        Ok::<_, Box<dyn Error + Send + Sync>>(row.try_get::<bool>("", "waiting")?)
    };
    let request = || ProductStorefrontAttributeFilterResolutionRequest {
        fallback_locale: "en".into(),
        filters: vec![ProductAttributeFilter {
            code: "weight".into(),
            value: "7".into(),
        }],
    };
    let (result, observed) = tokio::time::timeout(Duration::from_secs(3), async {
        tokio::join!(
            remote.resolve_storefront_attribute_filters(
                port_context().with_deadline(Duration::from_secs(1)),
                request(),
            ),
            async {
                loop {
                    if waiting().await? {
                        return Ok::<_, Box<dyn Error + Send + Sync>>(());
                    }
                    tokio::time::sleep(Duration::from_millis(5)).await;
                }
            },
        )
    })
    .await?;
    observed?;
    let error = result.expect_err("the blocked Product SQL must not return a filter");
    assert_eq!(error.kind, PortErrorKind::Timeout);
    assert!(
        !waiting().await?,
        "Product SQL still waits after the RPC deadline"
    );
    assert_eq!(
        session().await?,
        original,
        "Product pooled session was not restored"
    );
    blocker.rollback().await?;
    let recovered = remote
        .resolve_storefront_attribute_filters(port_context(), request())
        .await?;
    assert_eq!(recovered.len(), 1);
    Ok(())
}
