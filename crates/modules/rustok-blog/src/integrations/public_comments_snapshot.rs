use std::{sync::Arc, time::Duration};

use async_trait::async_trait;
use serde::{Deserialize, Serialize};
use uuid::Uuid;

use rustok_api::sha256_digest;
use rustok_core::error::ErrorKind;

use crate::{BlogError, BlogResult, CommentListItem, CommentService, ListCommentsFilter};

const SNAPSHOT_SCHEMA_VERSION: u16 = 3;
const SNAPSHOT_CACHE_TIMEOUT_MS: u64 = 250;
pub const MAX_PUBLIC_COMMENTS_SNAPSHOT_BYTES: usize = 256 * 1024;

/// Host-injected storage for a derived public snapshot, not Comments authority.
///
/// The host implements retention/expiry through its canonical cache capability.
/// Snapshots are retained temporarily for cutover verification only: a cached
/// body or moderation state is never returned when the Comments owner is
/// unavailable because current moderation freshness cannot be proven. Never
/// expose a store lookup directly as an authenticated/public comment read.
#[async_trait]
pub trait PublicCommentsSnapshotStore: Send + Sync {
    async fn load(&self, key: &str) -> Result<Option<Vec<u8>>, String>;
    async fn store(&self, key: String, value: Vec<u8>) -> Result<(), String>;
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PublicCommentsAvailability {
    Available,
    Disabled,
    ReadOnly,
    Unavailable,
    Timeout,
}

#[derive(Debug, Clone)]
pub struct PublicCommentsRead {
    pub availability: PublicCommentsAvailability,
    pub cached_snapshot: bool,
    pub items: Vec<CommentListItem>,
    pub total: u64,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
struct PublicCommentsSnapshotIdentity {
    tenant_id: Uuid,
    post_id: Uuid,
    requested_locale: String,
    fallback_locale: Option<String>,
    public_channel_slug: Option<String>,
    page: u64,
    per_page: u64,
    projection_revision: i64,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
struct PublicCommentsSnapshotEnvelope {
    schema_version: u16,
    identity: PublicCommentsSnapshotIdentity,
    items: Vec<CommentListItem>,
    total: u64,
}

pub async fn list_public_comments_with_snapshot(
    service: &CommentService,
    snapshot_store: Option<&Arc<dyn PublicCommentsSnapshotStore>>,
    storage: rustok_api::StorageScope,
    post_id: Uuid,
    requested_locale: &str,
    fallback_locale: Option<&str>,
    public_channel_slug: Option<&str>,
    page: u64,
    per_page: u64,
) -> BlogResult<PublicCommentsRead> {
    let (page, per_page) = crate::dto::bounded_public_comment_page(page, per_page);
    service
        .ensure_public_post_visible(storage, post_id, public_channel_slug)
        .await?;

    let comments_mode = match service.public_comments_mode(storage).await {
        Ok(mode) => mode,
        Err(BlogError::CommentsPolicyUnavailable) => {
            return Ok(PublicCommentsRead {
                availability: PublicCommentsAvailability::Unavailable,
                cached_snapshot: false,
                items: Vec::new(),
                total: 0,
            });
        }
        Err(error) => return Err(error),
    };
    if matches!(
        comments_mode,
        crate::domain::comment_policy::BlogCommentsMode::Disabled
    ) {
        return Ok(PublicCommentsRead {
            availability: PublicCommentsAvailability::Disabled,
            cached_snapshot: false,
            items: Vec::new(),
            total: 0,
        });
    }

    let stable_cursor_before = if snapshot_store.is_some() {
        Some(
            service
                .public_comments_projection_cursor(storage, post_id)
                .await?,
        )
    } else {
        None
    };

    match service
        .list_for_post_with_locale_fallback(
            storage,
            rustok_core::SecurityContext::public_read(),
            post_id,
            ListCommentsFilter {
                locale: Some(requested_locale.to_string()),
                page,
                per_page,
            },
            fallback_locale,
            public_channel_slug,
        )
        .await
    {
        Ok((items, total)) => {
            // The mode can change while the Comments provider read is in
            // flight. Use the latest Blog policy for availability and forbid
            // snapshot writes after discussion was disabled.
            let comments_mode = match service.public_comments_mode(storage).await {
                Ok(mode) => mode,
                Err(BlogError::CommentsPolicyUnavailable) => {
                    return Ok(unavailable_comments());
                }
                Err(error) => return Err(error),
            };
            if matches!(
                comments_mode,
                crate::domain::comment_policy::BlogCommentsMode::Disabled
            ) {
                return Ok(disabled_comments());
            }
            if let (Some(store), Some(projection_revision_before)) =
                (snapshot_store, stable_cursor_before)
            {
                let projection_revision_after = service
                    .public_comments_projection_cursor(storage, post_id)
                    .await?;
                if let Some(projection_revision) = stable_projection_revision(
                    projection_revision_before,
                    projection_revision_after,
                ) {
                    let identity = snapshot_identity(
                        storage,
                        post_id,
                        requested_locale,
                        fallback_locale,
                        public_channel_slug,
                        page,
                        per_page,
                        projection_revision,
                    );
                    store_snapshot_best_effort(store.as_ref(), &identity, &items, total).await;
                } else {
                    tracing::debug!(
                        storage = ?storage,
                        post_id = %post_id,
                        before = projection_revision_before,
                        after = projection_revision_after,
                        "Blog public comments projection changed during live read; skipping snapshot cache write"
                    );
                }
            }
            Ok(PublicCommentsRead {
                availability: match comments_mode {
                    crate::domain::comment_policy::BlogCommentsMode::Open => {
                        PublicCommentsAvailability::Available
                    }
                    crate::domain::comment_policy::BlogCommentsMode::ReadOnly => {
                        PublicCommentsAvailability::ReadOnly
                    }
                    // The disabled mode returns before the provider read, so this arm
                    // is a policy/read disagreement: report it instead of panicking.
                    crate::domain::comment_policy::BlogCommentsMode::Disabled => {
                        tracing::error!(
                            storage = ?storage,
                            post_id = %post_id,
                            "Blog comments policy reported disabled after a successful provider read"
                        );
                        return Err(BlogError::CommentsPolicyUnavailable);
                    }
                },
                cached_snapshot: false,
                items,
                total,
            })
        }
        Err(error) => {
            if matches!(error, BlogError::CommentsDisabled) {
                return Ok(PublicCommentsRead {
                    availability: PublicCommentsAvailability::Disabled,
                    cached_snapshot: false,
                    items: Vec::new(),
                    total: 0,
                });
            }
            if matches!(error, BlogError::CommentsPolicyUnavailable) {
                return Ok(PublicCommentsRead {
                    availability: PublicCommentsAvailability::Unavailable,
                    cached_snapshot: false,
                    items: Vec::new(),
                    total: 0,
                });
            }
            let Some(availability) = degraded_availability(&error) else {
                return Err(error);
            };

            // The live Comments owner may be unavailable, but a cached body
            // can contain a comment that was rejected or deleted after the
            // last processed invalidation. Blog's projection revision cannot
            // prove current moderation freshness, so never serve cached items.
            service
                .ensure_public_post_visible(storage, post_id, public_channel_slug)
                .await?;

            // Re-check Blog's discussion policy while the Comments read was
            // in flight. A disabled discussion remains absent even on outage.
            match service.public_comments_mode(storage).await {
                Ok(crate::domain::comment_policy::BlogCommentsMode::Disabled) => {
                    return Ok(disabled_comments());
                }
                Ok(_) => {}
                Err(BlogError::CommentsPolicyUnavailable) => {
                    return Ok(unavailable_comments());
                }
                Err(error) => return Err(error),
            }

            // Retain the bounded cache only as transition evidence. The result
            // is deliberately withheld from the public response.
            if let Some(store) = snapshot_store {
                let projection_revision = service
                    .public_comments_projection_cursor(storage, post_id)
                    .await?;
                let identity = snapshot_identity(
                    storage,
                    post_id,
                    requested_locale,
                    fallback_locale,
                    public_channel_slug,
                    page,
                    per_page,
                    projection_revision,
                );
                if load_snapshot_best_effort(store.as_ref(), &identity)
                    .await
                    .is_some()
                {
                    tracing::debug!(
                        storage = ?storage,
                        post_id = %post_id,
                        "Blog withheld a cached public comments snapshot because moderation freshness could not be proven"
                    );
                }
            }

            Ok(degraded_comments(availability))
        }
    }
}

fn disabled_comments() -> PublicCommentsRead {
    PublicCommentsRead {
        availability: PublicCommentsAvailability::Disabled,
        cached_snapshot: false,
        items: Vec::new(),
        total: 0,
    }
}

fn unavailable_comments() -> PublicCommentsRead {
    PublicCommentsRead {
        availability: PublicCommentsAvailability::Unavailable,
        cached_snapshot: false,
        items: Vec::new(),
        total: 0,
    }
}

fn degraded_comments(availability: PublicCommentsAvailability) -> PublicCommentsRead {
    PublicCommentsRead {
        availability,
        cached_snapshot: false,
        items: Vec::new(),
        total: 0,
    }
}

fn stable_projection_revision(before: i64, after: i64) -> Option<i64> {
    (before == after).then_some(after)
}

fn snapshot_identity(
    storage: rustok_api::StorageScope,
    post_id: Uuid,
    requested_locale: &str,
    fallback_locale: Option<&str>,
    public_channel_slug: Option<&str>,
    page: u64,
    per_page: u64,
    projection_revision: i64,
) -> PublicCommentsSnapshotIdentity {
    PublicCommentsSnapshotIdentity {
        tenant_id: storage.for_adapter(),
        post_id,
        requested_locale: requested_locale.to_string(),
        fallback_locale: fallback_locale.map(str::to_string),
        public_channel_slug: public_channel_slug.map(str::to_string),
        page,
        per_page,
        projection_revision,
    }
}

async fn store_snapshot_best_effort(
    store: &dyn PublicCommentsSnapshotStore,
    identity: &PublicCommentsSnapshotIdentity,
    items: &[CommentListItem],
    total: u64,
) {
    let envelope = PublicCommentsSnapshotEnvelope {
        schema_version: SNAPSHOT_SCHEMA_VERSION,
        identity: identity.clone(),
        items: items.to_vec(),
        total,
    };
    if !snapshot_matches(&envelope, identity) {
        tracing::warn!("Blog public comments live response failed snapshot visibility checks");
        return;
    }
    let bytes = match serde_json::to_vec(&envelope) {
        Ok(bytes) if bytes.len() <= MAX_PUBLIC_COMMENTS_SNAPSHOT_BYTES => bytes,
        Ok(bytes) => {
            tracing::warn!(
                encoded_bytes = bytes.len(),
                maximum_bytes = MAX_PUBLIC_COMMENTS_SNAPSHOT_BYTES,
                "Blog public comments snapshot exceeded the bounded payload size"
            );
            return;
        }
        Err(error) => {
            tracing::warn!(%error, "Blog public comments snapshot serialization failed");
            return;
        }
    };

    let Some(key) = snapshot_key(identity) else {
        return;
    };
    match tokio::time::timeout(
        Duration::from_millis(SNAPSHOT_CACHE_TIMEOUT_MS),
        store.store(key, bytes),
    )
    .await
    {
        Ok(Ok(())) => {}
        Ok(Err(error)) => {
            tracing::warn!(%error, "Blog public comments snapshot cache write failed");
        }
        Err(_) => {
            tracing::warn!("Blog public comments snapshot cache write timed out");
        }
    }
}

async fn load_snapshot_best_effort(
    store: &dyn PublicCommentsSnapshotStore,
    identity: &PublicCommentsSnapshotIdentity,
) -> Option<PublicCommentsSnapshotEnvelope> {
    let key = snapshot_key(identity)?;
    let bytes = match tokio::time::timeout(
        Duration::from_millis(SNAPSHOT_CACHE_TIMEOUT_MS),
        store.load(&key),
    )
    .await
    {
        Ok(Ok(Some(bytes))) if bytes.len() <= MAX_PUBLIC_COMMENTS_SNAPSHOT_BYTES => bytes,
        Ok(Ok(Some(bytes))) => {
            tracing::warn!(
                encoded_bytes = bytes.len(),
                maximum_bytes = MAX_PUBLIC_COMMENTS_SNAPSHOT_BYTES,
                "Blog public comments snapshot cache payload exceeded the bounded size"
            );
            return None;
        }
        Ok(Ok(None)) => return None,
        Ok(Err(error)) => {
            tracing::warn!(%error, "Blog public comments snapshot cache read failed");
            return None;
        }
        Err(_) => {
            tracing::warn!("Blog public comments snapshot cache read timed out");
            return None;
        }
    };

    let snapshot: PublicCommentsSnapshotEnvelope = match serde_json::from_slice(&bytes) {
        Ok(snapshot) => snapshot,
        Err(error) => {
            tracing::warn!(%error, "Blog public comments snapshot cache payload was invalid");
            return None;
        }
    };
    if !snapshot_matches(&snapshot, identity) {
        tracing::warn!("Blog public comments snapshot cache identity or visibility check failed");
        return None;
    }
    Some(snapshot)
}

fn snapshot_matches(
    snapshot: &PublicCommentsSnapshotEnvelope,
    identity: &PublicCommentsSnapshotIdentity,
) -> bool {
    snapshot.schema_version == SNAPSHOT_SCHEMA_VERSION
        && snapshot.identity == *identity
        && snapshot.items.len() <= identity.per_page as usize
        && snapshot.total >= snapshot.items.len() as u64
        && snapshot
            .items
            .iter()
            .all(|item| item.post_id == identity.post_id && item.status == "approved")
}

fn snapshot_key(identity: &PublicCommentsSnapshotIdentity) -> Option<String> {
    let encoded = match serde_json::to_vec(identity) {
        Ok(encoded) => encoded,
        Err(error) => {
            tracing::warn!(%error, "Blog public comments snapshot identity serialization failed");
            return None;
        }
    };
    const HEX: &[u8; 16] = b"0123456789abcdef";
    let digest = sha256_digest(&[b"blog-public-comments-snapshot-v3\0", encoded.as_slice()]);
    let mut hex = String::with_capacity(digest.len() * 2);
    for byte in digest {
        hex.push(HEX[(byte >> 4) as usize] as char);
        hex.push(HEX[(byte & 0x0f) as usize] as char);
    }
    Some(format!("snapshot:{hex}"))
}

fn degraded_availability(error: &BlogError) -> Option<PublicCommentsAvailability> {
    if matches!(error, BlogError::CommentsUnavailable) {
        return Some(PublicCommentsAvailability::Unavailable);
    }
    if matches!(error, BlogError::CommentsTimeout) {
        return Some(PublicCommentsAvailability::Timeout);
    }

    let BlogError::Rich(error) = error else {
        return None;
    };
    match error.kind {
        ErrorKind::ExternalService => Some(PublicCommentsAvailability::Unavailable),
        ErrorKind::Timeout => Some(PublicCommentsAvailability::Timeout),
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use async_trait::async_trait;
    use rustok_core::error::RichError;

    fn identity(tenant_id: Uuid, post_id: Uuid, page: u64) -> PublicCommentsSnapshotIdentity {
        PublicCommentsSnapshotIdentity {
            tenant_id,
            post_id,
            requested_locale: "fr".to_string(),
            fallback_locale: Some("en".to_string()),
            public_channel_slug: Some("web".to_string()),
            page,
            per_page: 20,
            projection_revision: 99,
        }
    }

    fn approved_item(post_id: Uuid) -> CommentListItem {
        CommentListItem {
            id: Uuid::new_v4(),
            locale: "fr".to_string(),
            effective_locale: "fr".to_string(),
            post_id,
            author_id: Some(Uuid::new_v4()),
            content_preview: "cached".to_string(),
            revision: 1,
            status: "approved".to_string(),
            parent_comment_id: None,
            created_at: "2026-08-09T00:00:00Z".to_string(),
        }
    }

    #[test]
    fn disabled_or_unavailable_discussion_never_replays_a_snapshot() {
        let disabled = disabled_comments();
        assert_eq!(disabled.availability, PublicCommentsAvailability::Disabled);
        assert!(!disabled.cached_snapshot);
        assert!(disabled.items.is_empty());
        assert_eq!(disabled.total, 0);

        let unavailable = unavailable_comments();
        assert_eq!(
            unavailable.availability,
            PublicCommentsAvailability::Unavailable
        );
        assert!(!unavailable.cached_snapshot);
        assert!(unavailable.items.is_empty());
        assert_eq!(unavailable.total, 0);
    }

    #[test]
    fn missing_comments_capability_is_a_degraded_unavailable_state() {
        assert_eq!(
            degraded_availability(&BlogError::CommentsUnavailable),
            Some(PublicCommentsAvailability::Unavailable)
        );
    }

    #[test]
    fn stable_projection_revision_rejects_cursor_changes() {
        assert_eq!(stable_projection_revision(10, 10), Some(10));
        assert_eq!(stable_projection_revision(10, 11), None);
    }

    #[test]
    fn snapshot_key_is_tenant_post_and_page_scoped() {
        let tenant_id = Uuid::new_v4();
        let post_id = Uuid::new_v4();
        assert_ne!(
            snapshot_key(&identity(tenant_id, post_id, 1)),
            snapshot_key(&identity(tenant_id, post_id, 2))
        );
        assert_ne!(
            snapshot_key(&identity(tenant_id, post_id, 1)),
            snapshot_key(&identity(Uuid::new_v4(), post_id, 1))
        );
        let mut different_channel = identity(tenant_id, post_id, 1);
        different_channel.public_channel_slug = Some("mobile".to_string());
        assert_ne!(
            snapshot_key(&identity(tenant_id, post_id, 1)),
            snapshot_key(&different_channel)
        );
    }

    #[test]
    fn snapshot_validation_rejects_cross_post_and_non_approved_rows() {
        let tenant_id = Uuid::new_v4();
        let post_id = Uuid::new_v4();
        let identity = identity(tenant_id, post_id, 1);
        let valid = PublicCommentsSnapshotEnvelope {
            schema_version: SNAPSHOT_SCHEMA_VERSION,
            identity: identity.clone(),
            items: vec![approved_item(post_id)],
            total: 1,
        };
        assert!(snapshot_matches(&valid, &identity));

        let mut cross_post = valid.clone();
        cross_post.items[0].post_id = Uuid::new_v4();
        assert!(!snapshot_matches(&cross_post, &identity));

        let mut pending = valid;
        pending.items[0].status = "pending".to_string();
        assert!(!snapshot_matches(&pending, &identity));
    }

    #[test]
    fn snapshot_key_changes_when_projection_cursor_changes() {
        let tenant_id = Uuid::new_v4();
        let post_id = Uuid::new_v4();
        let identity = identity(tenant_id, post_id, 1);
        let mut changed = identity.clone();
        changed.projection_revision = 100;
        assert_ne!(snapshot_key(&identity), snapshot_key(&changed));
    }

    #[test]
    fn snapshot_validation_rejects_stale_projection_cursor() {
        let tenant_id = Uuid::new_v4();
        let post_id = Uuid::new_v4();
        let identity = identity(tenant_id, post_id, 1);
        let valid = PublicCommentsSnapshotEnvelope {
            schema_version: SNAPSHOT_SCHEMA_VERSION,
            identity: identity.clone(),
            items: vec![approved_item(post_id)],
            total: 1,
        };
        let mut stale = valid.clone();
        stale.identity.projection_revision = 100;
        assert!(!snapshot_matches(&stale, &identity));
    }

    struct HangingSnapshotStore;

    #[async_trait]
    impl PublicCommentsSnapshotStore for HangingSnapshotStore {
        async fn load(&self, _key: &str) -> Result<Option<Vec<u8>>, String> {
            std::future::pending::<Result<Option<Vec<u8>>, String>>().await
        }

        async fn store(&self, _key: String, _value: Vec<u8>) -> Result<(), String> {
            std::future::pending::<Result<(), String>>().await
        }
    }

    #[tokio::test]
    async fn snapshot_cache_reads_and_writes_are_bounded() {
        let store = HangingSnapshotStore;
        let identity = identity(Uuid::new_v4(), Uuid::new_v4(), 1);
        let started = std::time::Instant::now();
        assert!(load_snapshot_best_effort(&store, &identity).await.is_none());
        store_snapshot_best_effort(&store, &identity, &[approved_item(identity.post_id)], 1).await;
        assert!(started.elapsed() < Duration::from_secs(2));
    }

    #[test]
    fn only_external_service_and_timeout_errors_degrade() {
        let unavailable = BlogError::Rich(Box::new(RichError::new(
            ErrorKind::ExternalService,
            "unavailable",
        )));
        let timeout = BlogError::Rich(Box::new(RichError::new(ErrorKind::Timeout, "timeout")));
        let validation = BlogError::Rich(Box::new(RichError::new(
            ErrorKind::Validation,
            "validation",
        )));

        assert_eq!(
            degraded_availability(&unavailable),
            Some(PublicCommentsAvailability::Unavailable)
        );
        assert_eq!(
            degraded_availability(&timeout),
            Some(PublicCommentsAvailability::Timeout)
        );
        assert_eq!(
            degraded_availability(&BlogError::CommentsTimeout),
            Some(PublicCommentsAvailability::Timeout)
        );
        assert_eq!(degraded_availability(&validation), None);
    }
}

#[cfg(test)]
mod degraded_read_tests {
    use super::*;

    #[test]
    fn owner_outages_never_return_cached_public_comments() {
        for availability in [
            PublicCommentsAvailability::Unavailable,
            PublicCommentsAvailability::Timeout,
        ] {
            let response = degraded_comments(availability);
            assert_eq!(response.availability, availability);
            assert!(!response.cached_snapshot);
            assert!(response.items.is_empty());
            assert_eq!(response.total, 0);
        }
    }
}
