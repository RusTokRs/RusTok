//! Product-owned native Pricing structural and locking authority.
use crate::NativeProductVariantPricingReferencePort;
use crate::services::catalog_references;
use async_trait::async_trait;
use rustok_product_ports::{
    MAX_STOREFRONT_BASE_PRICE_SKUS, ProductVariantParentReference,
    ProductVariantPricingReferencePort,
};
use sea_orm::{DatabaseTransaction, DbErr};
use std::sync::Arc;
use uuid::Uuid;

struct ProductVariantPricingReferenceAdapter;

/// The selected embedded Product provides only the caller-transaction capability.
pub fn in_process_product_variant_pricing_reference_port()
-> Arc<NativeProductVariantPricingReferencePort> {
    Arc::new(ProductVariantPricingReferenceAdapter)
}

#[async_trait]
impl ProductVariantPricingReferencePort for ProductVariantPricingReferenceAdapter {
    type Transaction = DatabaseTransaction;
    type StorageError = DbErr;

    async fn read_variant_parents_in_tx(
        &self,
        txn: &DatabaseTransaction,
        tenant_id: Uuid,
        variant_ids: &[Uuid],
    ) -> Result<Vec<ProductVariantParentReference>, DbErr> {
        if tenant_id.is_nil()
            || variant_ids.len() > MAX_STOREFRONT_BASE_PRICE_SKUS
            || variant_ids.iter().any(Uuid::is_nil)
            || variant_ids
                .iter()
                .copied()
                .collect::<std::collections::BTreeSet<_>>()
                .len()
                != variant_ids.len()
        {
            return Err(DbErr::Custom(
                "Invalid Product pricing reference scope".into(),
            ));
        }
        let references =
            catalog_references::find_variant_references_in_conn(txn, tenant_id, variant_ids)
                .await?;
        Ok(references
            .into_iter()
            .map(|reference| ProductVariantParentReference {
                tenant_id: reference.tenant_id,
                product_id: reference.product_id,
                variant_id: reference.variant_id,
            })
            .collect())
    }

    async fn lock_variant_for_pricing_in_tx(
        &self,
        txn: &DatabaseTransaction,
        tenant_id: Uuid,
        variant_id: Uuid,
    ) -> Result<Option<ProductVariantParentReference>, DbErr> {
        let Some(product_id) =
            catalog_references::lock_variant_reference_in_tx(txn, tenant_id, variant_id).await?
        else {
            return Ok(None);
        };
        // The child lock is already held. Parent proof must remain nonlocking,
        // so Product's parent-before-child mutation order is not inverted.
        if product_id.is_nil()
            || catalog_references::verify_variant_with_parent_in_conn(txn, tenant_id, variant_id)
                .await?
                != Some(product_id)
        {
            return Ok(None);
        }
        Ok(Some(ProductVariantParentReference {
            tenant_id,
            product_id,
            variant_id,
        }))
    }
}
