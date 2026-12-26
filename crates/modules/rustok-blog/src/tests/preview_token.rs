//! Preview-token lifecycle regressions: TTL bounds, draft-only minting, revocation,
//! and tenant-scoped retention.

use chrono::{Duration, Utc};
use rustok_core::events::TransactionalEventBus;
use sea_orm::{
    ActiveModelTrait, ColumnTrait, DatabaseConnection, EntityTrait, PaginatorTrait, QueryFilter,
    Set,
};
use uuid::Uuid;

use super::hardening::{
    admin, create_draft_post, post_service, set_blog_module_enabled, setup_hardening_schema,
};
use crate::BlogError;
use crate::entities::blog_preview_token;
use crate::services::PreviewTokenService;
use crate::services::preview_token::{
    MAX_ACTIVE_PREVIEW_TOKENS_PER_POST, MAX_PREVIEW_TOKEN_CLEANUP_BATCH,
    MAX_PREVIEW_TOKEN_LIST_LIMIT,
};

/// The length bound the service enforces; the constant lives in the service module.
const MAX_TTL_HOURS: i64 = 720;

fn token_service(
    db: &DatabaseConnection,
    event_bus: &TransactionalEventBus,
) -> PreviewTokenService {
    PreviewTokenService::new(db.clone(), event_bus.clone())
}

/// Writes a token that is already expired, which the service can no longer mint.
async fn insert_expired_token(
    db: &DatabaseConnection,
    tenant_id: Uuid,
    post_id: Uuid,
    hours_ago: i64,
) -> Uuid {
    let id = Uuid::new_v4();
    let created = Utc::now() - Duration::hours(hours_ago);
    let tx = sea_orm::TransactionTrait::begin(db).await.unwrap();
    rustok_api::StorageScope::try_from(tenant_id)
        .unwrap()
        .insert_on::<blog_preview_token::Entity>(
            &tx,
            [blog_preview_token::Model {
                id: id,
                post_id: post_id,
                token: format!("expired-{id}"),
                created_by: None,
                expires_at: created.into(),
                created_at: created.into(),
            }],
        )
        .await
        .unwrap();
    tx.commit().await.unwrap();
    id
}

async fn token_rows(db: &DatabaseConnection, tenant_id: Uuid) -> u64 {
    blog_preview_token::Entity::find()
        .filter(
            rustok_api::StorageScope::try_from(tenant_id)
                .unwrap()
                .predicate::<blog_preview_token::Entity>(),
        )
        .count(db)
        .await
        .expect("token count should be readable")
}

#[tokio::test]
async fn preview_token_ttl_bounds_reject_zero_and_values_above_the_maximum() {
    let (db, event_bus) = setup_hardening_schema().await;
    let tenant_id = Uuid::new_v4();
    set_blog_module_enabled(&db, tenant_id, true).await;
    let post_id = create_draft_post(&db, &event_bus, tenant_id, "ttl-bounds").await;
    let service = token_service(&db, &event_bus);

    for requested in [0_i64, -1, MAX_TTL_HOURS + 1] {
        let error = service
            .create_token(
                rustok_api::StorageScope::try_from(tenant_id).unwrap(),
                post_id,
                admin(),
                Some(requested),
            )
            .await
            .expect_err("an out-of-range TTL must be refused");
        assert!(
            matches!(error, BlogError::Validation(_)),
            "TTL {requested} must be reported as a validation error, got {error:?}"
        );
    }

    // The bounds themselves are accepted, so the refusal above is the range and not
    // an accidental off-by-one.
    service
        .create_token(
            rustok_api::StorageScope::try_from(tenant_id).unwrap(),
            post_id,
            admin(),
            Some(1),
        )
        .await
        .expect("the minimum TTL must be accepted");
    service
        .create_token(
            rustok_api::StorageScope::try_from(tenant_id).unwrap(),
            post_id,
            admin(),
            Some(MAX_TTL_HOURS),
        )
        .await
        .expect("the maximum TTL must be accepted");
}

#[tokio::test]
async fn preview_token_minting_is_draft_only() {
    let (db, event_bus) = setup_hardening_schema().await;
    let tenant_id = Uuid::new_v4();
    set_blog_module_enabled(&db, tenant_id, true).await;
    let post_id = create_draft_post(&db, &event_bus, tenant_id, "draft-only").await;
    let service = token_service(&db, &event_bus);
    let posts = post_service(&db, &event_bus);

    service
        .create_token(
            rustok_api::StorageScope::try_from(tenant_id).unwrap(),
            post_id,
            admin(),
            None,
        )
        .await
        .expect("a draft may be previewed");

    posts
        .publish_post(
            rustok_api::StorageScope::try_from(tenant_id).unwrap(),
            post_id,
            admin(),
        )
        .await
        .expect("the draft should publish");
    let published = service
        .create_token(
            rustok_api::StorageScope::try_from(tenant_id).unwrap(),
            post_id,
            admin(),
            None,
        )
        .await
        .expect_err("a published post must not mint a preview token");
    assert!(matches!(published, BlogError::Validation(_)));

    posts
        .archive_post(
            rustok_api::StorageScope::try_from(tenant_id).unwrap(),
            post_id,
            admin(),
            None,
        )
        .await
        .expect("the post should archive");
    let archived = service
        .create_token(
            rustok_api::StorageScope::try_from(tenant_id).unwrap(),
            post_id,
            admin(),
            None,
        )
        .await
        .expect_err("an archived post must not mint a preview token");
    assert!(matches!(archived, BlogError::Validation(_)));
}

#[tokio::test]
async fn preview_token_reads_stop_after_revocation_and_expiry() {
    let (db, event_bus) = setup_hardening_schema().await;
    let tenant_id = Uuid::new_v4();
    let foreign_tenant = Uuid::new_v4();
    set_blog_module_enabled(&db, tenant_id, true).await;
    set_blog_module_enabled(&db, foreign_tenant, true).await;
    let post_id = create_draft_post(&db, &event_bus, tenant_id, "revoked").await;
    let service = token_service(&db, &event_bus);

    let token = service
        .create_token(
            rustok_api::StorageScope::try_from(tenant_id).unwrap(),
            post_id,
            admin(),
            None,
        )
        .await
        .expect("a draft may be previewed");
    let preview = service
        .get_post_by_token(
            token
                .token
                .as_deref()
                .expect("a created token carries its one-time plaintext"),
            "en",
            None,
        )
        .await
        .expect("token read should not fail")
        .expect("a live token must resolve");
    assert_eq!(preview.id, post_id);

    service
        .revoke_token(
            rustok_api::StorageScope::try_from(tenant_id).unwrap(),
            token.id,
            admin(),
        )
        .await
        .expect("revocation should succeed");
    assert!(
        service
            .get_post_by_token(
                token
                    .token
                    .as_deref()
                    .expect("a created token carries its one-time plaintext"),
                "en",
                None
            )
            .await
            .expect("token read should not fail")
            .is_none(),
        "a revoked token must stop resolving"
    );

    // A missing token is reported as a missing token, and another tenant cannot reach
    // this tenant's token ids.
    for owner in [tenant_id, foreign_tenant] {
        let error = service
            .revoke_token(
                rustok_api::StorageScope::try_from(owner).unwrap(),
                token.id,
                admin(),
            )
            .await
            .expect_err("revoking a missing token must fail");
        assert!(matches!(error, BlogError::PreviewTokenNotFound(id) if id == token.id));
    }

    // Expire a genuinely minted credential without changing its digest.
    // A fabricated plaintext in the digest column would fail lookup even
    // without the expiry check, making this regression vacuous.
    let expired = service
        .create_token(
            rustok_api::StorageScope::try_from(tenant_id).unwrap(),
            post_id,
            admin(),
            None,
        )
        .await
        .expect("mint a second token");
    let plaintext = expired.token.as_deref().expect("one-time plaintext");
    assert!(
        service
            .get_post_by_token(plaintext, "en", None)
            .await
            .expect("live token lookup")
            .is_some()
    );
    let mut stored: blog_preview_token::ActiveModel =
        blog_preview_token::Entity::find_by_id(expired.id)
            .one(&db)
            .await
            .expect("lookup")
            .expect("token exists")
            .into();
    let now = Utc::now();
    stored.created_at = Set((now - Duration::hours(2)).into());
    stored.expires_at = Set((now - Duration::hours(1)).into());
    stored.update(&db).await.expect("expire token");
    assert!(
        service
            .get_post_by_token(plaintext, "en", None)
            .await
            .expect("token read should not fail")
            .is_none(),
        "an expired token must stop resolving"
    );
}

#[tokio::test]
async fn preview_token_read_fails_closed_when_blog_is_disabled_for_the_tenant() {
    let (db, event_bus) = setup_hardening_schema().await;
    let tenant_id = Uuid::new_v4();
    set_blog_module_enabled(&db, tenant_id, true).await;
    let post_id = create_draft_post(&db, &event_bus, tenant_id, "gate").await;
    let service = token_service(&db, &event_bus);

    let token = service
        .create_token(
            rustok_api::StorageScope::try_from(tenant_id).unwrap(),
            post_id,
            admin(),
            None,
        )
        .await
        .expect("a draft may be previewed");
    assert!(
        service
            .get_post_by_token(
                token
                    .token
                    .as_deref()
                    .expect("a created token carries its one-time plaintext"),
                "en",
                None
            )
            .await
            .expect("token read should not fail")
            .is_some(),
        "the enabled tenant resolves the token"
    );

    set_blog_module_enabled(&db, tenant_id, false).await;
    assert!(
        service
            .get_post_by_token(
                token
                    .token
                    .as_deref()
                    .expect("a created token carries its one-time plaintext"),
                "en",
                None
            )
            .await
            .expect("token read should not fail")
            .is_none(),
        "a disabled tenant must not keep serving previews from minted tokens"
    );
}

#[tokio::test]
async fn preview_token_cleanup_is_tenant_scoped_and_bounded() {
    let (db, event_bus) = setup_hardening_schema().await;
    let tenant_id = Uuid::new_v4();
    let other_tenant = Uuid::new_v4();
    set_blog_module_enabled(&db, tenant_id, true).await;
    set_blog_module_enabled(&db, other_tenant, true).await;
    let post_id = create_draft_post(&db, &event_bus, tenant_id, "cleanup").await;
    let other_post_id = create_draft_post(&db, &event_bus, other_tenant, "cleanup-other").await;
    let service = token_service(&db, &event_bus);

    let live = service
        .create_token(
            rustok_api::StorageScope::try_from(tenant_id).unwrap(),
            post_id,
            admin(),
            Some(1),
        )
        .await
        .expect("a draft may be previewed");
    let newer = insert_expired_token(&db, tenant_id, post_id, 3).await;
    let older = insert_expired_token(&db, tenant_id, post_id, 4).await;
    insert_expired_token(&db, other_tenant, other_post_id, 3).await;

    let mut expected_tenants = vec![tenant_id, other_tenant];
    expected_tenants.sort_unstable();
    assert_eq!(
        service
            .expired_token_scopes()
            .await
            .expect("tenant discovery").into_iter().map(rustok_api::StorageScope::for_adapter).collect::<Vec<_>>(),
        expected_tenants
    );

    // A zero limit is clamped to one row, so housekeeping stays bounded instead of
    // deleting the whole backlog in one call.
    assert_eq!(
        service
            .cleanup_expired(rustok_api::StorageScope::try_from(tenant_id).unwrap(), 0)
            .await
            .expect("cleanup should run"),
        1
    );
    assert!(
        blog_preview_token::Entity::find_by_id(older)
            .one(&db)
            .await
            .expect("older lookup")
            .is_none()
    );
    assert!(
        blog_preview_token::Entity::find_by_id(newer)
            .one(&db)
            .await
            .expect("newer lookup")
            .is_some()
    );
    assert_eq!(
        service
            .cleanup_expired(
                rustok_api::StorageScope::try_from(tenant_id).unwrap(),
                MAX_PREVIEW_TOKEN_CLEANUP_BATCH
            )
            .await
            .expect("cleanup should run"),
        1
    );
    assert_eq!(
        service
            .cleanup_expired(
                rustok_api::StorageScope::try_from(tenant_id).unwrap(),
                MAX_PREVIEW_TOKEN_CLEANUP_BATCH
            )
            .await
            .expect("cleanup should run"),
        0,
        "the tenant backlog is drained"
    );
    assert!(
        service
            .get_post_by_token(
                live.token
                    .as_deref()
                    .expect("a created token carries its one-time plaintext"),
                "en",
                None
            )
            .await
            .expect("token read should not fail")
            .is_some(),
        "cleanup must not touch unexpired tokens"
    );
    assert_eq!(
        token_rows(&db, other_tenant).await,
        1,
        "another tenant's expired tokens are untouched"
    );
    assert_eq!(
        service
            .cleanup_expired(
                rustok_api::StorageScope::try_from(other_tenant).unwrap(),
                MAX_PREVIEW_TOKEN_CLEANUP_BATCH
            )
            .await
            .expect("cleanup should run"),
        1,
        "each tenant drains its own backlog"
    );
}

/// A token authorizes a read of a draft only. Leaving the draft state revokes the row, so
/// the authorization cannot come back to life when the post returns to draft, and the row
/// does not linger as a credential for a post that is published or archived.
#[tokio::test]
async fn leaving_draft_revokes_the_post_preview_tokens() {
    let (db, event_bus) = setup_hardening_schema().await;
    let tenant_id = Uuid::new_v4();
    let other_tenant = Uuid::new_v4();
    set_blog_module_enabled(&db, tenant_id, true).await;
    set_blog_module_enabled(&db, other_tenant, true).await;
    let service = token_service(&db, &event_bus);
    let posts = post_service(&db, &event_bus);
    let post_id = create_draft_post(&db, &event_bus, tenant_id, "leave-draft").await;
    let other_post_id = create_draft_post(&db, &event_bus, other_tenant, "leave-draft-other").await;

    let token = service
        .create_token(
            rustok_api::StorageScope::try_from(tenant_id).unwrap(),
            post_id,
            admin(),
            None,
        )
        .await
        .expect("a draft may be previewed");
    let _other_token = service
        .create_token(
            rustok_api::StorageScope::try_from(other_tenant).unwrap(),
            other_post_id,
            admin(),
            None,
        )
        .await
        .expect("a draft may be previewed");
    assert!(
        service
            .get_post_by_token(
                token
                    .token
                    .as_deref()
                    .expect("a created token carries its one-time plaintext"),
                "en",
                None
            )
            .await
            .expect("token read should not fail")
            .is_some(),
        "a live token resolves its draft"
    );

    posts
        .publish_post(
            rustok_api::StorageScope::try_from(tenant_id).unwrap(),
            post_id,
            admin(),
        )
        .await
        .expect("the draft should publish");
    assert_eq!(
        token_rows(&db, tenant_id).await,
        0,
        "publishing revokes the post's preview tokens"
    );
    assert!(
        service
            .get_post_by_token(
                token
                    .token
                    .as_deref()
                    .expect("a created token carries its one-time plaintext"),
                "en",
                None
            )
            .await
            .expect("token read should not fail")
            .is_none(),
        "a token of a published post must not resolve"
    );
    assert_eq!(
        token_rows(&db, other_tenant).await,
        1,
        "another tenant's tokens stay untouched"
    );

    // The post returns to draft, but the authorization revoked by leaving the draft state
    // must not be resurrected by `unpublish`.
    posts
        .unpublish_post(
            rustok_api::StorageScope::try_from(tenant_id).unwrap(),
            post_id,
            admin(),
        )
        .await
        .expect("the post should unpublish");
    assert!(
        service
            .get_post_by_token(
                token
                    .token
                    .as_deref()
                    .expect("a created token carries its one-time plaintext"),
                "en",
                None
            )
            .await
            .expect("token read should not fail")
            .is_none(),
        "an unpublished draft does not revive a revoked preview token"
    );

    // The same rule holds for the archive transition: a token minted for a fresh draft is
    // revoked when the post is published and again when it is archived.
    let archived_token = service
        .create_token(
            rustok_api::StorageScope::try_from(tenant_id).unwrap(),
            post_id,
            admin(),
            None,
        )
        .await
        .expect("a draft may be previewed");
    assert_eq!(token_rows(&db, tenant_id).await, 1);
    posts
        .publish_post(
            rustok_api::StorageScope::try_from(tenant_id).unwrap(),
            post_id,
            admin(),
        )
        .await
        .expect("the post should publish again");
    assert_eq!(
        token_rows(&db, tenant_id).await,
        0,
        "the second publication revokes the new token as well"
    );
    posts
        .archive_post(
            rustok_api::StorageScope::try_from(tenant_id).unwrap(),
            post_id,
            admin(),
            None,
        )
        .await
        .expect("the post should archive");
    assert_eq!(
        token_rows(&db, tenant_id).await,
        0,
        "an archived post keeps no preview tokens"
    );
    assert!(
        service
            .get_post_by_token(
                archived_token
                    .token
                    .as_deref()
                    .expect("a created token carries its one-time plaintext"),
                "en",
                None
            )
            .await
            .expect("token read should not fail")
            .is_none(),
        "a token of an archived post must not resolve"
    );
    assert_eq!(
        token_rows(&db, other_tenant).await,
        1,
        "the other tenant's live token survives the whole lifecycle"
    );
}

#[tokio::test]
async fn preview_tokens_are_stored_as_digests_and_never_listed() {
    let (db, event_bus) = setup_hardening_schema().await;
    let tenant_id = Uuid::new_v4();
    set_blog_module_enabled(&db, tenant_id, true).await;
    let post_id = create_draft_post(&db, &event_bus, tenant_id, "digest-storage").await;
    let service = token_service(&db, &event_bus);

    let created = service
        .create_token(
            rustok_api::StorageScope::try_from(tenant_id).unwrap(),
            post_id,
            admin(),
            None,
        )
        .await
        .expect("a draft may be previewed");
    let plaintext = created
        .token
        .clone()
        .expect("the create result carries the one-time plaintext");

    assert!(!format!("{created:?}").contains(&plaintext));

    let stored = blog_preview_token::Entity::find_by_id(created.id)
        .one(&db)
        .await
        .expect("token row should be readable")
        .expect("token row should exist");
    assert_ne!(
        stored.token, plaintext,
        "the database must never store a usable preview token"
    );
    assert_eq!(
        stored.token.len(),
        64,
        "the stored value is a SHA-256 hex digest"
    );
    assert!(
        stored.token.chars().all(|c| c.is_ascii_hexdigit()),
        "the stored value is a hex digest"
    );

    let listed = service
        .list_tokens(
            rustok_api::StorageScope::try_from(tenant_id).unwrap(),
            post_id,
            admin(),
        )
        .await
        .expect("the author may list token metadata");
    assert_eq!(listed.len(), 1);
    assert!(
        listed[0].token.is_none(),
        "a token listing must not carry a credential"
    );

    // The plaintext still resolves exactly once through the digest lookup.
    assert!(
        service
            .get_post_by_token(&plaintext, "en", None)
            .await
            .expect("token read should not fail")
            .is_some(),
        "the minted plaintext resolves through its stored digest"
    );
}

/// Minting is capped per post: the oldest live token is evicted instead of
/// letting a long-lived draft accumulate an unbounded set of live credentials.
#[tokio::test]
async fn preview_token_minting_is_capped_per_post() {
    let (db, event_bus) = setup_hardening_schema().await;
    let tenant_id = Uuid::new_v4();
    set_blog_module_enabled(&db, tenant_id, true).await;
    let post_id = create_draft_post(&db, &event_bus, tenant_id, "active-cap").await;
    let service = token_service(&db, &event_bus);

    let mut minted = Vec::new();
    for _ in 0..MAX_ACTIVE_PREVIEW_TOKENS_PER_POST {
        let token = service
            .create_token(
                rustok_api::StorageScope::try_from(tenant_id).unwrap(),
                post_id,
                admin(),
                None,
            )
            .await
            .expect("a draft may be previewed");
        minted.push(token);
    }
    assert_eq!(
        token_rows(&db, tenant_id).await as usize,
        MAX_ACTIVE_PREVIEW_TOKENS_PER_POST,
        "the cap is reached exactly"
    );

    let newest = service
        .create_token(
            rustok_api::StorageScope::try_from(tenant_id).unwrap(),
            post_id,
            admin(),
            None,
        )
        .await
        .expect("the cap evicts instead of refusing the mint");

    assert_eq!(
        token_rows(&db, tenant_id).await as usize,
        MAX_ACTIVE_PREVIEW_TOKENS_PER_POST,
        "the row count stays at the cap"
    );
    // Several tokens can share a `created_at` timestamp inside one loop, so the
    // test asserts the eviction *count*, not which tied row lost.
    let mut still_live = 0;
    for token in &minted {
        if service
            .get_post_by_token(
                token
                    .token
                    .as_deref()
                    .expect("a created token carries its one-time plaintext"),
                "en",
                None,
            )
            .await
            .expect("token read should not fail")
            .is_some()
        {
            still_live += 1;
        }
    }
    assert_eq!(
        still_live,
        MAX_ACTIVE_PREVIEW_TOKENS_PER_POST - 1,
        "minting at the cap evicts exactly one live credential"
    );
    assert!(
        service
            .get_post_by_token(
                newest
                    .token
                    .as_deref()
                    .expect("a created token carries its one-time plaintext"),
                "en",
                None,
            )
            .await
            .expect("token read should not fail")
            .is_some(),
        "the token minted at the cap still resolves"
    );

    let listed = service
        .list_tokens(
            rustok_api::StorageScope::try_from(tenant_id).unwrap(),
            post_id,
            admin(),
        )
        .await
        .expect("the author may list token metadata");
    assert!(
        listed.len() as u64 <= MAX_PREVIEW_TOKEN_LIST_LIMIT,
        "listing is bounded even when rows await cleanup"
    );
    assert_eq!(
        listed.len() as usize,
        MAX_ACTIVE_PREVIEW_TOKENS_PER_POST,
        "listing shows the live set"
    );
}
