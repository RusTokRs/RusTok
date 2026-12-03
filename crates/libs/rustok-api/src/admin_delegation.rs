use std::sync::Arc;
use std::time::Duration;

use crate::{AuthContext, Permission, PortError};

/// Host authority for handing one tenant-wide permission to a selected owner.
/// The implementation revalidates the original request credential and module policy.
#[async_trait::async_trait]
pub trait AdminDelegationAuthority: Send + Sync {
    async fn authorize(
        &self,
        auth: &AuthContext,
        module: &str,
        permission: Permission,
    ) -> Result<Duration, PortError>;
}

#[derive(Clone)]
pub struct AdminDelegation(pub Arc<dyn AdminDelegationAuthority>);
