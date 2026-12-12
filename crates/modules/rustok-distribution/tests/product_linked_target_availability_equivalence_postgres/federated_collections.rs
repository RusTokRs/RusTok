//! One Commerce-owned manual collection intersected with the full SKU query.
use rustok_commerce::collection_membership::{
    MANUAL_COLLECTION_MEMBERSHIP_READ_CLAIM, read_manual_collection_membership,
};
use rustok_distribution::collection_index::apply_manual_collection_filter;
use rustok_index::{CursorValidationError, PostgresQueryBuildError, PostgresQueryPageBuildError};

use super::*;

pub(super) async fn exercise(
    owner: &DatabaseConnection,
    index: &TestDatabase,
    (port, query, prices, quantities): (
        &PostgresIndexQueryPort,
        &IndexQuery,
        &StorefrontVariantBasePriceSnapshot,
        &HashMap<Uuid, i32>,
    ),
    context: &PortContext,
) -> TestResult<()> {
    const COLLECTION: Uuid = Uuid::from_u128(870);
    const RULES: Uuid = Uuid::from_u128(871);
    let migration = rustok_commerce::migrations::migrations()
        .into_iter()
        .find(|migration| migration.name() == "m20250130_000017_create_commerce_collections")
        .ok_or("missing Commerce collection migration")?;
    migration.up(&SchemaManager::new(owner)).await?;
    owner
        .execute_unprepared(&format!(
            "INSERT INTO collections (id, tenant_id, type, conditions) VALUES
           ('{COLLECTION}', '{TENANT_ID}', 'manual', NULL),
           ('{RULES}', '{TENANT_ID}', 'dynamic', '{{}}'::jsonb);
         INSERT INTO collection_products (collection_id, product_id, position)
         VALUES ('{COLLECTION}', '{PRODUCT_A_ID}', 1), ('{COLLECTION}', '{PRODUCT_B_ID}', 0)"
        ))
        .await?;
    let manager = SchemaManager::new(&index.query);
    assert!(!manager.has_table("collections").await?);
    assert!(!manager.has_table("collection_products").await?);
    let context = context
        .clone()
        .with_claim(MANUAL_COLLECTION_MEMBERSHIP_READ_CLAIM);
    let candidates = [PRODUCT_A_ID, PRODUCT_B_ID];
    let product_id = FieldPath::new(FieldName::new("id")?);
    let query = stock_query(query, quantities)?;
    let read = async |collection| {
        let tx = owner.begin().await?;
        tx.execute_unprepared(
            "SET TRANSACTION ISOLATION LEVEL REPEATABLE READ READ ONLY; SET LOCAL statement_timeout = '2s'",
        ).await?;
        let membership =
            read_manual_collection_membership(&tx, &context, collection, &candidates).await;
        tx.rollback().await?;
        Ok::<_, Box<dyn std::error::Error + Send + Sync>>(membership?)
    };
    let initial = read(COLLECTION).await?;
    assert_eq!(initial.members().len(), 2);
    let old = apply_manual_collection_filter(query.clone(), product_id.clone(), &initial)?;
    let first = page(port, old.clone(), prices).await?;
    let cursor = first
        .next_cursor
        .clone()
        .ok_or("missing collection cursor")?;
    assert_eq!(
        CursorCodec::decode_scoped_for_query(&cursor, &old, port.registry())?.order_values,
        [IndexValue::Decimal(Decimal::ZERO)],
    );
    assert_ids_ordered(first, &[PRODUCT_A_ID], 2);
    let mut continuation = old;
    continuation.pagination = Pagination::Cursor {
        first: 1,
        after: Some(cursor.clone()),
    };
    let second = page(port, continuation, prices).await?;
    assert!(!second.has_more && second.next_cursor.is_none());
    assert_ids_ordered(second, &[PRODUCT_B_ID], 2);

    // The cheapest SKU still has stock and a current Index price. Removing
    // its Product from Commerce membership removes it before sort and count.
    owner.execute_unprepared(&format!(
        "DELETE FROM collection_products WHERE collection_id = '{COLLECTION}' AND product_id = '{PRODUCT_A_ID}'"
    )).await?;
    let membership = read(COLLECTION).await?;
    assert_eq!(membership.members(), &[PRODUCT_B_ID]);
    let updated = apply_manual_collection_filter(query.clone(), product_id.clone(), &membership)?;
    let single = page(port, updated.clone(), prices).await?;
    assert!(!single.has_more && single.next_cursor.is_none());
    assert_ids_ordered(single, &[PRODUCT_B_ID], 1);
    let mut stale = updated;
    stale.pagination = Pagination::Cursor {
        first: 1,
        after: Some(cursor),
    };
    let rejected = page(port, stale, prices).await;
    assert!(
        matches!(
            rejected,
            Err(IndexQueryExecutionError::Build(
                PostgresQueryPageBuildError::Query(PostgresQueryBuildError::Cursor(
                    CursorValidationError::QueryFingerprintMismatch
                ))
            ))
        ),
        "{rejected:?}"
    );

    owner
        .execute_unprepared(&format!(
            "DELETE FROM collection_products WHERE collection_id = '{COLLECTION}'"
        ))
        .await?;
    let known_empty = read(COLLECTION).await?;
    assert!(known_empty.members().is_empty());
    let empty = page(
        port,
        apply_manual_collection_filter(query, product_id, &known_empty)?,
        prices,
    )
    .await?;
    assert!(!empty.has_more && empty.next_cursor.is_none());
    assert_ids_ordered(empty, &[], 0);
    assert!(read(RULES).await.is_err());
    let mut foreign = context.clone();
    foreign.tenant_id = Uuid::new_v4().to_string();
    let tx = owner.begin().await?;
    assert!(
        read_manual_collection_membership(&tx, &foreign, COLLECTION, &candidates)
            .await
            .is_err()
    );
    tx.rollback().await?;
    owner
        .execute_unprepared(&format!(
            "UPDATE collections SET deleted_at = now() WHERE id = '{COLLECTION}'"
        ))
        .await?;
    assert!(read(COLLECTION).await.is_err());
    #[allow(clippy::print_stdout)]
    {
        println!("M8 Commerce manual membership precedes price order, cursor and exact count");
    }
    Ok(())
}
