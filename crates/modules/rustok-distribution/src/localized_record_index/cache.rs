use std::{future::Future, num::NonZeroU64, time::Duration};

use rustok_api::{PortError, localized_index::LocalizedIndexPublicScope};
use rustok_cache::{CacheEnvelope, CacheKeyBuilder, CacheLoadPolicy, CacheRuntime};
use rustok_core::Error;
use rustok_index::LocaleKey;
use serde::{Deserialize, Serialize};
use uuid::Uuid;

const VERSION: u32 = 1;
const TTL: Duration = Duration::from_secs(300);
const MAX_BYTES: u64 = 8 * 1024 * 1024;

pub(super) struct DetailCache<'a> {
    pub module: &'static str,
    pub scope: &'a LocalizedIndexPublicScope,
    pub locale: &'a LocaleKey,
    pub id: Uuid,
    pub revision: NonZeroU64,
}

#[derive(Clone, Deserialize, PartialEq, Serialize)]
struct Identity {
    tenant_id: Uuid,
    channel_id: Uuid,
    id: Uuid,
    locale: String,
    revision: NonZeroU64,
}

#[derive(Deserialize, Serialize)]
struct CachedTitle {
    identity: Identity,
    title: String,
}

impl DetailCache<'_> {
    pub async fn load<F>(
        &self,
        runtime: &CacheRuntime,
        fetch: impl Fn() -> F,
    ) -> Result<Option<String>, PortError>
    where
        F: Future<Output = Result<Option<(NonZeroU64, String)>, PortError>>,
    {
        let revision = self.revision.to_string();
        let identity = Identity {
            tenant_id: self.scope.tenant_id,
            channel_id: self.scope.channel_id,
            id: self.id,
            locale: self.locale.as_str().to_owned(),
            revision: self.revision,
        };
        let key = CacheKeyBuilder::new(
            "rustok",
            &runtime.environment,
            identity.tenant_id.to_string(),
            self.module,
            VERSION.to_string(),
            "remote-public-record",
        )
        .and_then(|key| key.named_identity("channel", identity.channel_id.as_bytes()))
        .and_then(|key| key.named_identity("id", identity.id.as_bytes()))
        .and_then(|key| key.named_identity("locale", &identity.locale))
        .and_then(|key| key.named_identity("revision", &revision));
        let Ok(key) = key else {
            tracing::warn!(
                module = self.module,
                "Invalid remote public record cache namespace"
            );
            return fetch().await.map(|record| record.map(|(_, title)| title));
        };
        let backend = runtime
            .service
            .backend_weighted(
                &format!("{}-remote-public-record", self.module),
                TTL,
                MAX_BYTES,
            )
            .await;
        // Retain the authoritative result if a fill races an owner mutation
        // or the cache backend fails after the owner read.
        let mut fetched = None;
        let cached = runtime
            .service
            .load_enveloped_or_fill(
                backend,
                key.build(),
                VERSION,
                CacheLoadPolicy::default(),
                || async {
                    let source = fetch().await;
                    let current_title = source
                        .as_ref()
                        .ok()
                        .and_then(Option::as_ref)
                        .filter(|(current, _)| *current == self.revision)
                        .map(|(_, title)| title.clone());
                    fetched = Some(source);
                    let title = current_title.ok_or_else(|| {
                        Error::Cache("Owner did not return the probed publication revision".into())
                    })?;
                    let timestamp = u64::try_from(chrono::Utc::now().timestamp_millis())
                        .map_err(|_| Error::Cache("clock is before the Unix epoch".into()))?;
                    CacheEnvelope::new(
                        VERSION,
                        timestamp,
                        CachedTitle {
                            identity: identity.clone(),
                            title,
                        },
                    )
                    .and_then(|envelope| envelope.with_source_revision(&revision))
                    .map_err(|error| Error::Cache(error.to_string()))
                },
            )
            .await;
        match cached {
            Ok(entry)
                if entry.value.identity == identity
                    && entry.source_revision.as_deref() == Some(revision.as_str()) =>
            {
                return Ok(Some(entry.value.title));
            }
            Ok(_) => {
                tracing::warn!(module = self.module, id = %self.id, "Remote public record cache identity mismatch")
            }
            Err(error) => {
                tracing::debug!(module = self.module, %error, "Bypassing the public detail cache")
            }
        }
        match fetched {
            Some(source) => source,
            None => fetch().await,
        }
        .map(|source| source.map(|(_, title)| title))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::future::ready;

    fn scope() -> LocalizedIndexPublicScope {
        LocalizedIndexPublicScope {
            tenant_id: Uuid::new_v4(),
            channel_id: Uuid::new_v4(),
            channel_slug: None,
            locale: "fr".into(),
            correlation_id: "cache-test".into(),
        }
    }

    fn runtime() -> CacheRuntime {
        CacheRuntime {
            service: rustok_cache::CacheService::from_url(None),
            environment: "test".into(),
        }
    }

    #[tokio::test]
    async fn cache_hit_requires_the_same_channel_locale_and_revision() {
        let runtime = runtime();
        let mut scope = scope();
        let locale = LocaleKey::new("fr").unwrap();
        let cache = DetailCache {
            module: "notes",
            scope: &scope,
            locale: &locale,
            id: Uuid::new_v4(),
            revision: NonZeroU64::new(1).unwrap(),
        };
        let load = |title: &str, revision| ready(Ok(Some((revision, title.to_owned()))));
        assert_eq!(
            cache
                .load(&runtime, || load("Titre", cache.revision))
                .await
                .unwrap()
                .as_deref(),
            Some("Titre")
        );
        assert_eq!(
            cache
                .load(&runtime, || load("Miss", cache.revision))
                .await
                .unwrap()
                .as_deref(),
            Some("Titre")
        );

        let next = DetailCache {
            revision: NonZeroU64::new(2).unwrap(),
            ..cache
        };
        assert_eq!(
            next.load(&runtime, || load("Révisé", next.revision))
                .await
                .unwrap()
                .as_deref(),
            Some("Révisé")
        );
        let en = LocaleKey::new("en").unwrap();
        let other_locale = DetailCache {
            locale: &en,
            ..cache
        };
        assert_eq!(
            other_locale
                .load(&runtime, || load("Title", cache.revision))
                .await
                .unwrap()
                .as_deref(),
            Some("Title")
        );

        let id = cache.id;
        let tenant = scope.tenant_id;
        scope.channel_id = Uuid::new_v4();
        let other_channel = DetailCache {
            module: "notes",
            scope: &scope,
            locale: &locale,
            id,
            revision: NonZeroU64::new(1).unwrap(),
        };
        assert_eq!(
            other_channel
                .load(&runtime, || load("Other channel", other_channel.revision))
                .await
                .unwrap()
                .as_deref(),
            Some("Other channel")
        );
        scope.tenant_id = Uuid::new_v4();
        assert_ne!(tenant, scope.tenant_id);
        let other_tenant = DetailCache {
            module: "notes",
            scope: &scope,
            locale: &locale,
            id,
            revision: NonZeroU64::new(1).unwrap(),
        };
        assert_eq!(
            other_tenant
                .load(&runtime, || load("Other tenant", other_tenant.revision))
                .await
                .unwrap()
                .as_deref(),
            Some("Other tenant")
        );
    }

    #[tokio::test]
    async fn concurrent_owner_change_never_fills_the_probed_cache_key() {
        let runtime = runtime();
        let scope = scope();
        let locale = LocaleKey::new("fr").unwrap();
        let cache = DetailCache {
            module: "notes",
            scope: &scope,
            locale: &locale,
            id: Uuid::new_v4(),
            revision: NonZeroU64::new(1).unwrap(),
        };
        let newer = NonZeroU64::new(2).unwrap();
        assert_eq!(
            cache
                .load(&runtime, || ready(Ok(Some((newer, "Current".into())))))
                .await
                .unwrap()
                .as_deref(),
            Some("Current")
        );
        assert_eq!(
            cache.load(&runtime, || ready(Ok(None))).await.unwrap(),
            None
        );
        let unavailable = PortError::unavailable("test.owner", "owner unavailable");
        assert_eq!(
            cache
                .load(&runtime, || ready(Err(unavailable.clone())))
                .await
                .unwrap_err()
                .code,
            unavailable.code
        );
    }
}
