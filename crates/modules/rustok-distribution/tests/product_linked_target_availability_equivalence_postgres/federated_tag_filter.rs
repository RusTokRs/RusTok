//! Canonical Product tags narrow the bounded SKU query, not a returned page.
use rustok_distribution::product_index::apply_product_tag_filter;
use rustok_index::{CursorValidationError, PostgresQueryBuildError, PostgresQueryPageBuildError};
use rustok_product::tag_membership::{
    PRODUCT_TAG_MEMBERSHIP_READ_CLAIM, read_product_tag_membership,
};

use super::*;

pub(super) async fn exercise(
    owner: &DatabaseConnection,
    (port, query, prices, stock): (
        &PostgresIndexQueryPort,
        &IndexQuery,
        &StorefrontVariantBasePriceSnapshot,
        &HashMap<Uuid, i32>,
    ),
    context: &PortContext,
) -> TestResult<()> {
    const TAG: Uuid = Uuid::from_u128(875);
    const OTHER_TAG: Uuid = Uuid::from_u128(876);
    let translation = Uuid::from_u128(877);
    owner.execute_unprepared(&format!(
        "INSERT INTO taxonomy_terms (id, tenant_id, kind, scope_type, scope_value, canonical_key)
          VALUES ('{TAG}', '{TENANT_ID}', 'tag', 'module', 'product', 'sale'),
                 ('{OTHER_TAG}', '{TENANT_ID}', 'tag', 'module', 'blog', 'sale');
         INSERT INTO taxonomy_term_translations (id, term_id, tenant_id, locale, name, slug)
          VALUES ('{translation}', '{TAG}', '{TENANT_ID}', 'en', 'Sale', 'sale');
         INSERT INTO product_tags (product_id, term_id, tenant_id)
          VALUES ('{PRODUCT_A_ID}', '{TAG}', '{TENANT_ID}'), ('{PRODUCT_B_ID}', '{TAG}', '{TENANT_ID}')"
    )).await?;

    let candidates = [PRODUCT_A_ID, PRODUCT_B_ID];
    let context = context
        .clone()
        .with_claim(PRODUCT_TAG_MEMBERSHIP_READ_CLAIM);
    let root = FieldPath::new(FieldName::new("id")?);
    let query = stock_query(query, stock)?;
    let read = async |tag| {
        let tx = owner.begin().await?;
        tx.execute_unprepared(
            "SET TRANSACTION ISOLATION LEVEL REPEATABLE READ READ ONLY; SET LOCAL statement_timeout = '2s'",
        ).await?;
        let result = read_product_tag_membership(&tx, &context, tag, &candidates).await;
        tx.rollback().await?;
        Ok::<_, Box<dyn std::error::Error + Send + Sync>>(result?)
    };
    assert!(read(OTHER_TAG).await.is_err());
    let membership = read(TAG).await?;
    assert_eq!(membership.members(), &candidates);
    let first_query = apply_product_tag_filter(query.clone(), root.clone(), &membership)?;
    let first = page(port, first_query.clone(), prices).await?;
    let cursor = first.next_cursor.clone().ok_or("missing tag cursor")?;
    assert_eq!(
        CursorCodec::decode_scoped_for_query(&cursor, &first_query, port.registry())?.order_values,
        [IndexValue::Decimal(Decimal::ZERO)],
    );
    assert_ids_ordered(first, &[PRODUCT_A_ID], 2);

    // The same canonical tag can have a new localized label without
    // changing selection. The original cursor still reaches Product B.
    owner
        .execute_unprepared(&format!(
            "UPDATE taxonomy_term_translations SET name = 'Clearance' WHERE term_id = '{TAG}'"
        ))
        .await?;
    let after_label = read(TAG).await?;
    let mut continuation = apply_product_tag_filter(query.clone(), root.clone(), &after_label)?;
    continuation.pagination = Pagination::Cursor {
        first: 1,
        after: Some(cursor.clone()),
    };
    let second = page(port, continuation, prices).await?;
    assert!(!second.has_more && second.next_cursor.is_none());
    assert_ids_ordered(second, &[PRODUCT_B_ID], 2);

    // The cheapest stocked SKU remains at the same Price revision, but
    // its Product loses the exact attachment. Do not keep it in the count.
    owner
        .execute_unprepared(&format!(
            "DELETE FROM product_tags WHERE product_id = '{PRODUCT_A_ID}' AND term_id = '{TAG}'"
        ))
        .await?;
    let membership = read(TAG).await?;
    assert_eq!(membership.members(), &[PRODUCT_B_ID]);
    let current = apply_product_tag_filter(query.clone(), root.clone(), &membership)?;
    let only_b = page(port, current.clone(), prices).await?;
    assert!(!only_b.has_more && only_b.next_cursor.is_none());
    assert_ids_ordered(only_b, &[PRODUCT_B_ID], 1);
    let mut stale = current;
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
        .execute_unprepared(&format!("DELETE FROM product_tags WHERE term_id = '{TAG}'"))
        .await?;
    let membership = read(TAG).await?;
    let empty = page(
        port,
        apply_product_tag_filter(query, root, &membership)?,
        prices,
    )
    .await?;
    assert!(!empty.has_more && empty.next_cursor.is_none());
    assert_ids_ordered(empty, &[], 0);
    assert!(read(Uuid::new_v4()).await.is_err());
    #[allow(clippy::print_stdout)]
    {
        println!(
            "M8 canonical Product tag membership precedes price ordering, cursor and exact count"
        );
    }
    Ok(())
}
