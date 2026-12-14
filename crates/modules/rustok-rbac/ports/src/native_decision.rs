use std::sync::Arc;

use async_trait::async_trait;

use crate::{NativePermissionKey, PortError};

/// Point-in-time decision for a trusted native module. The host obtains the
/// actor and tenant from the current authenticated request. The consumer
/// supplies only a canonical key, not a subject, role, claims, or tenant.
///
/// An error is a denial boundary, not permission to fall back to another
/// vocabulary. A positive decision does not fence a later write.
#[async_trait]
pub trait NativePermissionDecisionPort: Send + Sync {
    async fn allows(&self, permission: &NativePermissionKey) -> Result<bool, PortError>;
}

/// Registered by the host and discoverable as typed runtime data.
///
/// A native consumer needs only this package:
///
/// ```no_run
/// use rustok_rbac_ports::{NativePermissionDecisionHandle, NativePermissionKey, PortError};
///
/// async fn may_approve(port: &NativePermissionDecisionHandle) -> Result<bool, PortError> {
///     let key: NativePermissionKey = "native:partner_reports:approve".parse().unwrap();
///     port.0.allows(&key).await
/// }
/// ```
#[derive(Clone)]
pub struct NativePermissionDecisionHandle(pub Arc<dyn NativePermissionDecisionPort>);
