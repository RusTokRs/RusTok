use std::sync::Arc;

use rustok_api::{HostRuntimeContext, PortError};
use rustok_notifications_ports::NotificationInboxReconciliationInspectPort;

/// Deferred construction seam for the Notifications reconciliation inspection port.
///
/// Registration happens before DB-backed owner services exist. The executable host supplies the
/// immutable runtime context later, after all module runtime capabilities have been materialized.
pub trait NotificationInboxReconciliationInspectPortFactory: Send + Sync {
    fn build(
        &self,
        host: &HostRuntimeContext,
    ) -> Result<Arc<dyn NotificationInboxReconciliationInspectPort>, PortError>;
}
