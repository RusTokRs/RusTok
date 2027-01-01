//! Revisioned Channel-owned publication language policy.
use async_trait::async_trait;
use rustok_api::{PortContext, PortError, RuntimeLocale};
use serde::{Deserialize, Serialize};
use std::{
    collections::{BTreeMap, HashSet},
    sync::Arc,
};
use uuid::Uuid;

pub const CHANNEL_LOCALE_POLICY_KEY: &str = "channel_locale_policy";
pub const CHANNEL_LOCALE_POLICY_READ_CLAIM: &str = "channel:locale_policy:read";
pub const CHANNEL_LOCALE_POLICY_WRITE_CLAIM: &str = "channel:locale_policy:write";
pub const MAX_CHANNEL_LOCALES: usize = 128;

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ChannelLocalePolicy {
    pub locales: Vec<RuntimeLocale>,
    pub default_locale: RuntimeLocale,
    pub fallbacks: BTreeMap<RuntimeLocale, RuntimeLocale>,
}
impl ChannelLocalePolicy {
    pub fn single(locale: RuntimeLocale) -> Self {
        Self {
            locales: vec![locale.clone()],
            default_locale: locale,
            fallbacks: BTreeMap::new(),
        }
    }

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
        for (source, destination) in &self.fallbacks {
            if !unique.contains(source) || !unique.contains(destination) {
                return Err(PortError::validation(
                    "channel.locale_fallback_invalid",
                    "Fallback must remain in the Channel language set",
                ));
            }
            // A path cannot return to any visited language (including itself).
            let mut seen = HashSet::new();
            let mut current = source;
            while let Some(next) = self.fallbacks.get(current) {
                if !seen.insert(current) {
                    return Err(PortError::validation(
                        "channel.locale_fallback_cycle",
                        "Channel language fallback contains a cycle",
                    ));
                }
                current = next;
            }
        }
        Ok(())
    }
}

/// One explicit configuration; absence is not inheritance.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ChannelLocaleConfiguration {
    pub revision: i64,
    pub policy: ChannelLocalePolicy,
}
impl ChannelLocaleConfiguration {
    /// Explicit creation seed, not a fallback for missing stored policy.
    pub fn initial(locale: RuntimeLocale) -> Self {
        Self {
            revision: 0,
            policy: ChannelLocalePolicy::single(locale),
        }
    }

    pub fn from_settings(settings: &serde_json::Value) -> Result<Self, PortError> {
        let stored = settings.get(CHANNEL_LOCALE_POLICY_KEY).ok_or_else(|| {
            PortError::unavailable(
                "channel.locale_policy_missing",
                "Channel language policy is not configured",
            )
        })?;
        let configuration: Self = serde_json::from_value(stored.clone()).map_err(|_| {
            PortError::invariant_violation(
                "channel.locale_policy_invalid",
                "Stored Channel language policy is invalid",
            )
        })?;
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
        self.policy.validate()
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
    /// Exact authoring admission under this verified Channel policy. No
    /// negotiation of an explicitly requested but disabled locale.
    pub fn authoring_locale_for(
        &self,
        tenant: Uuid,
        channel: Uuid,
        slug: Option<&str>,
        requested: Option<&RuntimeLocale>,
    ) -> Result<RuntimeLocale, PortError> {
        self.verify_scope(tenant, channel, slug)?;
        if !self.is_active {
            return Err(PortError::forbidden(
                "channel.locale_policy_unavailable",
                "An active Channel is required for authoring",
            ));
        }
        let policy = &self.configuration.policy;
        let locale = requested.unwrap_or(&policy.default_locale);
        if !policy.locales.contains(locale) {
            return Err(PortError::validation(
                "channel.locale_authoring_disabled",
                "Locale is not enabled for this Channel",
            ));
        }
        Ok(locale.clone())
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
    pub policy: ChannelLocalePolicy,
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

/// Embedded transaction participant for fresh Channel-scoped authoring.
/// The caller owns commit/rollback and must acquire this before lower-ranked
/// owner locks. No snapshot-only or remote adapter may impersonate this fence.
/// Historical receipt replay must not require a new authoring admission.
#[async_trait]
pub trait ChannelLocalePolicyTransactionPort<T: Sync>: Send + Sync {
    /// A read-only projection in the caller snapshot, including inactive
    /// retained Channels. This evidence never authorizes a fresh write.
    async fn read_in(
        &self,
        transaction: &T,
        context: PortContext,
        channel_id: Uuid,
        expected_slug: Option<&str>,
    ) -> Result<ChannelLocaleProjection, PortError>;

    async fn read_for_authoring_in(
        &self,
        transaction: &T,
        context: PortContext,
        channel_id: Uuid,
        expected_slug: Option<&str>,
    ) -> Result<ChannelLocaleProjection, PortError>;
}
pub type SharedChannelLocalePolicyTransactionPort<T> =
    Arc<dyn ChannelLocalePolicyTransactionPort<T>>;
