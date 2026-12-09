//! # RusToK Events Module
//!
//! Runtime registration adapter for the `rustok-events` capability.
//!
//! Event contracts and transport-facing types remain owned by
//! `rustok_events`. This small adapter exists because `rustok-core` already
//! consumes those contracts; keeping the runtime implementation in a separate
//! crate preserves the dependency direction and avoids a cycle.

pub mod module;
mod profile;
pub use profile::EventDeliveryProfile;

#[cfg(feature = "profile-control")]
pub mod event_delivery_settings;
#[cfg(feature = "profile-control")]
mod profile_control;
#[cfg(feature = "profile-control")]
pub use profile_control::{
    EventDeliverySettingsError, ProfileChange, desired_profile, save_profile,
    verify_outbox_drain_for_iggy,
};

pub use module::EventsModule;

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
    runtime_publisher,
};

#[cfg(feature = "outbox-publisher")]
pub use publisher::outbox_database_transport;

#[cfg(test)]
mod tests;

#[cfg(test)]
mod contract_tests;
