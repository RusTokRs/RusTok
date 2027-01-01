//! Trusted in-process composition of the native SQL delivery capabilities.

use crate::{
    OutboxRetentionConfig, RelayConfig, SharedOutboxRelayRuntimePort, SharedOutboxRetentionPort,
};
use rustok_api::PortError;
use std::sync::Arc;

/// Canonical local route; persisted delivery checkpoints depend on this identity.
pub const LOCAL_OUTBOX_ROUTE: &str = "server-local";

/// Construction evidence, not a durable admission or a remote capability.
pub struct LocalRelayRuntime {
    pub route: String,
    pub policy: RelayConfig,
    pub relay: SharedOutboxRelayRuntimePort,
}

impl LocalRelayRuntime {
    pub fn into_selected(
        self,
        policy: &RelayConfig,
    ) -> Result<SharedOutboxRelayRuntimePort, PortError> {
        policy.validate()?;
        if self.route != LOCAL_OUTBOX_ROUTE || &self.policy != policy {
            return Err(PortError::conflict(
                "outbox.local_relay_mismatch",
                "local relay construction does not match the admitted route and policy",
            ));
        }
        Ok(self.relay)
    }
}

/// Synchronous native composition boundary. The selected host passes its own
/// database and acknowledged target. Implementations may allocate handles,
/// but must not admit, start workers, open brokers or perform SQL.
pub trait OutboxRuntimeFactory: Send + Sync {
    type Database: Sync;
    type Target: ?Sized + Send + Sync;
    fn local_relay(
        &self,
        db: &Self::Database,
        target: Arc<Self::Target>,
        policy: &RelayConfig,
    ) -> Result<LocalRelayRuntime, PortError>;

    fn retention(
        &self,
        db: &Self::Database,
        policy: OutboxRetentionConfig,
    ) -> Result<SharedOutboxRetentionPort, PortError>;
}

pub type SharedOutboxRuntimeFactory<D, T> = Arc<dyn OutboxRuntimeFactory<Database = D, Target = T>>;
