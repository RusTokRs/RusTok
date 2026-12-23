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
