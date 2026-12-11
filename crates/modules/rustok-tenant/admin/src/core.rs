use crate::model::{
    ReplaceSiteLanguagesInput, SiteLanguage, SiteLanguagePolicy, SiteLanguageScope,
    TenantAdminBootstrap, TenantAdminModule,
};

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TenantAdminShellCopy {
    pub badge: String,
    pub title: String,
    pub subtitle: String,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TenantAdminInfoCards {
    pub tenant_label: String,
    pub name_label: String,
    pub domain_label: String,
    pub status_label: String,
    pub domain_value: String,
    pub status_value: String,
}

pub struct TenantAdminInfoCardCopy {
    pub tenant_label: String,
    pub name_label: String,
    pub domain_label: String,
    pub status_label: String,
    pub not_available: String,
    pub active: String,
    pub inactive: String,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TenantAdminModulesCopy {
    pub title: String,
    pub subtitle: String,
    pub updated_prefix: String,
    pub enabled_label: String,
    pub disabled_label: String,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TenantAdminErrorCopy {
    pub load_bootstrap: String,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TenantAdminModuleViewModel {
    pub slug: String,
    pub name: String,
    pub description: String,
    pub kind: String,
    pub source: String,
    pub enabled_label: String,
}

pub fn shell_copy(
    badge: impl Into<String>,
    title: impl Into<String>,
    subtitle: impl Into<String>,
) -> TenantAdminShellCopy {
    TenantAdminShellCopy {
        badge: badge.into(),
        title: title.into(),
        subtitle: subtitle.into(),
    }
}

pub fn info_cards(
    bootstrap: &TenantAdminBootstrap,
    copy: TenantAdminInfoCardCopy,
) -> TenantAdminInfoCards {
    TenantAdminInfoCards {
        tenant_label: copy.tenant_label,
        name_label: copy.name_label,
        domain_label: copy.domain_label,
        status_label: copy.status_label,
        domain_value: bootstrap
            .tenant
            .domain
            .clone()
            .unwrap_or(copy.not_available),
        status_value: if bootstrap.tenant.is_active {
            copy.active
        } else {
            copy.inactive
        },
    }
}

pub fn modules_copy(
    title: impl Into<String>,
    subtitle: impl Into<String>,
    updated_prefix: impl Into<String>,
    enabled_label: impl Into<String>,
    disabled_label: impl Into<String>,
) -> TenantAdminModulesCopy {
    TenantAdminModulesCopy {
        title: title.into(),
        subtitle: subtitle.into(),
        updated_prefix: updated_prefix.into(),
        enabled_label: enabled_label.into(),
        disabled_label: disabled_label.into(),
    }
}

pub fn error_copy(load_bootstrap: impl Into<String>) -> TenantAdminErrorCopy {
    TenantAdminErrorCopy {
        load_bootstrap: load_bootstrap.into(),
    }
}

pub fn module_view_model(
    module: TenantAdminModule,
    copy: &TenantAdminModulesCopy,
) -> TenantAdminModuleViewModel {
    TenantAdminModuleViewModel {
        slug: module.slug,
        name: module.name,
        description: module.description,
        kind: module.kind,
        source: module.source,
        enabled_label: if module.enabled {
            copy.enabled_label.clone()
        } else {
            copy.disabled_label.clone()
        },
    }
}

pub fn load_bootstrap_error_message(
    copy: &TenantAdminErrorCopy,
    error: impl std::fmt::Display,
) -> String {
    format!("{}: {error}", copy.load_bootstrap)
}

pub enum SiteLanguageEdit {
    MakeDefault(String),
    Toggle(String),
    Rename {
        locale: String,
        name: String,
        native_name: String,
    },
    Add {
        locale: String,
        name: String,
        native_name: String,
    },
}

impl SiteLanguagePolicy {
    fn prepare(&self, edit: SiteLanguageEdit) -> Option<ReplaceSiteLanguagesInput> {
        if !self.can_manage {
            return None;
        }
        let mut languages = self.languages.clone();
        match edit {
            SiteLanguageEdit::MakeDefault(locale) => {
                if !languages
                    .iter()
                    .any(|entry| entry.locale == locale && entry.is_enabled && !entry.is_default)
                {
                    return None;
                }
                for entry in &mut languages {
                    entry.is_default = entry.locale == locale;
                }
            }
            SiteLanguageEdit::Toggle(locale) => {
                let entry = languages
                    .iter_mut()
                    .find(|entry| entry.locale == locale && !entry.is_default)?;
                entry.is_enabled = !entry.is_enabled;
                if !entry.is_enabled {
                    for entry in &mut languages {
                        if entry.fallback_locale.as_deref() == Some(locale.as_str()) {
                            entry.fallback_locale = None;
                        }
                    }
                }
            }
            SiteLanguageEdit::Rename {
                locale,
                name,
                native_name,
            } => {
                let entry = languages.iter_mut().find(|entry| entry.locale == locale)?;
                entry.name = name.trim().to_string();
                entry.native_name = native_name.trim().to_string();
            }
            SiteLanguageEdit::Add {
                locale,
                name,
                native_name,
            } => languages.push(SiteLanguage {
                locale: locale.trim().to_string(),
                name: name.trim().to_string(),
                native_name: native_name.trim().to_string(),
                is_default: false,
                is_enabled: true,
                fallback_locale: None,
            }),
        }
        Some(ReplaceSiteLanguagesInput {
            scope: self.scope,
            expected_revision: self.revision,
            idempotency_key: uuid::Uuid::new_v4(),
            languages,
        })
    }
}

#[derive(Debug, Default)]
pub enum SiteLanguageSave {
    #[default]
    Idle,
    Sending(ReplaceSiteLanguagesInput),
    Unconfirmed(ReplaceSiteLanguagesInput),
}

impl SiteLanguageSave {
    pub fn start(
        &mut self,
        snapshot: &SiteLanguagePolicy,
        edit: SiteLanguageEdit,
    ) -> Option<ReplaceSiteLanguagesInput> {
        if !matches!(self, Self::Idle) {
            return None;
        }
        let command = snapshot.prepare(edit)?;
        *self = Self::Sending(command.clone());
        Some(command)
    }

    pub fn is_unconfirmed(&self, scope: SiteLanguageScope) -> bool {
        matches!(self, Self::Unconfirmed(command) if scope == command.scope)
    }

    pub fn retry(&mut self, scope: SiteLanguageScope) -> Option<ReplaceSiteLanguagesInput> {
        if let Self::Unconfirmed(command) = self
            && scope == command.scope
        {
            let command = command.clone();
            *self = Self::Sending(command.clone());
            return Some(command);
        }
        None
    }

    pub fn discard(&mut self, scope: SiteLanguageScope) -> bool {
        if !self.is_unconfirmed(scope) {
            return false;
        }
        *self = Self::Idle;
        true
    }

    pub fn retain_for(&mut self, scope: SiteLanguageScope, can_manage: bool) {
        if let Self::Sending(command) | Self::Unconfirmed(command) = self
            && (!can_manage || scope != command.scope)
        {
            *self = Self::Idle;
        }
    }

    pub fn finish(&mut self, key: uuid::Uuid, definitive: bool) -> Option<SiteLanguageScope> {
        if let Self::Sending(command) = self
            && command.idempotency_key == key
        {
            let scope = command.scope;
            *self = if definitive {
                Self::Idle
            } else {
                Self::Unconfirmed(command.clone())
            };
            return Some(scope);
        }
        None
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model::{TenantAdminBootstrap, TenantAdminModule, TenantAdminTenant};

    fn language_policy() -> SiteLanguagePolicy {
        SiteLanguagePolicy {
            scope: SiteLanguageScope {
                tenant_id: uuid::Uuid::new_v4(),
                actor_id: uuid::Uuid::new_v4(),
                session_id: uuid::Uuid::new_v4(),
            },
            revision: 7,
            can_manage: true,
            languages: vec![SiteLanguage {
                locale: "en".into(),
                name: "English".into(),
                native_name: "English".into(),
                is_default: true,
                is_enabled: true,
                fallback_locale: None,
            }],
        }
    }

    fn add_french() -> SiteLanguageEdit {
        SiteLanguageEdit::Add {
            locale: " fr ".into(),
            name: " French ".into(),
            native_name: " Français ".into(),
        }
    }

    #[test]
    fn unconfirmed_site_language_save_retries_the_exact_command() {
        let mut policy = language_policy();
        let mut save = SiteLanguageSave::default();
        let original = save.start(&policy, add_french()).unwrap();
        assert!(save.retry(policy.scope).is_none());
        assert_eq!(
            save.finish(original.idempotency_key, false),
            Some(policy.scope)
        );

        // A verified read or same-session refresh can see the committed Add
        // and a higher revision without changing the command being retried.
        policy.revision += 1;
        policy.languages = original.languages.clone();
        save.retain_for(policy.scope, policy.can_manage);
        assert!(save.start(&policy, add_french()).is_none());
        assert_eq!(save.retry(policy.scope), Some(original.clone()));
        assert_eq!(
            save.finish(original.idempotency_key, true),
            Some(policy.scope)
        );
        assert!(save.retry(policy.scope).is_none());
    }

    #[test]
    fn language_save_scope_changes_and_definitive_replies_retire_attempts() {
        let policy = language_policy();
        let mut save = SiteLanguageSave::default();
        let first = save.start(&policy, add_french()).unwrap();
        save.finish(first.idempotency_key, false);
        for different_scope in [
            SiteLanguageScope {
                tenant_id: uuid::Uuid::new_v4(),
                ..policy.scope
            },
            SiteLanguageScope {
                actor_id: uuid::Uuid::new_v4(),
                ..policy.scope
            },
            SiteLanguageScope {
                session_id: uuid::Uuid::new_v4(),
                ..policy.scope
            },
        ] {
            assert!(save.retry(different_scope).is_none());
        }
        save.retain_for(policy.scope, false);
        assert!(!save.is_unconfirmed(policy.scope));

        let second = save.start(&policy, add_french()).unwrap();
        assert_ne!(first.idempotency_key, second.idempotency_key);
        assert_eq!(save.finish(first.idempotency_key, true), None);
        assert_eq!(
            save.finish(second.idempotency_key, true),
            Some(policy.scope)
        );
        assert!(save.retry(policy.scope).is_none());

        let third = save.start(&policy, add_french()).unwrap();
        save.finish(third.idempotency_key, false);
        assert!(save.discard(policy.scope));
        assert!(save.retry(policy.scope).is_none());
    }

    #[test]
    fn shell_copy_constructs_properly() {
        let copy = shell_copy("tenant", "Tenant Runtime", "Overview");
        assert_eq!(copy.badge, "tenant");
        assert_eq!(copy.title, "Tenant Runtime");
        assert_eq!(copy.subtitle, "Overview");
    }

    #[test]
    fn info_cards_handles_active_and_fallback_values() {
        let card_copy = TenantAdminInfoCardCopy {
            tenant_label: "Tenant".to_string(),
            name_label: "Name".to_string(),
            domain_label: "Domain".to_string(),
            status_label: "Status".to_string(),
            not_available: "n/a".to_string(),
            active: "active".to_string(),
            inactive: "inactive".to_string(),
        };

        let bootstrap_active = TenantAdminBootstrap {
            tenant: TenantAdminTenant {
                id: "t1".to_string(),
                slug: "acme".to_string(),
                name: "Acme Corp".to_string(),
                domain: Some("acme.com".to_string()),
                is_active: true,
                created_at: "2026-01-01T00:00:00Z".to_string(),
                updated_at: "2026-01-02T00:00:00Z".to_string(),
            },
            modules: vec![],
        };

        let cards = info_cards(&bootstrap_active, card_copy);
        assert_eq!(cards.tenant_label, "Tenant");
        assert_eq!(cards.domain_value, "acme.com");
        assert_eq!(cards.status_value, "active");

        let card_copy2 = TenantAdminInfoCardCopy {
            tenant_label: "Tenant".to_string(),
            name_label: "Name".to_string(),
            domain_label: "Domain".to_string(),
            status_label: "Status".to_string(),
            not_available: "н/д".to_string(),
            active: "активен".to_string(),
            inactive: "неактивен".to_string(),
        };

        let bootstrap_inactive = TenantAdminBootstrap {
            tenant: TenantAdminTenant {
                id: "t2".to_string(),
                slug: "beta".to_string(),
                name: "Beta".to_string(),
                domain: None,
                is_active: false,
                created_at: "2026-01-01T00:00:00Z".to_string(),
                updated_at: "2026-01-02T00:00:00Z".to_string(),
            },
            modules: vec![],
        };

        let cards2 = info_cards(&bootstrap_inactive, card_copy2);
        assert_eq!(cards2.domain_value, "н/д");
        assert_eq!(cards2.status_value, "неактивен");
    }

    #[test]
    fn module_view_model_reflects_enablement() {
        let copy = modules_copy("Modules", "Subtitle", "Updated", "enabled", "disabled");

        let mod_enabled = TenantAdminModule {
            slug: "catalog".to_string(),
            name: "Catalog".to_string(),
            description: "Catalog module".to_string(),
            kind: "core".to_string(),
            enabled: true,
            source: "builtin".to_string(),
        };
        let vm1 = module_view_model(mod_enabled, &copy);
        assert_eq!(vm1.enabled_label, "enabled");
        assert_eq!(vm1.slug, "catalog");

        let mod_disabled = TenantAdminModule {
            slug: "reviews".to_string(),
            name: "Reviews".to_string(),
            description: "Reviews module".to_string(),
            kind: "optional".to_string(),
            enabled: false,
            source: "plugin".to_string(),
        };
        let vm2 = module_view_model(mod_disabled, &copy);
        assert_eq!(vm2.enabled_label, "disabled");
    }

    #[test]
    fn error_copy_formats_message() {
        let err_copy = error_copy("Failed to load");
        assert_eq!(
            load_bootstrap_error_message(&err_copy, "network timeout"),
            "Failed to load: network timeout"
        );
    }
}
