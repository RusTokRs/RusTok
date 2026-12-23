//! # RusToK Inventory
//!
//! Inventory domain module extracted from commerce.
//! Provides stock availability checks, reservation leases, concurrency guards,
//! backorder policies, and stock location translations.

#[cfg(feature = "server")]
pub mod entities {
    pub use rustok_commerce_foundation::entities::{
        inventory_item, inventory_level, reservation_item, stock_location,
        stock_location_translation,
    };
}

#[cfg(feature = "migrations")]
pub mod migrations;
#[cfg(feature = "server")]
pub mod module;
#[path = "ports.rs"]
#[cfg(feature = "server")]
mod ports_impl;
#[cfg(feature = "server")]
mod product_availability;
#[cfg(feature = "server")]
pub use product_availability::{
    InventoryProductAvailabilityRuntime, NativeProductVariantInventoryTransactionPort,
};
#[cfg(feature = "server")]
pub mod product_inventory_port;
#[cfg(feature = "server")]
pub mod product_port;

/// Admitted in-process entry points. Domain contracts live in `rustok-inventory-ports`. The persistent
/// implementation stays private; all public paths use the same diagnostic boundary.
#[cfg(feature = "server")]
pub mod ports {
    pub use crate::product_inventory_port::{
        InventoryProductInventoryPortAdapter, in_process_product_inventory_port,
        in_process_product_inventory_port_with_product_reference,
    };
    pub use crate::product_port::{
        DatabaseFallbackProductAdapter, InventoryProductPort, InventoryProductVariantInfo,
    };
    pub use crate::reservation_owner_context::{
        PersistentInventoryReservationIdentityPort, in_process_inventory_reservation_identity_port,
    };
    pub use crate::reservation_port_context::{
        InProcessInventoryReservationPort, InventoryCheckoutRuntime,
        in_process_inventory_reservation_port,
    };
}
#[cfg(feature = "server")]
mod reservation_adoption;
#[cfg(feature = "server")]
pub mod reservation_cancellation;
#[cfg(feature = "server")]
mod reservation_events;
#[cfg(feature = "server")]
mod reservation_identity;
#[cfg(feature = "server")]
mod reservation_owner_context;
#[cfg(feature = "server")]
mod reservation_port_context;
#[cfg(feature = "server")]
pub mod return_restock;
#[cfg(feature = "server")]
pub mod services;
#[cfg(feature = "server")]
pub mod shipment_stock;
#[cfg(feature = "server")]
pub mod source_history;
#[cfg(feature = "server")]
mod stock_events;
#[cfg(feature = "server")]
mod translation_changes;
#[cfg(feature = "server")]
mod translation_target;

#[cfg(test)]
#[cfg(feature = "server")]
mod contract_tests;

#[cfg(feature = "server")]
pub use module::{InventoryModule, InventoryRuntimeSelected};
#[cfg(feature = "server")]
pub use ports::{
    DatabaseFallbackProductAdapter, InProcessInventoryReservationPort, InventoryCheckoutRuntime,
    InventoryProductPort, InventoryProductVariantInfo, PersistentInventoryReservationIdentityPort,
    in_process_inventory_reservation_identity_port, in_process_inventory_reservation_port,
};
#[cfg(feature = "server")]
pub use product_inventory_port::{
    InventoryProductInventoryPortAdapter, in_process_product_inventory_port,
    in_process_product_inventory_port_with_product_reference,
};
#[cfg(feature = "server")]
pub use rustok_inventory_ports::{
    STOREFRONT_STOCK_READ_CLAIM, StorefrontStockReadPort, StorefrontStockRequest,
};
#[cfg(feature = "server")]
pub use services::public_channel::in_process_storefront_stock_read_port;

#[cfg(feature = "server")]
pub use services::{
    BootstrapService, CatalogDeletionBlocker, CatalogDeletionError, InitialInventory,
    InventoryAvailabilityCheckResult, InventoryQuantityWriteResult,
    InventoryReservationReleaseWriteResult, InventoryReservationWriteResult, InventoryService,
    MAX_CATALOG_DELETE_VARIANTS, PublicChannelInventoryProjection,
    PublicChannelInventoryVariantProjectionInput, QuantityWriteBlocker, QuantityWriteError,
    StockLocationTranslationExactLocaleApply, StockLocationTranslationExactLocaleApplyReceipt,
    StockLocationTranslationExactLocaleError, StockLocationTranslationExactLocaleRecord,
    StockLocationTranslationExactLocaleResult, StockLocationTranslationExactLocaleSnapshot,
    StockLocationTranslationService, check_public_channel_inventory_request,
    check_variant_availability_for_public_channel, extract_allowed_channel_slugs,
    inventory_policy_allows_backorder, is_allowlist_visible_for_public_channel,
    is_metadata_visible_for_public_channel, load_available_inventory_by_variant_for_public_channel,
    load_available_inventory_for_variant_in_public_channel,
    load_inventory_projection_by_variant_for_public_channel, normalize_public_channel_slug,
    public_channel_inventory_projection,
};
#[cfg(feature = "server")]
pub use translation_changes::{
    StockLocationTranslationChangeLifecycle, StockLocationTranslationChangeRecord,
};
#[cfg(feature = "server")]
pub use translation_target::{
    StockLocationTranslationTargetProvider, register_stock_location_translation_target_provider,
};
