use super::*;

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
            rustok_api::StorageScope::try_from(tenant_id).unwrap(),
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
        .get_post(
            rustok_api::StorageScope::try_from(tenant_id).unwrap(),
            admin.clone(),
            post_id,
            "en",
        )
        .await
        .unwrap();
    service
        .update_post(
            rustok_api::StorageScope::try_from(tenant_id).unwrap(),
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
            rustok_api::StorageScope::try_from(tenant_id).unwrap(),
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
        .get_post(
            rustok_api::StorageScope::try_from(tenant_id).unwrap(),
            admin,
            post_id,
            "en",
        )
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
            rustok_api::StorageScope::try_from(tenant_id).unwrap(),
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
        .get_post(
            rustok_api::StorageScope::try_from(tenant_id).unwrap(),
            admin.clone(),
            post_id,
            "en",
        )
        .await
        .unwrap();
    service
        .update_post(
            rustok_api::StorageScope::try_from(tenant_id).unwrap(),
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
        .get_post(
            rustok_api::StorageScope::try_from(tenant_id).unwrap(),
            admin.clone(),
            post_id,
            "en",
        )
        .await
        .unwrap();
    assert_eq!(set.excerpt.as_deref(), Some("Summary"));
    assert_eq!(set.seo_title.as_deref(), Some("SEO title"));
    assert_eq!(set.seo_description.as_deref(), Some("SEO description"));
    assert_eq!(set.featured_image_url.as_deref(), Some("/cover.png"));
    service
        .update_post(
            rustok_api::StorageScope::try_from(tenant_id).unwrap(),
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
        .get_post(
            rustok_api::StorageScope::try_from(tenant_id).unwrap(),
            admin.clone(),
            post_id,
            "fr",
        )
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
            rustok_api::StorageScope::try_from(tenant_id).unwrap(),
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
            rustok_api::StorageScope::try_from(tenant_id).unwrap(),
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
        .get_post(
            rustok_api::StorageScope::try_from(tenant_id).unwrap(),
            admin,
            post_id,
            "en",
        )
        .await
        .unwrap();
    assert_eq!(cleared.excerpt, None);
    assert_eq!(cleared.seo_title, None);
    assert_eq!(cleared.seo_description, None);
    assert_eq!(cleared.featured_image_url, None);
    assert_eq!(cleared.available_locales, ["en"]);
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
            rustok_api::StorageScope::try_from(tenant_id).unwrap(),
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
            rustok_api::StorageScope::try_from(foreign_tenant_id).unwrap(),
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
            rustok_api::StorageScope::try_from(tenant_id).unwrap(),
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
            rustok_api::StorageScope::try_from(tenant_id).unwrap(),
            admin.user_id,
            post_id,
            "retired-draft",
            "routed-draft",
        )
        .await
        .unwrap();
    txn.commit().await.unwrap();

    let route_rows = crate::entities::blog_post_route::Entity::find()
        .filter(
            rustok_api::StorageScope::try_from(tenant_id)
                .unwrap()
                .predicate::<crate::entities::blog_post_route::Entity>(),
        )
        .filter(crate::entities::blog_post_route::Column::TargetId.eq(post_id))
        .all(&db)
        .await
        .unwrap();
    assert_eq!(route_rows.len(), 1);

    service
        .delete_post(
            rustok_api::StorageScope::try_from(tenant_id).unwrap(),
            post_id,
            admin.clone(),
        )
        .await
        .unwrap();

    let remaining_routes = crate::entities::blog_post_route::Entity::find()
        .filter(
            rustok_api::StorageScope::try_from(tenant_id)
                .unwrap()
                .predicate::<crate::entities::blog_post_route::Entity>(),
        )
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
            rustok_api::StorageScope::try_from(tenant_id).unwrap(),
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
            rustok_api::StorageScope::try_from(tenant_id).unwrap(),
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
        .get_post(
            rustok_api::StorageScope::try_from(tenant_id).unwrap(),
            customer.clone(),
            post_id,
            "en",
        )
        .await
        .expect_err("customer should not read drafts");
    assert!(matches!(denied_read, BlogError::Forbidden(_)));

    let listed = post_service
        .list_posts(
            rustok_api::StorageScope::try_from(tenant_id).unwrap(),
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
