//! Browser-safe projections for static module lifecycle state and recovery.
//!
//! The module owner deliberately omits internal override and trace evidence
//! from this contract. GraphQL and native adapters expose this same bounded
//! recovery surface to operator clients.

use std::sync::Arc;

use async_trait::async_trait;
use serde::{Deserialize, Serialize};
use serde_json::Value;
use uuid::Uuid;

use crate::ports::PortError;

/// Current explicit static-module lifecycle state in one tenant.
///
/// This is a bounded operator projection: the underlying lifecycle aggregate,
/// command receipt, and hook evidence remain owner-private.
#[derive(Clone, Debug, Deserialize, Serialize, PartialEq, Eq)]
pub struct StaticTenantModuleView {
    #[serde(rename = "moduleSlug")]
    pub module_slug: String,
    /// Effective enablement: the recorded tenant intent, or the platform
    /// default when no intent is recorded. Resolved by the control-plane
    /// owner; transports must not re-derive it.
    pub enabled: bool,
    /// Canonical JSON encoding of the owner-normalized settings object.
    pub settings: String,
    pub revision: i64,
}

/// Host-composed operator read of an exact static module settings snapshot.
/// The host admits the authenticated actor before accessing the settings owner.
#[cfg(feature = "server")]
#[async_trait]
pub trait StaticModuleSettingsAdminReader: Send + Sync {
    async fn read(
        &self,
        tenant: &crate::TenantContext,
        auth: &crate::AuthContext,
        module_slug: &str,
    ) -> Result<StaticTenantModuleView, PortError>;
}

#[cfg(feature = "server")]
#[derive(Clone)]
pub struct SharedStaticModuleSettingsAdminReader(pub Arc<dyn StaticModuleSettingsAdminReader>);

/// Normalized static settings state for one exact tenant/module scope.
///
/// Settings remain readable to trusted consumers while the module is unavailable.
/// The presence of settings does not establish availability.
#[derive(Clone, Debug, PartialEq)]
pub struct StaticModuleSettingsSnapshot {
    /// The runtime projection applies a tenant grant denial before the
    /// recorded tri-state enablement intent. `None` inherits the platform default.
    /// Resolve full availability through the Modules policy reader.
    pub enabled: Option<bool>,
    pub settings: Value,
}

/// Feature configuration after checking the exact grant. Module admission and
/// recorded enablement intent are separate decisions. A denied configuration
/// must never be interpreted as an absent override with permissive defaults.
#[derive(Debug, Clone, PartialEq)]
pub enum StaticModuleSettingsGrant {
    Absent,
    Denied,
    Granted(Value),
}

/// Owner port for reading static module settings.
///
/// The platform module-control-plane owns the persistence boundary; consumers receive
/// only this typed seam and never read `tenant_modules` directly.
#[async_trait]
pub trait StaticModuleSettingsReader: Send + Sync {
    async fn settings(
        &self,
        tenant_id: Uuid,
        module_slug: &str,
    ) -> Result<Option<StaticModuleSettingsSnapshot>, PortError>;

    /// Read feature settings independently of lifecycle intent. Providers that
    /// only know effective enablement cannot safely infer a grant.
    async fn granted_settings(
        &self,
        _tenant_id: Uuid,
        _module_slug: &str,
    ) -> Result<StaticModuleSettingsGrant, PortError> {
        Err(PortError::unavailable(
            "modules.static_grant_unavailable",
            "Exact module grant is unavailable",
        ))
    }
}

/// Shared owner-composed static settings reader published through the runtime extension registry.
#[derive(Clone)]
pub struct SharedStaticModuleSettingsReader(pub Arc<dyn StaticModuleSettingsReader>);

impl std::fmt::Debug for SharedStaticModuleSettingsReader {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("SharedStaticModuleSettingsReader").finish()
    }
}

impl SharedStaticModuleSettingsReader {
    pub async fn settings(
        &self,
        tenant_id: Uuid,
        module_slug: &str,
    ) -> Result<Option<StaticModuleSettingsSnapshot>, PortError> {
        self.0.settings(tenant_id, module_slug).await
    }

    pub async fn granted_settings(
        &self,
        tenant_id: Uuid,
        module_slug: &str,
    ) -> Result<StaticModuleSettingsGrant, PortError> {
        self.0.granted_settings(tenant_id, module_slug).await
    }
}

/// Recovery facts for one tenant-scoped failed static-module operation.
#[derive(Clone, Debug, Deserialize, Serialize, PartialEq, Eq)]
pub struct ModuleOperationRecoveryPlanView {
    #[serde(rename = "operationId")]
    pub operation_id: String,
    #[serde(rename = "tenantId")]
    pub tenant_id: String,
    #[serde(rename = "moduleSlug")]
    pub module_slug: String,
    #[serde(rename = "requestedEnabled")]
    pub requested_enabled: bool,
    #[serde(rename = "previousEffectiveEnabled")]
    pub previous_effective_enabled: bool,
    pub status: String,
    pub issue: String,
    pub retryable: bool,
    #[serde(rename = "recommendedAction")]
    pub recommended_action: String,
    #[serde(rename = "correlationId")]
    pub correlation_id: Option<String>,
    #[serde(rename = "requestedBy")]
    pub requested_by: Option<String>,
    #[serde(rename = "errorMessage")]
    pub error_message: Option<String>,
}

#[cfg(test)]
mod tests {
    use super::{ModuleOperationRecoveryPlanView, StaticTenantModuleView};

    #[test]
    fn static_lifecycle_view_uses_the_graphql_field_contract() {
        let view = StaticTenantModuleView {
            module_slug: "forum".to_string(),
            enabled: true,
            settings: r#"{\"visibility\":\"public\"}"#.to_string(),
            revision: 4,
        };

        let encoded = serde_json::to_value(view)
            .expect("static lifecycle view serializes: invariant validated at startup");
        assert_eq!(encoded["moduleSlug"], "forum");
        assert_eq!(encoded["settings"], r#"{\"visibility\":\"public\"}"#);
        assert_eq!(encoded["revision"], 4);
    }

    #[test]
    fn recovery_view_uses_the_graphql_field_contract() {
        let plan = ModuleOperationRecoveryPlanView {
            operation_id: "11111111-1111-1111-1111-111111111111".to_string(),
            tenant_id: "22222222-2222-2222-2222-222222222222".to_string(),
            module_slug: "forum".to_string(),
            requested_enabled: true,
            previous_effective_enabled: false,
            status: "failed".to_string(),
            issue: "post_hook_failed".to_string(),
            retryable: true,
            recommended_action: "retry_post_hook".to_string(),
            correlation_id: Some("correlation".to_string()),
            requested_by: Some("operator".to_string()),
            error_message: Some("hook failed".to_string()),
        };

        let encoded = serde_json::to_value(plan).expect("recovery view serializes");
        assert_eq!(
            encoded["operationId"],
            "11111111-1111-1111-1111-111111111111"
        );
        assert_eq!(encoded["recommendedAction"], "retry_post_hook");
        assert!(encoded.get("traceId").is_none());
    }
}
