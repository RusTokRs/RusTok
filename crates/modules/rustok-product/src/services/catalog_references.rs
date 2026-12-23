use std::collections::BTreeSet;

use sea_orm::sea_query::LockType;
use sea_orm::{
    ColumnTrait, ConnectionTrait, DatabaseBackend, DatabaseTransaction, DbErr, EntityTrait,
    QueryFilter, QueryOrder, QuerySelect, Select, Statement,
};
use uuid::Uuid;

use crate::entities::{product, product_variant};

pub use rustok_product_ports::{VariantLockLookup, VariantReference};

fn product_in_tenant(tenant_id: Uuid, product_id: Uuid) -> Select<product::Entity> {
    product::Entity::find_by_id(product_id).filter(product::Column::TenantId.eq(tenant_id))
}

fn variant_info_query(tenant_id: Uuid, variant_id: Uuid) -> Select<product_variant::Entity> {
    product_variant::Entity::find_by_id(variant_id)
        .filter(product_variant::Column::TenantId.eq(tenant_id))
        .select_only()
        .column(product_variant::Column::Id)
        .column(product_variant::Column::ProductId)
        .column(product_variant::Column::TenantId)
        .column(product_variant::Column::Sku)
        .column(product_variant::Column::InventoryPolicy)
}

fn tenant_owned_variant_info_query(
    tenant_id: Uuid,
    variant_id: Uuid,
) -> Select<product_variant::Entity> {
    variant_info_query(tenant_id, variant_id)
        .inner_join(product::Entity)
        .filter(product::Column::TenantId.eq(tenant_id))
}

fn reservation_variant_query(
    backend: DatabaseBackend,
    tenant_id: Uuid,
    variant_id: Uuid,
) -> Result<Select<product_variant::Entity>, DbErr> {
    let query = variant_info_query(tenant_id, variant_id);
    match backend {
        DatabaseBackend::Postgres | DatabaseBackend::MySql => Ok(query.lock_exclusive()),
        // SQLite's write transaction/snapshot exclusion rejects conflicting writers.
        DatabaseBackend::Sqlite => Ok(query),
        _ => Err(DbErr::Custom(
            "Inventory reservation isolation is unsupported".into(),
        )),
    }
}

async fn read_variant_reference<C: ConnectionTrait>(
    conn: &C,
    query: Select<product_variant::Entity>,
) -> Result<Option<VariantReference>, DbErr> {
    let row = query
        .into_tuple::<(Uuid, Uuid, Uuid, Option<String>, String)>()
        .one(conn)
        .await?;
    if row
        .as_ref()
        .is_some_and(|row| row.0.is_nil() || row.1.is_nil() || row.2.is_nil())
    {
        return Err(DbErr::Custom(
            "Stored Product variant identity is invalid".into(),
        ));
    }
    Ok(row.map(|row| VariantReference {
        variant_id: row.0,
        product_id: row.1,
        tenant_id: row.2,
        sku: row.3,
        inventory_policy: row.4,
    }))
}

/// Returns the owning tenant UUID of a Variant when present.
pub async fn variant_tenant_in_conn<C: ConnectionTrait>(
    conn: &C,
    variant_id: Uuid,
) -> Result<Option<Uuid>, DbErr> {
    if variant_id.is_nil() {
        return Ok(None);
    }
    product_variant::Entity::find_by_id(variant_id)
        .select_only()
        .column(product_variant::Column::TenantId)
        .into_tuple::<Uuid>()
        .one(conn)
        .await
}

/// Checks whether a Variant exists inside the caller's tenant.
pub async fn variant_exists_in_conn<C: ConnectionTrait>(
    conn: &C,
    tenant_id: Uuid,
    variant_id: Uuid,
) -> Result<bool, DbErr> {
    if tenant_id.is_nil() || variant_id.is_nil() {
        return Ok(false);
    }
    Ok(product_variant::Entity::find_by_id(variant_id)
        .select_only()
        .column(product_variant::Column::Id)
        .filter(product_variant::Column::TenantId.eq(tenant_id))
        .into_tuple::<Uuid>()
        .one(conn)
        .await?
        .is_some())
}

/// Locks a tenant-owned Variant row for co-located Pricing updates and returns its parent Product ID.
pub async fn lock_variant_reference_in_tx(
    txn: &DatabaseTransaction,
    tenant_id: Uuid,
    variant_id: Uuid,
) -> Result<Option<Uuid>, DbErr> {
    if tenant_id.is_nil() || variant_id.is_nil() {
        return Ok(None);
    }
    let query = product_variant::Entity::find_by_id(variant_id)
        .select_only()
        .column(product_variant::Column::ProductId)
        .filter(product_variant::Column::TenantId.eq(tenant_id));
    let query = match txn.get_database_backend() {
        DatabaseBackend::Postgres | DatabaseBackend::MySql => query.lock_exclusive(),
        DatabaseBackend::Sqlite => {
            let statement = Statement::from_sql_and_values(
                DatabaseBackend::Sqlite,
                "UPDATE product_variants SET updated_at = updated_at WHERE tenant_id = ?1 AND id = ?2",
                [tenant_id.into(), variant_id.into()],
            );
            txn.execute_raw(statement).await?;
            query
        }
        _ => query,
    };
    query.into_tuple::<Uuid>().one(txn).await
}

/// Loads a single tenant-owned Variant reference whose parent Product also belongs to the tenant.
pub async fn find_variant_reference_in_conn<C: ConnectionTrait>(
    conn: &C,
    tenant_id: Uuid,
    variant_id: Uuid,
) -> Result<Option<VariantReference>, DbErr> {
    if tenant_id.is_nil() || variant_id.is_nil() {
        return Ok(None);
    }
    read_variant_reference(conn, tenant_owned_variant_info_query(tenant_id, variant_id)).await
}

/// Serializes Variant policy/identity reads before child Inventory locks while keeping parent proof
/// nonlocking to preserve Product's parent-before-Variant global lock order.
pub async fn lock_variant_reference_with_parent_proof_in_tx(
    txn: &DatabaseTransaction,
    tenant_id: Uuid,
    variant_id: Uuid,
) -> Result<VariantLockLookup, DbErr> {
    if tenant_id.is_nil() || variant_id.is_nil() {
        return Ok(VariantLockLookup::NotFound);
    }
    let query = reservation_variant_query(txn.get_database_backend(), tenant_id, variant_id)?;
    let Some(variant) = read_variant_reference(txn, query).await? else {
        return Ok(VariantLockLookup::NotFound);
    };
    let parent_id = product_in_tenant(tenant_id, variant.product_id)
        .select_only()
        .column(product::Column::Id)
        .into_tuple::<Uuid>()
        .one(txn)
        .await?;
    if parent_id != Some(variant.product_id) {
        return Ok(VariantLockLookup::ParentUnverified);
    }
    Ok(VariantLockLookup::Found(variant))
}

/// Batch lookup of tenant-owned Variant references whose parent Products belong to the same tenant.
pub async fn find_variant_references_in_conn<C: ConnectionTrait>(
    conn: &C,
    tenant_id: Uuid,
    variant_ids: &[Uuid],
) -> Result<Vec<VariantReference>, DbErr> {
    if tenant_id.is_nil() || variant_ids.is_empty() {
        return Ok(Vec::new());
    }
    let rows = product_variant::Entity::find()
        .inner_join(product::Entity)
        .filter(product_variant::Column::TenantId.eq(tenant_id))
        .filter(product::Column::TenantId.eq(tenant_id))
        .filter(product_variant::Column::Id.is_in(variant_ids.iter().copied()))
        .select_only()
        .column(product_variant::Column::Id)
        .column(product_variant::Column::ProductId)
        .column(product_variant::Column::TenantId)
        .column(product_variant::Column::Sku)
        .column(product_variant::Column::InventoryPolicy)
        .into_tuple::<(Uuid, Uuid, Uuid, Option<String>, String)>()
        .all(conn)
        .await?;
    if rows
        .iter()
        .any(|row| row.0.is_nil() || row.1.is_nil() || row.2 != tenant_id)
    {
        return Err(DbErr::Custom(
            "Stored Product variant identity is invalid".into(),
        ));
    }
    Ok(rows
        .into_iter()
        .map(|row| VariantReference {
            variant_id: row.0,
            product_id: row.1,
            tenant_id: row.2,
            sku: row.3,
            inventory_policy: row.4,
        })
        .collect())
}

/// Cursor-paginated ID listing of tenant-owned Variants whose parent Product is in the same tenant.
pub async fn list_tenant_variant_ids_in_conn<C: ConnectionTrait>(
    conn: &C,
    tenant_id: Uuid,
    after_variant_id: Option<Uuid>,
    limit: usize,
) -> Result<Vec<Uuid>, DbErr> {
    if tenant_id.is_nil() {
        return Ok(Vec::new());
    }
    let mut query = product_variant::Entity::find()
        .inner_join(product::Entity)
        .select_only()
        .column(product_variant::Column::Id)
        .filter(product_variant::Column::TenantId.eq(tenant_id))
        .filter(product::Column::TenantId.eq(tenant_id))
        .order_by_asc(product_variant::Column::Id)
        .limit(limit.saturating_add(1) as u64);
    if let Some(after) = after_variant_id {
        query = query.filter(product_variant::Column::Id.gt(after));
    }
    query.into_tuple::<Uuid>().all(conn).await
}

/// Returns the sorted subset of `variant_ids` owned by `tenant_id` (both variant and parent product).
pub async fn list_owned_variant_ids_in_conn<C: ConnectionTrait>(
    conn: &C,
    tenant_id: Uuid,
    variant_ids: &[Uuid],
) -> Result<Vec<Uuid>, DbErr> {
    if tenant_id.is_nil() || variant_ids.is_empty() {
        return Ok(Vec::new());
    }
    product_variant::Entity::find()
        .inner_join(product::Entity)
        .select_only()
        .column(product_variant::Column::Id)
        .filter(product_variant::Column::TenantId.eq(tenant_id))
        .filter(product::Column::TenantId.eq(tenant_id))
        .filter(product_variant::Column::Id.is_in(variant_ids.iter().copied()))
        .order_by_asc(product_variant::Column::Id)
        .into_tuple::<Uuid>()
        .all(conn)
        .await
}

/// Locks the requested sorted `variant_ids` and proves all parent Products belong to `tenant_id`
/// via a nonlocking read (preserving Product's parent-before-Variant lock order).
pub async fn lock_variants_and_verify_parents_for_deletion_in_tx(
    txn: &DatabaseTransaction,
    tenant_id: Uuid,
    sorted_variant_ids: &[Uuid],
) -> Result<bool, DbErr> {
    if tenant_id.is_nil() || sorted_variant_ids.is_empty() {
        return Ok(false);
    }
    let query = product_variant::Entity::find()
        .select_only()
        .column(product_variant::Column::Id)
        .column(product_variant::Column::ProductId)
        .filter(product_variant::Column::TenantId.eq(tenant_id))
        .filter(product_variant::Column::Id.is_in(sorted_variant_ids.iter().copied()))
        .order_by_asc(product_variant::Column::Id)
        .limit(sorted_variant_ids.len().saturating_add(1) as u64);
    let query = match txn.get_database_backend() {
        DatabaseBackend::Sqlite => query,
        _ => query.lock_exclusive(),
    };
    let variants = query.into_tuple::<(Uuid, Uuid)>().all(txn).await?;
    if variants.len() != sorted_variant_ids.len()
        || !variants
            .iter()
            .zip(sorted_variant_ids)
            .all(|((actual, _), expected)| actual == expected)
        || variants
            .iter()
            .any(|(id, product_id)| id.is_nil() || product_id.is_nil())
    {
        return Ok(false);
    }
    let parent_ids: BTreeSet<Uuid> = variants.iter().map(|(_, pid)| *pid).collect();
    let owned_parent_ids = product::Entity::find()
        .select_only()
        .column(product::Column::Id)
        .filter(product::Column::TenantId.eq(tenant_id))
        .filter(product::Column::Id.is_in(parent_ids.iter().copied()))
        .order_by_asc(product::Column::Id)
        .limit(parent_ids.len().saturating_add(1) as u64)
        .into_tuple::<Uuid>()
        .all(txn)
        .await?;
    Ok(owned_parent_ids.into_iter().collect::<BTreeSet<_>>() == parent_ids)
}

/// Nonlocking structural check proving a Variant and its parent Product both belong to `tenant_id`.
pub async fn verify_variant_with_parent_in_conn<C: ConnectionTrait>(
    conn: &C,
    tenant_id: Uuid,
    variant_id: Uuid,
) -> Result<Option<Uuid>, DbErr> {
    if tenant_id.is_nil() || variant_id.is_nil() {
        return Ok(None);
    }
    let Some(parent) = product_variant::Entity::find_by_id(variant_id)
        .select_only()
        .column(product_variant::Column::ProductId)
        .filter(product_variant::Column::TenantId.eq(tenant_id))
        .into_tuple::<Uuid>()
        .one(conn)
        .await?
    else {
        return Ok(None);
    };
    if parent.is_nil()
        || product_in_tenant(tenant_id, parent)
            .select_only()
            .column(product::Column::Id)
            .into_tuple::<Uuid>()
            .one(conn)
            .await?
            != Some(parent)
    {
        return Ok(None);
    }
    Ok(Some(parent))
}

/// Checks a local Product reference without loading the aggregate or its lifecycle details.
async fn product_exists_in_tx(
    txn: &DatabaseTransaction,
    tenant_id: Uuid,
    product_id: Uuid,
) -> Result<bool, DbErr> {
    if tenant_id.is_nil() || product_id.is_nil() {
        return Ok(false);
    }
    Ok(product_in_tenant(tenant_id, product_id)
        .select_only()
        .column(product::Column::Id)
        .into_tuple::<Uuid>()
        .one(txn)
        .await?
        .is_some())
}

/// Serializes co-located extension writes on an existing Product until transaction completion.
/// The boolean is false when the Product is absent from the tenant.
async fn lock_product_reference_in_tx(
    txn: &DatabaseTransaction,
    tenant_id: Uuid,
    product_id: Uuid,
) -> Result<bool, DbErr> {
    if txn.get_database_backend() == DatabaseBackend::Sqlite {
        return lock_sqlite_product_in_tx(txn, tenant_id, product_id).await;
    }
    let query = product_in_tenant(tenant_id, product_id)
        .select_only()
        .column(product::Column::Id);
    // Keep foreign-key checks on the related Product compatible with reciprocal creates.
    let query = match txn.get_database_backend() {
        DatabaseBackend::Postgres => query.lock(LockType::NoKeyUpdate),
        DatabaseBackend::MySql => query.lock_exclusive(),
        backend => {
            return Err(DbErr::Custom(format!(
                "Unsupported Product lock backend {backend:?}"
            )));
        }
    };
    Ok(query.into_tuple::<Uuid>().one(txn).await?.is_some())
}

pub(super) async fn lock_sqlite_product_in_tx(
    txn: &DatabaseTransaction,
    tenant_id: Uuid,
    product_id: Uuid,
) -> Result<bool, DbErr> {
    // SQLite has no row-level lock. A no-op write acquires its transaction write lock.
    let statement = Statement::from_sql_and_values(
        DatabaseBackend::Sqlite,
        "UPDATE products SET updated_at = updated_at WHERE tenant_id = ?1 AND id = ?2",
        [tenant_id.into(), product_id.into()],
    );
    Ok(txn.execute_raw(statement).await?.rows_affected() == 1)
}

/// Advances the ProductVariant business predecessor and records the exact Index refresh cause
/// for a committed catalog base-price mutation, with the Pricing root envelope as that cause.
/// The co-located Pricing writer must hold the Variant write lock and use the same
/// transaction for its price rows, PriceUpdated event and this owner operation.
/// Contextual prices are not part of the catalog edit snapshot.
pub async fn record_catalog_base_price_change_in_tx(
    txn: &DatabaseTransaction,
    tenant_id: Uuid,
    product_id: Uuid,
    variant_id: Uuid,
    price_event_id: Uuid,
    actor_id: Option<Uuid>,
) -> crate::CommerceResult<()> {
    use crate::CommerceError;
    if [tenant_id, product_id, variant_id, price_event_id]
        .iter()
        .any(Uuid::is_nil)
    {
        return Err(CommerceError::Validation(
            "Catalog base-price revision requires complete owner and event identities".into(),
        ));
    }
    let backend = txn.get_database_backend();
    let sql = match backend {
        // PostgreSQL's BEFORE UPDATE triggers independently advance both owner counters.
        DatabaseBackend::Postgres => {
            "UPDATE product_variants SET index_revision = index_revision WHERE tenant_id = $1 AND product_id = $2 AND id = $3 AND index_revision > 0 AND index_revision < 9223372036854775807 AND revision > 0 AND revision < 9223372036854775807"
        }
        // SQLite has no ProductVariant revision triggers in the co-located test profile.
        DatabaseBackend::Sqlite => {
            "UPDATE product_variants SET index_revision = index_revision + 1, revision = revision + 1 WHERE tenant_id = ?1 AND product_id = ?2 AND id = ?3 AND index_revision > 0 AND index_revision < 9223372036854775807 AND revision > 0 AND revision < 9223372036854775807"
        }
        _ => {
            return Err(CommerceError::Core(rustok_core::error::Error::Internal(
                "Catalog base-price revision requires PostgreSQL or SQLite".into(),
            )));
        }
    };
    let updated = txn
        .execute_raw(Statement::from_sql_and_values(
            backend,
            sql,
            [tenant_id.into(), product_id.into(), variant_id.into()],
        ))
        .await?;
    if updated.rows_affected() != 1 {
        return Err(CommerceError::Core(rustok_core::error::Error::Internal(
            "Catalog base-price revision target is missing or exhausted".into(),
        )));
    }

    super::index_refresh::record_refresh_cause_in_tx(
        txn,
        price_event_id,
        tenant_id,
        product_id,
        Some(variant_id),
        actor_id,
    )
    .await?;
    super::index_refresh::record_exact_product_variant_refresh_in_tx(
        txn,
        tenant_id,
        product_id,
        variant_id,
        price_event_id,
    )
    .await
}

#[cfg(test)]
mod tests {
    use super::*;
    use sea_orm::QueryTrait;

    #[test]
    fn ordinary_variant_identity_reads_prove_the_parent_tenant_without_locking() {
        let sql = tenant_owned_variant_info_query(Uuid::from_u128(1), Uuid::from_u128(2))
            .build(DatabaseBackend::Postgres)
            .to_string();
        assert!(sql.contains("JOIN"), "{sql}");
        assert!(
            sql.contains("product_variants") && sql.contains("products"),
            "{sql}"
        );
        assert!(sql.matches("tenant_id").count() >= 2, "{sql}");
        assert!(!sql.contains("FOR UPDATE"), "{sql}");
    }

    #[test]
    fn reservation_policy_query_locks_only_the_tenant_scoped_variant() {
        let tenant = Uuid::from_u128(1);
        let variant = Uuid::from_u128(2);
        for backend in [DatabaseBackend::Postgres, DatabaseBackend::MySql] {
            let sql = reservation_variant_query(backend, tenant, variant)
                .unwrap()
                .build(backend)
                .to_string();
            assert!(sql.contains("FOR UPDATE"), "{sql}");
            assert!(
                sql.contains("tenant_id") && sql.contains("inventory_policy"),
                "{sql}"
            );
            assert!(!sql.contains("JOIN"), "{sql}");
            assert!(
                !variant_info_query(tenant, variant)
                    .build(backend)
                    .to_string()
                    .contains("FOR UPDATE")
            );
        }
        assert!(
            !reservation_variant_query(DatabaseBackend::Sqlite, tenant, variant)
                .unwrap()
                .build(DatabaseBackend::Sqlite)
                .to_string()
                .contains("FOR UPDATE")
        );
    }
}

pub type NativeProductStructuralReferencePort =
    dyn rustok_product_ports::ProductStructuralReferencePort<
            Transaction = DatabaseTransaction,
            StorageError = DbErr,
        >;

struct NativeProductStructuralReference;

pub fn in_process_product_structural_reference_port()
-> std::sync::Arc<NativeProductStructuralReferencePort> {
    std::sync::Arc::new(NativeProductStructuralReference)
}

#[async_trait::async_trait]
impl rustok_product_ports::ProductStructuralReferencePort for NativeProductStructuralReference {
    type Transaction = DatabaseTransaction;
    type StorageError = DbErr;

    async fn read_product_in_tx(
        &self,
        txn: &DatabaseTransaction,
        tenant_id: Uuid,
        product_id: Uuid,
    ) -> Result<Option<rustok_product_ports::ProductStructuralReference>, DbErr> {
        Ok(product_exists_in_tx(txn, tenant_id, product_id)
            .await?
            .then_some(rustok_product_ports::ProductStructuralReference {
                tenant_id,
                product_id,
            }))
    }

    async fn read_variant_parent_in_tx(
        &self,
        txn: &DatabaseTransaction,
        tenant_id: Uuid,
        variant_id: Uuid,
    ) -> Result<Option<rustok_product_ports::ProductVariantParentReference>, DbErr> {
        Ok(
            verify_variant_with_parent_in_conn(txn, tenant_id, variant_id)
                .await?
                .map(
                    |product_id| rustok_product_ports::ProductVariantParentReference {
                        tenant_id,
                        variant_id,
                        product_id,
                    },
                ),
        )
    }

    async fn lock_product_in_tx(
        &self,
        txn: &DatabaseTransaction,
        tenant_id: Uuid,
        product_id: Uuid,
    ) -> Result<Option<rustok_product_ports::ProductStructuralReference>, DbErr> {
        if tenant_id.is_nil() || product_id.is_nil() {
            return Ok(None);
        }
        Ok(lock_product_reference_in_tx(txn, tenant_id, product_id)
            .await?
            .then_some(rustok_product_ports::ProductStructuralReference {
                tenant_id,
                product_id,
            }))
    }
}
