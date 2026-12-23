use std::sync::Arc;

use rustok_api::{
    PortActor, PortContext, PortError, module_policy::SharedModuleEffectivePolicyReader,
};
use rustok_inventory::{
    STOREFRONT_STOCK_READ_CLAIM, StorefrontStockReadPort, StorefrontStockRequest,
    in_process_storefront_stock_read_port, inventory_policy_allows_backorder,
};
use rustok_product::{
    ProductStorefrontStockHydrator, ProductVariantIdentityReadPort, dto::ProductResponse,
};
use sea_orm::DatabaseConnection;

pub(super) struct InventoryStorefrontHydrator {
    stock: Arc<dyn StorefrontStockReadPort>,
    policy: SharedModuleEffectivePolicyReader,
}

impl InventoryStorefrontHydrator {
    pub(super) fn new(
        db: DatabaseConnection,
        identity: Arc<dyn ProductVariantIdentityReadPort>,
        registry: rustok_core::ModuleRegistry,
    ) -> Self {
        let policy =
            crate::services::effective_module_policy::ServerEffectiveModulePolicyReader::shared(
                db.clone(),
                registry,
            );
        Self {
            stock: in_process_storefront_stock_read_port(db, identity),
            policy,
        }
    }
}

fn unavailable() -> PortError {
    PortError::unavailable(
        "product.storefront_stock_unavailable",
        "Product storefront stock is temporarily unavailable",
    )
}

#[async_trait::async_trait]
impl ProductStorefrontStockHydrator for InventoryStorefrontHydrator {
    async fn hydrate_storefront_stock(
        &self,
        mut context: PortContext,
        product: &mut ProductResponse,
    ) -> Result<(), PortError> {
        let started = std::time::Instant::now();
        let policy = self
            .policy
            .0
            .resolve(product.tenant_id)
            .await
            .map_err(|_| unavailable())?;
        tracing::debug!(target: "rustok_server::storefront_stock_profile",
            phase = "inventory_policy",
            elapsed_us = started.elapsed().as_micros() as u64,
            "Storefront detail phase");
        if !policy
            .decisions
            .iter()
            .any(|decision| decision.module_slug == "inventory" && decision.enabled)
        {
            return Err(unavailable());
        }
        let elapsed_ms = started.elapsed().as_millis().min(u128::from(u64::MAX)) as u64;
        context.deadline_ms = context
            .deadline_ms
            .map(|budget| budget.saturating_sub(elapsed_ms));
        context.actor = PortActor::service("product.storefront.stock");
        context.claims = vec![STOREFRONT_STOCK_READ_CLAIM.to_owned()];
        context.roles.clear();
        let snapshot = self
            .stock
            .read_storefront_stock(
                context,
                StorefrontStockRequest {
                    product_id: product.id,
                    variant_ids: product.variants.iter().map(|sku| sku.id).collect(),
                },
            )
            .await?;
        if snapshot.product_id != product.id
            || snapshot.items.len() != product.variants.len()
            || !product
                .variants
                .iter()
                .map(|sku| sku.id)
                .eq(snapshot.items.iter().map(|stock| stock.variant_id))
        {
            return Err(unavailable());
        }
        for (sku, stock) in product.variants.iter_mut().zip(snapshot.items) {
            sku.inventory_quantity = stock.available_quantity;
            sku.in_stock = stock.available_quantity > 0
                || inventory_policy_allows_backorder(&sku.inventory_policy);
        }
        Ok(())
    }
}
