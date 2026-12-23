//! # RusToK Events Module
//!
//! Runtime registration adapter for the `rustok-events` capability.
//!
//! Event contracts and transport-facing types remain owned by
//! `rustok_events`. This small adapter exists because `rustok-core` already
//! consumes those contracts; keeping the runtime implementation in a separate
//! crate preserves the dependency direction and avoids a cycle.

#[cfg(feature = "profile-control")]
mod subscription_inventory;
#[cfg(feature = "profile-control")]
pub use subscription_inventory::{compose_required_consumer_groups, persistent_consumer_enabled};
mod backend_admission;
#[cfg(feature = "connector-settings")]
mod connector_settings;
pub mod module;
#[cfg(feature = "profile-control")]
pub mod readiness;
#[cfg(feature = "profile-control")]
pub mod worker_lifecycle;
pub use backend_admission::{BackendNotInstalled, EventModuleSelection};
#[cfg(feature = "profile-control")]
mod runtime_preparation;
#[cfg(feature = "connector-settings")]
pub use connector_settings::{
    IggyConnectorSettingsContext, IggyConnectorSettingsError, IggyConnectorSettingsService,
};
#[cfg(feature = "profile-control")]
pub use runtime_preparation::{
    DeliveryEffectContext, DeliveryEffects, MAX_EVENT_CHANNEL_CAPACITY, PreparedEventGraph,
    RuntimePreparation, RuntimePreparationError, RuntimeResource, prepare_event_graph,
};
#[cfg(feature = "connector-settings")]
pub use rustok_iggy::config::{IggyConfig, IggyMode};
#[cfg(feature = "connector-settings")]
pub use rustok_iggy_connector::{
    IggyConnectorConfigurationSnapshot, IggyConnectorControl, IggyConnectorControlError,
    IggyConnectorSettingsInput, IggyConnectorUpdateOutcome, SharedIggyConnectorControl,
};
mod profile;
pub use profile::EventDeliveryProfile;
mod journal_settings;
pub use journal_settings::IggyJournalSettings;
#[cfg(feature = "iggy-publisher")]
pub use journal_settings::{
    admit_iggy_publisher_route, check_iggy_publisher_readiness, iggy_journal_replication,
    journal_transport, verify_iggy_journal,
};

#[cfg(feature = "profile-read")]
pub mod event_delivery_settings;
#[cfg(feature = "profile-read")]
mod profile_read;
#[cfg(feature = "profile-read")]
pub use profile_read::{EventDeliverySettingsError, desired_profile};
#[cfg(feature = "profile-control")]
mod profile_control;
#[cfg(feature = "profile-control")]
pub use profile_control::{
    EventDeliveryConfiguration, ProfileChange, compact_retired_journal_completions,
    delivery_configuration, save_profile,
};

pub use module::EventsModule;

#[cfg(feature = "iggy-worker")]
mod contract_consumer;
#[cfg(feature = "iggy-worker")]
mod module_consumer;
#[cfg(feature = "iggy-worker")]
pub use contract_consumer::{
    ContractConsumer, ContractDecodeFailure, ContractDelivery, ContractEventDelivery,
    ContractPoison, NeutralPoisonError, NeutralPoisonPolicy, establish_neutral_poison_result,
    lookup_neutral_poison_receipt,
};
#[cfg(feature = "iggy-worker")]
pub use rustok_iggy_connector::migrations::{
    ConsumerPoisonClaimGuard, ConsumerPoisonIdentity, ConsumerPoisonReceipt,
    ConsumerPoisonReceiptError, ConsumerPoisonReceiptInspector, ConsumerPoisonReceiptState,
    ConsumerPoisonReceiptStore, ConsumerPoisonReceiptSummary, fence_owner_poison_claim,
};
#[cfg(feature = "iggy-worker")]
mod consumer_retry;
#[cfg(feature = "iggy-worker")]
pub use consumer_retry::{ConsumerRetryPolicy, DEFAULT_CONSUMER_IDLE_POLL_MS, consumer_idle_poll};
#[cfg(feature = "iggy-worker")]
pub mod event_dlq_duplicate_alert_observability;
#[cfg(feature = "iggy-worker")]
pub mod event_dlq_duplicate_alert_observer;
#[cfg(feature = "iggy-worker")]
pub mod iggy_module_delivery_worker;
#[cfg(feature = "iggy-worker")]
pub use iggy_module_delivery_worker::journal_module_delivery;
#[cfg(feature = "iggy-worker")]
pub use journal_settings::verify_outbox_drain_for_iggy;
#[cfg(feature = "outbox-worker")]
mod local_delivery;
#[cfg(feature = "outbox-worker")]
pub use local_delivery::{
    EventLocalDeliveryMetricsSnapshot, LocalEventDeliveryTransport,
    event_local_delivery_metrics_snapshot,
};
#[cfg(feature = "outbox-worker")]
pub mod outbox_relay_worker;
#[cfg(feature = "outbox-worker")]
pub use outbox_relay_worker::{local_outbox_relay, verify_local_outbox_resume};
#[cfg(any(feature = "outbox-worker", feature = "iggy-worker"))]
mod event_runtime;
#[cfg(feature = "receipt-retention")]
pub mod outbox_retention_worker;
#[cfg(any(feature = "outbox-worker", feature = "iggy-worker"))]
pub use event_runtime::EventRuntime;
#[cfg(feature = "profile-control")]
pub use event_runtime::legacy_iggy_relay;
#[cfg(feature = "iggy-worker")]
pub use event_runtime::{ContractConsumerSource, IggyConsumerRuntime};
/// Verified owner retirement evidence consumed by the profile-control API.
#[cfg(feature = "profile-control")]
pub type IggyRetirementPlan = (
    rustok_iggy::postgres_journal::PostgresJournalTransport,
    rustok_iggy::postgres_journal::JournalRetirement,
);
#[cfg(feature = "iggy-worker")]
pub use event_runtime::{
    ConsumerLoopExit, ConsumerOpenError, IggyTransportOpenError, close_iggy_transport,
    finish_iggy_consumer, open_iggy_consumer, open_iggy_transport,
    open_iggy_transport_with_cleanup_evidence, receive_delivery_until_stop,
    shutdown_unpublished_iggy,
};
#[cfg(all(feature = "iggy-worker", feature = "profile-read"))]
pub use event_runtime::{
    OfflineContractDrainObserver, OfflineOwnerRouteSettlement, OfflineSubscriptionSettlement,
};
#[cfg(all(feature = "iggy-worker", feature = "profile-read"))]
pub use rustok_iggy::IggyConfig as OfflineIggyConfig;
#[cfg(feature = "iggy-worker")]
pub use rustok_iggy::{
    DlqDuplicateAlertLevel, DlqDuplicateAlertRuntimeSnapshot, IggyTransport as IggyTransportHandle,
    postgres_journal::ReplicationConfig as IggyJournalReplicationConfig,
};
#[cfg(all(feature = "iggy-worker", feature = "profile-read"))]
pub use rustok_iggy::{IggyCutoverBoundary as OfflineContractBoundary, MODULE_BUILD_TOPIC};
/// Shared operation receipts are used regardless of the active delivery route.
#[cfg(feature = "owner-operation-receipts")]
pub mod owner_operation_receipts {
    pub use rustok_outbox_storage::idempotency::{
        Admission, Lease, OwnerOperationScope, admit, complete, fail, scoped_caller_idempotency_key,
    };
    /// Prepare the shared receipt schema for isolated owner fixtures or migrations.
    pub use rustok_outbox_storage::migration::prepare_owner_operation_receipt_schema;
}
#[cfg(feature = "receipt-retention")]
mod outbox_settings;
#[cfg(feature = "receipt-retention")]
pub use outbox_settings::{
    DlqSettings, OutboxRetentionSettings, RelayRetryPolicy, resolve_owner_receipt_retention,
};
#[cfg(feature = "outbox-worker")]
pub use outbox_settings::{resolve_outbox_relay_config, resolve_outbox_retention};

#[cfg(feature = "outbox-publisher")]
mod outbox_intake;
#[cfg(feature = "outbox-publisher")]
pub use outbox_intake::OutboxIntakeSource;

/// Operator API for the Outbox backend; callers admit the active Events
/// route and provide trusted request authority. No Outbox entity is exposed.
#[cfg(feature = "outbox-worker")]
pub mod outbox_dlq {
    pub use rustok_outbox::dlq::{
        DlqEvent, DlqFilter, DlqPage, DlqReplayAuthority, DlqReplayRequest, list_failed_events,
        replay_dlq,
    };
}

#[cfg(feature = "outbox-worker")]
mod outbox_metrics;
#[cfg(feature = "outbox-worker")]
pub use outbox_metrics::OutboxMetricsScrape;

#[cfg(feature = "outbox-publisher")]
mod observation;
#[cfg(feature = "outbox-publisher")]
pub use observation::{
    OutboxQueueCounts, OutboxQueueObserver, OutboxQueueSnapshot, TenantOutboxCounters,
};

#[cfg(any(feature = "outbox-publisher", feature = "iggy-publisher"))]
mod publisher;
#[cfg(any(feature = "outbox-publisher", feature = "iggy-publisher"))]
pub use publisher::{
    DatabaseEventWriter, database_publisher, database_transport, registry_database_transport,
    runtime_publisher, verify_installation_publisher_profile,
};

#[cfg(feature = "outbox-publisher")]
pub use publisher::outbox_database_transport;

#[cfg(test)]
mod tests;

#[cfg(test)]
mod contract_tests;
