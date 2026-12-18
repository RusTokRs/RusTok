/*
 * Copyright (c) 2026 RusTokRs.
 *
 * This file is part of RusTok.
 * Licensed under the Business Source License 1.1 with RusTok Additional Use Grant.
 * See the LICENSE file in the project root for full license terms.
 *
 * You may not remove or alter this copyright notice or license header.
 */
//! # RusToK Commerce
//!
//! Umbrella and orchestration module for the RusToK commerce domain.
//!
//! Coordinates cart, checkout, orders, inventory reservations, payments,
//! fulfillments, and marketplace financial transactions across domain services.

#![allow(clippy::collapsible_if)]

/// Runtime module dependencies in registration order.
#[cfg(feature = "server")]
pub const RUNTIME_DEPENDENCIES: &[&str] = &[
    "tenant",
    "cart",
    "customer",
    "product",
    "region",
    "pricing",
    "inventory",
    "order",
    "payment",
    "fulfillment",
];

#[cfg(feature = "server")]
pub mod collection_membership;
#[cfg(feature = "server")]
mod collection_translation_changes;
#[cfg(feature = "server")]
mod collection_translation_progress;
#[cfg(feature = "server")]
mod collection_translation_progress_target;
#[cfg(feature = "server")]
mod collection_translation_target;
#[cfg(feature = "server")]
pub mod controllers;
#[cfg(feature = "server")]
pub mod dto;
#[cfg(feature = "server")]
pub mod entities;
#[cfg(feature = "server")]
pub mod error;
#[cfg(feature = "server")]
pub mod fba;
#[cfg(feature = "server")]
pub mod graphql;
#[cfg(feature = "server")]
pub mod graphql_runtime;
#[cfg(feature = "migrations")]
pub mod migrations;
#[cfg(feature = "server")]
pub mod module;
#[cfg(feature = "server")]
pub mod openapi;
#[cfg(feature = "server")]
pub mod services;
#[cfg(feature = "server")]
pub mod state_machine;
#[cfg(feature = "server")]
mod storefront_channel;
#[cfg(feature = "server")]
mod storefront_customer;
#[cfg(feature = "server")]
pub use storefront_customer::resolve_host_storefront_customer_id;
#[cfg(feature = "server")]
pub use storefront_channel::{admit_storefront_buyer_request, admit_storefront_cart_request};
#[cfg(feature = "server")]
pub mod storefront_shop_routes;
#[cfg(feature = "server")]
pub mod storefront_cart_runtime;
#[cfg(feature = "server")]
mod storefront_checkout_pricing;
#[cfg(feature = "server")]
pub use storefront_checkout_pricing::{
    prepare_storefront_cart_context, read_storefront_cart_line_quote,
};
#[path = "storefront_checkout_runtime_mounted.rs"]
#[cfg(feature = "server")]
pub mod storefront_checkout_runtime;
#[cfg(feature = "server")]
mod storefront_shipping;

#[cfg(all(test, feature = "server"))]
extern crate self as rustok_commerce;

#[cfg(all(test, feature = "server"))]
mod contract_tests;
#[cfg(all(test, feature = "server"))]
mod state_machine_proptest;

#[cfg(feature = "server")]
pub use collection_translation_changes::{
    CollectionTranslationChangeLifecycle, CollectionTranslationChangeRecord,
    MAX_COLLECTION_TRANSLATION_CHANGE_PAGE,
};
#[cfg(feature = "server")]
pub use collection_translation_progress_target::CommerceCollectionTranslationTargetProvider;
#[cfg(feature = "server")]
pub use error::{CommerceError, CommerceResult};
#[cfg(feature = "server")]
pub use services::checkout_execution_admission_port;
#[cfg(feature = "server")]
pub use services::{
    ApplyOrderChangeResult, BeginCheckoutOperation, BeginReturnCompletionOperation,
    CheckoutCompensationError, CheckoutCompensationResult, CheckoutCompensationService,
    CheckoutCompensationSweepFailure, CheckoutCompensationSweepReport,
    CheckoutCompensationSweepService, CheckoutError, CheckoutFulfillmentCreatedState,
    CheckoutFulfillmentPlan, CheckoutFulfillmentPlanItem, CheckoutFulfillmentStageError,
    CheckoutFulfillmentStageExecutor, CheckoutFulfillmentStageResult,
    CheckoutInventoryExecutionError, CheckoutInventoryExecutionResult,
    CheckoutInventoryOrderAdoption, CheckoutInventoryOrderAdoptionError,
    CheckoutInventoryOrderAdoptionResult, CheckoutInventoryOrderAdoptionService,
    CheckoutInventoryReservationError, CheckoutInventoryReservationExecutor,
    CheckoutInventoryReservationJournal, CheckoutInventoryReservationResult,
    CheckoutInventoryReservationStatus, CheckoutOperationCheckpoint, CheckoutOperationError,
    CheckoutOperationJournal, CheckoutOperationResult, CheckoutOperationStage,
    CheckoutOperationStatus, CheckoutOrderConfirmationError, CheckoutOrderConfirmationExecutor,
    CheckoutOrderConfirmationResult, CheckoutOrderCreationError, CheckoutOrderCreationExecutor,
    CheckoutOrderCreationResult, CheckoutOrderPlanError, CheckoutOrderPlanJournal,
    CheckoutOrderPlanPayload, CheckoutOrderPlanRecord, CheckoutOrderPlanResult,
    CheckoutOrderStageError, CheckoutOrderStageExecutor, CheckoutOrderStageResult,
    CheckoutPaymentCapturedState, CheckoutPaymentReadyState, CheckoutPaymentStageError,
    CheckoutPaymentStageExecutor, CheckoutPaymentStageResult, CheckoutPlanBuilder,
    CheckoutReconciliationAction, CheckoutReconciliationActionRequest,
    CheckoutReconciliationDecision, CheckoutReconciliationError, CheckoutReconciliationOutcome,
    CheckoutReconciliationResult, CheckoutReconciliationService, CheckoutResult, CheckoutService,
    CheckoutStagePipeline, CheckoutStagePipelineError, CheckoutStagePipelineResult,
    CompleteReturnClaimInput, CompleteReturnExchangeInput, CompleteReturnRefundInput,
    CompleteReturnResolutionInput, CreateReturnDecisionInput, DEFAULT_CHECKOUT_LEASE_SECONDS,
    DEFAULT_RETURN_COMPLETION_LEASE_SECONDS, ExchangeDifferenceRefundInput,
    FulfillmentCreateLabelRecoveryService, FulfillmentReconciliationService,
    JournaledCheckoutError, JournaledCheckoutResult, JournaledCheckoutService,
    MAX_CHECKOUT_LEASE_SECONDS, MAX_RETURN_COMPLETION_LEASE_SECONDS, OrderChangeOrchestrationError,
    OrderChangeOrchestrationResult, OrderChangeOrchestrationService,
    PaidOrderCreateLabelSweepReport, PaidOrderCreateLabelSweepService, PaymentOrchestrationError,
    PaymentOrchestrationResult, PaymentOrchestrationService, PlanCheckoutInventoryReservation,
    PostOrderOrchestrationError, PostOrderOrchestrationService, ReconciliationResolution,
    RecoveringStagedCheckoutError, RecoveringStagedCheckoutResult, RecoveringStagedCheckoutService,
    ReturnClaimDecisionInput, ReturnCompletionOperationCheckpoint,
    ReturnCompletionOperationError, ReturnCompletionOperationJournal,
    ReturnCompletionOperationResult, ReturnCompletionOperationStage,
    ReturnCompletionOperationStatus, ReturnCompletionOrchestrationService, ReturnDecisionInput,
    ReturnDecisionOwnerOrchestrationError, ReturnDecisionOwnerOrchestrationResult,
    ReturnDecisionOwnerOrchestrationService, ReturnDecisionResponse, ReturnExchangeDecisionInput,
    ReturnRefundDecisionInput, ShippingProfileService, StagedCheckoutError, StagedCheckoutResult,
    StagedCheckoutService, StoreContextError, StoreContextResult, StoreContextService,
};
#[cfg(feature = "marketplace-financial")]
pub use services::{
    CheckoutMarketplaceFinancialError, CheckoutMarketplaceFinancialResult,
    CheckoutMarketplaceFinancialStage, IngestMarketplacePaidEvent, IngestMarketplaceReversalEvent,
    MarketplaceFinancialOperationError, MarketplaceFinancialOperationJournal,
    MarketplaceFinancialOperationOperatorView, MarketplaceFinancialOperationResult,
    MarketplaceFinancialOperationStatus, MarketplaceFinancialOperatorError,
    MarketplaceFinancialOperatorResult, MarketplaceFinancialOperatorService,
    MarketplaceFinancialRuntime, MarketplacePaidEventInboxError, MarketplacePaidEventInboxJournal,
    MarketplacePaidEventInboxResult, MarketplacePaidEventInboxService,
    MarketplacePaidEventOperatorView, MarketplacePaidEventStatus, MarketplacePaidEventSweepFailure,
    MarketplacePaidEventSweepReport, MarketplaceProviderPaidEventAdapter,
    MarketplaceProviderPaidEventAdapterError, MarketplaceProviderPaidEventAdapterResult,
    MarketplaceProviderReversalAdaptFailure, MarketplaceProviderReversalAdaptReport,
    MarketplaceProviderReversalBackfillError, MarketplaceProviderReversalBackfillResult,
    MarketplaceProviderReversalBackfillService, MarketplaceProviderReversalEventAdapter,
    MarketplaceProviderReversalEventAdapterError, MarketplaceProviderReversalEventAdapterResult,
    MarketplaceReversalAdaptationFailureError, MarketplaceReversalAdaptationFailureJournal,
    MarketplaceReversalAdaptationFailureResult, MarketplaceReversalAdaptationFailureStatus,
    MarketplaceReversalEventInboxError, MarketplaceReversalEventInboxJournal,
    MarketplaceReversalEventInboxResult, MarketplaceReversalEventInboxService,
    MarketplaceReversalEventOperatorView, MarketplaceReversalEventStatus,
    MarketplaceReversalEventSweepFailure, MarketplaceReversalEventSweepReport,
    MarketplaceReversalOperatorError, MarketplaceReversalOperatorResult,
    MarketplaceReversalOperatorService,
};
#[cfg(feature = "server")]
pub use services::{
    FulfillmentOrchestrationError, FulfillmentOrchestrationService,
    JournaledFulfillmentOrchestrationService,
};
#[cfg(feature = "server")]
pub use services::{
    InventoryShipmentStockPort, fulfillment_admin_command_runtime, fulfillment_service,
    inventory_shipment_stock_port,
};
#[cfg(feature = "server")]
pub use services::{
    ManualShipmentCommand, OrchestratedOrderAdminCommandPort, OrderCancellationOrchestrator,
    OrderShipmentProjector, ProjectingFulfillmentAdminCommandPort, ShipmentTruth,
    orchestrated_order_admin_command_runtime, projecting_fulfillment_admin_command_runtime,
    shipment_truth,
};
#[cfg(feature = "server")]
pub(crate) use storefront_checkout_pricing::StorefrontCheckoutPricingResolver;

#[cfg(feature = "server")]
pub use module::CommerceModule;
