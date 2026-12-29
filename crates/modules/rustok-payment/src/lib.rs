//! # RusToK Payment
//!
//! Payment domain module extracted from commerce.
//! Provides payment collection schemas, provider SPI abstraction, refund lifecycle,
//! checkout execution ports, and transactional event handling.

#![deny(clippy::float_arithmetic)]

#[cfg(feature = "runtime")]
mod admin_collection_command;
#[cfg(feature = "runtime")]
mod admin_read;
#[cfg(feature = "runtime")]
mod admin_refund_command;
#[cfg(feature = "runtime")]
mod cart_read;
#[cfg(feature = "runtime")]
mod checkout_admission_fence;
#[path = "checkout_compensation_api.rs"]
#[cfg(feature = "runtime")]
pub mod checkout_compensation;
#[cfg(feature = "runtime")]
mod checkout_compensation_context;
#[path = "checkout_compensation.rs"]
#[cfg(feature = "runtime")]
mod checkout_compensation_persistent;
#[cfg(feature = "runtime")]
pub mod checkout_execution;
#[cfg(feature = "runtime")]
mod collection_runtime;
#[cfg(feature = "server")]
#[cfg(feature = "runtime")]
pub mod controllers;
#[cfg(feature = "runtime")]
pub mod dto;
#[cfg(feature = "runtime")]
pub mod entities;
#[cfg(feature = "runtime")]
pub mod error;
#[cfg(feature = "server")]
#[cfg(feature = "runtime")]
pub mod http;
#[cfg(feature = "migrations")]
pub mod migrations;
#[cfg(feature = "runtime")]
pub mod module;
#[cfg(feature = "server")]
#[cfg(feature = "runtime")]
pub mod openapi;
#[cfg(feature = "runtime")]
mod order_read;
#[cfg(feature = "runtime")]
pub mod ports;
#[cfg(feature = "runtime")]
mod provider_event_read;
#[cfg(feature = "server")]
#[cfg(feature = "runtime")]
pub mod provider_event_recovery_controller;
#[cfg(feature = "runtime")]
pub use provider_event_read::in_process_payment_provider_event_read_port;
#[cfg(feature = "runtime")]
pub mod providers;
#[cfg(feature = "runtime")]
pub mod services;
#[cfg(feature = "stripe")]
#[cfg(feature = "runtime")]
pub mod stripe_provider;

#[cfg(test)]
#[cfg(feature = "runtime")]
mod contract_tests;

#[cfg(feature = "runtime")]
pub use admin_collection_command::{
    AuthorizeAdminPaymentCollectionRequest, CancelAdminPaymentCollectionRequest,
    CaptureAdminPaymentCollectionRequest, InProcessPaymentAdminCollectionCommandPort,
    PaymentAdminCollectionCommandPort, in_process_payment_admin_collection_command_port,
};
#[cfg(feature = "runtime")]
pub use admin_read::{
    InProcessPaymentAdminReadPort, ListPaymentCollectionProjectionsRequest,
    ListRefundProjectionsRequest, PaymentAdminReadPort, PaymentCollectionProjectionPage,
    ReadPaymentCollectionProjectionRequest, ReadRefundProjectionRequest, RefundProjectionPage,
    in_process_payment_admin_read_port,
};
#[cfg(feature = "runtime")]
pub use admin_refund_command::{
    CancelAdminRefundRequest, CompleteAdminRefundRequest, CreateAdminRefundRequest,
    InProcessPaymentAdminRefundCommandPort, PaymentAdminRefundCommandPort,
    RetryRefundProviderRequest, in_process_payment_admin_refund_command_port,
};
#[cfg(feature = "runtime")]
pub use cart_read::{
    InProcessPaymentCartReadPort, PaymentCartReadPort, ReusablePaymentCollectionByCartRequest,
    in_process_payment_cart_read_port,
};
#[cfg(feature = "runtime")]
pub use checkout_admission_fence::in_process_checkout_payment_admission_fence_port;
#[cfg(feature = "runtime")]
pub use checkout_compensation::{
    CheckoutPaymentCompensationPort, CheckoutPaymentCompensationRequest,
    InProcessCheckoutPaymentCompensationPort, in_process_checkout_payment_compensation_port,
};
#[cfg(feature = "runtime")]
pub use checkout_execution::{
    AuthorizeCheckoutPaymentCollectionRequest, CaptureCheckoutPaymentCollectionRequest,
    CheckoutPaymentExecutionPort, CheckoutPaymentIdentity, InProcessCheckoutPaymentExecutionPort,
    PrepareCheckoutPaymentCollectionRequest, ReadCheckoutPaymentCollectionRequest,
    in_process_checkout_payment_execution_port,
};
#[cfg(feature = "runtime")]
pub use collection_runtime::in_process_payment_collection_port;
#[cfg(feature = "runtime")]
pub use dto::{
    AuthorizePaymentInput, CancelPaymentInput, CancelRefundInput, CapturePaymentInput,
    CompleteRefundInput, CreatePaymentCollectionInput, CreateRefundInput,
    ListPaymentCollectionsInput, ListRefundsInput, PaymentCollectionResponse,
    PaymentCollectionStatusKind, PaymentResponse, PaymentStatusKind, RefundResponse,
    RefundStatusKind,
};
#[cfg(feature = "runtime")]
pub use entities::payment as payment_entity;
#[cfg(feature = "runtime")]
pub use entities::payment_collection as payment_collection_entity;
#[cfg(feature = "runtime")]
pub use error::{PaymentError, PaymentResult};
#[cfg(feature = "runtime")]
pub use module::PaymentModule;
#[cfg(feature = "runtime")]
pub use order_read::{
    InProcessPaymentOrderReadPort, LatestPaymentCollectionByOrderRequest,
    ListRefundsByOrderRequest, PaymentOrderReadPort, PaymentOrderRefundPage,
    in_process_payment_order_read_port,
};
#[cfg(feature = "runtime")]
pub use ports::{
    PaymentCollectionCreateOrReuseRequest, PaymentCollectionPort, PaymentCollectionStatusRequest,
    PaymentCollectionStatusSnapshot,
};
#[cfg(feature = "runtime")]
pub use providers::{
    ExternalPaymentProviderRegistration, MANUAL_PAYMENT_PROVIDER_ID, ManualPaymentProvider,
    PaymentProvider, PaymentProviderCapabilities, PaymentProviderDegradedMode,
    PaymentProviderDescriptor, PaymentProviderHealth, PaymentProviderOperationRequest,
    PaymentProviderOperationResult, PaymentProviderRegistry, PaymentProviderRuntimeMode,
    PaymentProviderWebhookRequest, PaymentProviderWebhookResult,
};
#[cfg(feature = "runtime")]
pub use services::{
    BeginProviderOperation, ChargebackLifecycleEventApplier, CheckoutAdmissionDecision,
    CheckoutAdmissionLinkState, CheckoutAdmissionRefusal, CheckoutExecutionAdmissionPort,
    CheckoutExecutionAdmissionRecord, CheckpointProviderEvent, CompleteProviderEvent,
    FailProviderEvent, PROVIDER_EVENT_DEAD_LETTER, PROVIDER_EVENT_FAILED, PROVIDER_EVENT_PROCESSED,
    PROVIDER_EVENT_PROCESSING, PROVIDER_EVENT_RECEIVED, PROVIDER_OPERATION_COMMITTED,
    PROVIDER_OPERATION_ERROR, PROVIDER_OPERATION_EXECUTING, PROVIDER_OPERATION_PENDING,
    PROVIDER_OPERATION_RECONCILIATION_REQUIRED, PROVIDER_OPERATION_SUCCEEDED,
    PaymentDomainEventApplier, PaymentLifecycleEventApplier, PaymentObservedDomainEventApplier,
    PaymentProviderEventApplier, PaymentProviderEventApplyError, PaymentProviderEventContext,
    PaymentProviderEventExecution, PaymentProviderEventIngressError,
    PaymentProviderEventIngressResult, PaymentProviderEventIngressService,
    PaymentProviderEventJournal, PaymentProviderEventObservers,
    PaymentProviderEventRecoveryFailure, PaymentProviderEventRecoveryOutcome,
    PaymentProviderEventRecoveryReport, PaymentProviderEventRecoveryService,
    PaymentProviderEventSnapshot, PaymentProviderOperationJournal,
    PaymentProviderOperationSnapshot, PaymentProviderProcessedEventObserver,
    PaymentRefundCreationService, PaymentService, ProviderExecutionAdmission,
    ProviderExecutionEffect, ReceiveProviderEvent, RefundLifecycleEventApplier,
    VerifiedProviderEvent, decide_checkout_admission_claim, execution_admission_refusal_error,
    refusal_metric_operation_label,
};
#[cfg(feature = "stripe")]
#[cfg(feature = "runtime")]
pub use stripe_provider::{
    STRIPE_PAYMENT_PROVIDER_ID, StaticStripeCredentialProvider, StripeCredentialProvider,
    StripeCredentials, StripePaymentProvider, StripePaymentProviderConfig,
};
