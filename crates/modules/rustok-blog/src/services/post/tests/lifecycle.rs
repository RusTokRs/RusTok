use super::super::commands::apply_status_transition_in_tx;
use super::*;

fn post_edit_input(version: i32) -> UpdatePostInput {
    UpdatePostInput {
        locale: None,
        title: None,
        content: None,
        excerpt: Patch::Keep,
        slug: None,
        tags: None,
        category_id: Patch::Keep,
        featured_image_url: Patch::Keep,
        seo_title: Patch::Keep,
        seo_description: Patch::Keep,
        channel_slugs: None,
        metadata: None,
        version,
        scheduled_at: Patch::Keep,
    }
}

#[tokio::test]
async fn stale_edit_preserves_owner_localized_rows_and_durable_events() {
    let db = setup_test_db().await;
    ensure_blog_schema(&db).await;
    let service = PostService::new(
        db.clone(),
        TransactionalEventBus::new(Arc::new(OutboxTransport::new(db.clone()))),
    );
    let tenant_id = Uuid::new_v4();
    let admin = SecurityContext::new(UserRole::Admin, Some(Uuid::new_v4()));
    let post_id = service
        .create_post(
            tenant_id,
            admin.clone(),
            CreatePostInput {
                command_id: uuid::Uuid::new_v4(),
                locale: "en".into(),
                title: "Original".into(),
                content: crate::richtext::article_document_from_plain_text("Body"),
                excerpt: Some("Original excerpt".into()),
                slug: Some("edit-cas".into()),
                publish: false,
                tags: vec![],
                category_id: None,
                featured_image_url: None,
                seo_title: None,
                seo_description: None,
                channel_slugs: None,
                metadata: None,
                scheduled_at: None,
            },
        )
        .await
        .unwrap();
    let original = service
        .get_post(tenant_id, admin.clone(), post_id, "en")
        .await
        .unwrap();
    service
        .update_post(
            tenant_id,
            post_id,
            admin.clone(),
            uuid::Uuid::new_v4(),
            UpdatePostInput {
                locale: Some("en".into()),
                title: Some("First writer".into()),
                excerpt: Patch::Set("First writer excerpt".into()),
                ..post_edit_input(original.version)
            },
        )
        .await
        .unwrap();
    let before = post_edit_persisted_state(&db, post_id).await;
    let result = service
        .update_post(
            tenant_id,
            post_id,
            admin.clone(),
            uuid::Uuid::new_v4(),
            UpdatePostInput {
                locale: Some("en".into()),
                title: Some("Stale writer".into()),
                excerpt: Patch::Clear,
                slug: Some("stale-route".into()),
                metadata: Some(serde_json::json!({"stale": true})),
                ..post_edit_input(original.version)
            },
        )
        .await;
    assert!(matches!(result, Err(BlogError::EditRejected(ref public)) if public.status == 409));
    assert_eq!(post_edit_persisted_state(&db, post_id).await, before);
    let saved = service
        .get_post(tenant_id, admin, post_id, "en")
        .await
        .unwrap();
    assert_eq!(saved.title, "First writer");
    assert_eq!(saved.excerpt.as_deref(), Some("First writer excerpt"));
    assert_eq!(saved.slug, "edit-cas");
}

#[tokio::test]
async fn persisted_patches_and_new_locale_validation_preserve_write_provenance() {
    let db = setup_test_db().await;
    ensure_blog_schema(&db).await;
    let service = PostService::new(
        db.clone(),
        TransactionalEventBus::new(Arc::new(OutboxTransport::new(db.clone()))),
    );
    let tenant_id = Uuid::new_v4();
    let admin = SecurityContext::new(UserRole::Admin, Some(Uuid::new_v4()));
    let post_id = service
        .create_post(
            tenant_id,
            admin.clone(),
            CreatePostInput {
                command_id: uuid::Uuid::new_v4(),
                locale: "en".into(),
                title: "English only".into(),
                content: crate::richtext::article_document_from_plain_text("English body"),
                excerpt: None,
                slug: Some("patch-provenance".into()),
                publish: false,
                tags: vec![],
                category_id: None,
                featured_image_url: None,
                seo_title: None,
                seo_description: None,
                channel_slugs: None,
                metadata: None,
                scheduled_at: None,
            },
        )
        .await
        .unwrap();
    let original = service
        .get_post(tenant_id, admin.clone(), post_id, "en")
        .await
        .unwrap();
    service
        .update_post(
            tenant_id,
            post_id,
            admin.clone(),
            uuid::Uuid::new_v4(),
            UpdatePostInput {
                locale: Some("en".into()),
                excerpt: Patch::Set("Summary".into()),
                seo_title: Patch::Set("SEO title".into()),
                seo_description: Patch::Set("SEO description".into()),
                featured_image_url: Patch::Set("/cover.png".into()),
                ..post_edit_input(original.version)
            },
        )
        .await
        .unwrap();
    let set = service
        .get_post(tenant_id, admin.clone(), post_id, "en")
        .await
        .unwrap();
    assert_eq!(set.excerpt.as_deref(), Some("Summary"));
    assert_eq!(set.seo_title.as_deref(), Some("SEO title"));
    assert_eq!(set.seo_description.as_deref(), Some("SEO description"));
    assert_eq!(set.featured_image_url.as_deref(), Some("/cover.png"));
    service
        .update_post(
            tenant_id,
            post_id,
            admin.clone(),
            uuid::Uuid::new_v4(),
            UpdatePostInput {
                metadata: Some(serde_json::json!({"reviewed": true})),
                ..post_edit_input(set.version)
            },
        )
        .await
        .unwrap();
    let kept = service
        .get_post(tenant_id, admin.clone(), post_id, "fr")
        .await
        .unwrap();
    assert_eq!(kept.effective_locale, "en");
    assert_eq!(kept.available_locales, ["en"]);
    assert_eq!(kept.excerpt, set.excerpt);
    assert_eq!(kept.seo_title, set.seo_title);
    assert_eq!(kept.seo_description, set.seo_description);
    assert_eq!(kept.featured_image_url, set.featured_image_url);

    let before = post_edit_persisted_state(&db, post_id).await;
    let rejected = service
        .update_post(
            tenant_id,
            post_id,
            admin.clone(),
            uuid::Uuid::new_v4(),
            UpdatePostInput {
                locale: Some("fr".into()),
                excerpt: Patch::Set("French summary without French title and body".into()),
                ..post_edit_input(kept.version)
            },
        )
        .await;
    assert!(matches!(rejected, Err(BlogError::EditRejected(ref public)) if public.status == 400));
    assert_eq!(post_edit_persisted_state(&db, post_id).await, before);

    service
        .update_post(
            tenant_id,
            post_id,
            admin.clone(),
            uuid::Uuid::new_v4(),
            UpdatePostInput {
                locale: Some("en".into()),
                excerpt: Patch::Clear,
                seo_title: Patch::Clear,
                seo_description: Patch::Clear,
                featured_image_url: Patch::Clear,
                ..post_edit_input(kept.version)
            },
        )
        .await
        .unwrap();
    let cleared = service
        .get_post(tenant_id, admin, post_id, "en")
        .await
        .unwrap();
    assert_eq!(cleared.excerpt, None);
    assert_eq!(cleared.seo_title, None);
    assert_eq!(cleared.seo_description, None);
    assert_eq!(cleared.featured_image_url, None);
    assert_eq!(cleared.available_locales, ["en"]);
}

async fn post_edit_persisted_state(
    db: &DatabaseConnection,
    post_id: Uuid,
) -> (
    blog_post::Model,
    Vec<blog_post_translation::Model>,
    Vec<rustok_outbox::SysEvent>,
) {
    let post = blog_post::Entity::find_by_id(post_id)
        .one(db)
        .await
        .unwrap()
        .unwrap();
    let translations = blog_post_translation::Entity::find()
        .filter(blog_post_translation::Column::PostId.eq(post_id))
        .order_by_asc(blog_post_translation::Column::Locale)
        .all(db)
        .await
        .unwrap();
    let events = rustok_outbox::entity::Entity::find()
        .order_by_asc(rustok_outbox::entity::Column::Id)
        .all(db)
        .await
        .unwrap();
    (post, translations, events)
}

#[tokio::test]
async fn deleting_post_purges_routes_before_target_and_rejects_cross_tenant_targets() {
    let db = setup_test_db().await;
    ensure_blog_schema(&db).await;

    let event_bus = TransactionalEventBus::new(Arc::new(OutboxTransport::new(db.clone())));
    let service = PostService::new(db.clone(), event_bus.clone());
    let route_owner = BlogPostRouteOwner::new(event_bus);
    let tenant_id = Uuid::new_v4();
    let foreign_tenant_id = Uuid::new_v4();
    let admin = SecurityContext::new(UserRole::Admin, Some(Uuid::new_v4()));

    let post_id = service
        .create_post(
            tenant_id,
            admin.clone(),
            CreatePostInput {
                command_id: Uuid::new_v4(),
                locale: "en".into(),
                title: "Routed draft".into(),
                content: crate::richtext::article_document_from_plain_text("Body"),
                excerpt: None,
                slug: Some("routed-draft".into()),
                publish: false,
                tags: vec![],
                category_id: None,
                featured_image_url: None,
                seo_title: None,
                seo_description: None,
                channel_slugs: None,
                metadata: None,
                scheduled_at: None,
            },
        )
        .await
        .unwrap();
    let foreign_post_id = service
        .create_post(
            foreign_tenant_id,
            admin.clone(),
            CreatePostInput {
                command_id: Uuid::new_v4(),
                locale: "en".into(),
                title: "Foreign draft".into(),
                content: crate::richtext::article_document_from_plain_text("Body"),
                excerpt: None,
                slug: Some("foreign-draft".into()),
                publish: false,
                tags: vec![],
                category_id: None,
                featured_image_url: None,
                seo_title: None,
                seo_description: None,
                channel_slugs: None,
                metadata: None,
                scheduled_at: None,
            },
        )
        .await
        .unwrap();

    let txn = db.begin().await.unwrap();
    let cross_tenant_target = route_owner
        .redirect_source_route_in_tx(
            &txn,
            tenant_id,
            admin.user_id,
            "/modules/blog?slug=foreign-alias",
            BLOG_POST_TARGET_TYPE,
            foreign_post_id,
            "/modules/blog?slug=foreign-draft",
        )
        .await;
    assert!(matches!(
        cross_tenant_target,
        Err(BlogError::PostNotFound(_))
    ));
    txn.rollback().await.unwrap();

    let txn = db.begin().await.unwrap();
    route_owner
        .redirect_retired_slug_in_tx(
            &txn,
            tenant_id,
            admin.user_id,
            post_id,
            "retired-draft",
            "routed-draft",
        )
        .await
        .unwrap();
    txn.commit().await.unwrap();

    let route_rows = crate::entities::blog_post_route::Entity::find()
        .filter(crate::entities::blog_post_route::Column::TenantId.eq(tenant_id))
        .filter(crate::entities::blog_post_route::Column::TargetId.eq(post_id))
        .all(&db)
        .await
        .unwrap();
    assert_eq!(route_rows.len(), 1);

    service
        .delete_post(tenant_id, post_id, admin.clone())
        .await
        .unwrap();

    let remaining_routes = crate::entities::blog_post_route::Entity::find()
        .filter(crate::entities::blog_post_route::Column::TenantId.eq(tenant_id))
        .filter(crate::entities::blog_post_route::Column::TargetId.eq(post_id))
        .all(&db)
        .await
        .unwrap();
    assert!(remaining_routes.is_empty());
    assert!(
        blog_post::Entity::find_by_id(post_id)
            .one(&db)
            .await
            .unwrap()
            .is_none()
    );
}

#[tokio::test]
async fn customer_cannot_create_or_read_draft_posts() {
    let db = setup_test_db().await;
    ensure_blog_schema(&db).await;

    let transport = OutboxTransport::new(db.clone());
    let event_bus = TransactionalEventBus::new(Arc::new(transport));
    let post_service = PostService::new(db.clone(), event_bus);

    let tenant_id = Uuid::new_v4();
    let admin = SecurityContext::new(UserRole::Admin, Some(Uuid::new_v4()));
    let customer = SecurityContext::new(UserRole::Customer, Some(Uuid::new_v4()));

    let denied_create = post_service
        .create_post(
            tenant_id,
            customer.clone(),
            CreatePostInput {
                command_id: uuid::Uuid::new_v4(),
                locale: "en".to_string(),
                title: "Customer draft".to_string(),
                content: crate::richtext::article_document_from_plain_text("Body"),
                excerpt: None,
                slug: Some("customer-draft".to_string()),
                publish: false,
                tags: vec![],
                category_id: None,
                featured_image_url: None,
                seo_title: None,
                seo_description: None,
                channel_slugs: None,
                metadata: None,
                scheduled_at: None,
            },
        )
        .await
        .expect_err("customer should not create posts");
    assert!(matches!(denied_create, BlogError::Forbidden(_)));

    let post_id = post_service
        .create_post(
            tenant_id,
            admin.clone(),
            CreatePostInput {
                command_id: uuid::Uuid::new_v4(),
                locale: "en".to_string(),
                title: "Admin draft".to_string(),
                content: crate::richtext::article_document_from_plain_text("Body"),
                excerpt: None,
                slug: Some("admin-draft".to_string()),
                publish: false,
                tags: vec![],
                category_id: None,
                featured_image_url: None,
                seo_title: None,
                seo_description: None,
                channel_slugs: None,
                metadata: None,
                scheduled_at: None,
            },
        )
        .await
        .expect("admin draft should be created");

    let denied_read = post_service
        .get_post(tenant_id, customer.clone(), post_id, "en")
        .await
        .expect_err("customer should not read drafts");
    assert!(matches!(denied_read, BlogError::Forbidden(_)));

    let listed = post_service
        .list_posts(
            tenant_id,
            customer,
            PostListQuery {
                per_page: Some(10),
                ..Default::default()
            },
        )
        .await
        .expect("customer listing should succeed");
    assert!(listed.items.is_empty());
    assert!(listed.next_cursor.is_none());
}

#[tokio::test]
async fn create_and_update_post_store_channel_visibility_in_typed_relation() {
    let db = setup_test_db().await;
    ensure_blog_schema(&db).await;

    let transport = OutboxTransport::new(db.clone());
    let event_bus = TransactionalEventBus::new(Arc::new(transport));
    let post_service = PostService::new(db.clone(), event_bus);

    let tenant_id = Uuid::new_v4();
    seed_tenant(&db, tenant_id).await;
    seed_channel(&db, tenant_id, "web").await;
    seed_channel(&db, tenant_id, "mobile").await;
    seed_channel(&db, tenant_id, "storefront").await;
    let admin = SecurityContext::new(UserRole::Admin, Some(Uuid::new_v4()));

    let post_id = post_service
        .create_post(
            tenant_id,
            admin.clone(),
            CreatePostInput {
                command_id: uuid::Uuid::new_v4(),
                locale: "en".to_string(),
                title: "Visible post".to_string(),
                content: crate::richtext::article_document_from_plain_text("Body"),
                excerpt: None,
                slug: Some("visible-post".to_string()),
                publish: true,
                tags: vec![],
                category_id: None,
                featured_image_url: None,
                seo_title: None,
                seo_description: None,
                channel_slugs: Some(vec![" Web ".to_string(), "mobile".to_string()]),
                metadata: Some(serde_json::json!({"custom": "value"})),
                scheduled_at: None,
            },
        )
        .await
        .expect("post should be created");

    let created = post_service
        .get_post(tenant_id, admin.clone(), post_id, "en")
        .await
        .expect("post should load");
    assert_eq!(
        created.channel_slugs,
        vec!["mobile".to_string(), "web".to_string()]
    );
    assert_eq!(created.metadata["custom"], "value");

    post_service
        .update_post(
            tenant_id,
            post_id,
            admin.clone(),
            uuid::Uuid::new_v4(),
            UpdatePostInput {
                locale: Some("en".to_string()),
                title: None,
                content: None,
                excerpt: Patch::Keep,
                slug: None,
                tags: None,
                category_id: Patch::Keep,
                featured_image_url: Patch::Keep,
                seo_title: Patch::Keep,
                seo_description: Patch::Keep,
                channel_slugs: Some(vec!["storefront".to_string()]),
                metadata: Some(serde_json::json!({"custom": "next"})),
                version: created.version,
                scheduled_at: Patch::Keep,
            },
        )
        .await
        .expect("post should update");

    let updated = post_service
        .get_post(tenant_id, admin, post_id, "en")
        .await
        .expect("updated post should load");
    assert_eq!(updated.channel_slugs, vec!["storefront".to_string()]);
    assert_eq!(updated.metadata["custom"], "next");
}

#[tokio::test]
async fn empty_post_patch_confirms_the_current_revision_without_side_effects() {
    let db = setup_test_db().await;
    ensure_blog_schema(&db).await;
    let event_bus = TransactionalEventBus::new(Arc::new(OutboxTransport::new(db.clone())));
    let service = PostService::new(db.clone(), event_bus);
    let tenant_id = Uuid::new_v4();
    let admin = SecurityContext::new(UserRole::Admin, Some(Uuid::new_v4()));
    let post_id = service
        .create_post(
            tenant_id,
            admin.clone(),
            CreatePostInput {
                command_id: Uuid::new_v4(),
                locale: "en".into(),
                title: "Empty patch".into(),
                content: crate::richtext::article_document_from_plain_text("Body"),
                excerpt: None,
                slug: Some("empty-patch".into()),
                publish: false,
                tags: vec![],
                category_id: None,
                featured_image_url: None,
                seo_title: None,
                seo_description: None,
                channel_slugs: None,
                metadata: None,
                scheduled_at: None,
            },
        )
        .await
        .unwrap();
    let (before, _, before_events) = post_edit_persisted_state(&db, post_id).await;

    service
        .update_post(
            tenant_id,
            post_id,
            admin,
            uuid::Uuid::new_v4(),
            post_edit_input(before.version),
        )
        .await
        .unwrap();

    let (after, _, after_events) = post_edit_persisted_state(&db, post_id).await;
    assert_eq!(after.version, before.version);
    assert_eq!(after.updated_at, before.updated_at);
    assert_eq!(after_events.len(), before_events.len());
}

#[tokio::test]
async fn post_snapshot_confirmation_rejects_a_concurrent_lifecycle_change() {
    let db = setup_test_db().await;
    ensure_blog_schema(&db).await;
    let event_bus = TransactionalEventBus::new(Arc::new(OutboxTransport::new(db.clone())));
    let service = PostService::new(db.clone(), event_bus);
    let tenant_id = Uuid::new_v4();
    let admin = SecurityContext::new(UserRole::Admin, Some(Uuid::new_v4()));
    let post_id = service
        .create_post(
            tenant_id,
            admin,
            CreatePostInput {
                command_id: Uuid::new_v4(),
                locale: "en".into(),
                title: "Snapshot fence".into(),
                content: crate::richtext::article_document_from_plain_text("Body"),
                excerpt: None,
                slug: Some("snapshot-fence".into()),
                publish: false,
                tags: vec![],
                category_id: None,
                featured_image_url: None,
                seo_title: None,
                seo_description: None,
                channel_slugs: None,
                metadata: None,
                scheduled_at: None,
            },
        )
        .await
        .unwrap();
    let stale = service.find_post(tenant_id, post_id).await.unwrap();

    db.execute_raw(Statement::from_sql_and_values(
        db.get_database_backend(),
        "UPDATE blog_posts SET status = ?, published_at = CURRENT_TIMESTAMP, version = version + 1 WHERE tenant_id = ? AND id = ?",
        [
            "published".to_string().into(),
            tenant_id.into(),
            post_id.into(),
        ],
    ))
    .await
    .unwrap();

    let txn = db.begin().await.unwrap();
    let result = PostService::confirm_post_snapshot_in_tx(&txn, tenant_id, &stale).await;
    assert!(matches!(result, Err(BlogError::Conflict(_))));
    txn.rollback().await.unwrap();
}

#[tokio::test]
async fn pin_snapshot_confirmation_rejects_a_concurrent_pin_change() {
    let db = setup_test_db().await;
    ensure_blog_schema(&db).await;
    let event_bus = TransactionalEventBus::new(Arc::new(OutboxTransport::new(db.clone())));
    let service = PostService::new(db.clone(), event_bus);
    let tenant_id = Uuid::new_v4();
    let admin = SecurityContext::new(UserRole::Admin, Some(Uuid::new_v4()));
    let post_id = service
        .create_post(
            tenant_id,
            admin.clone(),
            CreatePostInput {
                command_id: Uuid::new_v4(),
                locale: "en".into(),
                title: "Pin snapshot fence".into(),
                content: crate::richtext::article_document_from_plain_text("Body"),
                excerpt: None,
                slug: Some("pin-snapshot-fence".into()),
                publish: true,
                tags: vec![],
                category_id: None,
                featured_image_url: None,
                seo_title: None,
                seo_description: None,
                channel_slugs: None,
                metadata: None,
                scheduled_at: None,
            },
        )
        .await
        .unwrap();
    service.pin_post(tenant_id, post_id, admin).await.unwrap();
    let stale = service.find_post(tenant_id, post_id).await.unwrap();
    assert!(stale.is_pinned);
    assert!(stale.pinned_at.is_some());

    db.execute_raw(Statement::from_sql_and_values(
        db.get_database_backend(),
        "UPDATE blog_posts SET is_pinned = 0, pinned_at = NULL WHERE tenant_id = ? AND id = ?",
        [tenant_id.into(), post_id.into()],
    ))
    .await
    .unwrap();

    let txn = db.begin().await.unwrap();
    let result = super::super::pin::confirm_pin_state_in_tx(&txn, tenant_id, &stale).await;
    assert!(matches!(result, Err(BlogError::Conflict(_))));
    txn.rollback().await.unwrap();
}

#[tokio::test]
async fn lifecycle_transition_write_enforces_the_source_state_and_transition_graph() {
    let db = setup_test_db().await;
    ensure_blog_schema(&db).await;
    let service = PostService::new(
        db.clone(),
        TransactionalEventBus::new(Arc::new(OutboxTransport::new(db.clone()))),
    );
    let tenant_id = Uuid::new_v4();
    let admin = SecurityContext::new(UserRole::Admin, Some(Uuid::new_v4()));
    let post_id = service
        .create_post(
            tenant_id,
            admin,
            CreatePostInput {
                command_id: Uuid::new_v4(),
                locale: "en".into(),
                title: "Transition source guard".into(),
                content: crate::richtext::article_document_from_plain_text("Body"),
                excerpt: None,
                slug: Some("transition-source-guard".into()),
                publish: false,
                tags: vec![],
                category_id: None,
                featured_image_url: None,
                seo_title: None,
                seo_description: None,
                channel_slugs: None,
                metadata: None,
                scheduled_at: None,
            },
        )
        .await
        .expect("draft should be created");
    let post = service
        .find_post(tenant_id, post_id)
        .await
        .expect("post should load");

    let txn = db.begin().await.expect("transaction should begin");
    let invalid_edge = apply_status_transition_in_tx(
        &txn,
        tenant_id,
        post_id,
        post.author_id,
        post.version,
        BlogPostStatus::Draft,
        BlogPostStatus::Archived,
        None,
        Some(chrono::Utc::now()),
        None,
    )
    .await;
    assert!(
        invalid_edge.is_err(),
        "Draft -> Archived is not a legal owner transition"
    );
    txn.rollback()
        .await
        .expect("invalid transition transaction should roll back");

    // Simulate a stale/foreign writer changing the source state without advancing
    // the revision. The mutation predicate must still refuse to overwrite it.
    db.execute_raw(Statement::from_sql_and_values(
        db.get_database_backend(),
        "UPDATE blog_posts SET status = ? WHERE tenant_id = ? AND id = ?",
        [
            "archived".to_string().into(),
            tenant_id.into(),
            post_id.into(),
        ],
    ))
    .await
    .expect("source-state drift fixture should be stored");

    let txn = db.begin().await.expect("transaction should begin");
    let stale_edge = apply_status_transition_in_tx(
        &txn,
        tenant_id,
        post_id,
        post.author_id,
        post.version,
        BlogPostStatus::Draft,
        BlogPostStatus::Published,
        Some(chrono::Utc::now()),
        None,
        None,
    )
    .await;
    assert!(
        matches!(stale_edge, Err(BlogError::Conflict(_))),
        "a matching version must not override a different persisted source status"
    );
    txn.rollback()
        .await
        .expect("stale transition transaction should roll back");

    let after = service
        .find_post(tenant_id, post_id)
        .await
        .expect("post should remain readable");
    assert_eq!(after.status, "archived");
    assert_eq!(after.version, post.version);
}

#[tokio::test]
async fn scheduled_transition_rejects_changed_intent_even_at_the_same_revision() {
    let db = setup_test_db().await;
    ensure_blog_schema(&db).await;
    let service = PostService::new(
        db.clone(),
        TransactionalEventBus::new(Arc::new(OutboxTransport::new(db.clone()))),
    );
    let tenant_id = Uuid::new_v4();
    let admin = SecurityContext::new(UserRole::Admin, Some(Uuid::new_v4()));
    let post_id = service
        .create_post(
            tenant_id,
            admin.clone(),
            CreatePostInput {
                command_id: Uuid::new_v4(),
                locale: "en".into(),
                title: "Schedule transition guard".into(),
                content: crate::richtext::article_document_from_plain_text("Body"),
                excerpt: None,
                slug: Some("schedule-transition-guard".into()),
                publish: false,
                tags: vec![],
                category_id: None,
                featured_image_url: None,
                seo_title: None,
                seo_description: None,
                channel_slugs: None,
                metadata: None,
                scheduled_at: Some(chrono::Utc::now() + chrono::Duration::hours(2)),
            },
        )
        .await
        .unwrap();

    let due_at = (chrono::Utc::now() - chrono::Duration::hours(1)).fixed_offset();
    blog_post::Entity::update_many()
        .col_expr(
            blog_post::Column::ScheduledAt,
            sea_orm::sea_query::Expr::value(Some(due_at)),
        )
        .filter(blog_post::Column::Id.eq(post_id))
        .exec(&db)
        .await
        .unwrap();
    let snapshot = service.find_post(tenant_id, post_id).await.unwrap();
    let observed_schedule = snapshot.scheduled_at.unwrap();

    // A canonical cancellation advances the owner revision, which must fence
    // a previously scanned candidate.
    service
        .update_post(
            tenant_id,
            post_id,
            admin,
            uuid::Uuid::new_v4(),
            UpdatePostInput {
                scheduled_at: Patch::Clear,
                ..post_edit_input(snapshot.version)
            },
        )
        .await
        .unwrap();
    let cancelled = service.find_post(tenant_id, post_id).await.unwrap();
    assert!(cancelled.scheduled_at.is_none());
    assert!(cancelled.version > snapshot.version);

    // Both a stale owner revision and schedule drift with the current version
    // must reject the old scheduled intent. No transition or event is committed.
    for expected_version in [snapshot.version, cancelled.version] {
        let txn = db.begin().await.unwrap();
        let result = apply_status_transition_in_tx(
            &txn,
            tenant_id,
            post_id,
            snapshot.author_id,
            expected_version,
            BlogPostStatus::Draft,
            BlogPostStatus::Published,
            Some(chrono::Utc::now()),
            None,
            Some(observed_schedule),
        )
        .await;
        assert!(matches!(result, Err(BlogError::Conflict(_))));
        txn.rollback().await.unwrap();
    }

    let report = service.publish_scheduled_posts(tenant_id, 1).await.unwrap();
    assert!(report.published_ids.is_empty());
    assert!(!report.needs_retry());
    let after = service.find_post(tenant_id, post_id).await.unwrap();
    assert_eq!(after.status, status_to_storage(BlogPostStatus::Draft));
    assert_eq!(after.version, cancelled.version);
    assert!(after.scheduled_at.is_none());
}

#[tokio::test]
async fn schedule_changes_require_publication_authority_and_equal_intents_are_noops() {
    use rustok_api::Permission;

    let db = setup_test_db().await;
    ensure_blog_schema(&db).await;
    let service = PostService::new(
        db.clone(),
        TransactionalEventBus::new(Arc::new(OutboxTransport::new(db.clone()))),
    );
    let tenant_id = Uuid::new_v4();
    let author_id = Uuid::new_v4();
    let editor = SecurityContext::from_permissions(
        UserRole::Admin,
        Some(author_id),
        [Permission::BLOG_POSTS_CREATE, Permission::BLOG_POSTS_UPDATE],
    );
    let publisher = SecurityContext::from_permissions(
        UserRole::Admin,
        Some(author_id),
        [
            Permission::BLOG_POSTS_CREATE,
            Permission::BLOG_POSTS_UPDATE,
            Permission::BLOG_POSTS_PUBLISH,
        ],
    );
    // Use whole seconds to keep the equality test independent of database
    // timestamp precision.
    let schedule =
        chrono::DateTime::from_timestamp(chrono::Utc::now().timestamp() + 7200, 0).unwrap();
    let mut input = crate::tests::hardening::post_input("schedule-authority");
    input.scheduled_at = Some(schedule);

    assert!(matches!(
        service
            .create_post(tenant_id, editor.clone(), input.clone())
            .await,
        Err(BlogError::Forbidden(_))
    ));
    let scheduled_id = service
        .create_post(tenant_id, publisher.clone(), input.clone())
        .await
        .unwrap();
    // A previously admitted receipt must not bypass the current permission.
    assert!(matches!(
        service.create_post(tenant_id, editor.clone(), input).await,
        Err(BlogError::Forbidden(_))
    ));

    let post_id = service
        .create_post(
            tenant_id,
            editor.clone(),
            crate::tests::hardening::post_input("schedule-editor-draft"),
        )
        .await
        .unwrap();
    let before = post_edit_persisted_state(&db, post_id).await;
    let edit = |version, scheduled_at| UpdatePostInput {
        scheduled_at,
        ..post_edit_input(version)
    };
    assert!(matches!(
        service.update_post(tenant_id, post_id, editor.clone(), uuid::Uuid::new_v4(), edit(before.0.version, Patch::Set(schedule))).await,
        Err(BlogError::EditRejected(ref public)) if public.status == 403
    ));
    assert_eq!(post_edit_persisted_state(&db, post_id).await, before);

    // The editor can still save an ordinary unscheduled draft.
    service
        .update_post(
            tenant_id,
            post_id,
            editor.clone(),
            uuid::Uuid::new_v4(),
            edit(before.0.version, Patch::Clear),
        )
        .await
        .unwrap();
    assert_eq!(post_edit_persisted_state(&db, post_id).await, before);

    let scheduled = post_edit_persisted_state(&db, scheduled_id).await;
    assert!(matches!(
        service.update_post(tenant_id, scheduled_id, editor, uuid::Uuid::new_v4(), edit(scheduled.0.version, Patch::Clear)).await,
        Err(BlogError::EditRejected(ref public)) if public.status == 403
    ));
    service
        .update_post(
            tenant_id,
            scheduled_id,
            publisher.clone(),
            uuid::Uuid::new_v4(),
            edit(scheduled.0.version, Patch::Set(schedule)),
        )
        .await
        .unwrap();
    assert_eq!(
        post_edit_persisted_state(&db, scheduled_id).await,
        scheduled
    );
    service
        .update_post(
            tenant_id,
            scheduled_id,
            publisher.clone(),
            uuid::Uuid::new_v4(),
            edit(scheduled.0.version, Patch::Clear),
        )
        .await
        .unwrap();
    let cancelled = post_edit_persisted_state(&db, scheduled_id).await;
    assert!(cancelled.0.scheduled_at.is_none());
    assert_eq!(cancelled.0.version, scheduled.0.version + 1);
    assert_eq!(cancelled.2.len(), scheduled.2.len() + 1);
    service
        .update_post(
            tenant_id,
            scheduled_id,
            publisher,
            uuid::Uuid::new_v4(),
            edit(cancelled.0.version, Patch::Clear),
        )
        .await
        .unwrap();
    assert_eq!(
        post_edit_persisted_state(&db, scheduled_id).await,
        cancelled
    );
}

#[tokio::test]
async fn editorial_edit_receipt_replays_original_revision_without_repeating_events() {
    use rustok_api::Permission;

    let db = setup_test_db().await;
    ensure_blog_schema(&db).await;
    let service = PostService::new(
        db.clone(),
        TransactionalEventBus::new(Arc::new(OutboxTransport::new(db.clone()))),
    );
    let tenant = Uuid::new_v4();
    let actor = SecurityContext::new(UserRole::Admin, Some(Uuid::new_v4()));
    let post = service
        .create_post(
            tenant,
            actor.clone(),
            crate::tests::hardening::post_input("editorial-receipt"),
        )
        .await
        .unwrap();
    let original = post_edit_persisted_state(&db, post).await;
    let edit = UpdatePostInput {
        locale: Some("en".into()),
        title: Some("Edited draft".into()),
        ..post_edit_input(original.0.version)
    };
    let command = Uuid::new_v4();
    let revision = service
        .update_editorial_draft(tenant, post, actor.clone(), command, edit.clone())
        .await
        .unwrap();
    assert_eq!(revision, original.0.version + 1);
    let committed = post_edit_persisted_state(&db, post).await;
    assert_eq!(committed.2.len(), original.2.len() + 1);
    assert_eq!(
        service
            .update_editorial_draft(tenant, post, actor.clone(), command, edit.clone())
            .await
            .unwrap(),
        revision
    );
    assert_eq!(post_edit_persisted_state(&db, post).await, committed);

    let mut changed = edit.clone();
    changed.title = Some("Rebound command".into());
    assert_eq!(
        crate::BlogPublicError::from(
            service
                .update_editorial_draft(tenant, post, actor.clone(), command, changed)
                .await
                .unwrap_err()
        )
        .status,
        409
    );
    let denied = SecurityContext::from_permissions(
        UserRole::Admin,
        actor.user_id,
        [Permission::BLOG_POSTS_READ],
    );
    assert!(matches!(
        service
            .update_editorial_draft(tenant, post, denied, command, edit.clone())
            .await,
        Err(BlogError::Forbidden(_))
    ));
    assert_eq!(post_edit_persisted_state(&db, post).await, committed);

    service
        .update_post(
            tenant,
            post,
            actor.clone(),
            uuid::Uuid::new_v4(),
            UpdatePostInput {
                locale: Some("en".into()),
                title: Some("Later edit".into()),
                ..post_edit_input(revision)
            },
        )
        .await
        .unwrap();
    let later = post_edit_persisted_state(&db, post).await;
    assert_eq!(
        service
            .update_editorial_draft(tenant, post, actor, command, edit)
            .await
            .unwrap(),
        revision
    );
    assert_eq!(post_edit_persisted_state(&db, post).await, later);
}

#[tokio::test]
async fn editorial_edit_rolls_back_when_event_write_fails_and_retries_same_command() {
    let db = setup_test_db().await;
    ensure_blog_schema(&db).await;
    let service = PostService::new(
        db.clone(),
        TransactionalEventBus::new(Arc::new(OutboxTransport::new(db.clone()))),
    );
    let tenant = Uuid::new_v4();
    let actor = SecurityContext::new(UserRole::Admin, Some(Uuid::new_v4()));
    let post = service
        .create_post(
            tenant,
            actor.clone(),
            crate::tests::hardening::post_input("editorial-retry"),
        )
        .await
        .unwrap();
    let original = post_edit_persisted_state(&db, post).await;
    let edit = UpdatePostInput {
        locale: Some("en".into()),
        title: Some("Retry draft".into()),
        ..post_edit_input(original.0.version)
    };
    let command = Uuid::new_v4();
    use sea_orm::ConnectionTrait;
    db.execute_unprepared("CREATE TRIGGER reject_editorial_event BEFORE INSERT ON sys_events BEGIN SELECT RAISE(ABORT, 'injected outbox failure'); END").await.unwrap();
    assert!(
        service
            .update_editorial_draft(tenant, post, actor.clone(), command, edit.clone())
            .await
            .is_err()
    );
    assert_eq!(post_edit_persisted_state(&db, post).await, original);
    db.execute_unprepared("DROP TRIGGER reject_editorial_event")
        .await
        .unwrap();
    let revision = service
        .update_editorial_draft(tenant, post, actor.clone(), command, edit.clone())
        .await
        .unwrap();
    assert_eq!(revision, original.0.version + 1);
    assert_eq!(
        service
            .update_editorial_draft(tenant, post, actor, command, edit)
            .await
            .unwrap(),
        revision
    );
    assert_eq!(
        post_edit_persisted_state(&db, post).await.2.len(),
        original.2.len() + 1
    );
}

#[tokio::test]
async fn ordinary_edit_replays_and_rejects_payload_rebinding() {
    let (db, events) = crate::tests::hardening::setup_hardening_schema().await;
    let service = PostService::new(db.clone(), events);
    let tenant = Uuid::new_v4();
    let actor = SecurityContext::new(UserRole::Admin, Some(Uuid::new_v4()));
    let post = service
        .create_post(
            tenant,
            actor.clone(),
            crate::tests::hardening::post_input("ordinary-edit-receipt"),
        )
        .await
        .unwrap();
    let original = post_edit_persisted_state(&db, post).await;
    let input = UpdatePostInput {
        locale: Some("en".into()),
        title: Some("Confirmed edit".into()),
        ..post_edit_input(original.0.version)
    };
    let command = Uuid::new_v4();
    service
        .update_post(tenant, post, actor.clone(), command, input.clone())
        .await
        .unwrap();
    let committed = post_edit_persisted_state(&db, post).await;
    assert_eq!(committed.0.version, original.0.version + 1);
    assert_eq!(committed.2.len(), original.2.len() + 1);
    service
        .update_post(tenant, post, actor.clone(), command, input.clone())
        .await
        .unwrap();
    assert_eq!(post_edit_persisted_state(&db, post).await, committed);
    let mut changed = input.clone();
    changed.title = Some("Different edit".into());
    let conflict = service
        .update_post(tenant, post, actor.clone(), command, changed)
        .await
        .unwrap_err();
    assert_eq!(crate::BlogPublicError::from(conflict).status, 409);
    let stale_command = Uuid::new_v4();
    for _ in 0..2 {
        assert!(matches!(
            service.update_post(tenant, post, actor.clone(), stale_command, input.clone()).await,
            Err(BlogError::EditRejected(ref public)) if public.status == 409
        ));
    }
    assert!(matches!(
        service
            .update_post(tenant, post, actor, Uuid::nil(), input)
            .await,
        Err(BlogError::Validation(_))
    ));
    assert_eq!(post_edit_persisted_state(&db, post).await, committed);
}

#[tokio::test]
async fn ordinary_schedule_receipt_rechecks_publish_authority_but_noop_does_not() {
    use rustok_api::Permission;
    let (db, events) = crate::tests::hardening::setup_hardening_schema().await;
    let service = PostService::new(db.clone(), events);
    let tenant = Uuid::new_v4();
    let actor_id = Uuid::new_v4();
    let publisher = SecurityContext::new(UserRole::Admin, Some(actor_id));
    let editor = SecurityContext::from_permissions(
        UserRole::Admin,
        Some(actor_id),
        [Permission::BLOG_POSTS_UPDATE],
    );
    let post = service
        .create_post(
            tenant,
            publisher.clone(),
            crate::tests::hardening::post_input("schedule-replay"),
        )
        .await
        .unwrap();
    let original = post_edit_persisted_state(&db, post).await;
    let noop = UpdatePostInput {
        scheduled_at: Patch::Clear,
        ..post_edit_input(original.0.version)
    };
    let noop_id = Uuid::new_v4();
    service
        .update_post(tenant, post, editor.clone(), noop_id, noop.clone())
        .await
        .unwrap();
    let scheduled = UpdatePostInput {
        scheduled_at: Patch::Set(chrono::Utc::now() + chrono::Duration::hours(2)),
        ..post_edit_input(original.0.version)
    };
    let command = Uuid::new_v4();
    service
        .update_post(tenant, post, publisher.clone(), command, scheduled.clone())
        .await
        .unwrap();
    let committed = post_edit_persisted_state(&db, post).await;
    assert!(matches!(
        service
            .update_post(tenant, post, editor.clone(), command, scheduled.clone())
            .await,
        Err(BlogError::Forbidden(_))
    ));
    service
        .update_post(tenant, post, publisher, command, scheduled)
        .await
        .unwrap();
    service
        .update_post(tenant, post, editor, noop_id, noop)
        .await
        .unwrap();
    assert_eq!(post_edit_persisted_state(&db, post).await, committed);
}

#[tokio::test]
async fn ordinary_edit_retry_after_event_failure_uses_original_command() {
    use sea_orm::ConnectionTrait;
    let (db, events) = crate::tests::hardening::setup_hardening_schema().await;
    let service = PostService::new(db.clone(), events);
    let tenant = Uuid::new_v4();
    let actor = SecurityContext::new(UserRole::Admin, Some(Uuid::new_v4()));
    let post = service
        .create_post(
            tenant,
            actor.clone(),
            crate::tests::hardening::post_input("ordinary-edit-rollback"),
        )
        .await
        .unwrap();
    let original = post_edit_persisted_state(&db, post).await;
    let input = UpdatePostInput {
        locale: Some("en".into()),
        title: Some("Retry this exact edit".into()),
        ..post_edit_input(original.0.version)
    };
    let command = Uuid::new_v4();
    db.execute_unprepared(
        "CREATE TRIGGER reject_ordinary_edit_event BEFORE INSERT ON sys_events BEGIN SELECT RAISE(ABORT, 'injected outbox failure'); END"
    ).await.unwrap();
    assert!(
        service
            .update_post(tenant, post, actor.clone(), command, input.clone())
            .await
            .is_err()
    );
    assert_eq!(post_edit_persisted_state(&db, post).await, original);
    db.execute_unprepared("DROP TRIGGER reject_ordinary_edit_event")
        .await
        .unwrap();
    service
        .update_post(tenant, post, actor.clone(), command, input.clone())
        .await
        .unwrap();
    let saved = post_edit_persisted_state(&db, post).await;
    service
        .update_post(tenant, post, actor, command, input)
        .await
        .unwrap();
    assert_eq!(post_edit_persisted_state(&db, post).await, saved);
    assert_eq!(saved.2.len(), original.2.len() + 1);
}
