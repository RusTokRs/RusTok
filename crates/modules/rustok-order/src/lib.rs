/*
 * Copyright (c) 2026 RusTokRs.
 *
 * This file is part of RusTok.
 * Licensed under the Business Source License 1.1 with RusTok Additional Use Grant.
 * See the LICENSE file in the project root for full license terms.
 *
 * You may not remove or alter this copyright notice or license header.
 */

//! # RusToK Order
//!
//! Order domain module extracted from commerce.
//! Provides order lifecycle state machines, staged checkout compensation,
//! checkout recovery adapters, post-order command execution, and read projections.

#![deny(clippy::float_arithmetic)]

#[cfg(feature = "server")]
mod admin_command;
#[cfg(feature = "server")]
pub mod analytics;
#[cfg(feature = "server")]
mod cancellation_transaction;
#[cfg(feature = "server")]
mod checkout_compensation;
#[cfg(feature = "server")]
mod checkout_compensation_local_context;
#[cfg(feature = "server")]
mod checkout_order_lifecycle;
#[cfg(feature = "server")]
mod checkout_order_recovery;
#[path = "checkout_owner_context.rs"]
#[cfg(feature = "server")]
mod checkout_owner_context_impl;
#[cfg(feature = "server")]
mod checkout_payment_settlement;
#[cfg(feature = "server")]
mod command_receipts;
#[cfg(feature = "server")]
pub mod dto;
#[cfg(feature = "server")]
pub mod entities;
#[cfg(feature = "server")]
pub mod error;
#[cfg(feature = "migrations")]
pub mod migrations;
#[cfg(feature = "server")]
pub mod module;
#[cfg(feature = "server")]
mod order_line_inventory;
#[cfg(feature = "server")]
mod order_read;
#[cfg(feature = "server")]
mod paid_order_admission;
#[cfg(feature = "server")]
pub mod ports;
#[cfg(feature = "server")]
mod post_order_command;
#[cfg(feature = "server")]
pub mod services;
#[cfg(feature = "server")]
pub mod status;
#[cfg(feature = "server")]
mod tenant_status;

#[cfg(all(test, feature = "server"))]
mod contract_tests;

#[cfg(feature = "server")]
pub mod checkout_owner_context {
    pub use crate::checkout_compensation_local_context::{
        InProcessCheckoutOrderCompensationPort, in_process_checkout_order_compensation_port,
    };
    pub use crate::checkout_owner_context_impl::{
        InProcessCheckoutOrderPaymentSettlementPort,
        in_process_checkout_order_payment_settlement_port,
    };
}

#[cfg(feature = "server")]
pub use admin_command::{
    CancelOrderRequest, DeliverOrderRequest, InProcessOrderAdminCommandPort, MarkOrderPaidRequest,
    OrderAdminCommandPort, ShipOrderRequest, in_process_order_admin_command_port,
    in_process_order_admin_command_port_with_runtime,
};
#[cfg(feature = "server")]
pub use analytics::{OrderStatsSnapshot, load_order_stats_snapshot};
#[cfg(feature = "server")]
pub use cancellation_transaction::in_process_order_cancellation_transaction_port;
#[cfg(feature = "server")]
pub use checkout_compensation::{
    CheckoutOrderCompensationPort, CheckoutOrderCompensationRequest,
    CheckoutOrderCompensationSnapshot,
};
#[cfg(feature = "server")]
pub use checkout_compensation_local_context::{
    InProcessCheckoutOrderCompensationPort, in_process_checkout_order_compensation_port,
    in_process_checkout_order_compensation_with_effect,
};
#[cfg(feature = "server")]
pub use checkout_order_lifecycle::in_process_checkout_order_lifecycle_binding;
#[cfg(feature = "server")]
pub use checkout_order_recovery::{
    CheckoutOrderProjectionReadPort, InProcessCheckoutOrderProjectionReadPort,
    ReadCheckoutOrderProjectionRequest, in_process_checkout_order_projection_read_port,
};
#[cfg(feature = "server")]
pub use checkout_owner_context_impl::{
    InProcessCheckoutOrderPaymentSettlementPort, in_process_checkout_order_payment_settlement_port,
};
#[cfg(feature = "server")]
pub use checkout_payment_settlement::{
    CheckoutOrderPaymentSettlementPort, SettleCheckoutOrderPaymentRequest,
};
#[cfg(feature = "server")]
pub use dto::{
    ApplyOrderChangeInput, CancelOrderChangeInput, CancelOrderInput, CancelOrderReturnInput,
    CompleteOrderReturnInput, CreateOrderAdjustmentInput, CreateOrderChangeInput, CreateOrderInput,
    CreateOrderLineItemInput, CreateOrderReturnInput, CreateOrderReturnItemInput,
    CreateOrderTaxLineInput, DeliverOrderInput, ListOrderChangesInput, ListOrderReturnsInput,
    ListOrdersInput, MarkPaidOrderInput, OrderAdjustmentResponse, OrderChangeResponse,
    OrderLineFulfillmentRequirement, OrderLineItemResponse, OrderResponse, OrderReturnItemResponse,
    OrderReturnResponse, OrderTaxLineResponse, ShipOrderInput,
};
#[cfg(feature = "server")]
pub use entities::order as order_entity;
#[cfg(feature = "server")]
pub use error::{OrderError, OrderResult};
#[cfg(feature = "server")]
pub use module::OrderModule;
#[cfg(feature = "server")]
pub use order_read::{
    InProcessOrderReadPort, ListOrderChangeProjectionsRequest, ListOrderProjectionsRequest,
    ListOrderReturnProjectionsRequest, MAX_ORDER_LINE_INVENTORY_BINDINGS,
    OrderChangeProjectionPage, OrderLineInventoryBinding, OrderLineInventoryBindingsSnapshot,
    OrderProjectionPage, OrderReadPort, OrderReturnProjectionPage,
    ReadOrderChangeProjectionRequest, ReadOrderLineInventoryBindingsRequest,
    ReadOrderProjectionRequest, ReadOrderReturnProjectionRequest, in_process_order_read_port,
};
#[cfg(feature = "server")]
pub use paid_order_admission::in_process_paid_order_admission_read_port;
#[cfg(feature = "server")]
pub use ports::{
    BindCheckoutOrderIdentityRequest, CheckoutCompletionPort, CheckoutCompletionSnapshot,
    CheckoutOrderIdentityPort, CheckoutOrderIdentitySnapshot, CheckoutResultByOperationRequest,
    CheckoutResultRequest, CompleteCheckoutPortRequest, InProcessCheckoutCompletionPort,
    InProcessCheckoutOrderIdentityPort, InProcessOrderStatusReader, OrderStatusRequest,
    OrderStatusSnapshot, ReadCheckoutOrderIdentityByCartRequest,
    ReadCheckoutOrderIdentityByOperationRequest, in_process_checkout_completion_port,
    in_process_checkout_order_identity_port,
};
#[cfg(feature = "server")]
pub use post_order_command::{
    ApplyOrderChangeRequest, CancelOrderChangeRequest, CancelOrderReturnRequest,
    CompleteOrderReturnRequest, CreateOrderChangeRequest, CreateOrderReturnRequest,
    InProcessOrderPostOrderCommandPort, OrderPostOrderCommandPort,
    in_process_order_post_order_command_port,
    in_process_order_post_order_command_port_with_runtime,
};
#[cfg(feature = "server")]
pub use services::{
    CreateCheckoutOrderIdentityInput, OrderCheckoutIdentityError, OrderCheckoutIdentityJournal,
    OrderCheckoutIdentityResult, OrderService, RecordOrderCheckoutIdentity,
};
#[cfg(feature = "server")]
pub use status::{OrderChangeStatusKind, OrderReturnStatusKind, OrderStatusKind};

#[cfg(feature = "server")]
pub use rustok_order_ports::{SharedTenantOrderStatusReader, TenantOrderStatusReadPort};
#[cfg(feature = "server")]
pub use tenant_status::tenant_order_status_reader_from_host;

#[cfg(feature = "server")]
pub use order_read::in_process_order_read_port_with_runtime;
#[cfg(feature = "server")]
pub use services::OrderServiceRuntime;
