use std::sync::Arc;

use rustok_blog::{
    BlogPostRouteOwner, CommentService as BlogCommentService,
    CreateCommentInput as BlogCreateCommentInput, CreatePostInput, PostService,
    canonical_post_route,
};
use rustok_comments::{CommentsService, ListCommentsFilter};
use rustok_content::{ContentError, ContentOrchestrationService, DemotePostToTopicInput};
use rustok_forum::{CategoryService, CreateCategoryInput};
use rustok_outbox::{OutboxTransport, TransactionalEventBus};
use sea_orm::TransactionTrait;
use uuid::Uuid;

use crate::ServerContentOrchestrationBridge;
use crate::tests::helpers::{
    admin_security, blog_settings_reader, ensure_conversion_schema, insert_test_actor, richtext,
    setup_conversion_test_db,
};

#[tokio::test]
async fn demotion_rejects_posts_with_comments_and_preserves_the_source() {
    let db = setup_conversion_test_db().await;
    ensure_conversion_schema(&db).await;

    let events = TransactionalEventBus::new(Arc::new(OutboxTransport::new(db.clone())));
    let security = admin_security();
    let tenant_id = Uuid::new_v4();
    insert_test_actor(&db, tenant_id, &security).await;

    let forum_category = CategoryService::new(db.clone())
        .create(
            rustok_api::StorageScope::try_from(tenant_id).expect("fixture storage"),
            security.clone(),
            CreateCategoryInput {
                locale: "en".to_string(),
                name: "Imported".to_string(),
                slug: "imported".to_string(),
                description: None,
                icon: None,
                color: None,
                parent_id: None,
                position: Some(0),
                moderated: false,
            },
        )
        .await
        .expect("forum destination category should be created");

    let post_id = PostService::new(db.clone(), events.clone())
        .create_post(
            rustok_api::StorageScope::try_from(tenant_id).unwrap(),
            security.clone(),
            CreatePostInput {
                command_id: Uuid::new_v4(),
                locale: "en".to_string(),
                title: "Legacy post".to_string(),
                content: richtext("Original blog body"),
                excerpt: None,
                slug: Some("legacy-post".to_string()),
                publish: true,
                tags: Vec::new(),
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
        .expect("blog post should be created");

    let blog_comment_service = BlogCommentService::from_runtime_capabilities(
        db.clone(),
        Some(rustok_comments::in_process_comments_thread_port(
            db.clone(),
            events.clone(),
        )),
        Some(blog_settings_reader("open")),
    );
    blog_comment_service
        .create_public_comment(
            rustok_api::StorageScope::try_from(tenant_id).unwrap(),
            security.clone(),
            post_id,
            None,
            BlogCreateCommentInput {
                command_id: Uuid::new_v4(),
                locale: "en".to_string(),
                content: richtext("First blog comment"),
                parent_comment_id: None,
            },
        )
        .await
        .expect("first blog comment should be created");
    blog_comment_service
        .create_public_comment(
            rustok_api::StorageScope::try_from(tenant_id).unwrap(),
            security.clone(),
            post_id,
            None,
            BlogCreateCommentInput {
                command_id: Uuid::new_v4(),
                locale: "en".to_string(),
                content: richtext("Second blog comment"),
                parent_comment_id: None,
            },
        )
        .await
        .expect("second blog comment should be created");

    let orchestration = ContentOrchestrationService::new(
        db.clone(),
        events.clone(),
        Arc::new(ServerContentOrchestrationBridge::new(
            db.clone(),
            events.clone(),
        )),
    );
    let error = orchestration
        .demote_post_to_topic(
            tenant_id,
            security.clone(),
            DemotePostToTopicInput {
                post_id,
                locale: "en".into(),
                forum_category_id: forum_category.id,
                reason: None,
                idempotency_key: "post-with-comments".into(),
            },
        )
        .await
        .unwrap_err();
    assert!(matches!(
        error,
        ContentError::Validation(message)
            if message.contains("until Forum uses the canonical richtext contract")
    ));
    PostService::new(db.clone(), events)
        .get_post(
            rustok_api::StorageScope::try_from(tenant_id).unwrap(),
            security.clone(),
            post_id,
            "en",
        )
        .await
        .unwrap();
    let (_, count) = CommentsService::new(db)
        .list_comments_for_target(
            rustok_api::StorageScope::try_from(tenant_id).unwrap(),
            security,
            "blog_post",
            post_id,
            ListCommentsFilter {
                locale: "en".into(),
                page: 1,
                per_page: 20,
            },
            None,
        )
        .await
        .unwrap();
    assert_eq!(count, 2);
}

#[tokio::test]
async fn demotion_purges_blog_aliases_and_redirects_canonical_route_to_forum() {
    let db = setup_conversion_test_db().await;
    ensure_conversion_schema(&db).await;

    let events = TransactionalEventBus::new(Arc::new(OutboxTransport::new(db.clone())));
    let security = admin_security();
    let tenant_id = Uuid::new_v4();
    insert_test_actor(&db, tenant_id, &security).await;

    let forum_category = CategoryService::new(db.clone())
        .create(
            rustok_api::StorageScope::try_from(tenant_id).expect("fixture storage"),
            security.clone(),
            CreateCategoryInput {
                locale: "en".to_string(),
                name: "Imported".to_string(),
                slug: "imported".to_string(),
                description: None,
                icon: None,
                color: None,
                parent_id: None,
                position: Some(0),
                moderated: false,
            },
        )
        .await
        .expect("forum destination category should be created");

    let post_id = PostService::new(db.clone(), events.clone())
        .create_post(
            rustok_api::StorageScope::try_from(tenant_id).unwrap(),
            security.clone(),
            CreatePostInput {
                command_id: Uuid::new_v4(),
                locale: "en".to_string(),
                title: "Legacy post".to_string(),
                content: richtext("Original blog body"),
                excerpt: None,
                slug: Some("legacy-post".to_string()),
                publish: true,
                tags: Vec::new(),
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
        .expect("blog post should be created");

    let route_owner = BlogPostRouteOwner::new(events.clone());
    let txn = db.begin().await.unwrap();
    route_owner
        .redirect_retired_slug_in_tx(
            &txn,
            rustok_api::StorageScope::try_from(tenant_id).unwrap(),
            None,
            post_id,
            "retired-legacy-post",
            "legacy-post",
        )
        .await
        .unwrap();
    txn.commit().await.unwrap();

    let orchestration = ContentOrchestrationService::new(
        db.clone(),
        events.clone(),
        Arc::new(ServerContentOrchestrationBridge::new(
            db.clone(),
            events.clone(),
        )),
    );
    let result = orchestration
        .demote_post_to_topic(
            tenant_id,
            security.clone(),
            DemotePostToTopicInput {
                post_id,
                locale: "en".into(),
                forum_category_id: forum_category.id,
                reason: None,
                idempotency_key: "post-demotion-route-ownership".into(),
            },
        )
        .await
        .expect("demotion must retire Blog aliases before deleting the source");

    let retired_route = canonical_post_route("retired-legacy-post");
    assert!(
        BlogPostRouteOwner::find_redirect(
            &db,
            rustok_api::StorageScope::try_from(tenant_id).unwrap(),
            &retired_route
        )
        .await
        .unwrap()
        .is_none(),
        "a retired alias must not keep pointing at the deleted Blog post"
    );

    let canonical_route = canonical_post_route("legacy-post");
    let redirect = BlogPostRouteOwner::find_redirect(
        &db,
        rustok_api::StorageScope::try_from(tenant_id).unwrap(),
        &canonical_route,
    )
    .await
    .unwrap()
    .expect("the canonical Blog route must redirect to the new Forum topic");
    assert_eq!(redirect.target_kind, "forum_topic");
    assert_eq!(redirect.target_id, result.target_id);

    let source_post = PostService::new(db.clone(), events)
        .get_post(
            rustok_api::StorageScope::try_from(tenant_id).unwrap(),
            security,
            post_id,
            "en",
        )
        .await;
    assert!(
        source_post.is_err(),
        "the Blog source post must be deleted after the route transfer"
    );
}
