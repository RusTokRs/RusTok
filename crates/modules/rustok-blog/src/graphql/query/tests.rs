use super::ensure_public_blog_channel_enabled;
use super::visibility::{post_is_readable, security_context_from_auth};
use crate::BlogPostStatus;
use rustok_api::AuthContext;
use rustok_api::{RequestContext, context::ChannelResolutionSource};
use rustok_channel::{ChannelService, CreateChannelInput};
use rustok_core::{SecurityActorKind, SecurityContext, UserRole};
use rustok_test_utils::setup_test_db;
use sea_orm::DatabaseConnection;
use uuid::Uuid;

#[path = "../../../tests/support/schema.rs"]
mod schema;

#[test]
fn graphql_query_security_preserves_service_principal_identity() {
    let auth = AuthContext {
        user_id: Uuid::new_v4(),
        session_id: Uuid::nil(),
        tenant_id: Uuid::new_v4(),
        permissions: vec![rustok_api::Permission::BLOG_POSTS_READ],
        client_id: Some(Uuid::new_v4()),
        scopes: vec!["content:read".to_string()],
        grant_type: "client_credentials".to_string(),
    };

    let security = security_context_from_auth(&auth);
    assert_eq!(security.actor_kind, SecurityActorKind::Service);
    assert_eq!(security.user_id, None);
}
async fn setup_channel_db() -> DatabaseConnection {
    let db = setup_test_db().await;
    schema::apply_blog_schema(&db, crate::migrations::migrations())
        .await
        .expect("Blog and Channel prerequisites should apply");
    db
}

async fn seed_tenant(db: &DatabaseConnection, tenant_id: Uuid, slug: &str) {
    rustok_test_host::insert_project(db, tenant_id, &format!("{slug} tenant"), slug, "en", None)
    .await
    .expect("tenant should be inserted");
}

fn request_context(tenant_id: Uuid, channel_id: Uuid, channel_slug: &str) -> RequestContext {
    RequestContext {
        tenant_id,
        user_id: None,
        channel_id: Some(channel_id),
        channel_slug: Some(channel_slug.to_string()),
        channel_resolution_source: Some(ChannelResolutionSource::Host),
        locale: "en".to_string(),
        correlation_id: "test-correlation-id".to_string(),
    }
}

#[tokio::test]
async fn public_request_rejects_inactive_blog_channel() {
    let db = setup_channel_db().await;
    let tenant_id = Uuid::new_v4();
    seed_tenant(&db, tenant_id, "tenant-blog").await;
    let service = ChannelService::new(db.clone());
    let channel = service
        .create_channel(CreateChannelInput {
            tenant_id,
            slug: "blog-web".to_string(),
            name: "Blog Web".to_string(),
            settings: None,
        })
        .await
        .expect("channel should be created");
    service
        .set_channel_active(tenant_id, channel.id, false)
        .await
        .unwrap();

    let result = ensure_public_blog_channel_enabled(
        &crate::BlogChannelAvailability::new(Some(
            rustok_channel::ports::in_process_active_selection_port(db),
        )),
        rustok_api::StorageScope::try_from(tenant_id).unwrap(),
        Some(&request_context(tenant_id, channel.id, "blog-web")),
        false,
    )
    .await;

    assert!(
        result.is_err(),
        "public blog read-path must require an active channel"
    );
}

#[tokio::test]
async fn authorized_editor_bypasses_blog_channel_gate() {
    let db = setup_channel_db().await;
    let tenant_id = Uuid::new_v4();
    seed_tenant(&db, tenant_id, "tenant-blog").await;
    let service = ChannelService::new(db.clone());
    let channel = service
        .create_channel(CreateChannelInput {
            tenant_id,
            slug: "blog-web".to_string(),
            name: "Blog Web".to_string(),
            settings: None,
        })
        .await
        .expect("channel should be created");
    service
        .set_channel_active(tenant_id, channel.id, false)
        .await
        .unwrap();

    let result = ensure_public_blog_channel_enabled(
        &crate::BlogChannelAvailability::default(),
        rustok_api::StorageScope::try_from(tenant_id).unwrap(),
        Some(&request_context(tenant_id, channel.id, "blog-web")),
        true,
    )
    .await;

    assert!(
        result.is_ok(),
        "authenticated/admin blog flows must not be blocked"
    );
}

#[tokio::test]
async fn public_request_allows_active_blog_channel_without_module_binding() {
    let db = setup_channel_db().await;
    let tenant_id = Uuid::new_v4();
    seed_tenant(&db, tenant_id, "tenant-blog").await;
    let service = ChannelService::new(db.clone());
    let channel = service
        .create_channel(CreateChannelInput {
            tenant_id,
            slug: "blog-web".to_string(),
            name: "Blog Web".to_string(),
            settings: None,
        })
        .await
        .expect("channel should be created");

    let result = ensure_public_blog_channel_enabled(
        &crate::BlogChannelAvailability::new(Some(
            rustok_channel::ports::in_process_active_selection_port(db),
        )),
        rustok_api::StorageScope::try_from(tenant_id).unwrap(),
        Some(&request_context(tenant_id, channel.id, "blog-web")),
        false,
    )
    .await;

    assert!(result.is_ok(), "an active channel needs no Blog binding");
}

/// Visibility follows the caller's authority, not the presence of a token.
///
/// A signed-in customer sees exactly the public view (published, and visible in
/// the current channel); an editor with tenant-wide `blog_posts:read` sees
/// non-public and other-channel posts too. The previous rule treated *any*
/// authentication as authorization, which gave every customer a different view
/// of the same post than an anonymous reader.
#[test]
fn channel_visibility_follows_authority_not_authentication() {
    let channel_slugs = vec!["web".to_string()];
    let customer = SecurityContext::new(UserRole::Customer, Some(Uuid::new_v4()));
    let editor = SecurityContext::from_permissions(
        UserRole::Manager,
        Some(Uuid::new_v4()),
        [rustok_api::Permission::BLOG_POSTS_READ],
    );

    assert!(!post_is_readable(
        &customer,
        BlogPostStatus::Published,
        &channel_slugs,
        None,
        false,
    ));
    assert!(post_is_readable(
        &customer,
        BlogPostStatus::Published,
        &channel_slugs,
        Some("web"),
        false,
    ));
    assert!(!post_is_readable(
        &customer,
        BlogPostStatus::Draft,
        &channel_slugs,
        Some("web"),
        false,
    ));
    assert!(post_is_readable(
        &customer,
        BlogPostStatus::Draft,
        &channel_slugs,
        Some("web"),
        true,
    ));

    assert!(post_is_readable(
        &editor,
        BlogPostStatus::Draft,
        &channel_slugs,
        None,
        false,
    ));
    assert!(post_is_readable(
        &editor,
        BlogPostStatus::Published,
        &channel_slugs,
        Some("other"),
        false,
    ));
}

#[tokio::test]
async fn inactive_channel_error_is_redacted() {
    let db = setup_channel_db().await;
    let tenant_id = Uuid::new_v4();
    seed_tenant(&db, tenant_id, "tenant-blog").await;
    let service = ChannelService::new(db.clone());
    let channel = service
        .create_channel(CreateChannelInput {
            tenant_id,
            slug: "blog-web".to_string(),
            name: "Blog Web".to_string(),
            settings: None,
        })
        .await
        .expect("channel should be created");
    service
        .set_channel_active(tenant_id, channel.id, false)
        .await
        .unwrap();

    let request_context = RequestContext {
        tenant_id,
        user_id: None,
        channel_id: Some(channel.id),
        channel_slug: Some("blog-web".to_string()),
        channel_resolution_source: Some(ChannelResolutionSource::Query),
        locale: "en".to_string(),
        correlation_id: "test-correlation-id".to_string(),
    };

    let availability = crate::BlogChannelAvailability::new(Some(
        rustok_channel::ports::in_process_active_selection_port(db),
    ));
    let error = ensure_public_blog_channel_enabled(
        &availability,
        rustok_api::StorageScope::try_from(tenant_id).unwrap(),
        Some(&request_context),
        false,
    )
    .await
    .expect_err("inactive channel should be reported");

    assert_eq!(
        error.message,
        "Blog is not available for the current channel"
    );
}

#[tokio::test]
async fn resolved_channel_requires_a_provider_instead_of_falling_back() {
    let tenant_id = Uuid::new_v4();
    let availability = crate::BlogChannelAvailability::default();
    assert!(
        ensure_public_blog_channel_enabled(
            &availability,
            rustok_api::StorageScope::try_from(tenant_id).unwrap(),
            None,
            false
        )
        .await
        .is_ok()
    );
    let request = request_context(tenant_id, Uuid::new_v4(), "web");
    let error = ensure_public_blog_channel_enabled(
        &availability,
        rustok_api::StorageScope::try_from(tenant_id).unwrap(),
        Some(&request),
        false,
    )
    .await
    .unwrap_err();
    assert_eq!(error.message, "Unable to verify Blog channel availability");
}

#[tokio::test]
async fn resolved_channel_id_cannot_borrow_another_tenants_identity() {
    let db = setup_channel_db().await;
    let owner = Uuid::new_v4();
    let tenant = Uuid::new_v4();
    seed_tenant(&db, owner, "channel-owner").await;
    seed_tenant(&db, tenant, "channel-reader").await;
    let channel = ChannelService::new(db.clone())
        .create_channel(CreateChannelInput {
            tenant_id: owner,
            slug: "blog-web".into(),
            name: "Blog Web".into(),
            settings: None,
        })
        .await
        .unwrap();
    let availability = crate::BlogChannelAvailability::from_port(
        rustok_channel::ports::in_process_active_selection_port(db),
    );
    let request = request_context(tenant, channel.id, "blog-web");
    assert_eq!(
        availability
            .for_request(
                rustok_api::StorageScope::try_from(tenant).unwrap(),
                Some(&request)
            )
            .await
            .unwrap(),
        Some(false)
    );
}
