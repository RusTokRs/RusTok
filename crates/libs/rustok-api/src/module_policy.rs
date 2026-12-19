//! Browser-safe effective module-policy projections.
//!
//! The modules owner keeps the full policy evidence private. These values
//! carry the revisioned availability decision and stable denial taxonomy that
//! operator clients need without exposing resolver internals or capability
//! grant contents.

use serde::{Deserialize, Serialize};

/// One browser-safe effective-policy snapshot for the authenticated tenant.
#[derive(Clone, Debug, Deserialize, Serialize, PartialEq, Eq)]
pub struct ModuleEffectivePolicyView {
    #[serde(rename = "policyRevision")]
    pub policy_revision: String,
    pub decisions: Vec<ModuleEffectivePolicyDecisionView>,
}

impl ModuleEffectivePolicyView {
    /// Returns the enabled module identities from this exact owner decision.
    ///
    /// Decisions are emitted in canonical module-slug order by the owner.
    pub fn enabled_module_slugs(&self) -> Vec<String> {
        self.decisions
            .iter()
            .filter(|decision| decision.enabled)
            .map(|decision| decision.module_slug.clone())
            .collect()
    }
}

/// Browser-safe availability result for one module under a policy revision.
#[derive(Clone, Debug, Deserialize, Serialize, PartialEq, Eq)]
pub struct ModuleEffectivePolicyDecisionView {
    #[serde(rename = "moduleSlug")]
    pub module_slug: String,
    pub enabled: bool,
    /// Why this module was selected (or left unselected) in the same snapshot.
    #[serde(rename = "selectionSource")]
    pub selection_source: ModuleEffectivePolicySelectionSource,
    #[serde(rename = "policyRevision")]
    pub policy_revision: String,
    #[serde(rename = "denialReasons")]
    pub denial_reasons: Vec<ModuleEffectivePolicyDenialReasonView>,
}

/// Public classification of the owner's effective-policy inputs, without raw facts.
#[derive(Clone, Copy, Debug, Deserialize, Serialize, PartialEq, Eq)]
#[serde(rename_all = "kebab-case")]
pub enum ModuleEffectivePolicySelectionSource {
    CoreDefault,
    TenantOverride,
    ManifestDefault,
    PolicyDependency,
    Disabled,
}

impl ModuleEffectivePolicySelectionSource {
    pub const fn code(self) -> &'static str {
        match self {
            Self::CoreDefault => "core-default",
            Self::TenantOverride => "tenant-override",
            Self::ManifestDefault => "manifest-default",
            Self::PolicyDependency => "policy-dependency",
            Self::Disabled => "disabled",
        }
    }
}

/// Stable, redacted explanation for why a module is unavailable.
#[derive(Clone, Debug, Deserialize, Serialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case", tag = "kind")]
pub enum ModuleEffectivePolicyDenialReasonView {
    UnknownModule,
    NotSelected,
    TenantDisabled,
    ArtifactInstallationUnavailable,
    CapabilityPolicyUnavailable,
    ExecutorUnavailable,
    DependencyUnavailable {
        #[serde(rename = "moduleSlug")]
        module_slug: String,
    },
    DependencyVersionMismatch {
        #[serde(rename = "moduleSlug")]
        module_slug: String,
    },
    CoRequisiteUnavailable {
        #[serde(rename = "moduleSlug")]
        module_slug: String,
    },
    CoRequisiteVersionMismatch {
        #[serde(rename = "moduleSlug")]
        module_slug: String,
    },
    RegistryReleaseUnavailable,
    SecurityStateUnavailable,
    Quarantined,
    Revoked,
    ChannelInactive,
    ChannelBindingUnavailable,
    ChannelDisabled,
    MaintenanceActive,
}

impl ModuleEffectivePolicyDenialReasonView {
    pub const fn code(&self) -> &'static str {
        match self {
            Self::UnknownModule => "unknown_module",
            Self::NotSelected => "not_selected",
            Self::TenantDisabled => "tenant_disabled",
            Self::ArtifactInstallationUnavailable => "artifact_installation_unavailable",
            Self::CapabilityPolicyUnavailable => "capability_policy_unavailable",
            Self::ExecutorUnavailable => "executor_unavailable",
            Self::DependencyUnavailable { .. } => "dependency_unavailable",
            Self::DependencyVersionMismatch { .. } => "dependency_version_mismatch",
            Self::CoRequisiteUnavailable { .. } => "co_requisite_unavailable",
            Self::CoRequisiteVersionMismatch { .. } => "co_requisite_version_mismatch",
            Self::RegistryReleaseUnavailable => "registry_release_unavailable",
            Self::SecurityStateUnavailable => "security_state_unavailable",
            Self::Quarantined => "quarantined",
            Self::Revoked => "revoked",
            Self::ChannelInactive => "channel_inactive",
            Self::ChannelBindingUnavailable => "channel_binding_unavailable",
            Self::ChannelDisabled => "channel_disabled",
            Self::MaintenanceActive => "maintenance_active",
        }
    }

    pub fn related_module_slug(&self) -> Option<&str> {
        match self {
            Self::DependencyUnavailable { module_slug }
            | Self::DependencyVersionMismatch { module_slug }
            | Self::CoRequisiteUnavailable { module_slug }
            | Self::CoRequisiteVersionMismatch { module_slug } => Some(module_slug),
            _ => None,
        }
    }
}

/// Host-composed read boundary for the browser-safe effective-policy decision.
///
/// The module owner retains policy semantics and private facts. Hosts supply
/// their active composition inputs through one implementation of this port;
/// operator transports never rebuild effective availability from tenant rows.
#[async_trait::async_trait]
pub trait ModuleEffectivePolicyReader: Send + Sync {
    async fn resolve(
        &self,
        tenant_id: uuid::Uuid,
    ) -> Result<ModuleEffectivePolicyView, ModuleEffectivePolicyReaderError>;
}

/// Stable host-port failure for an unavailable effective-policy projection.
#[derive(Clone, Copy, Debug, thiserror::Error, PartialEq, Eq)]
pub enum ModuleEffectivePolicyReaderError {
    #[error("effective module policy is unavailable")]
    Unavailable,
}

/// A host-composed effective-policy reader shared with internal transports.
#[derive(Clone)]
pub struct SharedModuleEffectivePolicyReader(pub std::sync::Arc<dyn ModuleEffectivePolicyReader>);

/// Selection and inherited intent from one verified active composition.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ActiveModuleIntegrationProfile {
    pub ai_selected: bool,
    pub owner_selected: bool,
    pub retired_selected: bool,
    pub default_enabled: Option<bool>,
}

/// Point-in-time Modules owner read. Tenant policy and operation authorization
/// remain separate; this read is not a fence for a later effect.
#[async_trait::async_trait]
pub trait ActiveModuleCompositionReader: Send + Sync {
    async fn integration_profile(
        &self,
        owner_slug: &str,
        retired_slug: &str,
        default_key: &str,
    ) -> Result<ActiveModuleIntegrationProfile, crate::PortError>;
}

#[derive(Clone)]
pub struct SharedActiveModuleCompositionReader(
    pub std::sync::Arc<dyn ActiveModuleCompositionReader>,
);

#[cfg(test)]
mod tests {
    use super::{
        ModuleEffectivePolicyDecisionView, ModuleEffectivePolicyDenialReasonView,
        ModuleEffectivePolicyView,
    };

    #[test]
    fn policy_view_serializes_owner_selection_source() {
        let view = ModuleEffectivePolicyView {
            policy_revision: "sha256:policy".to_string(),
            decisions: vec![ModuleEffectivePolicyDecisionView {
                module_slug: "product".to_string(),
                enabled: false,
                selection_source: super::ModuleEffectivePolicySelectionSource::ManifestDefault,
                policy_revision: "sha256:policy".to_string(),
                denial_reasons: vec![
                    ModuleEffectivePolicyDenialReasonView::CoRequisiteUnavailable {
                        module_slug: "inventory".to_string(),
                    },
                ],
            }],
        };

        let encoded = serde_json::to_value(&view).expect("policy view serializes");
        assert_eq!(encoded["policyRevision"], "sha256:policy");
        assert_eq!(encoded["decisions"][0]["moduleSlug"], "product");
        assert!(encoded["decisions"][0].get("facts").is_none());
        assert_eq!(
            encoded["decisions"][0]["selectionSource"],
            "manifest-default"
        );
        assert_eq!(
            encoded["decisions"][0]["denialReasons"][0]["kind"],
            "co_requisite_unavailable"
        );
        assert_eq!(
            encoded["decisions"][0]["denialReasons"][0]["moduleSlug"],
            "inventory"
        );
        assert!(view.enabled_module_slugs().is_empty());
    }

    #[test]
    fn denial_reason_exposes_a_stable_code_and_related_module() {
        let reason = ModuleEffectivePolicyDenialReasonView::DependencyUnavailable {
            module_slug: "taxonomy".to_string(),
        };

        assert_eq!(reason.code(), "dependency_unavailable");
        assert_eq!(reason.related_module_slug(), Some("taxonomy"));
    }
}
