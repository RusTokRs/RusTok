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

/// Minimal projection for comparing a protected document with a fresh owner
/// observation. The binding is document/tenant-specific and includes durable
/// policy continuity, not just the current set of enabled modules. Neither
/// the binding nor the slugs authorize a read or a command.
#[derive(Clone, Debug, Deserialize, Serialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct ModuleDocumentPolicyProjection {
    binding: String,
    enabled_module_slugs: Vec<String>,
}

impl ModuleDocumentPolicyProjection {
    pub fn valid_nonce(nonce: &str) -> bool {
        !nonce.is_empty() && nonce.len() <= 256
    }

    /// Construct from one coherent, uncached owner observation. The opaque
    /// continuity input must include the durable owner observations bracketing
    /// this exact view (including changes that restore identical decisions).
    /// It is hashed here, never included in the browser DTO.
    pub fn from_owner_observation(
        tenant_id: uuid::Uuid,
        nonce: &str,
        policy: &ModuleEffectivePolicyView,
        continuity: &[u8],
    ) -> Option<Self> {
        use sha2::{Digest, Sha256};

        if tenant_id.is_nil()
            || !Self::valid_nonce(nonce)
            || policy.policy_revision.is_empty()
            || continuity.is_empty()
            || policy.decisions.iter().any(|decision| {
                !crate::is_valid_module_slug(&decision.module_slug)
                    || decision.policy_revision != policy.policy_revision
            })
        {
            return None;
        }
        let mut identities: Vec<_> = policy.decisions.iter().map(|d| &d.module_slug).collect();
        identities.sort_unstable();
        if identities.windows(2).any(|pair| pair[0] == pair[1]) {
            return None;
        }
        let mut enabled_module_slugs = policy.enabled_module_slugs();
        enabled_module_slugs.sort_unstable();
        let data = serde_json::to_vec(&(
            tenant_id,
            nonce,
            &policy.policy_revision,
            continuity,
            &enabled_module_slugs,
        ))
        .ok()?;
        let mut digest = Sha256::new();
        digest.update(b"rustok/modules/document-policy\0");
        digest.update(data);
        Some(Self {
            binding: hex::encode(digest.finalize()),
            enabled_module_slugs,
        })
    }

    pub fn binding(&self) -> &str {
        &self.binding
    }

    pub fn enabled_module_slugs(&self) -> &[String] {
        &self.enabled_module_slugs
    }

    /// Compare a fresh response against the original marker, rejecting
    /// malformed responses. Only use after independent Auth admission.
    pub fn matches_binding(&self, expected: &str) -> bool {
        expected.len() == 64
            && expected
                .bytes()
                .all(|b| matches!(b, b'0'..=b'9' | b'a'..=b'f'))
            && self.binding == expected
            && self
                .enabled_module_slugs
                .iter()
                .all(|slug| crate::is_valid_module_slug(slug))
            && self
                .enabled_module_slugs
                .windows(2)
                .all(|pair| pair[0] < pair[1])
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
    TenantGrantDenied,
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
            Self::TenantGrantDenied => "tenant_grant_denied",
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

    /// Independently observe document continuity for the authenticated tenant.
    /// Cached projections or providers without durable continuity must refuse;
    /// the ordinary operator/navigation view is not sufficient evidence.
    async fn resolve_document_policy(
        &self,
        _tenant_id: uuid::Uuid,
        _nonce: &str,
    ) -> Result<ModuleDocumentPolicyProjection, ModuleEffectivePolicyReaderError> {
        Err(ModuleEffectivePolicyReaderError::Unavailable)
    }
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

#[cfg(feature = "server")]
impl SharedModuleEffectivePolicyReader {
    /// Read the host's current decision for request admission. A write that
    /// requires a transaction-held fence must still acquire it at commit.
    pub async fn is_enabled(
        &self,
        tenant_id: uuid::Uuid,
        module_slug: &str,
    ) -> Result<bool, ModuleEffectivePolicyReaderError> {
        self.all_enabled(tenant_id, &[module_slug]).await
    }

    /// Evaluate the complete operation against one live observation. Never
    /// combine two per-module reads from different policy revisions.
    pub async fn all_enabled_for(
        &self,
        request: &crate::RequestContext,
        modules: &[&str],
    ) -> Result<bool, ModuleEffectivePolicyReaderError> {
        self.all_enabled(request.tenant_id, modules).await
    }

    async fn all_enabled(
        &self,
        tenant_id: uuid::Uuid,
        modules: &[&str],
    ) -> Result<bool, ModuleEffectivePolicyReaderError> {
        if tenant_id.is_nil() || modules.is_empty() {
            return Ok(false);
        }
        let policy =
            tokio::time::timeout(std::time::Duration::from_secs(2), self.0.resolve(tenant_id))
                .await
                .map_err(|_| ModuleEffectivePolicyReaderError::Unavailable)??;
        Ok(modules.iter().all(|slug| {
            let mut matches = policy
                .decisions
                .iter()
                .filter(|row| row.module_slug == *slug);
            matches.next().is_some_and(|row| row.enabled) && matches.next().is_none()
        }))
    }
}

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

    fn document_policy() -> ModuleEffectivePolicyView {
        let decision = |slug: &str, enabled| ModuleEffectivePolicyDecisionView {
            module_slug: slug.to_owned(),
            enabled,
            selection_source: super::ModuleEffectivePolicySelectionSource::ManifestDefault,
            policy_revision: "owner-revision".to_owned(),
            denial_reasons: if enabled {
                vec![]
            } else {
                vec![ModuleEffectivePolicyDenialReasonView::TenantDisabled]
            },
        };
        ModuleEffectivePolicyView {
            policy_revision: "owner-revision".to_owned(),
            decisions: vec![
                decision("search", true),
                decision("secret_disabled", false),
                decision("auth", true),
            ],
        }
    }

    #[test]
    fn document_projection_binds_exact_owner_revision_and_minimizes_disclosure() {
        use super::ModuleDocumentPolicyProjection as Projection;
        let tenant = uuid::Uuid::new_v4();
        let mut policy = document_policy();
        let first =
            Projection::from_owner_observation(tenant, "nonce", &policy, b"durable-1").unwrap();
        assert_eq!(first.enabled_module_slugs(), &["auth", "search"]);
        assert!(first.matches_binding(first.binding()));
        let wire = serde_json::to_string(&first).unwrap();
        assert!(!wire.contains("owner-revision"));
        assert!(!wire.contains("durable-1"));
        assert!(!wire.contains("secret_disabled"));
        assert!(!wire.contains("tenant_disabled"));
        assert!(!wire.contains(&tenant.to_string()));
        assert!(!wire.contains("nonce"));
        assert_eq!(serde_json::from_str::<Projection>(&wire).unwrap(), first);

        policy.decisions.reverse();
        assert_eq!(
            Projection::from_owner_observation(tenant, "nonce", &policy, b"durable-1").unwrap(),
            first
        );
        for changed in [
            Projection::from_owner_observation(tenant, "nonce", &policy, b"durable-3"),
            Projection::from_owner_observation(tenant, "other-nonce", &policy, b"durable-1"),
            Projection::from_owner_observation(
                uuid::Uuid::new_v4(),
                "nonce",
                &policy,
                b"durable-1",
            ),
        ] {
            let changed = changed.unwrap();
            assert_eq!(changed.enabled_module_slugs(), first.enabled_module_slugs());
            assert!(!changed.matches_binding(first.binding()));
        }
        // The view revision may change even if the enabled set stays the same.
        policy.policy_revision = "new-revision".to_owned();
        for decision in &mut policy.decisions {
            decision.policy_revision = policy.policy_revision.clone();
        }
        assert!(
            !Projection::from_owner_observation(tenant, "nonce", &policy, b"durable-1")
                .unwrap()
                .matches_binding(first.binding())
        );
        policy.decisions[0].enabled = false;
        assert!(
            !Projection::from_owner_observation(tenant, "nonce", &policy, b"durable-1")
                .unwrap()
                .matches_binding(first.binding())
        );
    }

    #[test]
    fn document_projection_refuses_incomplete_observations_and_malformed_wire() {
        use super::ModuleDocumentPolicyProjection as Projection;
        let tenant = uuid::Uuid::new_v4();
        let mut policy = document_policy();
        assert!(
            Projection::from_owner_observation(uuid::Uuid::nil(), "nonce", &policy, b"1").is_none()
        );
        assert!(Projection::from_owner_observation(tenant, "", &policy, b"1").is_none());
        assert!(
            Projection::from_owner_observation(tenant, &"x".repeat(257), &policy, b"1").is_none()
        );
        assert!(Projection::from_owner_observation(tenant, "nonce", &policy, b"").is_none());
        let valid = Projection::from_owner_observation(tenant, "nonce", &policy, b"1").unwrap();
        for invalid in ["", "abc", &"F".repeat(64)] {
            assert!(!valid.matches_binding(invalid));
        }
        for slugs in [
            vec!["search", "auth"],
            vec!["auth", "auth"],
            vec!["bad slug"],
        ] {
            let invalid: Projection = serde_json::from_value(serde_json::json!({
                "binding": valid.binding(), "enabledModuleSlugs": slugs
            }))
            .unwrap();
            assert!(!invalid.matches_binding(valid.binding()));
        }
        policy.decisions[0].policy_revision = "other".into();
        assert!(Projection::from_owner_observation(tenant, "nonce", &policy, b"1").is_none());
        policy.decisions[0].policy_revision = policy.policy_revision.clone();
        policy.decisions.push(policy.decisions[0].clone());
        assert!(Projection::from_owner_observation(tenant, "nonce", &policy, b"1").is_none());
        policy.decisions.pop();
        policy.decisions[0].module_slug = "not valid".into();
        assert!(Projection::from_owner_observation(tenant, "nonce", &policy, b"1").is_none());
    }

    #[tokio::test]
    async fn ordinary_policy_provider_cannot_claim_document_continuity() {
        struct OrdinaryProvider;
        #[async_trait::async_trait]
        impl super::ModuleEffectivePolicyReader for OrdinaryProvider {
            async fn resolve(
                &self,
                _: uuid::Uuid,
            ) -> Result<ModuleEffectivePolicyView, super::ModuleEffectivePolicyReaderError>
            {
                Ok(document_policy())
            }
        }
        use super::ModuleEffectivePolicyReader;
        let tenant = uuid::Uuid::new_v4();
        assert!(OrdinaryProvider.resolve(tenant).await.is_ok());
        assert_eq!(
            OrdinaryProvider
                .resolve_document_policy(tenant, "nonce")
                .await,
            Err(super::ModuleEffectivePolicyReaderError::Unavailable)
        );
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
