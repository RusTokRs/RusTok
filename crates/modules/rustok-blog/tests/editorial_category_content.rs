use std::sync::Arc;

use rustok_blog::{
    CategoryService, CreateCategoryInput, CreatePostInput, PostService, PublicFeaturedSelection,
    PublicLatestSelection,
};
use rustok_channel::{ChannelService, CreateChannelInput};
use rustok_core::{SecurityContext, UserRole};
use rustok_outbox::{OutboxTransport, TransactionalEventBus};
use uuid::Uuid;

mod support;

#[tokio::test]
async fn editorial_categories_and_tag_feeds_follow_the_public_archive_corpus() {
    let db = rustok_test_utils::setup_test_db().await;
    support::apply_blog_schema(&db).await.unwrap();
    let tenant_id = Uuid::new_v4();
    rustok_test_host::insert_project(&db, tenant_id, "Editorial tenant", "editorial-tenant", "en", None)
    .await
    .unwrap();

    let channels = ChannelService::new(db.clone());
    for slug in ["web", "mobile"] {
        channels
            .create_channel(CreateChannelInput {
                tenant_id,
                slug: slug.into(),
                name: slug.into(),
                settings: None,
            })
            .await
            .unwrap();
    }

    let events = TransactionalEventBus::new(Arc::new(OutboxTransport::new(db.clone())));
    let taxonomy = rustok_content_orchestration::in_process_blog_taxonomy_port(db.clone());
    let categories =
        CategoryService::new(db.clone(), events.clone()).with_taxonomy_port(taxonomy.clone());
    let posts = PostService::new(db.clone(), events)
        .with_taxonomy_port(taxonomy)
        .with_channel_runtime(support::native_channel_runtime(&db));
    let admin = SecurityContext::new(UserRole::Admin, Some(Uuid::new_v4()));
    let create_category = |slug: &'static str, parent_id, position| {
        categories.create(
            rustok_api::StorageScope::try_from(tenant_id).unwrap(),
            admin.clone(),
            CreateCategoryInput {
                locale: "en".into(),
                name: slug.into(),
                slug: Some(slug.into()),
                description: None,
                parent_id,
                position: Some(position),
                settings: serde_json::json!({}),
            },
        )
    };
    let parent = create_category("parent", None, 0).await.unwrap();
    let web_child = create_category("web-child", Some(parent), 0).await.unwrap();
    let draft_only = create_category("draft-only", None, 1).await.unwrap();
    let mobile_only = create_category("mobile-only", None, 2).await.unwrap();
    let global = create_category("global", None, 3).await.unwrap();

    let mut stories = vec![
        ("web-story".to_owned(), web_child, Some("web"), true, true),
        (
            "draft-story".to_owned(),
            draft_only,
            Some("web"),
            false,
            true,
        ),
        (
            "mobile-story".to_owned(),
            mobile_only,
            Some("mobile"),
            true,
            true,
        ),
        ("global-story".to_owned(), global, None, true, true),
    ];
    // Newer untagged posts must not crowd the older matches before the limit.
    stories.extend((1..=7).map(|i| (format!("other-{i}"), global, None, true, false)));
    for (slug, category_id, channel, published, tagged) in stories {
        posts
            .create_post(
                rustok_api::StorageScope::try_from(tenant_id).unwrap(),
                admin.clone(),
                CreatePostInput {
                    command_id: Uuid::new_v4(),
                    locale: "en".into(),
                    title: slug.clone(),
                    content: rustok_blog::richtext::article_document_from_plain_text("Body"),
                    excerpt: None,
                    slug: Some(slug),
                    publish: published,
                    tags: if tagged {
                        vec!["Rust Core".into()]
                    } else {
                        Vec::new()
                    },
                    category_id: Some(category_id),
                    featured_image_url: None,
                    seo_title: None,
                    seo_description: None,
                    channel_slugs: channel.map(|name| vec![name.into()]),
                    metadata: None,
                    scheduled_at: None,
                },
            )
            .await
            .unwrap();
    }

    let directory = categories
        .public_directory(
            rustok_api::StorageScope::try_from(tenant_id).unwrap(),
            "en",
            false,
        )
        .await
        .unwrap();
    assert_eq!(
        directory.len(),
        5,
        "the default directory still keeps empty categories"
    );
    let populated = posts
        .filter_public_directory_by_articles(
            rustok_api::StorageScope::try_from(tenant_id).unwrap(),
            Some("web"),
            directory.clone(),
        )
        .await
        .unwrap();
    assert_eq!(
        populated
            .into_iter()
            .map(|entry| entry.id)
            .collect::<Vec<_>>(),
        [web_child, global],
        "taxonomy order survives; drafts, mobile-only posts and empty parents do not count"
    );
    let mobile = posts
        .filter_public_directory_by_articles(
            rustok_api::StorageScope::try_from(tenant_id).unwrap(),
            Some("mobile"),
            directory,
        )
        .await
        .unwrap();
    assert_eq!(
        mobile.into_iter().map(|entry| entry.id).collect::<Vec<_>>(),
        [mobile_only, global]
    );
    let roots = categories
        .public_directory(
            rustok_api::StorageScope::try_from(tenant_id).unwrap(),
            "en",
            true,
        )
        .await
        .unwrap();
    let populated_roots = posts
        .filter_public_directory_by_articles(
            rustok_api::StorageScope::try_from(tenant_id).unwrap(),
            Some("web"),
            roots,
        )
        .await
        .unwrap();
    assert_eq!(
        populated_roots
            .into_iter()
            .map(|entry| entry.id)
            .collect::<Vec<_>>(),
        [global]
    );

    let latest_for_tag = posts
        .public_editorial_feed(
            rustok_api::StorageScope::try_from(tenant_id).unwrap(),
            "en",
            Some("en"),
            Some("web"),
            PublicFeaturedSelection::Omit,
            PublicLatestSelection::from_filters(true, None, Some("rust-core")),
        )
        .await
        .unwrap();
    let mut slugs = latest_for_tag
        .latest
        .into_iter()
        .map(|post| post.slug)
        .collect::<Vec<_>>();
    slugs.sort_unstable();
    assert_eq!(slugs, ["global-story", "web-story"]);

    let combined = posts
        .public_editorial_feed(
            rustok_api::StorageScope::try_from(tenant_id).unwrap(),
            "en",
            Some("en"),
            Some("web"),
            PublicFeaturedSelection::ArticleSlug("other-1"),
            PublicLatestSelection::from_filters(
                true,
                Some(&web_child.to_string()),
                Some("Rust Core"),
            ),
        )
        .await
        .unwrap();
    assert_eq!(combined.featured.unwrap().slug, "other-1");
    assert_eq!(
        combined
            .latest
            .into_iter()
            .map(|post| post.slug)
            .collect::<Vec<_>>(),
        ["web-story"]
    );

    let unknown = posts
        .public_editorial_feed(
            rustok_api::StorageScope::try_from(tenant_id).unwrap(),
            "en",
            Some("en"),
            Some("web"),
            PublicFeaturedSelection::ArticleSlug("other-1"),
            PublicLatestSelection::from_filters(true, None, Some("no-such-tag")),
        )
        .await
        .unwrap();
    assert_eq!(unknown.featured.unwrap().slug, "other-1");
    assert!(unknown.latest.is_empty());
}
