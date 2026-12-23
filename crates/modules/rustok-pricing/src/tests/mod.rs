mod contract;
mod ports;
mod product_identity;

pub(crate) fn embedded_pricing_service(
    db: sea_orm::DatabaseConnection,
    events: rustok_core::events::TransactionalEventBus,
) -> crate::PricingService {
    let product = rustok_product::ProductCatalogReadRuntime::in_process(db.clone(), events.clone());
    crate::PricingService::new_with_product_catalog_read_runtime(db, events, product)
}
