use super::*;

#[tokio::test]
async fn due_scheduled_tenants_are_distinct_and_sorted() {
    let db = setup_test_db().await;
    ensure_blog_schema(&db).await;

    let event_bus = TransactionalEventBus::new(Arc::new(OutboxTransport::new(db.clone())));
    let service = PostService::new(db.clone(), event_bus);
    let first_tenant = Uuid::new_v4();
    let second_tenant = Uuid::new_v4();
    let admin = SecurityContext::new(UserRole::Admin, Some(Uuid::new_v4()));

    async fn create_draft(
        service: &PostService,
        tenant_id: Uuid,
        admin: &SecurityContext,
        slug: &str,
    ) -> Uuid {
        service
            .create_post(
                rustok_api::StorageScope::try_from(tenant_id).unwrap(),
                admin.clone(),
                CreatePostInput {
                    command_id: Uuid::new_v4(),
                    locale: "en".into(),
                    title: format!("Scheduled {slug}"),
                    content: crate::richtext::article_document_from_plain_text("Body"),
                    excerpt: None,
                    slug: Some(slug.into()),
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
            .unwrap()
    }

    let post_ids = [
        create_draft(&service, first_tenant, &admin, "due-first-a").await,
        create_draft(&service, first_tenant, &admin, "due-first-b").await,
        create_draft(&service, second_tenant, &admin, "due-second").await,
    ];
    let due_at = chrono::Utc::now() - chrono::Duration::minutes(5);
    for post_id in post_ids {
        blog_post::Entity::update_many()
            .col_expr(
                blog_post::Column::ScheduledAt,
                sea_orm::sea_query::Expr::value(Some(due_at.fixed_offset())),
            )
            .filter(blog_post::Column::Id.eq(post_id))
            .exec(&db)
            .await
            .unwrap();
    }

    let mut expected = vec![first_tenant, second_tenant];
    expected.sort_unstable();
    assert_eq!(
        service
            .scheduled_post_scopes()
            .await
            .unwrap().into_iter().map(rustok_api::StorageScope::for_adapter).collect::<Vec<_>>(),
        expected
    );
}

/// The wiring, not just the predicate: a caller that patches `scheduled_at` on a post it has
/// already published is refused, and publishing a scheduled draft clears the field.
#[tokio::test]
async fn published_posts_reject_a_schedule_patch() {
    let db = setup_test_db().await;
    ensure_blog_schema(&db).await;

    let transport = OutboxTransport::new(db.clone());
    let event_bus = TransactionalEventBus::new(Arc::new(transport));
    let post_service = PostService::new(db.clone(), event_bus);

    let tenant_id = Uuid::new_v4();
    let admin = SecurityContext::new(UserRole::Admin, Some(Uuid::new_v4()));

    let post_id = post_service
        .create_post(
            rustok_api::StorageScope::try_from(tenant_id).unwrap(),
            admin.clone(),
            CreatePostInput {
                command_id: uuid::Uuid::new_v4(),
                locale: "en".to_string(),
                title: "Scheduled later".to_string(),
                content: crate::richtext::article_document_from_plain_text("Body"),
                excerpt: None,
                slug: Some("scheduled-later".to_string()),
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

    let draft = post_service
        .get_post(
            rustok_api::StorageScope::try_from(tenant_id).unwrap(),
            admin.clone(),
            post_id,
            "en",
        )
        .await
        .expect("draft should load");

    post_service
        .update_post(
            rustok_api::StorageScope::try_from(tenant_id).unwrap(),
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
                channel_slugs: None,
                metadata: None,
                version: draft.version,
                scheduled_at: Patch::Set(chrono::Utc::now() + chrono::Duration::hours(2)),
            },
        )
        .await
        .expect("a draft may be scheduled");

    let scheduled = post_service
        .get_post(
            rustok_api::StorageScope::try_from(tenant_id).unwrap(),
            admin.clone(),
            post_id,
            "en",
        )
        .await
        .expect("scheduled draft should load");
    assert_eq!(scheduled.status, BlogPostStatus::Draft);
    assert!(
        scheduled.scheduled_at.is_some(),
        "the schedule of a draft is stored"
    );

    post_service
        .publish_post(
            rustok_api::StorageScope::try_from(tenant_id).unwrap(),
            post_id,
            admin.clone(),
        )
        .await
        .expect("draft should publish");

    let published = post_service
        .get_post(
            rustok_api::StorageScope::try_from(tenant_id).unwrap(),
            admin.clone(),
            post_id,
            "en",
        )
        .await
        .expect("published post should load");
    assert_eq!(published.status, BlogPostStatus::Published);
    assert!(
        published.scheduled_at.is_none(),
        "publishing clears the schedule it consumed"
    );

    let refused = post_service
        .update_post(
            rustok_api::StorageScope::try_from(tenant_id).unwrap(),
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
                channel_slugs: None,
                metadata: None,
                version: published.version,
                scheduled_at: Patch::Set(chrono::Utc::now() + chrono::Duration::hours(3)),
            },
        )
        .await
        .expect_err("a published post must not take a schedule");
    assert!(matches!(refused, BlogError::EditRejected(ref public) if public.status == 400));
}
