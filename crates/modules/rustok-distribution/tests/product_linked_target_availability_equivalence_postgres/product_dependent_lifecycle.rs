//! Co-located Product deletion through the selected public command owner.
//! Real FK cascades, owner receipts and the transactional Outbox share the
//! database; no invented cross-database atomicity or derived owner event.
use super::*;
#[cfg(feature = "mod-marketplace_listing")]
#[path = "marketplace_listing_lifecycle.rs"]
mod marketplace_listing_lifecycle;

use rustok_api::{PortActor, PortContext};
use rustok_commerce::collection_membership::{
    COLLECTION_MEMBERSHIP_READ_CLAIM, read_collection_membership,
};
use rustok_core::events::TransactionalEventBus;
use rustok_product::{ProductCatalogCommandRuntime, ProductCatalogReadRuntime};
use rustok_product_bundles::{
    BundleCommandContext, BundleItemInput, BundlePort, BundleService, CreateBundleInput,
};
use rustok_product_relations::{
    CreateProductRelationInput, ProductRelationCommandContext, ProductRelationService,
    ProductRelationsPort, RelationType,
};
use sea_orm::TransactionTrait;
use sea_orm_migration::MigrationTrait;
use std::{sync::Arc, time::Duration};

#[tokio::test]
#[ignore = "requires an isolated RUSTOK_INDEX_TEST_DATABASE_URL PostgreSQL database"]
async fn product_commands_preserve_dependent_cascades_live_reads_and_receipts() -> TestResult<()> {
    let database = TestDatabase::setup()
        .await?
        .ok_or("explicit PostgreSQL required")?;
    let outcome = exercise(&database).await;
    let cleanup = database.cleanup().await;
    outcome?;
    cleanup
}

async fn exercise(database: &TestDatabase) -> TestResult<()> {
    let db = &database.writer;
    seed_m8_variant_and_translation(db).await?;
    let manager = SchemaManager::new(db);
    for migration in rustok_region::migrations::migrations()
        .into_iter()
        .chain(rustok_pricing::migrations::migrations())
        .chain(rustok_product_bundles::migrations::migrations())
        .chain(rustok_product_relations::migrations::migrations())
    {
        migration.up(&manager).await?;
    }
    // The lifecycle adapter needs the real Inventory tables and deletion history,
    // not Order's reservation creation or unrelated checkout migrations.
    for migration in rustok_inventory::migrations::migrations()
        .into_iter()
        .filter(|m| {
            matches!(
                m.name(),
                "m20250130_000016_create_commerce_inventory"
                    | "m20260713_000017_enforce_reservation_identity"
                    | "m20260713_000018_enforce_inventory_state_invariants"
                    | "m20261021_000024_create_inventory_return_restocks"
                    | "m20261101_000025_create_shipment_stock_proofs"
                    | "m20261101_000026_index_catalog_deletion_history"
                    | "m20261101_000027_create_inventory_source_history"
            )
        })
    {
        migration.up(&manager).await?;
    }
    rustok_outbox::SysEventsMigration.up(&manager).await?;
    for name in [
        "m20250130_000017_create_commerce_collections",
        "m20261224_000001_enforce_collection_membership_tenant",
    ] {
        let migration = rustok_commerce::migrations::migrations()
            .into_iter()
            .find(|m| m.name() == name)
            .ok_or("missing Collection migration")?;
        let tx = db.begin().await?;
        migration.up(&SchemaManager::new(&tx)).await?;
        tx.commit().await?;
    }

    let collection = Uuid::from_u128(880);
    let dynamic = Uuid::from_u128(881);
    let third = Uuid::from_u128(882);
    let third_variant = Uuid::from_u128(883);
    let other = Uuid::from_u128(884);
    let foreign = Uuid::from_u128(885);
    db.execute_unprepared(&format!(
        r#"
        INSERT INTO tenants (id) VALUES ('{other}');
        INSERT INTO products (id,tenant_id,product_type,status,published_at,metadata) VALUES
            ('{third}','{TENANT_ID}','physical','active',now(),'{{}}'),
            ('{foreign}','{other}','physical','draft',NULL,'{{}}');
        INSERT INTO product_variants (id,product_id,tenant_id,sku)
            VALUES ('{third_variant}','{third}','{TENANT_ID}','third-lifecycle');
        INSERT INTO product_translations (id,product_id,tenant_id,locale,title,handle)
            VALUES ('{}','{third}','{TENANT_ID}','en','Third','third-lifecycle');
        UPDATE products SET status='active', published_at=now(), product_type='physical',
            metadata='{{}}'::jsonb WHERE tenant_id='{TENANT_ID}';
        INSERT INTO inventory_items (id,variant_id) VALUES
           ('{}','{VARIANT_A_ID}'), ('{}','{EXTRA_VARIANT_ID}'), ('{}','{VARIANT_B_ID}'), ('{}','{third_variant}');
        INSERT INTO collections (id,tenant_id,type,conditions) VALUES
           ('{collection}','{TENANT_ID}','manual',NULL),
           ('{dynamic}','{TENANT_ID}','dynamic','{{"version":1,"product_type":"physical"}}');
        INSERT INTO collection_products (tenant_id,collection_id,product_id,position) VALUES
           ('{TENANT_ID}','{collection}','{PRODUCT_A_ID}',0),
           ('{TENANT_ID}','{collection}','{PRODUCT_B_ID}',1),
           ('{TENANT_ID}','{collection}','{third}',2);
    "#,
        Uuid::from_u128(886),
        Uuid::from_u128(887),
        Uuid::from_u128(888),
        Uuid::from_u128(889),
        Uuid::from_u128(890)
    ))
    .await?;

    let events =
        TransactionalEventBus::new(Arc::new(rustok_outbox::OutboxTransport::new(db.clone())));
    let pricing = rustok_pricing::in_process_product_pricing_port(
        Some(rustok_product::in_process_product_variant_pricing_reference_port()),
        events.clone(),
        None,
    );
    let inventory = rustok_inventory::in_process_product_inventory_port(
        rustok_inventory::InventoryProductAvailabilityRuntime::from_native_transaction(
            rustok_product::in_process_product_variant_inventory_transaction_port(),
        ),
        db.clone(),
        events.clone(),
    );
    let taxonomy = rustok_distribution::in_process_product_taxonomy_port(db.clone());
    let commands = ProductCatalogCommandRuntime::in_process_with_collaborators(
        db.clone(),
        events.clone(),
        Some(pricing.clone()),
        Some(inventory.clone()),
        Some(taxonomy.clone()),
    )
    .command_port();
    let catalog_runtime = ProductCatalogReadRuntime::in_process_with_collaborators(
        database.query.clone(),
        events.clone(),
        Some(pricing),
        Some(inventory),
        Some(taxonomy),
    );
    let catalog = catalog_runtime.read_port();
    let reference = rustok_product::in_process_product_structural_reference_port();
    let bundles =
        BundleService::new(db.clone()).with_product_reference_port(Some(reference.clone()));
    let relations =
        ProductRelationService::new(db.clone()).with_product_reference_port(Some(reference));
    let actor = Uuid::new_v4();
    let ctx = || {
        PortContext::new(
            TENANT_ID.to_string(),
            PortActor::user(actor.to_string()),
            "en",
            "dependent-lifecycle",
        )
        .with_deadline(Duration::from_secs(10))
    };
    let read_ctx = PortContext::new(
        TENANT_ID.to_string(),
        PortActor::service("dependent-lifecycle"),
        "en",
        "dependent-lifecycle",
    )
    .with_claim(COLLECTION_MEMBERSHIP_READ_CLAIM)
    .with_deadline(Duration::from_secs(10));
    let member = async |id, candidates: &[Uuid]| {
        let tx = database.query.begin().await?;
        let result = read_collection_membership(&tx, &read_ctx, id, candidates).await;
        tx.rollback().await?;
        Ok::<_, Box<dyn Error + Send + Sync>>(result?)
    };
    let item = |product_id, variant_id| BundleItemInput {
        product_id,
        variant_id,
        quantity: 1,
        is_optional: None,
        discount_rate: None,
        position: None,
    };
    let input = |owner, slug: &str, items| CreateBundleInput {
        bundle_product_id: Some(owner),
        slug: slug.into(),
        bundle_type: None,
        status: None,
        discount_type: None,
        discount_value: None,
        metadata: None,
        translations: vec![],
        items,
    };
    let bundle_ctx = |key| BundleCommandContext::new(TENANT_ID, Some(actor), key);
    let surviving_input = input(
        PRODUCT_B_ID,
        "survivor",
        vec![
            item(PRODUCT_A_ID, Some(EXTRA_VARIANT_ID)),
            item(PRODUCT_A_ID, None),
            item(third, None),
        ],
    );
    let surviving = bundles
        .create_bundle_idempotent(bundle_ctx("bundle-surviving"), surviving_input.clone())
        .await?;
    let owned_input = input(PRODUCT_A_ID, "owned", vec![item(third, None)]);
    let owned = bundles
        .create_bundle_idempotent(bundle_ctx("bundle-owned"), owned_input.clone())
        .await?;
    let rel_input = |target| CreateProductRelationInput {
        product_id: PRODUCT_B_ID,
        related_product_id: target,
        relation_type: RelationType::Related,
        position: None,
        metadata: None,
    };
    let relation_ctx = |key| ProductRelationCommandContext::new(TENANT_ID, Some(actor), key);
    let edge = relations
        .create_relation_idempotent(relation_ctx("relation-a"), rel_input(PRODUCT_A_ID))
        .await?;
    let remaining = relations
        .create_relation_idempotent(relation_ctx("relation-third"), rel_input(third))
        .await?;
    let outbound = relations
        .create_relation_idempotent(
            relation_ctx("relation-outbound"),
            CreateProductRelationInput {
                product_id: PRODUCT_A_ID,
                related_product_id: PRODUCT_B_ID,
                relation_type: RelationType::Related,
                position: None,
                metadata: None,
            },
        )
        .await?;
    let recommend = || {
        rustok_product_relations::storefront::read_related_products(
            database.query.clone(),
            catalog.clone(),
            read_ctx.clone(),
            PRODUCT_B_ID,
            "en".into(),
        )
    };
    let surviving_revision = || async {
        let row = db
            .query_one_raw(Statement::from_sql_and_values(
                DbBackend::Postgres,
                "SELECT revision::bigint AS revision,index_revision FROM products WHERE tenant_id=$1 AND id=$2",
                [TENANT_ID.into(), PRODUCT_B_ID.into()],
            ))
            .await?
            .ok_or("missing surviving Product")?;
        Ok::<_, Box<dyn Error + Send + Sync>>((
            row.try_get::<i64>("", "revision")?,
            row.try_get::<i64>("", "index_revision")?,
        ))
    };
    let original_survivor_revision = surviving_revision().await?;
    let scalar_count = async |sql: &str, id: Uuid| {
        let row = db
            .query_one_raw(Statement::from_sql_and_values(
                DbBackend::Postgres,
                sql,
                [id.into()],
            ))
            .await?
            .ok_or("missing scalar count")?;
        Ok::<_, Box<dyn Error + Send + Sync>>(row.try_get::<i64>("", "count")?)
    };
    let product_tombstone =
        "SELECT count(*) AS count FROM product_index_tombstones WHERE product_id=$1";
    let variant_tombstone =
        "SELECT count(*) AS count FROM product_variant_index_tombstones WHERE variant_id=$1";
    let candidates = [PRODUCT_A_ID, PRODUCT_B_ID, third];
    assert_eq!(
        member(collection, &candidates).await?.members(),
        &candidates
    );
    assert_eq!(member(dynamic, &candidates).await?.members(), &candidates);
    assert!(member(collection, &[PRODUCT_A_ID, foreign]).await.is_err());
    assert_eq!(
        recommend().await?.iter().map(|r| r.id).collect::<Vec<_>>(),
        vec![PRODUCT_A_ID, third]
    );

    #[cfg(feature = "mod-marketplace_listing")]
    let marketplace = marketplace_listing_lifecycle::ListingLifecycle::setup(
        database,
        &catalog_runtime,
        events.clone(),
        actor,
    )
    .await?;

    // Product visibility changes do not remove merchandising ownership.
    let withdraw = ctx().with_idempotency_key("unpublish-a");
    for _ in 0..2 {
        commands
            .unpublish_product(withdraw.clone(), PRODUCT_A_ID)
            .await?;
    }
    assert_eq!(
        recommend().await?.iter().map(|r| r.id).collect::<Vec<_>>(),
        vec![third]
    );
    assert_eq!(
        bundles
            .get_bundle(TENANT_ID, surviving.id, None)
            .await?
            .items
            .len(),
        3
    );
    assert_eq!(
        relations
            .list_relations(TENANT_ID, PRODUCT_B_ID, None)
            .await?
            .len(),
        2
    );
    assert_eq!(
        member(collection, &candidates).await?.members(),
        &candidates
    );

    #[cfg(feature = "mod-marketplace_listing")]
    marketplace.after_unpublish().await?;

    let revision: i64 = db
        .query_one_raw(Statement::from_sql_and_values(
            DbBackend::Postgres,
            "SELECT revision FROM product_variants WHERE id=$1",
            [EXTRA_VARIANT_ID.into()],
        ))
        .await?
        .ok_or("missing fixture SKU")?
        .try_get("", "revision")?;
    let delete_sku = ctx().with_idempotency_key("delete-extra-sku");
    for _ in 0..2 {
        commands
            .delete_variant(delete_sku.clone(), EXTRA_VARIANT_ID, revision.to_string())
            .await?;
    }
    assert_eq!(
        bundles
            .get_bundle(TENANT_ID, surviving.id, None)
            .await?
            .items
            .iter()
            .map(|i| i.position)
            .collect::<Vec<_>>(),
        vec![1, 2]
    );
    assert_eq!(
        member(collection, &candidates).await?.members(),
        &candidates
    );

    assert_eq!(scalar_count(variant_tombstone, EXTRA_VARIANT_ID).await?, 1);

    #[cfg(feature = "mod-marketplace_listing")]
    marketplace.after_sku_delete().await?;

    // Inject failure at the final Product event, AFTER FK cleanup. The outbox,
    // dependent rows, Inventory and receipts must all roll back together.
    db.execute_unprepared(
        r#"
        CREATE SEQUENCE rejected_product_event_observed;
        CREATE FUNCTION reject_product_event() RETURNS trigger LANGUAGE plpgsql AS $$
        BEGIN IF NEW.event_type = 'product.deleted' THEN
            PERFORM nextval('rejected_product_event_observed');
            RAISE EXCEPTION 'dependent lifecycle injected rollback';
        END IF; RETURN NEW; END $$;
        CREATE TRIGGER reject_product_event BEFORE INSERT ON sys_events
            FOR EACH ROW EXECUTE FUNCTION reject_product_event();
    "#,
    )
    .await?;
    let refused = commands
        .delete_product(ctx().with_idempotency_key("delete-refused"), PRODUCT_A_ID)
        .await;
    assert!(refused.is_err());
    // Sequence increments are not rolled back: prove that final event
    // insertion was actually reached, rather than an earlier owner refusal.
    let proof = db
        .query_one_raw(Statement::from_string(
            DbBackend::Postgres,
            "SELECT is_called FROM rejected_product_event_observed",
        ))
        .await?
        .ok_or("missing rollback witness")?;
    assert!(proof.try_get::<bool>("", "is_called")?);
    assert_eq!(scalar_count(product_tombstone, PRODUCT_A_ID).await?, 0);
    assert_eq!(scalar_count(variant_tombstone, VARIANT_A_ID).await?, 0);
    assert_eq!(
        scalar_count(
            "SELECT count(*) AS count FROM inventory_items WHERE variant_id=$1",
            VARIANT_A_ID
        )
        .await?,
        1
    );
    assert_eq!(
        bundles
            .get_bundle(TENANT_ID, surviving.id, None)
            .await?
            .items
            .len(),
        2
    );
    assert_eq!(
        bundles
            .get_bundle(TENANT_ID, owned.id, None)
            .await?
            .items
            .len(),
        1
    );
    assert_eq!(
        relations
            .get_relation(TENANT_ID, edge.id)
            .await?
            .related_product_id,
        PRODUCT_A_ID
    );
    assert_eq!(
        member(collection, &candidates).await?.members(),
        &candidates
    );
    db.execute_unprepared(
        "DROP TRIGGER reject_product_event ON sys_events; DROP FUNCTION reject_product_event(); DROP SEQUENCE rejected_product_event_observed",
    )
    .await?;
    let delete_product = ctx().with_idempotency_key("delete-a");
    for _ in 0..2 {
        commands
            .delete_product(delete_product.clone(), PRODUCT_A_ID)
            .await?;
    }
    #[cfg(feature = "mod-marketplace_listing")]
    marketplace.after_product_delete().await?;

    let current = bundles.get_bundle(TENANT_ID, surviving.id, None).await?;
    assert_eq!(
        current
            .items
            .iter()
            .map(|i| (i.product_id, i.position))
            .collect::<Vec<_>>(),
        vec![(third, 2)]
    );
    assert!(
        bundles
            .get_owned_bundle_for_product(TENANT_ID, PRODUCT_A_ID, None)
            .await?
            .is_none()
    );
    assert!(bundles.get_bundle(TENANT_ID, owned.id, None).await.is_err());
    assert!(relations.get_relation(TENANT_ID, edge.id).await.is_err());
    assert!(
        relations
            .get_relation(TENANT_ID, outbound.id)
            .await
            .is_err()
    );
    assert_eq!(
        relations
            .get_relation(TENANT_ID, remaining.id)
            .await?
            .position,
        0
    );
    assert_eq!(
        recommend().await?.iter().map(|r| r.id).collect::<Vec<_>>(),
        vec![third]
    );
    assert!(member(collection, &candidates).await.is_err());
    assert!(member(dynamic, &candidates).await.is_err());
    assert_eq!(
        member(collection, &[PRODUCT_B_ID, third]).await?.members(),
        &[PRODUCT_B_ID, third]
    );
    assert_eq!(
        member(dynamic, &[PRODUCT_B_ID, third]).await?.members(),
        &[PRODUCT_B_ID, third]
    );
    assert_eq!(
        bundles
            .create_bundle_idempotent(bundle_ctx("bundle-owned"), owned_input)
            .await?
            .id,
        owned.id
    );
    assert_eq!(
        bundles
            .create_bundle_idempotent(bundle_ctx("bundle-surviving"), surviving_input)
            .await?
            .items
            .len(),
        3
    );
    assert_eq!(
        relations
            .create_relation_idempotent(relation_ctx("relation-a"), rel_input(PRODUCT_A_ID))
            .await?
            .id,
        edge.id
    );
    assert_eq!(
        bundles
            .get_bundle(TENANT_ID, surviving.id, None)
            .await?
            .items
            .len(),
        1
    );
    assert_eq!(
        relations
            .list_relations(TENANT_ID, PRODUCT_B_ID, None)
            .await?
            .len(),
        1
    );
    assert!(scalar_count(product_tombstone, PRODUCT_A_ID).await? >= 2);
    assert_eq!(scalar_count(variant_tombstone, VARIANT_A_ID).await?, 1);
    assert_eq!(
        scalar_count(
            "SELECT count(*) AS count FROM collection_products WHERE product_id=$1",
            PRODUCT_A_ID
        )
        .await?,
        0
    );
    assert_eq!(
        surviving_revision().await?,
        original_survivor_revision,
        "there is no derived Bundle/Relations Product projection to revise"
    );
    // Compare deletion refresh targets with the exact retained owner clocks.
    // Neither a Bundle nor a Relation has a materialized Product schema.
    let locale_refreshes = scalar_count(
        "SELECT count(*) AS count FROM product_index_locale_refresh_ledger ledger
         JOIN sys_events event ON event.id=ledger.root_event_id AND event.tenant_id=ledger.tenant_id
         JOIN product_index_tombstones tombstone ON tombstone.tenant_id=ledger.tenant_id
              AND tombstone.product_id=ledger.product_id AND tombstone.locale=ledger.locale
              AND tombstone.source_version=ledger.source_version
         WHERE event.event_type='product.deleted' AND ledger.product_id=$1",
        PRODUCT_A_ID,
    )
    .await?;
    assert_eq!(
        locale_refreshes,
        scalar_count(product_tombstone, PRODUCT_A_ID).await?
    );
    let variant_refreshes = scalar_count(
        "SELECT count(*) AS count FROM product_variant_index_refresh_ledger ledger
         JOIN sys_events event ON event.id=ledger.root_event_id AND event.tenant_id=ledger.tenant_id
         JOIN product_variant_index_tombstones tombstone ON tombstone.tenant_id=ledger.tenant_id
              AND tombstone.variant_id=ledger.variant_id AND tombstone.source_version=ledger.source_version
         WHERE event.event_type='product.deleted' AND ledger.product_id=$1",
        PRODUCT_A_ID,
    ).await?;
    assert_eq!(variant_refreshes, 2);
    for event in ["product.unpublished", "variant.deleted", "product.deleted"] {
        let count: i64 = db.query_one_raw(Statement::from_sql_and_values(
            DbBackend::Postgres, "SELECT count(*) AS count FROM sys_events WHERE tenant_id=$1 AND event_type=$2 AND payload->>'actor_id'=$3",
            [TENANT_ID.into(), event.into(), actor.to_string().into()]
        )).await?.ok_or("missing count")?.try_get("", "count")?;
        assert_eq!(count, 1, "{event}: exact once after replay and rollback");
    }
    Ok(())
}
