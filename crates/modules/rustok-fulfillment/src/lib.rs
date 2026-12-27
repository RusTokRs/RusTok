//! # RusToK Fulfillment
//!
//! Fulfillment domain module extracted from commerce.
//! Provides shipping-option schemas, carrier provider SPI abstraction, fulfillment lifecycle,
//! checkout execution ports, and item-level delivery progress tracking.

#[cfg(feature = "server")]
mod admin_command;
#[cfg(feature = "server")]
mod admin_create_command;
#[cfg(feature = "server")]
pub mod checkout_execution;
#[cfg(feature = "server")]
mod checkout_execution_typed;
#[cfg(feature = "server")]
pub mod dto;
#[cfg(feature = "server")]
pub mod entities;
#[cfg(feature = "server")]
pub mod error;
#[cfg(feature = "server")]
mod fulfillment_read;
#[cfg(feature = "migrations")]
pub mod migrations;
#[cfg(feature = "server")]
pub mod module;
#[cfg(feature = "server")]
mod paid_label_recovery;
#[cfg(feature = "server")]
pub mod ports;
#[cfg(feature = "server")]
pub mod providers;
#[cfg(feature = "server")]
pub mod services;
#[cfg(feature = "server")]
mod shipment_stock;
#[cfg(feature = "server")]
mod shipping_option_admin_command;
#[cfg(feature = "server")]
mod shipping_option_read;
#[cfg(feature = "server")]
pub mod status;
#[cfg(feature = "server")]
mod translation_changes;
#[cfg(feature = "server")]
mod translation_target;

#[cfg(test)]
#[cfg(feature = "server")]
mod contract_tests;

#[cfg(feature = "server")]
pub use admin_command::{
    CancelAdminFulfillmentRequest, DeliverAdminFulfillmentRequest, FulfillmentAdminCommandPort,
    FulfillmentAdminCommandRuntime, FulfillmentProviderResolution,
    InProcessFulfillmentAdminCommandPort, QuarantineStaleFulfillmentOperationsRequest,
    ReopenAdminFulfillmentRequest, ReshipAdminFulfillmentRequest,
    ResolveFulfillmentProviderOperationRequest, RetryLocalFulfillmentPersistenceRequest,
    ShipAdminFulfillmentRequest, in_process_fulfillment_admin_command_port,
    in_process_fulfillment_admin_command_port_with_shipment_stock,
};
#[cfg(feature = "server")]
pub use admin_create_command::{
    CreateAdminFulfillmentRequest, FulfillmentAdminCreateCommandPort,
    FulfillmentAdminCreateCommandRuntime, InProcessFulfillmentAdminCreateCommandPort,
    RetryCreateLabelRequest, in_process_fulfillment_admin_create_command_port,
};
#[cfg(feature = "server")]
pub use checkout_execution::{
    CheckoutFulfillmentCommand, CheckoutFulfillmentExecutionPort, CheckoutFulfillmentItemCommand,
    EnsureCheckoutFulfillmentsRequest, ReadCheckoutFulfillmentsRequest,
};
#[cfg(feature = "server")]
pub use checkout_execution_typed::{
    TypedCheckoutFulfillmentExecutionPort, in_process_checkout_fulfillment_execution_port,
};
#[cfg(feature = "server")]
pub use dto::{
    CancelFulfillmentInput, CreateFulfillmentInput, CreateFulfillmentItemInput,
    CreateShippingOptionInput, DeliverFulfillmentInput, FulfillmentItemQuantityInput,
    FulfillmentItemResponse, FulfillmentResponse, ListFulfillmentsInput, ReopenFulfillmentInput,
    ReshipFulfillmentInput, ShipFulfillmentInput, ShippingOptionTranslationInput,
    UpdateShippingOptionInput,
};
#[cfg(feature = "server")]
pub use entities::fulfillment as fulfillment_entity;
#[cfg(feature = "server")]
pub use entities::fulfillment_item as fulfillment_item_entity;
#[cfg(feature = "server")]
pub use entities::shipping_option as shipping_option_entity;
#[cfg(feature = "server")]
pub use fulfillment_read::{InProcessFulfillmentReadPort, in_process_fulfillment_read_port};
#[cfg(feature = "server")]
pub use module::FulfillmentModule;
#[cfg(feature = "server")]
pub use paid_label_recovery::in_process_paid_order_label_recovery_port;
#[cfg(feature = "server")]
pub use ports::{
    ListSellerShippingOptionsRequest, SelectShippingOptionPortRequest,
    SelectedShippingOptionSnapshot, SellerShippingOptionsSnapshot, ShippingOptionProjection,
    ShippingSelectionPort,
};
#[cfg(feature = "server")]
pub use providers::{
    ExternalFulfillmentProviderRegistration, FulfillmentProvider, FulfillmentProviderCapabilities,
    FulfillmentProviderDegradedMode, FulfillmentProviderDescriptor, FulfillmentProviderHealth,
    FulfillmentProviderOperationRequest, FulfillmentProviderOperationResult,
    FulfillmentProviderRegistry, FulfillmentProviderRuntimeMode, FulfillmentRateQuote,
    FulfillmentRateQuoteRequest, MANUAL_FULFILLMENT_PROVIDER_ID, ManualFulfillmentProvider,
};
#[cfg(feature = "server")]
pub use rustok_fulfillment_ports::{
    CreateAdminShippingOptionRequest, DeactivateAdminShippingOptionRequest,
    ReactivateAdminShippingOptionRequest, ShippingOptionAdminCommandBinding,
    ShippingOptionAdminCommandPort, ShippingOptionAdminCommandRuntime,
    UpdateAdminShippingOptionRequest,
};
#[cfg(feature = "server")]
pub use rustok_fulfillment_ports::{
    FindLatestFulfillmentByOrderProjectionRequest, FulfillmentLifecycleReadBinding,
    FulfillmentProjectionPage, FulfillmentReadPort, FulfillmentReconciliationOperation,
    ListFulfillmentProjectionsRequest, ListFulfillmentReconciliationRequest,
    ReadFulfillmentProjectionRequest,
};
#[cfg(feature = "server")]
pub use shipment_stock::{
    MAX_SHIPMENT_STOCK_ITEMS, NoopShipmentStockPort, PreparedFulfillmentStock,
    PreparedShipmentStock, ShipmentStockAction, ShipmentStockError, ShipmentStockItemScope,
    ShipmentStockPort, ShipmentStockRequest, ShipmentStockScope, UnconfiguredShipmentStockPort,
};
#[cfg(feature = "server")]
pub use shipping_option_admin_command::{
    InProcessShippingOptionAdminCommandPort, in_process_shipping_option_admin_command_port,
};
#[cfg(feature = "server")]
pub use shipping_option_read::{
    InProcessShippingOptionAdminReadPort, InProcessShippingOptionReadPort,
    in_process_shipping_option_admin_read_port, in_process_shipping_option_read_port,
};
#[cfg(feature = "server")]
pub use status::FulfillmentStatusKind;
#[cfg(feature = "server")]
pub use translation_changes::{
    ShippingOptionTranslationChangeLifecycle, ShippingOptionTranslationChangeRecord,
};
#[cfg(feature = "server")]
pub use translation_target::{
    ShippingOptionTranslationTargetProvider, register_shipping_option_translation_target_provider,
};

#[cfg(feature = "server")]
pub use error::{FulfillmentError, FulfillmentResult};
#[cfg(feature = "server")]
pub use services::{
    BeginProviderOperation, FulfillmentProviderOperationJournal,
    FulfillmentProviderOperationRecovery, FulfillmentService, MAX_PROVIDER_OPERATION_PAYLOAD_BYTES,
    PROVIDER_OPERATION_COMMITTED, PROVIDER_OPERATION_ERROR, PROVIDER_OPERATION_EXECUTING,
    PROVIDER_OPERATION_PENDING, PROVIDER_OPERATION_RECONCILIATION_REQUIRED,
    PROVIDER_OPERATION_SUCCEEDED, PendingCreateLabelOperation, PendingCreateLabelOperationsPage,
    PendingCreateLabelSweepEntry, ProviderOperationSnapshot,
    ShippingOptionTranslationExactLocaleApply, ShippingOptionTranslationExactLocaleApplyReceipt,
    ShippingOptionTranslationExactLocaleError, ShippingOptionTranslationExactLocaleRecord,
    ShippingOptionTranslationExactLocaleResult, ShippingOptionTranslationExactLocaleSnapshot,
    ShippingOptionTranslationService,
};
