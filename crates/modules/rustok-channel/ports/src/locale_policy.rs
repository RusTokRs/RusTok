//! Revisioned Channel publication language policy; Tenant owns the allowed set.
use async_trait::async_trait;
use rustok_api::{PortContext, PortError, TenantLocale};
use serde::{Deserialize, Serialize};
use std::{collections::HashSet, sync::Arc};
use uuid::Uuid;

pub const CHANNEL_LOCALE_POLICY_KEY: &str = "channel_locale_policy";
pub const CHANNEL_LOCALE_POLICY_READ_CLAIM: &str = "channel:locale_policy:read";
pub const CHANNEL_LOCALE_POLICY_WRITE_CLAIM: &str = "channel:locale_policy:write";
pub const MAX_CHANNEL_LOCALES: usize = 128;

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ChannelLocalePolicy {
    pub locales: Vec<TenantLocale>,
    pub default_locale: TenantLocale,
}
impl ChannelLocalePolicy {
    pub fn validate(&self) -> Result<(), PortError> {
        let unique: HashSet<_> = self.locales.iter().collect();
        if self.locales.is_empty()
            || self.locales.len() > MAX_CHANNEL_LOCALES
            || unique.len() != self.locales.len()
            || !unique.contains(&self.default_locale)
        {
            return Err(PortError::validation(
                "channel.locale_policy_invalid",
                "Choose a nonempty unique locale set with an included default",
            ));
        }
        Ok(())
    }
    pub fn validate_subset(&self, enabled: &[TenantLocale]) -> Result<(), PortError> {
        self.validate()?;
        if self.locales.iter().any(|locale| !enabled.contains(locale)) {
            return Err(PortError::validation(
                "channel.locale_not_enabled",
                "Channel languages must be enabled by Tenant",
            ));
        }
        Ok(())
    }
}

/// None means inheritance. A revision remains even after returning to inheritance.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ChannelLocaleConfiguration {
    pub revision: i64,
    pub policy: Option<ChannelLocalePolicy>,
}
impl ChannelLocaleConfiguration {
    pub fn from_settings(settings: &serde_json::Value) -> Result<Self, PortError> {
        let configuration = match settings.get(CHANNEL_LOCALE_POLICY_KEY) {
            None => Self::default(),
            Some(value) => serde_json::from_value(value.clone()).map_err(|_| {
                PortError::invariant_violation(
                    "channel.locale_policy_invalid",
                    "Stored Channel language policy is invalid",
                )
            })?,
        };
        configuration.validate()?;
        Ok(configuration)
    }
    pub fn validate(&self) -> Result<(), PortError> {
        if self.revision < 0 {
            return Err(PortError::invariant_violation(
                "channel.locale_revision_invalid",
                "Invalid language policy revision",
            ));
        }
        if let Some(policy) = &self.policy {
            policy.validate()?;
        }
        Ok(())
    }

    /// Intersect with current authority. Never widen an explicitly configured Channel.
    pub fn effective(
        &self,
        enabled: &[TenantLocale],
        tenant_default: &TenantLocale,
    ) -> Result<ChannelLocalePolicy, PortError> {
        self.validate()?;
        let unique: HashSet<_> = enabled.iter().collect();
        if unique.len() != enabled.len() || !unique.contains(tenant_default) {
            return Err(PortError::invariant_violation(
                "channel.tenant_locale_policy_invalid",
                "Tenant enabled locale projection is inconsistent",
            ));
        }
        // The configured subset has a size limit; inheritance retains the
        // Tenant's full policy without imposing that new Channel-only limit.
        let Some(policy) = &self.policy else {
            return Ok(ChannelLocalePolicy {
                locales: enabled.to_vec(),
                default_locale: tenant_default.clone(),
            });
        };
        let locales: Vec<_> = policy
            .locales
            .iter()
            .filter(|locale| enabled.contains(locale))
            .cloned()
            .collect();
        let default_locale = if locales.contains(&policy.default_locale) {
            policy.default_locale.clone()
        } else {
            locales.first().cloned().ok_or_else(|| {
                PortError::unavailable(
                    "channel.no_enabled_locales",
                    "Channel has no enabled languages",
                )
            })?
        };
        Ok(ChannelLocalePolicy {
            locales,
            default_locale,
        })
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct ChannelLocaleProjection {
    pub tenant_id: Uuid,
    pub channel_id: Uuid,
    pub slug: String,
    pub is_active: bool,
    pub configuration: ChannelLocaleConfiguration,
}
impl ChannelLocaleProjection {
    pub fn verify_scope(
        &self,
        tenant: Uuid,
        channel: Uuid,
        slug: Option<&str>,
    ) -> Result<(), PortError> {
        if tenant.is_nil()
            || channel.is_nil()
            || self.tenant_id != tenant
            || self.channel_id != channel
            || self.slug.is_empty()
            || slug.is_some_and(|expected| expected != self.slug)
        {
            return Err(PortError::invariant_violation(
                "channel.locale_scope_mismatch",
                "Language policy belongs to another Channel",
            ));
        }
        self.configuration.validate()
    }
    pub fn verify_replacement(
        &self,
        tenant: Uuid,
        channel: Uuid,
        request: &ReplaceChannelLocalePolicy,
    ) -> Result<(), PortError> {
        self.verify_scope(tenant, channel, None)?;
        if self.configuration.policy != request.policy
            || self.configuration.revision < request.expected_revision
            || self.configuration.revision > request.expected_revision.saturating_add(1)
        {
            return Err(PortError::invariant_violation(
                "channel.locale_write_proof_invalid",
                "Channel language write response mismatch",
            ));
        }
        Ok(())
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ReplaceChannelLocalePolicy {
    pub expected_revision: i64,
    pub policy: Option<ChannelLocalePolicy>,
}

#[async_trait]
pub trait ChannelLocalePolicyPort: Send + Sync {
    async fn read_locale_policy(
        &self,
        context: PortContext,
        channel_id: Uuid,
    ) -> Result<ChannelLocaleProjection, PortError>;
    /// Ordinary HTTP delivery already holds an admitted Channel snapshot.
    /// Only a provider owning that projection may reuse its settings.
    /// Deferred or administrative reads always use read_locale_policy.
    async fn read_resolved_locale_policy(
        &self,
        context: PortContext,
        channel: &rustok_api::ChannelContext,
    ) -> Result<ChannelLocaleProjection, PortError> {
        self.read_locale_policy(context, channel.id).await
    }

    async fn replace_publication_locale_policy(
        &self,
        context: PortContext,
        channel_id: Uuid,
        request: ReplaceChannelLocalePolicy,
    ) -> Result<ChannelLocaleProjection, PortError>;
}
pub type SharedChannelLocalePolicyPort = Arc<dyn ChannelLocalePolicyPort>;
