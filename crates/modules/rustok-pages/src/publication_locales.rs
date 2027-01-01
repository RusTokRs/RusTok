//! Neutral read selection derived from the exact host-admitted Channel proof.
use rustok_api::{ChannelContext, PLATFORM_FALLBACK_LOCALE, RequestContext, RuntimeLocale};
use rustok_channel_ports::{ChannelLocalePolicy, ChannelLocaleProjection};
use uuid::Uuid;

use crate::{PagesError, PagesResult};

/// A request-local publication language snapshot. The configured fallback chain
/// and default are authoritative; neither base-tag expansion nor the platform
/// seed may silently add a disabled language.
#[derive(Clone, Debug)]
pub struct PagePublicationLocales {
    tenant_id: Uuid,
    channel_id: Option<Uuid>,
    channel_slug: Option<String>,
    policy: rustok_api::SiteLocaleAdmission,
    requested: RuntimeLocale,
}

impl PagePublicationLocales {
    pub fn from_request(
        tenant_id: Uuid,
        request: Option<&RequestContext>,
        selected: Option<&ChannelContext>,
        proof: Option<&ChannelLocaleProjection>,
        preference: Option<&str>,
    ) -> PagesResult<Self> {
        let unavailable = || PagesError::validation("Pages publication language is unavailable");
        if tenant_id.is_nil() || request.is_some_and(|request| request.tenant_id != tenant_id) {
            return Err(unavailable());
        }
        let channel = match (request, selected) {
            (Some(request), selected) => {
                match (request.channel_id, request.channel_slug.as_deref()) {
                    (Some(id), Some(slug))
                        if selected.is_none_or(|c| {
                            c.id == id && c.slug == slug && c.tenant_id == tenant_id && c.is_active
                        }) =>
                    {
                        Some((id, slug))
                    }
                    (None, None) if selected.is_none() => None,
                    _ => return Err(unavailable()),
                }
            }
            (None, Some(channel)) if channel.tenant_id == tenant_id && channel.is_active => {
                Some((channel.id, channel.slug.as_str()))
            }
            (None, Some(_)) => return Err(unavailable()),
            (None, None) => None,
        };
        let preferred = preference
            .filter(|raw| !raw.trim().is_empty())
            .map(RuntimeLocale::new)
            .transpose()
            .map_err(|_| PagesError::validation("Invalid Pages locale"))?;
        let negotiated = request.and_then(|request| RuntimeLocale::new(&request.locale).ok());
        let policy = match (channel, proof) {
            (Some((id, slug)), Some(proof)) => {
                proof
                    .verify_scope(tenant_id, id, Some(slug))
                    .map_err(|_| unavailable())?;
                if !proof.is_active {
                    return Err(unavailable());
                }
                proof.configuration.policy.clone()
            }
            (None, None) => {
                // Independent reads use explicit presentation preferences
                // and the neutral platform seed, never a Tenant language list.
                let default_locale =
                    RuntimeLocale::new(PLATFORM_FALLBACK_LOCALE).map_err(|_| unavailable())?;
                let mut locales = Vec::new();
                for tag in preferred
                    .iter()
                    .chain(negotiated.iter())
                    .chain(std::iter::once(&default_locale))
                {
                    if !locales.contains(tag) {
                        locales.push(tag.clone());
                    }
                }
                ChannelLocalePolicy {
                    locales,
                    default_locale,
                    fallbacks: Default::default(),
                }
            }
            _ => return Err(unavailable()),
        };
        let requested = preferred
            .filter(|tag| policy.locales.contains(tag))
            .or_else(|| negotiated.filter(|tag| policy.locales.contains(tag)))
            .unwrap_or_else(|| policy.default_locale.clone());
        let admission = rustok_api::SiteLocaleAdmission::new(
            policy.locales.iter().map(RuntimeLocale::as_str),
            policy.default_locale.as_str().to_owned(),
        );
        let admission = match proof {
            Some(proof) => admission
                .with_channel_policy(
                    rustok_api::ChannelPublicationScope {
                        tenant_id: proof.tenant_id,
                        channel_id: proof.channel_id,
                        slug: proof.slug.clone(),
                        revision: proof.configuration.revision,
                    },
                    policy.fallbacks,
                )
                .map_err(|_| unavailable())?,
            None => admission,
        };
        Ok(Self {
            tenant_id,
            channel_id: channel.map(|(id, _)| id),
            channel_slug: channel.map(|(_, slug)| slug.to_owned()),
            policy: admission,
            requested,
        })
    }

    pub(crate) fn verify_scope(
        &self,
        tenant_id: Uuid,
        channel_slug: Option<&str>,
    ) -> PagesResult<()> {
        if self.tenant_id != tenant_id || self.channel_slug.as_deref() != channel_slug {
            return Err(PagesError::validation(
                "Pages publication language scope mismatch",
            ));
        }
        Ok(())
    }

    pub(crate) fn verify_assignment(
        &self,
        tenant_id: Uuid,
        channel: Option<&crate::ChannelHomepageSelection>,
    ) -> PagesResult<()> {
        self.verify_scope(tenant_id, channel.map(|channel| channel.slug.as_str()))?;
        if self.channel_id != channel.map(|channel| channel.id) {
            return Err(PagesError::validation(
                "Pages homepage publication language scope mismatch",
            ));
        }
        Ok(())
    }

    pub(crate) fn channel_slug(&self) -> Option<&str> {
        self.channel_slug.as_deref()
    }
    pub fn requested(&self) -> &str {
        self.requested.as_str()
    }
    pub fn default_locale(&self) -> &str {
        self.policy.default_locale()
    }
    pub fn admits(&self, locale: &str) -> bool {
        self.policy.admits(locale)
    }
    pub fn candidates(&self, locale: &str) -> Vec<String> {
        self.policy.exact_candidates(locale)
    }

    pub(crate) fn from_delivery_admission(
        tenant_id: Uuid,
        channel_slug: &str,
        admission: &rustok_api::SiteLocaleAdmission,
        locale: &str,
    ) -> PagesResult<Self> {
        let scope = admission
            .channel_scope()
            .filter(|scope| scope.tenant_id == tenant_id && scope.slug == channel_slug)
            .ok_or_else(|| PagesError::validation("Pages publication language scope mismatch"))?;
        let requested = RuntimeLocale::new(locale)
            .map_err(|_| PagesError::validation("Invalid Pages locale"))?;
        if !admission.admits(requested.as_str()) {
            return Err(PagesError::validation("Pages locale is not enabled"));
        }
        Ok(Self {
            tenant_id,
            channel_id: Some(scope.channel_id),
            channel_slug: Some(scope.slug.clone()),
            policy: admission.clone(),
            requested,
        })
    }
}

/// Native transport extraction of the same host proof used by GraphQL.
/// Missing proof remains missing; scoped selection subsequently fails closed.
pub struct PageChannelLanguageProof(pub Option<ChannelLocaleProjection>);

impl<S: Send + Sync> axum::extract::FromRequestParts<S> for PageChannelLanguageProof {
    type Rejection = std::convert::Infallible;

    async fn from_request_parts(
        parts: &mut axum::http::request::Parts,
        _: &S,
    ) -> Result<Self, Self::Rejection> {
        Ok(Self(
            parts.extensions.get::<ChannelLocaleProjection>().cloned(),
        ))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use rustok_channel_ports::ChannelLocaleConfiguration;

    fn tag(value: &str) -> RuntimeLocale {
        RuntimeLocale::new(value).unwrap()
    }
    #[test]
    fn exact_policy_chain_refuses_disabled_base_and_seed_and_foreign_or_missing_proof() {
        let tenant_id = Uuid::new_v4();
        let channel_id = Uuid::new_v4();
        let request = RequestContext {
            tenant_id,
            user_id: None,
            channel_id: Some(channel_id),
            channel_slug: Some("web".into()),
            channel_resolution_source: None,
            locale: "sr-Latn-RS".into(),
            correlation_id: "test".into(),
        };
        let proof = ChannelLocaleProjection {
            tenant_id,
            channel_id,
            slug: "web".into(),
            is_active: true,
            configuration: ChannelLocaleConfiguration {
                revision: 4,
                policy: ChannelLocalePolicy {
                    locales: vec![tag("sr-Latn-RS"), tag("fr-CA"), tag("ru")],
                    default_locale: tag("ru"),
                    fallbacks: [(tag("sr-Latn-RS"), tag("fr-CA"))].into_iter().collect(),
                },
            },
        };
        let locales = PagePublicationLocales::from_request(
            tenant_id,
            Some(&request),
            None,
            Some(&proof),
            Some("en"),
        )
        .unwrap();
        assert_eq!(locales.requested(), "sr-Latn-RS");
        assert_eq!(
            locales.candidates(locales.requested()),
            ["sr-Latn-RS", "fr-CA", "ru"]
        );
        assert!(locales.candidates("sr-Latn").is_empty());
        assert!(!locales.admits("en"));
        assert!(
            PagePublicationLocales::from_request(tenant_id, Some(&request), None, None, None)
                .is_err()
        );
        let mut foreign = proof.clone();
        foreign.channel_id = Uuid::new_v4();
        assert!(
            PagePublicationLocales::from_request(
                tenant_id,
                Some(&request),
                None,
                Some(&foreign),
                None
            )
            .is_err()
        );
        let mut invalid = proof;
        invalid
            .configuration
            .policy
            .fallbacks
            .insert(tag("fr-CA"), tag("sr-Latn-RS"));
        assert!(
            PagePublicationLocales::from_request(
                tenant_id,
                Some(&request),
                None,
                Some(&invalid),
                None
            )
            .is_err()
        );
    }
}
