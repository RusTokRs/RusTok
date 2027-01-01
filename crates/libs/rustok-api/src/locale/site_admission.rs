use super::{PLATFORM_FALLBACK_LOCALE, RuntimeLocale};
use uuid::Uuid;

/// The enabled site locales captured by the host for public locale selection.
/// The policy carries no writer and does not trigger a new owner lookup.
#[derive(Clone, Debug)]
pub struct SiteLocaleAdmission {
    enabled: std::sync::Arc<[String]>,
    default_locale: String,
    channel: Option<ChannelPublicationScope>,
    fallbacks: std::collections::BTreeMap<RuntimeLocale, RuntimeLocale>,
}

/// Host-verified delivery identity, not an authoring or mutation authority.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ChannelPublicationScope {
    pub tenant_id: Uuid,
    pub channel_id: Uuid,
    pub slug: String,
    pub revision: i64,
}

impl SiteLocaleAdmission {
    pub fn new<'a>(enabled: impl IntoIterator<Item = &'a str>, default_locale: String) -> Self {
        Self {
            enabled: enabled.into_iter().map(str::to_owned).collect(),
            default_locale,
            channel: None,
            fallbacks: Default::default(),
        }
    }

    /// Bind the presentation projection to the exact verified owner policy.
    /// Reject inconsistent snapshots before they reach delivery consumers.
    pub fn with_channel_policy(
        mut self,
        scope: ChannelPublicationScope,
        fallbacks: std::collections::BTreeMap<RuntimeLocale, RuntimeLocale>,
    ) -> Result<Self, crate::PortError> {
        let invalid = || {
            crate::PortError::validation(
                "locale.publication_scope_invalid",
                "Invalid Channel publication policy",
            )
        };
        let enabled: Vec<_> = self
            .enabled
            .iter()
            .map(|locale| RuntimeLocale::new(locale))
            .collect::<Result<_, _>>()
            .map_err(|_| invalid())?;
        let default = RuntimeLocale::new(&self.default_locale).map_err(|_| invalid())?;
        if scope.tenant_id.is_nil()
            || scope.channel_id.is_nil()
            || scope.slug.is_empty()
            || scope.revision < 0
            || enabled.is_empty()
            || !enabled.contains(&default)
            || enabled
                .iter()
                .collect::<std::collections::BTreeSet<_>>()
                .len()
                != enabled.len()
            || enabled
                .iter()
                .zip(self.enabled.iter())
                .any(|(tag, raw)| tag.as_str() != raw)
            || default.as_str() != self.default_locale
        {
            return Err(invalid());
        }
        for (source, target) in &fallbacks {
            if !enabled.contains(source) || !enabled.contains(target) {
                return Err(invalid());
            }
            let mut seen = std::collections::BTreeSet::new();
            let mut cursor = source;
            while let Some(next) = fallbacks.get(cursor) {
                if !seen.insert(cursor) {
                    return Err(invalid());
                }
                cursor = next;
            }
        }
        self.channel = Some(scope);
        self.fallbacks = fallbacks;
        Ok(self)
    }

    pub fn channel_scope(&self) -> Option<&ChannelPublicationScope> {
        self.channel.as_ref()
    }

    pub fn matches_request(&self, request: &crate::RequestContext) -> bool {
        self.channel.as_ref().is_some_and(|scope| {
            scope.tenant_id == request.tenant_id
                && Some(scope.channel_id) == request.channel_id
                && Some(scope.slug.as_str()) == request.channel_slug.as_deref()
        })
    }

    pub fn admits(&self, locale: &str) -> bool {
        RuntimeLocale::new(locale)
            .is_ok_and(|tag| self.enabled.iter().any(|item| item == tag.as_str()))
    }

    pub fn exact_candidates(&self, locale: &str) -> Vec<String> {
        let Ok(requested) = RuntimeLocale::new(locale) else {
            return Vec::new();
        };
        if !self.admits(requested.as_str()) || !self.admits(&self.default_locale) {
            return Vec::new();
        }
        let mut candidates = vec![requested.as_str().to_owned()];
        let mut cursor = &requested;
        while let Some(next) = self.fallbacks.get(cursor) {
            if candidates.iter().any(|item| item == next.as_str()) || !self.admits(next.as_str()) {
                return Vec::new();
            }
            candidates.push(next.as_str().to_owned());
            cursor = next;
        }
        if !candidates.contains(&self.default_locale) {
            candidates.push(self.default_locale.clone());
        }
        candidates
    }

    /// Select the first existing exact translation in the configured chain.
    /// No base-tag, lexical or unrelated platform fallback is introduced.
    pub fn select_exact<'a, T>(
        &self,
        locale: &str,
        items: &'a [T],
        locale_of: impl Fn(&T) -> &str,
    ) -> Option<(&'a T, String)> {
        self.exact_candidates(locale)
            .into_iter()
            .find_map(|candidate| {
                items
                    .iter()
                    .find(|item| super::locale_tags_match(locale_of(item), &candidate))
                    .map(|item| (item, candidate))
            })
    }

    pub fn matches_publication(&self, tenant_id: Uuid, slug: &str, locale: &str) -> bool {
        self.channel
            .as_ref()
            .is_some_and(|scope| scope.tenant_id == tenant_id && scope.slug == slug)
            && self.admits(locale)
    }

    pub fn enabled_locales(&self) -> impl Iterator<Item = &str> {
        self.enabled.iter().map(String::as_str)
    }

    /// The site's content default captured alongside the negotiated locale.
    pub fn default_locale(&self) -> &str {
        &self.default_locale
    }

    /// Validated default for owners without a dependency on server request types.
    pub fn default_tenant_locale(&self) -> Option<crate::TenantLocale> {
        crate::TenantLocale::new(&self.default_locale).ok()
    }

    /// Transport payload preferences cannot override a disabled site locale.
    /// Without admission data, use the already-negotiated locale, not raw input.
    pub fn resolve(
        policy: Option<&Self>,
        preference: Option<&str>,
        negotiated: Option<&str>,
        site_default: &str,
    ) -> String {
        if let Some(policy) = policy {
            let enabled = |raw: &str| {
                crate::RuntimeLocale::new(raw)
                    .ok()
                    .filter(|locale| policy.enabled.iter().any(|entry| entry == locale.as_str()))
                    .map(crate::RuntimeLocale::into_inner)
            };
            return preference
                .and_then(enabled)
                .or_else(|| negotiated.and_then(enabled))
                .unwrap_or_else(|| policy.default_locale.clone());
        }
        negotiated
            .and_then(|locale| crate::RuntimeLocale::new(locale).ok())
            .or_else(|| crate::RuntimeLocale::new(site_default).ok())
            .map(crate::RuntimeLocale::into_inner)
            .unwrap_or_else(|| PLATFORM_FALLBACK_LOCALE.to_string())
    }
}

#[cfg(test)]
mod site_locale_admission_tests {
    use super::SiteLocaleAdmission;

    #[test]
    fn scoped_publication_candidates_are_exact_and_bound_to_request_identity() {
        use super::{ChannelPublicationScope, RuntimeLocale};
        use uuid::Uuid;
        let (tenant_id, channel_id) = (Uuid::new_v4(), Uuid::new_v4());
        let scope = ChannelPublicationScope {
            tenant_id,
            channel_id,
            slug: "web".into(),
            revision: 3,
        };
        let locale = |raw: &str| RuntimeLocale::new(raw).unwrap();
        let policy = SiteLocaleAdmission::new(["sr-Latn-RS", "fr-CA", "ru"], "ru".into())
            .with_channel_policy(
                scope.clone(),
                [(locale("sr-Latn-RS"), locale("fr-CA"))]
                    .into_iter()
                    .collect(),
            )
            .unwrap();
        assert_eq!(
            policy.exact_candidates("sr-Latn-RS"),
            ["sr-Latn-RS", "fr-CA", "ru"]
        );
        assert!(policy.exact_candidates("sr-Latn").is_empty());
        assert!(!policy.admits("en"));
        let mut request = crate::RequestContext {
            tenant_id,
            channel_id: Some(channel_id),
            channel_slug: Some("web".into()),
            user_id: None,
            channel_resolution_source: None,
            locale: "ru".into(),
            correlation_id: "test".into(),
        };
        assert!(policy.matches_request(&request));
        request.channel_id = Some(Uuid::new_v4());
        assert!(!policy.matches_request(&request));
        for fallbacks in [
            [(locale("fr-CA"), locale("en"))].into_iter().collect(),
            [
                (locale("fr-CA"), locale("sr-Latn-RS")),
                (locale("sr-Latn-RS"), locale("fr-CA")),
            ]
            .into_iter()
            .collect(),
        ] {
            assert!(
                SiteLocaleAdmission::new(["sr-Latn-RS", "fr-CA", "ru"], "ru".into())
                    .with_channel_policy(scope.clone(), fallbacks)
                    .is_err()
            );
        }
    }

    #[test]
    fn public_locale_preferences_cannot_activate_a_disabled_language() {
        let policy = SiteLocaleAdmission::new(["en", "ru"], "en".into());
        assert_eq!(
            SiteLocaleAdmission::resolve(Some(&policy), Some("fr"), Some("ru"), "en"),
            "ru"
        );
        assert_eq!(
            SiteLocaleAdmission::resolve(Some(&policy), Some("FR"), Some("fr"), "en"),
            "en"
        );
        assert_eq!(
            SiteLocaleAdmission::resolve(Some(&policy), Some("RU"), Some("en"), "en"),
            "ru"
        );
        assert_eq!(
            SiteLocaleAdmission::resolve(None, Some("fr"), Some("ru"), "en"),
            "ru"
        );
    }
}
