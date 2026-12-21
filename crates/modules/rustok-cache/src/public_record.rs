use std::{sync::Arc, time::Duration};

use async_trait::async_trait;
use rustok_cache_ports::{
    CacheBackendError, CacheResult,
    public_record::{
        PublicRecordCacheKey, PublicRecordCachePort, PublicRecordLoader,
        SharedPublicRecordCachePort,
    },
};
use serde::{Deserialize, Serialize};
use serde_json::Value;

use crate::{
    CacheEnvelope, CacheKeyBuilder, CacheLoadPolicy, CacheRuntime, clock::unix_time_millis,
};

const VERSION: u32 = 2;
const TTL: Duration = Duration::from_secs(300);
const MAX_WEIGHT: u64 = 8 * 1024 * 1024;

#[derive(Serialize, Deserialize)]
struct CachedRecord {
    scope: String,
    json: Vec<u8>,
}

impl CacheRuntime {
    /// Publish the deployment's bounded public-record cache without exposing
    /// the cache service or how its backend was selected.
    pub fn public_record_cache(&self) -> SharedPublicRecordCachePort {
        Arc::new(self.clone())
    }
}

#[async_trait]
impl PublicRecordCachePort for CacheRuntime {
    async fn load(
        &self,
        scope: PublicRecordCacheKey<'_>,
        loader: PublicRecordLoader<'_>,
    ) -> CacheResult<Value> {
        if scope.tenant_id.is_nil() || scope.record_id.is_nil() || scope.revision <= 0 {
            return Err(CacheBackendError(
                "invalid public record cache scope".into(),
            ));
        }
        let revision = scope.revision.to_string();
        let key = CacheKeyBuilder::new(
            "rustok",
            &self.environment,
            scope.tenant_id.to_string(),
            scope.module,
            VERSION.to_string(),
            "public-record",
        )
        .and_then(|key| key.named_identity("id", scope.record_id.as_bytes()))
        .and_then(|key| key.named_identity("revision", &revision))
        .and_then(|key| key.named_identity("locale", scope.requested_locale))
        .and_then(|key| match scope.fallback_locale {
            Some(locale) => key.named_identity("fallback", locale),
            None => Ok(key),
        })
        .map_err(cache_error)?
        .build();
        let backend = self
            .service
            .backend_weighted(&format!("{}-public-record", scope.module), TTL, MAX_WEIGHT)
            .await;

        let result = self
            .service
            .load_enveloped_or_fill(
                backend,
                key.clone(),
                VERSION,
                CacheLoadPolicy::default(),
                || async {
                    let record = loader().await?;
                    if record.revision != scope.revision {
                        return Err(rustok_core::Error::Cache(
                            "public record revision changed before cache fill".into(),
                        ));
                    }
                    CacheEnvelope::new(
                        VERSION,
                        unix_time_millis()?,
                        CachedRecord {
                            scope: key.clone(),
                            // Postcard can store JSON bytes but cannot deserialize Value.
                            json: serde_json::to_vec(&record.value)
                                .map_err(|error| rustok_core::Error::Cache(error.to_string()))?,
                        },
                    )
                    .and_then(|envelope| envelope.with_source_revision(revision.clone()))
                    .map_err(|error| rustok_core::Error::Cache(error.to_string()))
                },
            )
            .await
            .map_err(cache_error)?;

        if result.source_revision.as_deref() != Some(revision.as_str()) || result.value.scope != key
        {
            return Err(CacheBackendError(
                "public record cache scope or revision mismatch".into(),
            ));
        }
        serde_json::from_slice(&result.value.json).map_err(cache_error)
    }
}

fn cache_error(error: impl std::fmt::Display) -> CacheBackendError {
    CacheBackendError(error.to_string())
}

#[cfg(test)]
mod tests {
    use super::*;
    use rustok_cache_ports::public_record::RevisionedPublicRecord;
    use serde_json::json;
    use uuid::Uuid;

    fn runtime() -> CacheRuntime {
        CacheRuntime {
            environment: "cache-port-test".into(),
            service: crate::CacheService::from_url(None),
        }
    }

    fn key() -> PublicRecordCacheKey<'static> {
        PublicRecordCacheKey {
            module: "test_notes",
            tenant_id: Uuid::new_v4(),
            record_id: Uuid::new_v4(),
            revision: 1,
            requested_locale: "fr",
            fallback_locale: None,
        }
    }

    fn source<'a>(revision: i64, title: &'a str) -> PublicRecordLoader<'a> {
        Box::new(move || {
            Box::pin(async move {
                Ok(RevisionedPublicRecord {
                    revision,
                    value: json!(title),
                })
            })
        })
    }

    #[tokio::test]
    async fn public_record_cache_binds_module_tenant_record_locales_and_revision() {
        let runtime = runtime();
        let cache = runtime.public_record_cache();
        let root = key();
        assert_eq!(
            cache.load(root, source(1, "warm")).await.unwrap(),
            json!("warm")
        );
        assert_eq!(
            cache
                .load(root, Box::new(|| panic!("warm key must not call owner")))
                .await
                .unwrap(),
            json!("warm")
        );
        for changed in [
            PublicRecordCacheKey {
                module: "another_owner",
                ..root
            },
            PublicRecordCacheKey {
                tenant_id: Uuid::new_v4(),
                ..root
            },
            PublicRecordCacheKey {
                record_id: Uuid::new_v4(),
                ..root
            },
            PublicRecordCacheKey {
                requested_locale: "en",
                ..root
            },
            PublicRecordCacheKey {
                fallback_locale: Some("en"),
                ..root
            },
            PublicRecordCacheKey {
                revision: 2,
                ..root
            },
        ] {
            assert_eq!(
                cache
                    .load(changed, source(changed.revision, "other"))
                    .await
                    .unwrap(),
                json!("other")
            );
        }
        let other_environment = CacheRuntime {
            environment: "another-env".into(),
            service: runtime.service,
        };
        assert_eq!(
            other_environment
                .public_record_cache()
                .load(root, source(1, "separate"))
                .await
                .unwrap(),
            json!("separate")
        );
    }

    #[tokio::test]
    async fn public_record_cache_never_fills_an_old_revision_or_uses_a_nil_tenant() {
        let cache = runtime().public_record_cache();
        let root = key();
        assert!(cache.load(root, source(2, "new")).await.is_err());
        assert_eq!(
            cache.load(root, source(1, "old")).await.unwrap(),
            json!("old")
        );
        let invalid = PublicRecordCacheKey {
            tenant_id: Uuid::nil(),
            ..root
        };
        assert!(
            cache
                .load(
                    invalid,
                    Box::new(|| panic!("invalid scope must not call owner"))
                )
                .await
                .is_err()
        );
    }
}
