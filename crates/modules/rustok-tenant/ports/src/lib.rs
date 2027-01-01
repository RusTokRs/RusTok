//! Portable Tenant owner read contracts. No database or runtime dependencies.
use async_trait::async_trait;
use serde::{Deserialize, Serialize};
use std::sync::Arc;
use uuid::Uuid;

pub use rustok_api::{
    PortActor, PortCallPolicy, PortContext, PortError, PortErrorKind, TenantLocale,
};

/// Transport-neutral selector for tenant resolution/read consumers.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum TenantReadSelector {
    Id(Uuid),
    Slug(String),
    Domain(String),
}

/// Transport-neutral request for tenant read-projection consumers.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct TenantReadRequest {
    pub selector: TenantReadSelector,
    pub include_inactive: bool,
}

/// Transport-neutral tenant projection exposed by the tenant owner module.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct TenantReadProjection {
    pub id: Uuid,
    pub name: String,
    pub slug: String,
    pub domain: Option<String>,
    pub is_active: bool,
    pub default_locale: String,
    pub settings: serde_json::Value,
}

/// Transport-neutral owner boundary for tenant read projections.
#[async_trait]
pub trait TenantReadPort: Send + Sync {
    async fn read_tenant(
        &self,
        context: PortContext,
        request: TenantReadRequest,
    ) -> Result<TenantReadProjection, PortError>;

    async fn read_default_active_tenant(
        &self,
        context: PortContext,
    ) -> Result<TenantReadProjection, PortError>;
}

/// Installed Tenant owner factory for a selected native host connection type.
/// Consumers resolve the host binding and never construct an owner runtime.
/// The connection is supplied by the host, not the portable package.
pub struct TenantReadFactory<C>(pub fn(C) -> Arc<dyn TenantReadPort>);

// A function pointer is copyable even when its connection argument is not.
impl<C> Copy for TenantReadFactory<C> {}
impl<C> Clone for TenantReadFactory<C> {
    fn clone(&self) -> Self {
        *self
    }
}

// Preserve the owner wire contract while sharing the language vocabulary.
pub use rustok_api::LocalePolicyEntry as TenantLocalePolicyEntry;

/// Revisioned tenant-owned locale policy consumed by runtime and translation.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct TenantLocalePolicyProjection {
    pub tenant_id: Uuid,
    pub revision: i64,
    pub default_locale: TenantLocale,
    pub locales: Vec<TenantLocalePolicyEntry>,
}

impl TenantLocalePolicyProjection {
    /// A consumer may select a language only from the complete, scoped policy.
    /// An unseeded policy is not an authoring grant.
    pub fn into_validated_policy(
        self,
        tenant_id: Uuid,
    ) -> Result<rustok_api::LocalePolicy, PortError> {
        if tenant_id.is_nil() || self.tenant_id != tenant_id {
            return Err(PortError::invariant_violation(
                "tenant.locale_policy_scope",
                "Locale policy belongs to a different tenant",
            ));
        }
        let policy = rustok_api::LocalePolicy {
            revision: self.revision,
            default_locale: self.default_locale,
            locales: self.locales,
        };
        policy.validate()?;
        Ok(policy)
    }

    /// Prove an exact authoring language against the selected policy and
    /// return its admitted display fallback. Historical stored locale tags
    /// do not grant permission to author new content in that language.
    pub fn authoring_fallback_for(
        self,
        tenant_id: Uuid,
        requested: &str,
    ) -> Result<TenantLocale, PortError> {
        if !rustok_api::RuntimeLocale::new(requested)
            .is_ok_and(|locale| locale.as_str() == requested)
        {
            return Err(PortError::validation(
                "tenant.locale_not_canonical",
                "Authoring locale must be canonical",
            ));
        }
        let policy = self.into_validated_policy(tenant_id)?;
        let entry = policy
            .locales
            .iter()
            .find(|entry| entry.is_enabled && entry.locale.as_str() == requested)
            .ok_or_else(|| {
                PortError::validation(
                    "tenant.locale_disabled",
                    "Locale is not enabled for this tenant",
                )
            })?;
        let fallback = entry
            .fallback_locale
            .as_ref()
            .unwrap_or(&policy.default_locale);
        if entry.fallback_locale.as_ref() == Some(&entry.locale)
            || !policy
                .locales
                .iter()
                .any(|candidate| candidate.is_enabled && &candidate.locale == fallback)
        {
            return Err(PortError::invariant_violation(
                "tenant.locale_fallback_invalid",
                "Invalid locale fallback",
            ));
        }
        Ok(fallback.clone())
    }
}

/// Atomic replacement command for the locale-policy aggregate.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ReplaceTenantLocalePolicyRequest {
    pub expected_revision: i64,
    pub locales: Vec<TenantLocalePolicyEntry>,
}

/// Read-only locale policy shared with other modules.
#[async_trait]
pub trait TenantLocalePolicyPort: Send + Sync {
    async fn read_locale_policy(
        &self,
        context: PortContext,
    ) -> Result<TenantLocalePolicyProjection, PortError>;
}

/// Native owner projection on a caller-owned transaction. The caller must hold
/// the Tenant parent fence when locale admission must remain stable to commit.
#[async_trait]
pub trait TenantLocalePolicyTransactionPort<T: Sync>: Send + Sync {
    async fn read_on(
        &self,
        tx: &T,
        tenant_id: Uuid,
    ) -> Result<TenantLocalePolicyProjection, PortError>;

    /// Acquire the live Tenant authoring fence on the caller's transaction
    /// before projecting language policy. The owner retains the fence until
    /// the caller commits; a read-only provider cannot grant authoring.
    async fn read_for_authoring_on(
        &self,
        tx: &T,
        tenant_id: Uuid,
    ) -> Result<TenantLocalePolicyProjection, PortError>;
}
pub type SharedTenantLocalePolicyTransactionPort<T> = Arc<dyn TenantLocalePolicyTransactionPort<T>>;

/// Selected storefront tenant admission and revisioned locale authority.
/// The composition root binds both capabilities; an absent binding does not
/// authorize a consumer to recreate the Tenant owner.
#[derive(Clone)]
pub struct TenantStorefrontReadBinding {
    pub tenant: Arc<dyn TenantReadPort>,
    pub locales: Arc<dyn TenantLocalePolicyPort>,
}

impl TenantStorefrontReadBinding {
    pub fn new(tenant: Arc<dyn TenantReadPort>, locales: Arc<dyn TenantLocalePolicyPort>) -> Self {
        Self { tenant, locales }
    }
}

#[cfg(test)]
mod locale_projection_tests {
    use super::*;

    fn projection(tenant_id: Uuid) -> TenantLocalePolicyProjection {
        let default_locale = TenantLocale::new("sr-Latn-RS").unwrap();
        TenantLocalePolicyProjection {
            tenant_id,
            revision: 8,
            default_locale: default_locale.clone(),
            locales: vec![TenantLocalePolicyEntry {
                locale: default_locale,
                name: "Serbian".into(),
                native_name: "Srpski".into(),
                is_default: true,
                is_enabled: true,
                fallback_locale: None,
            }],
        }
    }

    #[test]
    fn exact_authoring_requires_enabled_language_and_valid_fallback() {
        let tenant = Uuid::new_v4();
        let mut policy = projection(tenant);
        let locale = TenantLocale::new("fr").unwrap();
        policy.locales.push(TenantLocalePolicyEntry {
            locale: locale.clone(),
            name: "French".into(),
            native_name: "Français".into(),
            is_default: false,
            is_enabled: true,
            fallback_locale: None,
        });
        assert_eq!(
            policy.clone().authoring_fallback_for(tenant, "fr").unwrap(),
            policy.default_locale
        );
        assert!(policy.clone().authoring_fallback_for(tenant, "FR").is_err());
        assert!(
            policy
                .clone()
                .authoring_fallback_for(tenant, "und")
                .is_err()
        );
        assert!(policy.clone().authoring_fallback_for(tenant, "ar").is_err());
        assert!(
            policy
                .clone()
                .authoring_fallback_for(Uuid::new_v4(), "fr")
                .is_err()
        );
        policy.locales[1].is_enabled = false;
        assert!(policy.clone().authoring_fallback_for(tenant, "fr").is_err());
        policy.locales[1].is_enabled = true;
        policy.locales[1].fallback_locale = Some(locale);
        assert!(policy.clone().authoring_fallback_for(tenant, "fr").is_err());
        policy.locales[1].fallback_locale = Some(TenantLocale::new("ar").unwrap());
        assert!(policy.authoring_fallback_for(tenant, "fr").is_err());
    }

    #[test]
    fn selected_policy_proves_exact_scope_and_enabled_default() {
        let tenant = Uuid::new_v4();
        let valid = projection(tenant);
        assert_eq!(
            valid
                .clone()
                .into_validated_policy(tenant)
                .unwrap()
                .default_locale
                .as_str(),
            "sr-Latn-RS"
        );
        assert!(valid.clone().into_validated_policy(Uuid::new_v4()).is_err());
        assert!(
            projection(Uuid::nil())
                .into_validated_policy(Uuid::nil())
                .is_err()
        );
        for malformed in [
            TenantLocalePolicyProjection {
                revision: -1,
                ..valid.clone()
            },
            TenantLocalePolicyProjection {
                locales: vec![],
                ..valid.clone()
            },
            TenantLocalePolicyProjection {
                locales: vec![valid.locales[0].clone(), valid.locales[0].clone()],
                ..valid.clone()
            },
            TenantLocalePolicyProjection {
                locales: vec![TenantLocalePolicyEntry {
                    is_enabled: false,
                    ..valid.locales[0].clone()
                }],
                ..valid.clone()
            },
            TenantLocalePolicyProjection {
                default_locale: TenantLocale::new("en").unwrap(),
                ..valid.clone()
            },
        ] {
            assert!(malformed.into_validated_policy(tenant).is_err());
        }
    }
}
