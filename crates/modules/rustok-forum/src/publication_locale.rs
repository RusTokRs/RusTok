//! Request-bound Forum storefront language selection. Storage is not language authority.
use rustok_api::{
    PLATFORM_FALLBACK_LOCALE, RequestContext, RuntimeLocale, SiteLocaleAdmission, StorageScope,
};

#[derive(Clone, Debug)]
pub struct ForumPublicationLocale {
    requested: String,
    policy: Option<SiteLocaleAdmission>,
}

impl ForumPublicationLocale {
    /// A route or explicit content locale must actually be enabled. A missing
    /// scoped proof must never fall through to independent language selection.
    pub fn admit(
        storage: StorageScope,
        request: Option<&RequestContext>,
        proof: Option<&SiteLocaleAdmission>,
        requested: Option<&str>,
    ) -> Option<Self> {
        if request.is_some_and(|r| !r.matches_binding(storage.for_adapter())) {
            return None;
        }
        let policy = match (request, proof) {
            (Some(r), Some(p))
                if r.channel_id.is_some()
                    && r.channel_slug.is_some()
                    && p.matches_request(r)
                    && p.admits(&r.locale) =>
            {
                Some(p.clone())
            }
            (Some(r), p)
                if r.channel_id.is_none()
                    && r.channel_slug.is_none()
                    && p.is_none_or(|p| p.channel_scope().is_none()) =>
            {
                None
            }
            (None, p) if p.is_none_or(|p| p.channel_scope().is_none()) => None,
            _ => return None,
        };
        let requested = requested
            .filter(|s| !s.trim().is_empty())
            .or_else(|| request.map(|r| r.locale.as_str()))
            .unwrap_or(PLATFORM_FALLBACK_LOCALE);
        let requested = RuntimeLocale::new(requested).ok()?.into_inner();
        if policy.as_ref().is_some_and(|p| !p.admits(&requested)) {
            return None;
        }
        Some(Self { requested, policy })
    }

    pub fn admit_route(
        storage: StorageScope,
        request: Option<&RequestContext>,
        proof: Option<&SiteLocaleAdmission>,
        locale: &str,
    ) -> crate::ForumResult<Option<Self>> {
        let locale = RuntimeLocale::new(locale)
            .map_err(|_| crate::ForumError::Validation("Invalid Forum route locale".into()))?;
        Ok(Self::admit(storage, request, proof, Some(locale.as_str())))
    }

    pub fn requested(&self) -> &str {
        &self.requested
    }

    pub fn default_locale(&self) -> &str {
        self.policy.as_ref().map_or(
            PLATFORM_FALLBACK_LOCALE,
            SiteLocaleAdmission::default_locale,
        )
    }

    pub fn policy(&self) -> Option<&SiteLocaleAdmission> {
        self.policy.as_ref()
    }

    /// Select the canonical descriptor through the existing route owner.
    /// The original resolution proves the address/alias identity; changing
    /// delivery language must not rebind it or manufacture a Gone decision.
    pub async fn category_route(
        &self,
        service: &crate::ForumCategoryRouteService,
        storage: StorageScope,
        mut resolution: crate::ForumCategoryRouteResolution,
    ) -> crate::ForumResult<Option<crate::ForumCategoryRouteResolution>> {
        let Some(policy) = self.policy() else {
            return Ok(Some(resolution));
        };
        if resolution.requested_locale != self.requested() {
            return Err(crate::ForumError::CategoryRouteResolutionConflict);
        }
        let category_id = resolution.canonical.category_id;
        for candidate in policy.exact_candidates(self.requested()) {
            let descriptor = match service
                .canonical_descriptor(storage, category_id, &candidate, None)
                .await
            {
                Ok(descriptor) => descriptor,
                Err(crate::ForumError::CategoryNotFound(_))
                | Err(crate::ForumError::CategoryRouteNotFound) => return Ok(None),
                Err(error) => return Err(error),
            };
            if descriptor.category_id != category_id {
                return Err(crate::ForumError::CategoryRouteResolutionConflict);
            }
            if descriptor.locale == candidate {
                if descriptor != resolution.canonical {
                    resolution.disposition = crate::ForumCategoryRouteDisposition::Redirect;
                    resolution.canonical = descriptor;
                }
                return Ok(Some(resolution));
            }
        }
        Ok(None)
    }

    pub async fn topic_route(
        &self,
        service: &crate::ForumTopicRouteService,
        storage: StorageScope,
        mut resolution: crate::ForumTopicRouteResolution,
    ) -> crate::ForumResult<Option<crate::ForumTopicRouteResolution>> {
        let Some(policy) = self.policy() else {
            return Ok(Some(resolution));
        };
        if resolution.requested_locale != self.requested() {
            return Err(crate::ForumError::TopicRouteResolutionConflict);
        }
        if resolution.disposition == crate::ForumTopicRouteDisposition::Gone {
            return Ok(Some(resolution));
        }
        let original = resolution
            .canonical
            .as_ref()
            .ok_or(crate::ForumError::TopicRouteResolutionConflict)?;
        for candidate in policy.exact_candidates(self.requested()) {
            let descriptor = match service
                .canonical_descriptor(storage, original.topic_id, &candidate)
                .await
            {
                Ok(descriptor) => descriptor,
                Err(crate::ForumError::TopicRouteNotFound) => continue,
                Err(crate::ForumError::TopicNotFound(_)) | Err(crate::ForumError::TopicDeleted) => {
                    return Ok(None);
                }
                Err(error) => return Err(error),
            };
            if descriptor.topic_id != original.topic_id || descriptor.locale != candidate {
                return Err(crate::ForumError::TopicRouteResolutionConflict);
            }
            if &descriptor != original {
                resolution.disposition = crate::ForumTopicRouteDisposition::Redirect;
                resolution.canonical = Some(descriptor);
            }
            return Ok(Some(resolution));
        }
        Ok(None)
    }

    /// Recheck the descriptor choice against the final audience-authorized
    /// owner snapshot; concurrent translation changes cannot authorize an old route.
    pub fn matches_canonical(&self, effective: &str, available: &[String]) -> bool {
        self.policy().is_none_or(|p| {
            p.select_exact(self.requested(), available, String::as_str)
                .is_some_and(|(_, selected)| selected == effective)
        })
    }

    /// Redirects may use only the selected configured fallback chain.
    pub fn allows_canonical(&self, locale: &str) -> bool {
        self.policy.as_ref().is_none_or(|p| {
            p.exact_candidates(&self.requested)
                .iter()
                .any(|candidate| candidate == locale)
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use rustok_api::ChannelPublicationScope;
    use uuid::Uuid;

    #[test]
    fn exact_request_binding_and_configured_chain_are_required() {
        let storage = StorageScope::try_from(Uuid::new_v4()).unwrap();
        let request = RequestContext {
            tenant_id: storage.for_adapter(),
            user_id: None,
            channel_id: Some(Uuid::new_v4()),
            channel_slug: Some("web".into()),
            channel_resolution_source: None,
            locale: "en".into(),
            correlation_id: "forum-test".into(),
        };
        let policy = SiteLocaleAdmission::new(["en", "fr", "fr-CA", "de"], "en".into())
            .with_channel_policy(
                ChannelPublicationScope {
                    tenant_id: storage.for_adapter(),
                    channel_id: request.channel_id.unwrap(),
                    slug: "web".into(),
                    revision: 1,
                },
                [(
                    RuntimeLocale::new("fr-CA").unwrap(),
                    RuntimeLocale::new("fr").unwrap(),
                )]
                .into_iter()
                .collect(),
            )
            .unwrap();
        let selected =
            ForumPublicationLocale::admit(storage, Some(&request), Some(&policy), Some("fr-CA"))
                .unwrap();
        assert_eq!(selected.requested(), "fr-CA");
        assert_eq!(selected.default_locale(), "en");
        assert!(selected.allows_canonical("fr"));
        assert!(selected.allows_canonical("en"));
        assert!(!selected.allows_canonical("de"));
        assert!(!selected.allows_canonical("ru"));
        assert!(
            ForumPublicationLocale::admit(storage, Some(&request), Some(&policy), Some("ru"))
                .is_none()
        );
        assert!(ForumPublicationLocale::admit(storage, Some(&request), None, Some("en")).is_none());
        let mut foreign = request.clone();
        foreign.channel_id = Some(Uuid::new_v4());
        assert!(
            ForumPublicationLocale::admit(storage, Some(&foreign), Some(&policy), Some("en"))
                .is_none()
        );
        foreign = request.clone();
        foreign.tenant_id = Uuid::new_v4();
        assert!(
            ForumPublicationLocale::admit(storage, Some(&foreign), Some(&policy), Some("en"))
                .is_none()
        );
        assert!(ForumPublicationLocale::admit(storage, None, Some(&policy), Some("en")).is_none());
        let independent = ForumPublicationLocale::admit(storage, None, None, Some("ru")).unwrap();
        assert_eq!(independent.requested(), "ru");
        assert_eq!(independent.default_locale(), PLATFORM_FALLBACK_LOCALE);
    }
}
