//! Consumer contracts for the RBAC owner’s platform and native permission decisions.

#[cfg(feature = "embedded")]
pub mod embedded;

mod native_decision;
pub use native_decision::{NativePermissionDecisionHandle, NativePermissionDecisionPort};

mod native_key;
pub use native_key::{InvalidNativePermissionKey, NativePermissionKey};

use async_trait::async_trait;
use serde::{Deserialize, Serialize};

pub use rustok_api::{PortActor, PortActorKind, PortContext, PortError, PortErrorKind};

/// Transport-neutral request for checking effective permission claims.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct RbacPermissionCheckRequest {
    pub permissions: Vec<String>,
    pub mode: RbacPermissionCheckMode,
}

/// Evaluation strategy for a permission check request.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum RbacPermissionCheckMode {
    Any,
    All,
}

/// Transport-neutral response for permission check consumers.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct RbacPermissionCheckResponse {
    pub allowed: bool,
    pub matched_permissions: Vec<String>,
    pub missing_permissions: Vec<String>,
    pub reason: Option<String>,
}

/// Transport-neutral owner boundary for RBAC permission decisions.
/// Context must be supplied by a trusted host after current actor admission;
/// claims are the credential- and module-policy-narrowed permission ceiling,
/// not caller assertions or role names. An empty ceiling grants nothing.
#[async_trait]
pub trait RbacPermissionDecisionPort: Send + Sync {
    async fn check_permissions(
        &self,
        context: PortContext,
        request: RbacPermissionCheckRequest,
    ) -> Result<RbacPermissionCheckResponse, PortError>;
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;

    #[test]
    fn v1_request_preserves_wire_names() {
        for (mode, wire) in [
            (RbacPermissionCheckMode::Any, "any"),
            (RbacPermissionCheckMode::All, "all"),
        ] {
            let request = RbacPermissionCheckRequest {
                permissions: vec!["pages:read".into()],
                mode,
            };
            let value = json!({"permissions": ["pages:read"], "mode": wire});
            assert_eq!(serde_json::to_value(&request).unwrap(), value);
            assert_eq!(
                serde_json::from_value::<RbacPermissionCheckRequest>(value).unwrap(),
                request
            );
        }
    }

    #[test]
    fn v1_response_preserves_wire_names() {
        let value = json!({
            "allowed": false,
            "matched_permissions": [],
            "missing_permissions": ["pages:read"],
            "reason": "permission_denied"
        });
        let response = RbacPermissionCheckResponse {
            allowed: false,
            matched_permissions: vec![],
            missing_permissions: vec!["pages:read".into()],
            reason: Some("permission_denied".into()),
        };
        assert_eq!(serde_json::to_value(&response).unwrap(), value);
        assert_eq!(
            serde_json::from_value::<RbacPermissionCheckResponse>(value).unwrap(),
            response
        );
    }
}
