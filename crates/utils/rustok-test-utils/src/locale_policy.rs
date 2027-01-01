//! Explicit language authority for detached owner fixtures without Tenant storage.
use rustok_tenant_ports::{
    PortError, SharedTenantLocalePolicyTransactionPort, TenantLocale, TenantLocalePolicyEntry,
    TenantLocalePolicyProjection, TenantLocalePolicyTransactionPort,
};
use std::sync::Arc;
use uuid::Uuid;

struct FixturePolicy {
    default: TenantLocale,
    entries: Vec<TenantLocalePolicyEntry>,
}

impl FixturePolicy {
    fn project(&self, tenant_id: Uuid) -> Result<TenantLocalePolicyProjection, PortError> {
        if tenant_id.is_nil() {
            return Err(PortError::validation("fixture.tenant", "Tenant required"));
        }
        Ok(TenantLocalePolicyProjection {
            tenant_id,
            revision: 1,
            default_locale: self.default.clone(),
            locales: self.entries.clone(),
        })
    }
}

#[async_trait::async_trait]
impl<T: Sync> TenantLocalePolicyTransactionPort<T> for FixturePolicy {
    async fn read_on(
        &self,
        _: &T,
        tenant_id: Uuid,
    ) -> Result<TenantLocalePolicyProjection, PortError> {
        self.project(tenant_id)
    }
    async fn read_for_authoring_on(
        &self,
        _: &T,
        tenant_id: Uuid,
    ) -> Result<TenantLocalePolicyProjection, PortError> {
        self.project(tenant_id)
    }
}

pub fn selected_fixture_policy<T: Sync>(
    default_locale: &str,
    enabled: &[&str],
) -> SharedTenantLocalePolicyTransactionPort<T> {
    let default = TenantLocale::new(default_locale).expect("valid fixture default");
    let mut entries = vec![TenantLocalePolicyEntry {
        locale: default.clone(),
        name: default_locale.into(),
        native_name: default_locale.into(),
        is_default: true,
        is_enabled: true,
        fallback_locale: None,
    }];
    for locale in enabled {
        let language = TenantLocale::new(locale).expect("valid fixture language");
        if language == default || entries.iter().any(|entry| entry.locale == language) {
            continue;
        }
        entries.push(TenantLocalePolicyEntry {
            locale: language,
            name: (*locale).into(),
            native_name: (*locale).into(),
            is_default: false,
            is_enabled: true,
            fallback_locale: None,
        });
    }
    Arc::new(FixturePolicy { default, entries })
}

/// Conventional detached Commerce/Order tests. Tests of language policy must
/// select a scoped, independently configured provider instead.
pub fn fixture_tenant_locale_policy<T: Sync>() -> SharedTenantLocalePolicyTransactionPort<T> {
    selected_fixture_policy(
        "en",
        &[
            "ru", "ru-RU", "de", "de-DE", "fr", "fr-FR", "ar", "en-US", "pl-PL", "pt-BR",
        ],
    )
}
