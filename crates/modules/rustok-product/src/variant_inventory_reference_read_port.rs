//! Native owner implementation of the portable, nonlocking Inventory policy read.
use std::sync::Arc;

use async_trait::async_trait;
use rustok_api::{PortActorKind, PortCallPolicy, PortContext, PortError};
use rustok_product_ports::{
    ProductVariantInventoryReference, ProductVariantInventoryReferenceReadPort,
    ProductVariantInventoryReferenceRequest, VARIANT_INVENTORY_REFERENCE_READ_CLAIM,
};
use sea_orm::{DatabaseConnection, DbErr};
use uuid::Uuid;

struct ProductVariantInventoryReferenceReader(DatabaseConnection);

/// Product's owner-managed embedded adapter. No consumer sees owner tables.
pub fn in_process_product_variant_inventory_reference_read_port(
    db: DatabaseConnection,
) -> Arc<dyn ProductVariantInventoryReferenceReadPort> {
    Arc::new(ProductVariantInventoryReferenceReader(db))
}

#[async_trait]
impl ProductVariantInventoryReferenceReadPort for ProductVariantInventoryReferenceReader {
    async fn read_variant_inventory_reference(
        &self,
        context: PortContext,
        request: ProductVariantInventoryReferenceRequest,
    ) -> Result<ProductVariantInventoryReference, PortError> {
        context.require_policy(PortCallPolicy::read())?;
        if context.actor.kind != PortActorKind::Service
            || context.actor.id.trim().is_empty()
            || !context
                .claims
                .iter()
                .any(|claim| claim == VARIANT_INVENTORY_REFERENCE_READ_CLAIM)
        {
            return Err(PortError::forbidden(
                "product.inventory_reference_forbidden",
                "Product Inventory reference access is denied",
            ));
        }
        let tenant_id = context
            .tenant_id
            .parse::<Uuid>()
            .ok()
            .filter(|id| !id.is_nil())
            .ok_or_else(|| {
                PortError::validation(
                    "product.inventory_reference_invalid",
                    "Product Inventory reference requires a non-nil tenant and variant",
                )
            })?;
        if request.variant_id.is_nil() {
            return Err(PortError::validation(
                "product.inventory_reference_invalid",
                "Product Inventory reference requires a non-nil tenant and variant",
            ));
        }
        let reference = crate::services::catalog_references::find_variant_reference_in_conn(
            &self.0,
            tenant_id,
            request.variant_id,
        )
        .await
        .map_err(|error| {
            let invariant = matches!(error, DbErr::Custom(_));
            tracing::error!(
                owner = "rustok_product",
                operation = "read_variant_inventory_reference",
                correlation_id_length = context.correlation_id.len(),
                invariant,
                "Product Inventory reference read failed"
            );
            if invariant {
                PortError::invariant_violation(
                    "product.inventory_reference_invalid_data",
                    "Product Inventory reference is invalid",
                )
            } else {
                PortError::unavailable(
                    "product.inventory_reference_unavailable",
                    "Product Inventory reference is unavailable",
                )
            }
        })?
        .ok_or_else(|| {
            PortError::not_found(
                "product.inventory_reference_missing",
                "SKU was not found in the current tenant",
            )
        })?;
        Ok(ProductVariantInventoryReference {
            tenant_id: reference.tenant_id,
            product_id: reference.product_id,
            variant_id: reference.variant_id,
            inventory_policy: reference.inventory_policy,
        })
    }
}

pub type NativeProductVariantInventoryTransactionPort =
    dyn rustok_product_ports::ProductVariantInventoryTransactionPort<
            Transaction = sea_orm::DatabaseTransaction,
            StorageError = DbErr,
        >;

struct ProductVariantInventoryTransactionAdapter;

/// Owner-selected native capability. It uses exactly the caller's transaction
/// and never opens a new connection or independently commits.
pub fn in_process_product_variant_inventory_transaction_port()
-> Arc<NativeProductVariantInventoryTransactionPort> {
    Arc::new(ProductVariantInventoryTransactionAdapter)
}

#[async_trait]
impl rustok_product_ports::ProductVariantInventoryTransactionPort
    for ProductVariantInventoryTransactionAdapter
{
    type Transaction = sea_orm::DatabaseTransaction;
    type StorageError = DbErr;

    async fn read_variant_reference_in_tx(
        &self,
        txn: &Self::Transaction,
        tenant_id: Uuid,
        variant_id: Uuid,
    ) -> Result<Option<rustok_product_ports::VariantReference>, DbErr> {
        crate::services::catalog_references::find_variant_reference_in_conn(
            txn, tenant_id, variant_id,
        )
        .await
    }

    async fn read_variant_references_in_tx(
        &self,
        txn: &Self::Transaction,
        tenant_id: Uuid,
        variant_ids: &[Uuid],
    ) -> Result<Vec<rustok_product_ports::VariantReference>, DbErr> {
        if tenant_id.is_nil()
            || variant_ids.iter().any(Uuid::is_nil)
            || variant_ids.len() > rustok_product_ports::MAX_VARIANT_IDENTITY_BATCH
            || variant_ids
                .iter()
                .copied()
                .collect::<std::collections::BTreeSet<_>>()
                .len()
                != variant_ids.len()
        {
            return Err(DbErr::Custom(
                "Product inventory transaction reference batch is invalid".into(),
            ));
        }
        crate::services::catalog_references::find_variant_references_in_conn(
            txn,
            tenant_id,
            variant_ids,
        )
        .await
    }

    async fn verify_variant_parent_in_tx(
        &self,
        txn: &Self::Transaction,
        tenant_id: Uuid,
        variant_id: Uuid,
    ) -> Result<Option<rustok_product_ports::ProductVariantParentReference>, DbErr> {
        crate::services::catalog_references::verify_variant_with_parent_in_conn(
            txn, tenant_id, variant_id,
        )
        .await
        .map(|parent| {
            parent.map(
                |product_id| rustok_product_ports::ProductVariantParentReference {
                    tenant_id,
                    variant_id,
                    product_id,
                },
            )
        })
    }

    async fn list_tenant_variant_ids_in_tx(
        &self,
        txn: &Self::Transaction,
        tenant_id: Uuid,
        after: Option<Uuid>,
        limit: usize,
    ) -> Result<Vec<Uuid>, DbErr> {
        if tenant_id.is_nil()
            || after.is_some_and(|id| id.is_nil())
            || limit == 0
            || limit > rustok_product_ports::MAX_VARIANT_IDENTITY_BATCH
        {
            return Err(DbErr::Custom(
                "Product inventory transaction page is invalid".into(),
            ));
        }
        crate::services::catalog_references::list_tenant_variant_ids_in_conn(
            txn, tenant_id, after, limit,
        )
        .await
    }

    async fn list_owned_variant_ids_in_tx(
        &self,
        txn: &Self::Transaction,
        tenant_id: Uuid,
        sorted_variant_ids: &[Uuid],
    ) -> Result<Vec<Uuid>, DbErr> {
        if tenant_id.is_nil()
            || sorted_variant_ids.len() > rustok_product_ports::MAX_VARIANT_IDENTITY_BATCH
            || sorted_variant_ids.iter().any(Uuid::is_nil)
            || sorted_variant_ids.windows(2).any(|pair| pair[0] >= pair[1])
        {
            return Err(DbErr::Custom(
                "Product inventory transaction identity batch is invalid".into(),
            ));
        }
        crate::services::catalog_references::list_owned_variant_ids_in_conn(
            txn,
            tenant_id,
            sorted_variant_ids,
        )
        .await
    }

    async fn lock_variants_for_deletion_in_tx(
        &self,
        txn: &Self::Transaction,
        tenant_id: Uuid,
        sorted_variant_ids: &[Uuid],
    ) -> Result<bool, DbErr> {
        if tenant_id.is_nil()
            || sorted_variant_ids.is_empty()
            || sorted_variant_ids.len() > rustok_product_ports::MAX_CATALOG_DELETE_VARIANTS
            || sorted_variant_ids.iter().any(Uuid::is_nil)
            || sorted_variant_ids.windows(2).any(|pair| pair[0] >= pair[1])
        {
            return Ok(false);
        }
        crate::services::catalog_references::lock_variants_and_verify_parents_for_deletion_in_tx(
            txn,
            tenant_id,
            sorted_variant_ids,
        )
        .await
    }

    async fn lock_variant_reference_in_tx(
        &self,
        txn: &Self::Transaction,
        tenant_id: Uuid,
        variant_id: Uuid,
    ) -> Result<rustok_product_ports::VariantLockLookup, DbErr> {
        crate::services::catalog_references::lock_variant_reference_with_parent_proof_in_tx(
            txn, tenant_id, variant_id,
        )
        .await
    }
}

/// Explicit compatibility composition for hosts selecting the embedded Product
/// owner. Both capabilities are created by Product, never by its consumers.
pub fn in_process_product_inventory_reference_ports(
    db: &DatabaseConnection,
) -> rustok_product_ports::ProductInventoryNativePorts<sea_orm::DatabaseTransaction, DbErr> {
    (
        in_process_product_variant_inventory_reference_read_port(db.clone()),
        in_process_product_variant_inventory_transaction_port(),
    )
}
