#![cfg(feature = "service")]

use std::{process::Stdio, sync::Arc, time::Duration};

use anyhow::{Context, Result, ensure};
use rust_decimal::Decimal;
use rustok_api::{PortActor, PortContext, PortErrorKind};
use rustok_pricing_ports::{
    StorefrontCardPriceReadPort, StorefrontCardPriceRequest, grpc::GrpcStorefrontCardPriceProvider,
};
use rustok_product::entities::product::ProductStatus;
use rustok_product_ports::{
    FilteredPublishedProductsRequest, ProductCatalogReadPort, StorefrontPriceFilter,
    StorefrontProductCardDetailsRequest, StorefrontProductListQuery,
    grpc::GrpcProductCatalogReadProvider,
};
use rustok_test_utils::{
    postgres_fixture::{PostgresChild, PostgresDatabase, with_postgres_database},
    unique_postgres_database_name,
};
use sea_orm::{
    ActiveModelTrait, ConnectionTrait, DatabaseConnection, Schema, Set, TransactionTrait,
};
use tokio::{net::TcpListener, process::Command};
use tonic::transport::Endpoint;
use uuid::Uuid;

const PRODUCT_TOKEN: &str = "product-storefront-fixture";
const PRICING_TOKEN: &str = "pricing-storefront-fixture";

#[tokio::test]
#[ignore = "requires disposable PostgreSQL and the real Product binary"]
async fn standalone_product_reads_owned_prices_over_grpc_and_fails_closed() -> Result<()> {
    let source = std::env::var("RUSTOK_PRICING_EVIDENCE_DATABASE_URL")
        .context("set a disposable PostgreSQL URL")?;
    let product_binary = std::env::var("RUSTOK_PRICING_EVIDENCE_PRODUCT_BIN")
        .context("set the built rustok-product-catalog-service binary")?;
    let name = unique_postgres_database_name("pricing_cards");
    with_postgres_database(&source, &name, move |fixture| async move {
        exercise_processes(&fixture, &product_binary).await
    })
    .await?;
    Ok(())
}

/// Exercises the real Pricing process with only its schema and the narrow
/// Channel projection. An invalid/inactive/foreign Channel must be rejected
/// before a connection to the selected Product service is even attempted.
#[tokio::test]
#[ignore = "requires disposable PostgreSQL"]
async fn standalone_pricing_admits_only_active_tenant_channel_before_product_rpc() -> Result<()> {
    let source = std::env::var("RUSTOK_PRICING_EVIDENCE_DATABASE_URL")
        .context("set a disposable PostgreSQL URL")?;
    let name = unique_postgres_database_name("pricing_channel");
    with_postgres_database(&source, &name, |fixture| async move {
        exercise_standalone_channel(&fixture).await
    })
    .await?;
    Ok(())
}

async fn exercise_standalone_channel(fixture: &PostgresDatabase) -> Result<()> {
    use sea_orm::Statement;
    let db = fixture.connection();
    let url = fixture.url();
    let backend = db.get_database_backend();
    db.execute_raw(backend.build(
        &Schema::new(backend).create_table_from_entity(rustok_pricing::entities::price::Entity),
    ))
    .await?;
    db.execute_unprepared(
        "CREATE TABLE channels (id uuid PRIMARY KEY, tenant_id uuid NOT NULL, slug text NOT NULL, is_active boolean NOT NULL)",
    ).await?;
    let tenant = Uuid::new_v4();
    let foreign = Uuid::new_v4();
    for (owner, slug, active) in [
        (tenant, "web", true),
        (tenant, "hidden", false),
        (foreign, "foreign", true),
    ] {
        db.execute_raw(Statement::from_sql_and_values(
            backend,
            "INSERT INTO channels VALUES ($1, $2, $3, $4)",
            [
                Uuid::new_v4().into(),
                owner.into(),
                slug.into(),
                active.into(),
            ],
        ))
        .await?;
    }
    let product_listener = TcpListener::bind("127.0.0.1:0").await?;
    let product_url = format!("http://{}", product_listener.local_addr()?);
    let pricing_address = reserve_address().await?;
    let mut pricing = Command::new(env!("CARGO_BIN_EXE_rustok-pricing-service"));
    pricing
        .env("RUSTOK_PRICING_DATABASE_URL", url)
        .env("RUSTOK_PRICING_SERVICE_BIND", &pricing_address)
        .env("RUSTOK_PRICING_SERVICE_ALLOW_INSECURE_LOOPBACK", "true")
        .env("RUSTOK_PRICING_STOREFRONT_GRPC_BEARER_TOKEN", PRICING_TOKEN)
        .env(
            "RUSTOK_PRICING_STOREFRONT_GRPC_TENANTS",
            format!("{tenant},{foreign}"),
        )
        .env("RUSTOK_PRICING_PRODUCT_GRPC_ENDPOINT", &product_url)
        .env(
            "RUSTOK_PRICING_PRODUCT_GRPC_ALLOW_INSECURE_LOOPBACK",
            "true",
        )
        .env("RUSTOK_PRODUCT_CATALOG_GRPC_BEARER_TOKEN", PRODUCT_TOKEN);
    let pricing = fixture.spawn_child(&mut pricing)?;
    await_listener(&pricing, &pricing_address).await?;
    let reader = GrpcStorefrontCardPriceProvider::new(
        &format!("http://{pricing_address}"),
        PRICING_TOKEN,
        true,
        None,
    )?;
    let request = StorefrontCardPriceRequest {
        product_ids: vec![Uuid::new_v4()],
        currency_code: Some("USD".into()),
    };
    for (owner, slug) in [
        (tenant, "missing"),
        (tenant, "hidden"),
        (tenant, "foreign"),
        (foreign, "web"),
    ] {
        let error = reader
            .read_storefront_card_prices(context(owner, 2000).with_channel(slug), request.clone())
            .await
            .unwrap_err();
        assert_eq!(error.kind, PortErrorKind::Validation);
        assert!(!error.retryable);
    }
    assert!(
        tokio::time::timeout(Duration::from_millis(100), product_listener.accept())
            .await
            .is_err(),
        "invalid Channel attempted a Product connection"
    );
    // An active tenant Channel reaches Product. The selected Product endpoint
    // is deliberately not serving gRPC, so a price must not be fabricated locally.
    let mut accepted = tokio::task::JoinSet::new();
    accepted.spawn(async move {
        let (socket, _) =
            tokio::time::timeout(Duration::from_secs(3), product_listener.accept()).await??;
        // Keep the accepted socket open but never answer HTTP/2. The caller
        // deadline, not a malformed protocol/reset, must end this request.
        Ok::<_, anyhow::Error>(socket)
    });
    let error = reader
        .read_storefront_card_prices(context(tenant, 750), request.clone())
        .await
        .unwrap_err();
    drop(
        accepted
            .join_next()
            .await
            .context("registered Product accept task")???,
    );
    assert_eq!(error.kind, PortErrorKind::Timeout, "{error:?}");
    assert!(error.retryable);
    db.execute_unprepared("UPDATE channels SET is_active = FALSE WHERE slug = 'web'")
        .await?;
    let revoked = reader
        .read_storefront_card_prices(context(tenant, 2000), request)
        .await
        .unwrap_err();
    assert_eq!(revoked.kind, PortErrorKind::Validation);
    pricing.terminate().await?;
    Ok(())
}

async fn exercise_processes(fixture: &PostgresDatabase, product_binary: &str) -> Result<()> {
    let database = fixture.connection();
    let url = fixture.url();
    let (tenant_id, card, unpriced) = seed(&database).await?;
    let product_address = reserve_address().await?;
    let pricing_address = reserve_address().await?;
    let product_url = format!("http://{product_address}");
    let pricing_url = format!("http://{pricing_address}");
    let actor = Uuid::new_v4().to_string();

    let mut product = Command::new(product_binary);
    product
        .stdout(Stdio::null())
        .env("RUSTOK_PRODUCT_CATALOG_DATABASE_URL", url)
        .env("RUSTOK_PRODUCT_CATALOG_DATABASE_MAX_CONNECTIONS", "1")
        .env("RUSTOK_PRODUCT_CATALOG_SERVICE_BIND", &product_address)
        .env(
            "RUSTOK_PRODUCT_CATALOG_SERVICE_ALLOW_INSECURE_LOOPBACK",
            "true",
        )
        .env("RUSTOK_PRODUCT_CATALOG_GRPC_BEARER_TOKEN", PRODUCT_TOKEN)
        .env("RUSTOK_PRODUCT_CATALOG_TRUSTED_SERVICE_ACTOR", &actor)
        .env("RUSTOK_PRODUCT_PRICING_GRPC_ENDPOINT", &pricing_url)
        .env(
            "RUSTOK_PRODUCT_PRICING_GRPC_ALLOW_INSECURE_LOOPBACK",
            "true",
        )
        .env("RUSTOK_PRICING_STOREFRONT_GRPC_BEARER_TOKEN", PRICING_TOKEN);
    let product = fixture.spawn_child(&mut product)?;
    let mut pricing = Command::new(env!("CARGO_BIN_EXE_rustok-pricing-service"));
    pricing
        .env("RUSTOK_PRICING_DATABASE_URL", url)
        .env("RUSTOK_PRICING_SERVICE_BIND", &pricing_address)
        .env("RUSTOK_PRICING_SERVICE_ALLOW_INSECURE_LOOPBACK", "true")
        .env("RUSTOK_PRICING_STOREFRONT_GRPC_BEARER_TOKEN", PRICING_TOKEN)
        .env(
            "RUSTOK_PRICING_STOREFRONT_GRPC_TENANTS",
            tenant_id.to_string(),
        )
        .env("RUSTOK_PRICING_PRODUCT_GRPC_ENDPOINT", &product_url)
        .env(
            "RUSTOK_PRICING_PRODUCT_GRPC_ALLOW_INSECURE_LOOPBACK",
            "true",
        )
        .env("RUSTOK_PRODUCT_CATALOG_GRPC_BEARER_TOKEN", PRODUCT_TOKEN);
    let pricing = fixture.spawn_child(&mut pricing)?;
    await_listener(&product, &product_address).await?;
    await_listener(&pricing, &pricing_address).await?;
    let provider = Arc::new(
        GrpcProductCatalogReadProvider::connect(Endpoint::from_shared(product_url)?)
            .await?
            .with_bearer_token(PRODUCT_TOKEN)?,
    );

    let request_for_range = |page, per_page| FilteredPublishedProductsRequest {
        brand_id: None,
        locale: None,
        fallback_locale: None,
        public_channel_slug: Some("web".into()),
        query: StorefrontProductListQuery {
            currency_code: Some("USD".into()),
            ..Default::default()
        }
        .with_price_filter(
            StorefrontPriceFilter::from_wire(Some("USD"), Some("11.50"), Some("11.50")).unwrap(),
        )
        .with_price_filter_probe(true)
        .with_pagination(page, per_page),
    };
    let refused = provider
        .list_filtered_published_products(context(tenant_id, 2000), request_for_range(1, 1))
        .await
        .expect_err("remote Pricing must not be consulted within the Product read transaction");
    assert_eq!(refused.kind, PortErrorKind::Unavailable);

    let bus = rustok_test_utils::mock_non_durable_event_bus();
    let embedded = rustok_product::CatalogService::new(database.clone(), bus.clone())
        .with_pricing_port(rustok_pricing::in_process_product_pricing_port(
            Some(rustok_product::in_process_product_variant_pricing_reference_port()),
            bus,
            Some(rustok_pricing::PricingChannelRuntime::from(
                rustok_channel::ports::in_process_channel_reference_runtime(database.clone()),
            )),
        ));
    let page = embedded
        .list_filtered_published_products(context(tenant_id, 2000), request_for_range(1, 1))
        .await?;
    assert_eq!(
        page.applied_price_filter,
        request_for_range(1, 1).query.price_filter
    );
    assert_eq!(page.price_filter_available, Some(true));
    assert_eq!(page.total, 1);
    assert_eq!(
        page.items.iter().map(|item| item.id).collect::<Vec<_>>(),
        vec![card]
    );
    assert_eq!(
        page.items[0].price_from.as_ref().map(|price| price.amount),
        Some(Decimal::new(1150, 2))
    );
    assert!(!page.has_next);
    let empty_page = embedded
        .list_filtered_published_products(context(tenant_id, 2000), request_for_range(2, 1))
        .await?;
    assert_eq!(empty_page.total, 1);
    assert!(empty_page.items.is_empty());
    assert_eq!(empty_page.applied_price_filter, page.applied_price_filter);

    let request = StorefrontProductCardDetailsRequest {
        product_ids: vec![unpriced, card],
        fallback_locale: None,
        public_channel_slug: "web".to_owned(),
        currency_code: Some("USD".to_owned()),
    };
    let details = provider
        .load_storefront_product_card_details(context(tenant_id, 2000), request.clone())
        .await?;
    assert_eq!(
        details
            .iter()
            .map(|item| item.product_id)
            .collect::<Vec<_>>(),
        request.product_ids
    );
    assert!(details[0].price_from.is_none());
    let sale = details[1].price_from.as_ref().unwrap();
    assert_eq!(sale.amount, Decimal::new(1150, 2));
    assert_eq!(sale.compare_at_amount, Some(Decimal::new(2000, 2)));
    assert!(sale.on_sale);

    let page = provider
        .list_filtered_published_products(
            context(tenant_id, 2000),
            FilteredPublishedProductsRequest {
                brand_id: None,
                locale: None,
                fallback_locale: None,
                public_channel_slug: Some("web".to_owned()),
                query: StorefrontProductListQuery {
                    currency_code: Some("USD".to_owned()),
                    ..Default::default()
                },
            },
        )
        .await?;
    assert_eq!(page.total, 2);
    assert_eq!(
        page.items
            .iter()
            .find(|item| item.id == card)
            .unwrap()
            .price_from
            .as_ref(),
        Some(sale)
    );

    let mut euro = request.clone();
    euro.currency_code = Some("EUR".to_owned());
    let euro = provider
        .load_storefront_product_card_details(context(tenant_id, 2000), euro)
        .await?;
    assert_eq!(
        euro[1].price_from.as_ref().unwrap().amount,
        Decimal::new(850, 2)
    );
    assert!(!euro[1].price_from.as_ref().unwrap().on_sale);

    let blocker = database.begin().await?;
    blocker
        .execute_unprepared("LOCK TABLE prices IN ACCESS EXCLUSIVE MODE")
        .await?;
    let waiter = provider.clone();
    let pending_request = request.clone();
    let mut blocked = tokio::task::JoinSet::new();
    blocked.spawn(async move {
        waiter
            .load_storefront_product_card_details(context(tenant_id, 750), pending_request)
            .await
    });
    let count_waiting = || async {
        let row = database.query_one_raw(sea_orm::Statement::from_string(database.get_database_backend(),
            "SELECT count(*) AS waiting FROM pg_locks WHERE relation = 'prices'::regclass AND NOT granted"
        )).await?.context("expected lock wait count")?;
        Ok::<i64, anyhow::Error>(row.try_get::<i64>("", "waiting")?)
    };
    tokio::time::timeout(Duration::from_millis(650), async {
        loop {
            if count_waiting().await? > 0 {
                return Ok::<(), anyhow::Error>(());
            }
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
    })
    .await
    .context("Pricing query never waited for the held lock")??;
    let timeout = blocked
        .join_next()
        .await
        .context("registered Pricing lock contender")??
        .unwrap_err();
    assert_eq!(timeout.kind, PortErrorKind::Timeout);
    assert_eq!(
        count_waiting().await?,
        0,
        "Pricing SQL did not stop before release"
    );
    blocker.rollback().await?;
    let recovered = provider
        .load_storefront_product_card_details(context(tenant_id, 2000), request.clone())
        .await?;
    assert_eq!(recovered[1].price_from.as_ref(), Some(sale));

    pricing.terminate().await?;
    let outage = provider
        .load_storefront_product_card_details(context(tenant_id, 2000), request)
        .await
        .unwrap_err();
    assert_eq!(
        outage.kind,
        PortErrorKind::Unavailable,
        "no local Pricing fallback"
    );
    product.terminate().await?;
    Ok(())
}

async fn reserve_address() -> Result<String> {
    Ok(TcpListener::bind("127.0.0.1:0")
        .await?
        .local_addr()?
        .to_string())
}

async fn await_listener(child: &PostgresChild, address: &str) -> Result<()> {
    for _ in 0..100 {
        ensure!(
            child.try_wait().await?.is_none(),
            "owner process exited during startup"
        );
        if tokio::net::TcpStream::connect(address).await.is_ok() {
            return Ok(());
        }
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
    anyhow::bail!("owner listener did not become ready")
}

fn context(tenant: Uuid, deadline_ms: u64) -> PortContext {
    PortContext::new(
        tenant.to_string(),
        PortActor::service("pricing-process-test"),
        "en",
        "pricing-process-test",
    )
    .with_channel("web")
    .with_deadline(Duration::from_millis(deadline_ms))
}

async fn seed(database: &DatabaseConnection) -> Result<(Uuid, Uuid, Uuid)> {
    use rustok_channel::entities::{channel, channel_oauth_app, channel_target};
    use rustok_pricing::entities::price;
    use rustok_product::entities::{product, product_translation, product_variant};
    let backend = database.get_database_backend();
    let schema = Schema::new(backend);
    use sea_orm_migration::SchemaManager;
    SchemaManager::new(database)
        .create_type(
            schema
                .create_enum_from_active_enum::<ProductStatus>()
                .unwrap(),
        )
        .await?;
    for table in [
        schema.create_table_from_entity(product::Entity),
        schema.create_table_from_entity(product_variant::Entity),
        schema.create_table_from_entity(product_translation::Entity),
        schema.create_table_from_entity(rustok_product::entities::ProductTag),
        schema.create_table_from_entity(rustok_product::entities::ProductImage),
        schema.create_table_from_entity(price::Entity),
        schema.create_table_from_entity(channel::Entity),
        schema.create_table_from_entity(channel_oauth_app::Entity),
        schema.create_table_from_entity(channel_target::Entity),
    ] {
        database.execute_raw(backend.build(&table)).await?;
    }
    database.execute_unprepared(
        "CREATE TABLE channel_translations (tenant_id uuid, channel_id uuid, locale text, name text);
         CREATE TABLE product_attached_localized_values (id uuid, tenant_id uuid, product_id uuid, field_key text, locale text, value jsonb, created_at timestamptz, updated_at timestamptz);
         CREATE TABLE product_index_refresh_causes (root_event_id uuid, tenant_id uuid, product_id uuid, variant_id uuid, actor_id uuid);"
    ).await?;
    let migrations = rustok_product::migrations::migrations();
    let manager = SchemaManager::new(database);
    for name in [
        "m20260711_000004_normalize_product_channel_visibility",
        "m20261202_000050_enforce_product_channel_visibility",
        "m20261228_000056_create_product_publication_days",
    ] {
        migrations
            .iter()
            .find(|migration| migration.name() == name)
            .with_context(|| format!("missing Product migration {name}"))?
            .up(&manager)
            .await?;
    }
    let tenant = Uuid::new_v4();
    let card = Uuid::new_v4();
    let unpriced = Uuid::new_v4();
    let channel_id = Uuid::new_v4();
    let sku = Uuid::new_v4();
    let now = chrono::Utc::now().fixed_offset();
    channel::ActiveModel {
        id: Set(channel_id),
        tenant_id: Set(tenant),
        slug: Set("web".into()),
        is_active: Set(true),
        is_default: Set(true),
        settings: Set(serde_json::json!({})),
        created_at: Set(now),
        updated_at: Set(now),
    }
    .insert(database)
    .await?;
    for (id, variant) in [(card, sku), (unpriced, Uuid::new_v4())] {
        product::ActiveModel {
            id: Set(id),
            tenant_id: Set(tenant),
            status: Set(ProductStatus::Active),
            metadata: Set(serde_json::json!({})),
            created_at: Set(now),
            updated_at: Set(now),
            published_at: Set(Some(now)),
            revision: Set(1),
            ..Default::default()
        }
        .insert(database)
        .await?;
        product_variant::ActiveModel {
            id: Set(variant),
            product_id: Set(id),
            tenant_id: Set(tenant),
            inventory_policy: Set("deny".into()),
            inventory_management: Set("none".into()),
            inventory_quantity: Set(0),
            position: Set(0),
            created_at: Set(now),
            updated_at: Set(now),
            revision: Set(1),
            index_revision: Set(1),
            ..Default::default()
        }
        .insert(database)
        .await?;
        product_translation::ActiveModel {
            id: Set(Uuid::new_v4()),
            product_id: Set(id),
            tenant_id: Set(tenant),
            locale: Set("en".into()),
            title: Set("Pricing fixture".into()),
            handle: Set(id.to_string()),
            ..Default::default()
        }
        .insert(database)
        .await?;
    }
    for (currency, amount, reference, channel) in [
        ("USD", 1290, None, None),
        ("USD", 1150, Some(2000), Some(channel_id)),
        ("EUR", 850, None, None),
    ] {
        price::ActiveModel {
            id: Set(Uuid::new_v4()),
            variant_id: Set(sku),
            price_list_id: Set(None),
            channel_id: Set(channel),
            channel_slug: Set(channel.map(|_| "web".into())),
            currency_code: Set(currency.into()),
            amount: Set(Decimal::new(amount, 2)),
            compare_at_amount: Set(reference.map(|value| Decimal::new(value, 2))),
            region_id: Set(None),
            min_quantity: Set(None),
            max_quantity: Set(None),
            legacy_amount: Set(None),
            legacy_compare_at_amount: Set(None),
        }
        .insert(database)
        .await?;
    }
    Ok((tenant, card, unpriced))
}
