//! One Commerce-owned manual collection intersected with the full SKU query.
use rustok_commerce::collection_membership::{
    COLLECTION_MEMBERSHIP_READ_CLAIM, MANUAL_COLLECTION_MEMBERSHIP_READ_CLAIM,
    read_collection_membership, read_manual_collection_membership,
};
use rustok_commerce::services::collection_translation::{
    CollectionTranslationExactLocaleRecord, CollectionTranslationService,
};
use rustok_distribution::collection_index::{
    apply_collection_filter, apply_manual_collection_filter,
};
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
    let migration = rustok_commerce::migrations::migrations()
        .into_iter()
        .find(|migration| {
            migration.name() == "m20261224_000001_enforce_collection_membership_tenant"
        })
        .ok_or("missing Collection membership tenant migration")?;
    let tx = owner.begin().await?;
    migration.up(&SchemaManager::new(&tx)).await?;
    tx.commit().await?;
    owner
        .execute_unprepared(&format!(
            "INSERT INTO collections (id, tenant_id, type, conditions) VALUES
           ('{COLLECTION}', '{TENANT_ID}', 'manual', NULL),
           ('{RULES}', '{TENANT_ID}', 'dynamic', '{{}}'::jsonb);
         INSERT INTO collection_products (tenant_id, collection_id, product_id, position)
         VALUES ('{TENANT_ID}', '{COLLECTION}', '{PRODUCT_A_ID}', 1), ('{TENANT_ID}', '{COLLECTION}', '{PRODUCT_B_ID}', 0)"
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

    exercise_dynamic(owner, port, &query, prices, &context, RULES).await?;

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

async fn exercise_dynamic(
    owner: &DatabaseConnection,
    port: &PostgresIndexQueryPort,
    query: &IndexQuery,
    prices: &StorefrontVariantBasePriceSnapshot,
    context: &PortContext,
    unsupported: Uuid,
) -> TestResult<()> {
    const CATEGORY: Uuid = Uuid::from_u128(872);
    let journal = rustok_commerce::migrations::migrations()
        .into_iter()
        .find(|step| step.name() == "m20260909_000008_add_collection_translation_change_journal")
        .ok_or("missing Commerce collection journal")?;
    journal.up(&SchemaManager::new(owner)).await?;
    owner.execute_unprepared(&format!(
        "INSERT INTO taxonomy_terms (id, tenant_id, kind, scope_type, scope_value, canonical_key)
           VALUES ('{CATEGORY}', '{TENANT_ID}', 'category', 'module', 'product', 'product-category-{CATEGORY}');
         INSERT INTO taxonomy_category_hierarchy (term_id, tenant_id, parent_term_id, position)
           VALUES ('{CATEGORY}', '{TENANT_ID}', NULL, 0);
         INSERT INTO catalog_categories (id, tenant_id, code, path)
           VALUES ('{CATEGORY}', '{TENANT_ID}', 'm8dynamic', 'm8dynamic');
         UPDATE products SET primary_category_id = '{CATEGORY}' WHERE tenant_id = '{TENANT_ID}';
         UPDATE products SET product_type = 'physical' WHERE id = '{PRODUCT_B_ID}'"
    )).await?;
    let service = CollectionTranslationService::new(
        owner.clone(),
        TransactionalEventBus::new(Arc::new(MemoryTransport::new())),
    );
    let translations = vec![CollectionTranslationExactLocaleRecord {
        locale: "en".into(),
        title: "Dynamic M8".into(),
        handle: "dynamic-m8".into(),
        description: None,
    }];
    let invalid = serde_json::json!({"version": 1, "unknown": "physical"});
    assert!(
        service
            .create_collection_owner(
                TENANT_ID,
                "dynamic".into(),
                Some(invalid.clone()),
                serde_json::json!({}),
                translations.clone(),
            )
            .await
            .is_err()
    );
    let selector = serde_json::json!({"version": 1, "primary_category_id": CATEGORY});
    let collection = service
        .create_collection_owner(
            TENANT_ID,
            "dynamic".into(),
            Some(selector),
            serde_json::json!({}),
            translations,
        )
        .await?;
    let context = context.clone().with_claim(COLLECTION_MEMBERSHIP_READ_CLAIM);
    let candidates = [PRODUCT_A_ID, PRODUCT_B_ID];
    let field = FieldPath::new(FieldName::new("id")?);
    let read = async |id| {
        let tx = owner.begin().await?;
        tx.execute_unprepared(
            "SET TRANSACTION ISOLATION LEVEL REPEATABLE READ READ ONLY; SET LOCAL statement_timeout = '2s'",
        ).await?;
        let result = read_collection_membership(&tx, &context, id, &candidates).await;
        tx.rollback().await?;
        Ok::<_, Box<dyn std::error::Error + Send + Sync>>(result?)
    };
    assert!(read(unsupported).await.is_err());
    let membership = read(collection).await?;
    assert_eq!(membership.members(), &candidates);
    let old = apply_collection_filter(query.clone(), field.clone(), &membership)?;
    let first = page(port, old, prices).await?;
    let cursor = first
        .next_cursor
        .clone()
        .ok_or("missing dynamic collection cursor")?;
    assert_ids_ordered(first, &[PRODUCT_A_ID], 2);

    // Only the Product owner changes; the collection rule and Index prices
    // stay untouched. The cheapest previously matching Product is now out.
    owner
        .execute_unprepared(&format!(
            "UPDATE products SET primary_category_id = NULL WHERE id = '{PRODUCT_A_ID}'"
        ))
        .await?;
    let membership = read(collection).await?;
    assert_eq!(membership.members(), &[PRODUCT_B_ID]);
    let current = apply_collection_filter(query.clone(), field.clone(), &membership)?;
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

    // An invalid replacement leaves the previous rule unchanged. A valid
    // category AND type rule can establish a genuinely empty collection.
    assert!(
        service
            .update_collection_owner(TENANT_ID, collection, None, Some(Some(invalid)), None, None,)
            .await
            .is_err()
    );
    assert_eq!(read(collection).await?.members(), &[PRODUCT_B_ID]);
    assert!(service.update_collection_owner(
        TENANT_ID, collection, None,
        Some(Some(serde_json::json!({"version": 1, "primary_category_id": CATEGORY, "product_type": "digital"}))),
        None, None,
    ).await?);
    let membership = read(collection).await?;
    let empty = page(
        port,
        apply_collection_filter(query.clone(), field, &membership)?,
        prices,
    )
    .await?;
    assert!(!empty.has_more && empty.next_cursor.is_none());
    assert_ids_ordered(empty, &[], 0);
    service
        .delete_collection_owner(TENANT_ID, collection)
        .await?;
    assert!(read(collection).await.is_err());
    #[allow(clippy::print_stdout)]
    {
        println!(
            "M8 Commerce dynamic collection recomputes category and type before cursor and exact count"
        );
    }
    Ok(())
}
