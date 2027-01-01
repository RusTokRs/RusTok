/*
 * Copyright (c) 2026 RusTokRs.
 *
 * This file is part of RusTok.
 * Licensed under the Business Source License 1.1 with RusTok Additional Use Grant.
 * See the LICENSE file in the project root for full license terms.
 *
 * You may not remove or alter this copyright notice or license header.
 */

//! # RusToK Outbox
//!
//! Transactional event persistence, reliable outbox relay, DLQ, and event retention
//! infrastructure for the RusToK platform.
//!
//! `rustok-outbox` guarantees atomic event persistence within database transactions
//! (`sys_events` table) and reliable asynchronous dispatch through background relay workers,
//! preventing dual-write inconsistencies and phantom events.
//!
//! ## Core Architecture & Modules
//!
//! - **Transactional Bus**: [`TransactionalEventBus`] provides transactional publish methods
//!   for root events and bounded typed contract events within caller transactions.
//! - **Relay Engine**: [`OutboxRelay`] polls, claims, batches, and dispatches pending events with
//!   lease-based concurrency controls and dead-letter queue (DLQ) transitions.
//! - **Idempotency & Write-Once**: [`ContractEventWriteOnceError`] and idempotency mechanics
//!   enforce exact-replay matching and detect conflict reuse.
//! - **Retention & Pruning**: [`OutboxRetention`] and [`OutboxRetentionConfig`] clean up
//!   dispatched events based on tenant or platform retention windows.
//! - **Module Entry Point**: [`OutboxModule`] exposes canonical module metadata and migrations.

pub mod admission;
mod attempts;
mod checkpoints;
pub mod dlq;
#[cfg(feature = "iggy")]
mod historical_route;
#[cfg(feature = "iggy")]
mod iggy_cutover;
#[cfg(feature = "iggy")]
pub use historical_route::NativeOutboxHistoricalFactory;
#[cfg(feature = "iggy")]
mod iggy_module_delivery;
#[cfg(feature = "iggy")]
mod iggy_publisher;
pub mod module;
pub mod ports;
mod relay;
pub mod retention;

#[cfg(feature = "iggy")]
pub use iggy_cutover::IggyCutover;
#[cfg(feature = "iggy")]
pub use iggy_module_delivery::IggyModuleDelivery;
#[cfg(feature = "iggy")]
pub use iggy_publisher::{IggyBrokerDelivery, IggyRelayPublisher};
pub use module::OutboxModule;
pub use ports::{NativeOutboxRuntimeFactory, OutboxRelayAdmission};
pub use ports::{
    OutboxRelayPort, OutboxRelayRunOnceProjection, OutboxRelayRunOnceRequest,
    OutboxRelayRuntimePort, RelayMetricsSnapshot, SharedOutboxRelayRuntimePort,
    TransactionalEventWriter, require_outbox_relay_policy,
};
pub use relay::{
    BrokerOnlyRecoveryTransport, OutboxRelay, RelayExecutionAdmission,
    publish_primary_with_checkpoint,
};
pub use retention::{
    DEFAULT_OUTBOX_RETENTION_BATCH_SIZE, OutboxPruneReport, OutboxRetention, OutboxRetentionConfig,
};
pub use rustok_outbox_ports::{
    MAX_RELAY_BATCH_SIZE, OutboxRetentionPort, OutboxRetentionProjection,
    SharedOutboxRetentionPort, relay_poll_delay,
};
pub use rustok_outbox_ports::{MAX_RELAY_CONCURRENCY, RelayConfig};
pub use rustok_outbox_storage::MAX_RETENTION_BATCH_SIZE as MAX_OUTBOX_RETENTION_BATCH_SIZE;
pub use rustok_outbox_storage::drain::verify_standalone_drain_in_tx;
pub use rustok_outbox_storage::{
    ContractEventWriteOnceError, OutboxConsumer, OutboxEventWriter, OutboxTransport, SysEvent,
    SysEvents, SysEventsMigration, TransactionalEventBus, entity, idempotency, migration,
    replay_audit, transactional, transport,
};

#[cfg(test)]
mod contract_tests;
