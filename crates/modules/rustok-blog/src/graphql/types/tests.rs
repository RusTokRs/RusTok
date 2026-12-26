use super::{DomainUpdatePostInput, UpdatePostInput};
use async_graphql::MaybeUndefined;
use rustok_api::{Patch, RichTextDocument};
use uuid::Uuid;

#[test]
fn moderation_queue_never_manufactures_system_or_missing_list_authority() {
    use rustok_api::{AuthContext, Permission};
    use rustok_core::SecurityActorKind;
    let actor = Uuid::new_v4();
    let mut auth = AuthContext {
        user_id: actor,
        tenant_id: Uuid::new_v4(),
        session_id: Uuid::new_v4(),
        client_id: None,
        scopes: vec![],
        grant_type: "direct".into(),
        permissions: vec![Permission::COMMENTS_MODERATE],
    };
    assert!(super::comment_moderation_security(&auth).is_err());
    auth.permissions = vec![Permission::COMMENTS_LIST];
    assert!(super::comment_moderation_security(&auth).is_err());
    auth.permissions.push(Permission::COMMENTS_MODERATE);
    let security = super::comment_moderation_security(&auth).unwrap();
    assert_eq!(security.actor_kind, SecurityActorKind::User);
    assert_eq!(security.user_id, Some(actor));
    assert_eq!(security.permissions().len(), 2);
    auth.permissions = vec![Permission::COMMENTS_MANAGE];
    assert!(super::comment_moderation_security(&auth).is_ok());
}

#[test]
fn update_post_input_conversion_preserves_canonical_content() {
    let canonical = RichTextDocument::single_paragraph("canonical update");
    let input = UpdatePostInput {
        command_id: Uuid::new_v4(),
        locale: Some("en".to_string()),
        title: Some("Title".to_string()),
        content: Some(canonical.clone()),
        excerpt: MaybeUndefined::Undefined,
        slug: None,
        tags: None,
        category_id: MaybeUndefined::Undefined,
        featured_image_url: MaybeUndefined::Undefined,
        seo_title: MaybeUndefined::Undefined,
        seo_description: MaybeUndefined::Undefined,
        channel_slugs: None,
        version: 1,
        scheduled_at: MaybeUndefined::Undefined,
    };
    let domain: DomainUpdatePostInput = input.try_into().expect("valid update input converts");
    assert_eq!(domain.content, Some(canonical));
}

#[test]
fn update_post_input_conversion_preserves_patch_and_revision_semantics() {
    let canonical = RichTextDocument::single_paragraph("canonical update");
    let input = UpdatePostInput {
        command_id: Uuid::new_v4(),
        locale: Some("ru".to_string()),
        title: Some("Заголовок".to_string()),
        content: Some(canonical.clone()),
        excerpt: MaybeUndefined::Null,
        slug: Some("post".to_string()),
        tags: Some(vec!["tag".to_string()]),
        category_id: MaybeUndefined::Value(Uuid::nil()),
        featured_image_url: MaybeUndefined::Undefined,
        seo_title: MaybeUndefined::Value("SEO".to_string()),
        seo_description: MaybeUndefined::Null,
        channel_slugs: Some(vec!["web".to_string()]),
        version: 7,
        scheduled_at: MaybeUndefined::Undefined,
    };
    let domain: DomainUpdatePostInput = input.try_into().expect("valid update input converts");
    assert_eq!(domain.content, Some(canonical));
    assert_eq!(domain.excerpt, Patch::Clear);
    assert_eq!(domain.category_id, Patch::Set(Uuid::nil()));
    assert_eq!(domain.featured_image_url, Patch::Keep);
    assert_eq!(domain.seo_description, Patch::Clear);
    assert!(domain.metadata.is_none());
    assert_eq!(domain.version, 7);
}

#[test]
fn update_post_input_conversion_rejects_invalid_scheduled_at() {
    let input = UpdatePostInput {
        command_id: Uuid::new_v4(),
        locale: None,
        title: None,
        content: None,
        excerpt: MaybeUndefined::Undefined,
        slug: None,
        tags: None,
        category_id: MaybeUndefined::Undefined,
        featured_image_url: MaybeUndefined::Undefined,
        seo_title: MaybeUndefined::Undefined,
        seo_description: MaybeUndefined::Undefined,
        channel_slugs: None,
        version: 1,
        scheduled_at: MaybeUndefined::Value("next friday".to_string()),
    };
    assert!(matches!(
        DomainUpdatePostInput::try_from(input),
        Err(crate::BlogError::Validation(_))
    ));
}

#[test]
fn nested_post_binding_fails_closed_on_mismatch() {
    use crate::graphql::types::{GqlContentStatus, GqlPost};
    use rustok_api::TenantContext;

    let tenant = TenantContext {
        id: Uuid::new_v4(),
        name: "Tenant A".to_string(),
        slug: "tenant-a".to_string(),
        domain: None,
        settings: serde_json::json!({}),
        default_locale: "en".to_string(),
        is_active: true,
    };
    let mut post = GqlPost {
        storage: rustok_api::StorageScope::try_from(Uuid::new_v4()).unwrap(),
        id: Uuid::new_v4(),
        requested_locale: "en".to_string(),
        effective_locale: "en".to_string(),
        available_locales: vec!["en".to_string()],
        title: "Post".to_string(),
        slug: Some("post".to_string()),
        excerpt: None,
        content: rustok_api::RichTextView::default(),
        content_plain_text: String::new(),
        status: GqlContentStatus::Published,
        author_id: None,
        author_profile: None,
        category_id: None,
        category_name: None,
        created_at: String::new(),
        updated_at: String::new(),
        published_at: None,
        scheduled_at: None,
        is_pinned: false,
        pinned_at: None,
        tags: Vec::new(),
        featured_image_url: None,
        seo_title: None,
        seo_description: None,
        channel_slugs: Vec::new(),
        version: 1,
    };
    assert!(
        rustok_api::StorageScope::admitted(&tenant, None, Some(post.storage.for_adapter()))
            .is_err()
    );

    post.storage = rustok_api::StorageScope::from_active(&tenant).unwrap();
    assert_eq!(
        rustok_api::StorageScope::admitted(&tenant, None, Some(post.storage.for_adapter()))
            .unwrap(),
        post.storage
    );
}
