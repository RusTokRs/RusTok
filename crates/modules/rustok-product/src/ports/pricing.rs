//! Native aliases for the Product-owned portable Pricing collaboration contract.
pub use rustok_product_ports::pricing_lifecycle::{
    CatalogBasePriceSnapshot, InitialPrice, MAX_STOREFRONT_BASE_PRICE_SKUS,
    MAX_STOREFRONT_LIST_PRICE_SKUS, ProductCatalogPriceRevision, ProductCatalogPriceRevisionPort,
    ProductPricingFailure, ProductPricingPort, ProductVariantPricingReferencePort,
};
use sea_orm::{DatabaseConnection, DatabaseTransaction};
pub type PricingConnection<'a> =
    rustok_product_ports::PricingConnection<'a, DatabaseConnection, DatabaseTransaction>;
pub type NativeProductPricingPort = dyn ProductPricingPort<
        Connection = DatabaseConnection,
        Transaction = DatabaseTransaction,
        DatabaseError = sea_orm::DbErr,
        CoreError = rustok_core::error::Error,
    >;
pub type NativeProductVariantPricingReferencePort = dyn ProductVariantPricingReferencePort<
        Transaction = DatabaseTransaction,
        StorageError = sea_orm::DbErr,
    >;

pub type NativeProductCatalogPriceRevisionPort = dyn ProductCatalogPriceRevisionPort<
        Transaction = DatabaseTransaction,
        DatabaseError = sea_orm::DbErr,
        CoreError = rustok_core::error::Error,
    >;

pub trait AsPricingConnection {
    fn as_pricing_connection(&self) -> PricingConnection<'_>;
}
impl AsPricingConnection for DatabaseConnection {
    fn as_pricing_connection(&self) -> PricingConnection<'_> {
        PricingConnection::Connection(self)
    }
}
impl AsPricingConnection for DatabaseTransaction {
    fn as_pricing_connection(&self) -> PricingConnection<'_> {
        PricingConnection::Transaction(self)
    }
}
impl AsPricingConnection for crate::services::write_transaction::ProductWriteTransaction {
    fn as_pricing_connection(&self) -> PricingConnection<'_> {
        PricingConnection::Transaction(self)
    }
}
