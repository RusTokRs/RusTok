use super::*;

/// The customer-facing list is a public surface, so it applies the same corpus
/// rule as the public keyset list, the SEO scan and the comment target gate.
///
/// A published row whose `published_at` was lost is damaged state: an editor with
/// tenant-wide read authority still sees it (that is how it gets repaired), a
/// customer does not — the list used to filter on `status` only and showed it.
#[tokio::test]
async fn public_visible_listing_filters_by_typed_channel_relation() {
    use rustok_api::{PortActor, PortContext};
    use rustok_blog_ports::{
        BLOG_PUBLISHED_POST_READ_CLAIM, BlogPublishedPostReadPort, ReadBlogPublishedPost,
    };
    use std::time::Duration;

    let db = setup_test_db().await;
    ensure_blog_schema(&db).await;

    let transport = OutboxTransport::new(db.clone());
    let event_bus = TransactionalEventBus::new(Arc::new(transport));
    let post_service =
        PostService::new(db.clone(), event_bus).with_channel_runtime(native_channel_runtime(&db));

    let tenant_id = Uuid::new_v4();
    seed_tenant(&db, tenant_id).await;
    seed_channel(&db, tenant_id, "web").await;
    seed_channel(&db, tenant_id, "mobile").await;
    let admin = SecurityContext::new(UserRole::Admin, Some(Uuid::new_v4()));

    for (slug, title, channel_slugs, publish) in [
        (
            "web-visible",
            "Web Visible",
            Some(vec!["web".to_string()]),
            true,
        ),
        (
            "mobile-only",
            "Mobile Only",
            Some(vec!["mobile".to_string()]),
            true,
        ),
        ("global", "Global", None, true),
        ("draft", "Draft", Some(vec!["web".to_string()]), false),
    ] {
        post_service
            .create_post(
                rustok_api::StorageScope::try_from(tenant_id).unwrap(),
                admin.clone(),
                CreatePostInput {
                    command_id: uuid::Uuid::new_v4(),
                    locale: "en".to_string(),
                    title: title.to_string(),
                    content: crate::richtext::article_document_from_plain_text("Body"),
                    excerpt: None,
                    slug: Some(slug.to_string()),
                    publish,
                    tags: vec![],
                    category_id: None,
                    featured_image_url: None,
                    seo_title: None,
                    seo_description: None,
                    channel_slugs,
                    metadata: None,
                    scheduled_at: None,
                },
            )
            .await
            .expect("post should be created");
    }

    let visible = post_service
        .list_public_visible_keyset(
            rustok_api::StorageScope::try_from(tenant_id).unwrap(),
            PublicPostsPageQuery {
                locale: Some("en".to_string()),
                per_page: Some(10),
                ..Default::default()
            },
            Some("en"),
            Some("web"),
        )
        .await
        .expect("public visible list should succeed");

    assert!(visible.next_cursor.is_none());
    let slugs = visible
        .items
        .into_iter()
        .map(|item| item.slug)
        .collect::<Vec<_>>();
    assert!(slugs.contains(&"web-visible".to_string()));
    assert!(slugs.contains(&"global".to_string()));
    assert!(!slugs.contains(&"mobile-only".to_string()));
    assert!(!slugs.contains(&"draft".to_string()));

    let editorial = post_service
        .public_editorial_feed(
            rustok_api::StorageScope::try_from(tenant_id).unwrap(),
            "fr",
            Some("en"),
            Some("web"),
            crate::PublicFeaturedSelection::Automatic,
            crate::PublicLatestSelection::All,
        )
        .await
        .unwrap();
    let mut editorial_slugs = editorial
        .featured
        .into_iter()
        .chain(editorial.latest)
        .map(|item| item.slug)
        .collect::<Vec<_>>();
    editorial_slugs.sort();
    assert_eq!(editorial_slugs, ["global", "web-visible"]);
    let rss = post_service
        .list_public_feed_posts(
            rustok_api::StorageScope::try_from(tenant_id).unwrap(),
            "fr",
            Some("en"),
            Some("web"),
        )
        .await
        .unwrap();
    let mut rss_slugs = rss.into_iter().map(|item| item.slug).collect::<Vec<_>>();
    rss_slugs.sort();
    assert_eq!(rss_slugs, ["global", "web-visible"]);

    for slug in ["mobile-only", "draft", "does-not-exist", "/blog/global"] {
        let selection = crate::PublicFeaturedSelection::ArticleSlug(slug);
        let feed = post_service
            .public_editorial_feed(
                rustok_api::StorageScope::try_from(tenant_id).unwrap(),
                "fr",
                Some("en"),
                Some("web"),
                selection,
                crate::PublicLatestSelection::All,
            )
            .await
            .unwrap();
        assert!(
            feed.featured.is_none(),
            "must not substitute an article for {slug}"
        );
        assert_eq!(feed.latest.len(), 2);
    }

    let context = PortContext::new(
        tenant_id.to_string(),
        PortActor::service("storefront"),
        "fr",
        "test",
    )
    .with_channel(" WEB ")
    .with_claim(BLOG_PUBLISHED_POST_READ_CLAIM)
    .with_deadline(Duration::from_secs(5));
    let port: &dyn BlogPublishedPostReadPort = &post_service;
    let post = port
        .read_published_post(
            context,
            ReadBlogPublishedPost {
                slug: "web-visible".to_string(),
                fallback_locale: Some("en".to_string()),
            },
        )
        .await
        .expect("visible slug lookup should succeed")
        .expect("the web channel should see its post");
    assert_eq!(post.requested_locale, "fr");
    assert_eq!(post.effective_locale, "en");
    assert_eq!(post.available_locales, vec!["en".to_string()]);

    for (tenant, slug, channel) in [
        (tenant_id, "mobile-only", Some("web")),
        (tenant_id, "web-visible", None),
        (tenant_id, "global", Some("missing-channel")),
        (tenant_id, "draft", Some("web")),
        (Uuid::new_v4(), "web-visible", Some("web")),
    ] {
        assert!(
            post_service
                .get_post_by_slug_on_channel(
                    rustok_api::StorageScope::try_from(tenant).unwrap(),
                    SecurityContext::public_read(),
                    "en",
                    slug,
                    None,
                    channel,
                )
                .await
                .expect("an unavailable post should have a normal absence result")
                .is_none(),
            "{slug} should be hidden in tenant {tenant} and channel {channel:?}"
        );
    }

    assert!(
        post_service
            .get_post_by_slug_on_channel(
                rustok_api::StorageScope::try_from(tenant_id).unwrap(),
                admin,
                "en",
                "mobile-only",
                None,
                Some("web")
            )
            .await
            .expect("tenant-wide editor lookup should succeed")
            .is_some()
    );

    let channels = rustok_channel::ChannelService::new(db.clone());
    let web = channels
        .get_channel_by_slug(tenant_id, "web")
        .await
        .expect("channel lookup should succeed")
        .expect("web channel should exist");
    channels
        .set_channel_active(tenant_id, web.id, false)
        .await
        .unwrap();
    let customer = SecurityContext::new(UserRole::Customer, Some(Uuid::new_v4()));
    assert!(
        post_service
            .get_post_by_slug_on_channel(
                rustok_api::StorageScope::try_from(tenant_id).unwrap(),
                customer,
                "en",
                "global",
                None,
                Some("web")
            )
            .await
            .expect("inactive channel should produce a normal absence result")
            .is_none()
    );
}

#[tokio::test]
async fn public_visible_keyset_keeps_pinned_post_via_cursor_rank() {
    let db = setup_test_db().await;
    ensure_blog_schema(&db).await;

    let transport = OutboxTransport::new(db.clone());
    let event_bus = TransactionalEventBus::new(Arc::new(transport));
    let post_service =
        PostService::new(db.clone(), event_bus).with_channel_runtime(native_channel_runtime(&db));

    let tenant_id = Uuid::new_v4();
    seed_tenant(&db, tenant_id).await;
    seed_channel(&db, tenant_id, "web").await;
    let admin = SecurityContext::new(UserRole::Admin, Some(Uuid::new_v4()));

    let mut created = Vec::new();
    for index in 0..5 {
        let post = post_service
            .create_post(
                rustok_api::StorageScope::try_from(tenant_id).unwrap(),
                admin.clone(),
                CreatePostInput {
                    command_id: uuid::Uuid::new_v4(),
                    locale: "en".to_string(),
                    title: format!("Paged {index}"),
                    content: crate::richtext::article_document_from_plain_text("Body"),
                    excerpt: None,
                    slug: Some(format!("paged-{index}")),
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
            .expect("post should be created");
        created.push(post);
    }

    // The oldest post is pinned after publication. A cursor that only carried
    // `(published_at, id)` could not describe this rank, so paging would either
    // repeat or skip the remaining posts.
    let pinned = created[0];
    post_service
        .pin_post(
            rustok_api::StorageScope::try_from(tenant_id).unwrap(),
            pinned,
            admin.clone(),
        )
        .await
        .expect("published post should be pinnable");

    let mut seen: Vec<Uuid> = Vec::new();
    let mut after: Option<PublishedPostCursor> = None;
    let mut pages = 0;
    loop {
        pages += 1;
        assert!(pages <= 5, "keyset pagination must terminate");
        let page = post_service
            .list_public_visible_keyset(
                rustok_api::StorageScope::try_from(tenant_id).unwrap(),
                PublicPostsPageQuery {
                    locale: Some("en".to_string()),
                    per_page: Some(2),
                    after,
                    ..Default::default()
                },
                Some("en"),
                Some("web"),
            )
            .await
            .expect("public keyset page should succeed");
        seen.extend(page.items.iter().map(|item| item.id));

        match page.next_cursor {
            Some(cursor) => {
                let decoded = PublishedPostCursor::decode(&cursor.encode())
                    .expect("cursor must survive the client boundary");
                assert_eq!(decoded, cursor);
                after = Some(cursor);
            }
            None => break,
        }
    }

    assert_eq!(
        seen.first(),
        Some(&pinned),
        "pinned post leads the first page"
    );
    assert_eq!(seen.len(), created.len(), "no post may be repeated");
    let mut expected = created.clone();
    expected.sort();
    let mut actual = seen.clone();
    actual.sort();
    assert_eq!(
        actual, expected,
        "every published post must be reached once"
    );
}

#[tokio::test]
async fn editorial_latest_is_chronological_and_excludes_only_the_displayed_feature() {
    let db = setup_test_db().await;
    ensure_blog_schema(&db).await;
    let event_bus = TransactionalEventBus::new(Arc::new(OutboxTransport::new(db.clone())));
    let service =
        PostService::new(db.clone(), event_bus).with_channel_runtime(native_channel_runtime(&db));
    let tenant_id = Uuid::new_v4();
    seed_tenant(&db, tenant_id).await;
    seed_channel(&db, tenant_id, "web").await;
    let admin = SecurityContext::new(UserRole::Admin, Some(Uuid::new_v4()));

    let mut posts = Vec::new();
    for day in 1..=26 {
        let id = service
            .create_post(
                rustok_api::StorageScope::try_from(tenant_id).unwrap(),
                admin.clone(),
                CreatePostInput {
                    command_id: Uuid::new_v4(),
                    locale: "en".into(),
                    title: format!("Article {day}"),
                    content: crate::richtext::article_document_from_plain_text("Body"),
                    excerpt: None,
                    slug: Some(format!("article-{day}")),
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
        let row = blog_post::Entity::find_by_id(id)
            .one(&db)
            .await
            .unwrap()
            .unwrap();
        let mut row: blog_post::ActiveModel = row.into();
        row.published_at = sea_orm::Set(Some(
            chrono::DateTime::parse_from_rfc3339(&format!("2025-01-{day:02}T12:00:00Z")).unwrap(),
        ));
        row.update(&db).await.unwrap();
        posts.push(id);
    }
    let read = |featured_selection| {
        service.public_editorial_feed(
            rustok_api::StorageScope::try_from(tenant_id).unwrap(),
            "en",
            Some("en"),
            Some("web"),
            featured_selection,
            crate::PublicLatestSelection::All,
        )
    };
    let ids = |latest: &[PostSummary]| latest.iter().map(|post| post.id).collect::<Vec<_>>();
    let no_pin = read(crate::PublicFeaturedSelection::Pinned).await.unwrap();
    assert!(no_pin.featured.is_none());
    assert_eq!(
        ids(&no_pin.latest),
        posts[20..26].iter().rev().copied().collect::<Vec<_>>()
    );

    service
        .pin_post(
            rustok_api::StorageScope::try_from(tenant_id).unwrap(),
            posts[0],
            admin.clone(),
        )
        .await
        .unwrap();
    let old_pinned = read(crate::PublicFeaturedSelection::Pinned).await.unwrap();
    assert_eq!(old_pinned.featured.unwrap().id, posts[0]);
    assert_eq!(
        ids(&old_pinned.latest),
        posts[21..26].iter().rev().copied().collect::<Vec<_>>()
    );

    let rss = service
        .list_public_feed_posts(
            rustok_api::StorageScope::try_from(tenant_id).unwrap(),
            "en",
            Some("en"),
            Some("web"),
        )
        .await
        .unwrap();
    assert_eq!(
        ids(&rss),
        posts[1..].iter().rev().copied().collect::<Vec<_>>()
    );

    let recent_only = read(crate::PublicFeaturedSelection::Omit).await.unwrap();
    assert!(recent_only.featured.is_none());
    assert_eq!(ids(&recent_only.latest), ids(&no_pin.latest));

    let manual = read(crate::PublicFeaturedSelection::from_settings(
        Some(true),
        Some("article-25"),
    ))
    .await
    .unwrap();
    assert_eq!(manual.featured.unwrap().id, posts[24]);
    assert_eq!(
        ids(&manual.latest),
        [posts[25], posts[23], posts[22], posts[21], posts[20]]
    );

    service
        .unpin_post(
            rustok_api::StorageScope::try_from(tenant_id).unwrap(),
            posts[0],
            admin.clone(),
        )
        .await
        .unwrap();
    service
        .pin_post(
            rustok_api::StorageScope::try_from(tenant_id).unwrap(),
            posts[25],
            admin,
        )
        .await
        .unwrap();
    let newest_pinned = read(crate::PublicFeaturedSelection::Automatic)
        .await
        .unwrap();
    assert_eq!(newest_pinned.featured.unwrap().id, posts[25]);
    assert_eq!(
        ids(&newest_pinned.latest),
        posts[20..25].iter().rev().copied().collect::<Vec<_>>()
    );
    let rss_after_pin = service
        .list_public_feed_posts(
            rustok_api::StorageScope::try_from(tenant_id).unwrap(),
            "en",
            Some("en"),
            Some("web"),
        )
        .await
        .unwrap();
    assert_eq!(ids(&rss_after_pin), ids(&rss));
}

#[tokio::test]
async fn customer_list_hides_a_published_post_without_a_publication_timestamp() {
    let db = setup_test_db().await;
    ensure_blog_schema(&db).await;

    let transport = OutboxTransport::new(db.clone());
    let event_bus = TransactionalEventBus::new(Arc::new(transport));
    let post_service =
        PostService::new(db.clone(), event_bus).with_channel_runtime(native_channel_runtime(&db));

    let tenant_id = Uuid::new_v4();
    let admin = SecurityContext::new(UserRole::Admin, Some(Uuid::new_v4()));
    let customer = SecurityContext::new(UserRole::Customer, Some(Uuid::new_v4()));

    let healthy = post_service
        .create_post(
            rustok_api::StorageScope::try_from(tenant_id).unwrap(),
            admin.clone(),
            CreatePostInput {
                command_id: uuid::Uuid::new_v4(),
                locale: "en".to_string(),
                title: "Healthy".to_string(),
                content: crate::richtext::article_document_from_plain_text("Body"),
                excerpt: None,
                slug: Some("healthy".to_string()),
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
        .expect("published post should be created");
    let damaged = post_service
        .create_post(
            rustok_api::StorageScope::try_from(tenant_id).unwrap(),
            admin.clone(),
            CreatePostInput {
                command_id: uuid::Uuid::new_v4(),
                locale: "en".to_string(),
                title: "Damaged".to_string(),
                content: crate::richtext::article_document_from_plain_text("Body"),
                excerpt: None,
                slug: Some("damaged".to_string()),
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
        .expect("published post should be created");

    crate::tests::hardening::allow_legacy_invalid_post_fixture(&db).await;
    let row = blog_post::Entity::find_by_id(damaged)
        .one(&db)
        .await
        .expect("post read should not fail")
        .expect("post should exist");
    let mut active: blog_post::ActiveModel = row.into();
    active.published_at = sea_orm::Set(None);
    active.update(&db).await.expect("damage should persist");

    let listed_for_customer = post_service
        .list_posts(
            rustok_api::StorageScope::try_from(tenant_id).unwrap(),
            customer.clone(),
            PostListQuery {
                per_page: Some(10),
                ..Default::default()
            },
        )
        .await
        .expect("customer listing should succeed");
    let visible = listed_for_customer
        .items
        .iter()
        .map(|item| item.id)
        .collect::<Vec<_>>();
    assert_eq!(
        visible,
        vec![healthy],
        "only the intact published post belongs in the customer list"
    );

    let denied_detail = post_service
        .get_post(
            rustok_api::StorageScope::try_from(tenant_id).unwrap(),
            customer.clone(),
            damaged,
            "en",
        )
        .await
        .expect_err("unstamped published detail is not public");
    assert!(matches!(denied_detail, BlogError::Forbidden(_)));
    assert!(
        post_service
            .get_post_by_slug(
                rustok_api::StorageScope::try_from(tenant_id).unwrap(),
                customer.clone(),
                "en",
                "damaged"
            )
            .await
            .expect("slug lookup should succeed")
            .is_none(),
        "unstamped published post must not be exposed through the slug lookup"
    );
    assert_eq!(
        post_service
            .get_post(
                rustok_api::StorageScope::try_from(tenant_id).unwrap(),
                admin.clone(),
                damaged,
                "en"
            )
            .await
            .expect("an editor may repair the broken post")
            .id,
        damaged
    );

    // The explicit `status: Published` request takes the other branch and must
    // apply the same rule.
    let explicit = post_service
        .list_posts(
            rustok_api::StorageScope::try_from(tenant_id).unwrap(),
            customer,
            PostListQuery {
                status: Some(BlogPostStatus::Published),
                per_page: Some(10),
                ..Default::default()
            },
        )
        .await
        .expect("explicit-status listing should succeed");
    assert_eq!(explicit.items.len(), 1);

    let listed_for_admin = post_service
        .list_posts(
            rustok_api::StorageScope::try_from(tenant_id).unwrap(),
            admin,
            PostListQuery {
                per_page: Some(10),
                ..Default::default()
            },
        )
        .await
        .expect("admin listing should succeed");
    assert_eq!(
        listed_for_admin.items.len(),
        2,
        "an authorized editor still sees the damaged row they have to repair"
    );
}

/// The public cursor must be calculated over renderable posts, not a page
/// containing posts whose translations have been lost.
#[tokio::test]
async fn reader_lists_skip_untranslated_posts_before_limit() {
    let db = setup_test_db().await;
    ensure_blog_schema(&db).await;
    let transport = OutboxTransport::new(db.clone());
    let event_bus = TransactionalEventBus::new(Arc::new(transport));
    let post_service =
        PostService::new(db.clone(), event_bus).with_channel_runtime(native_channel_runtime(&db));
    let tenant_id = Uuid::new_v4();
    let admin = SecurityContext::new(UserRole::Admin, Some(Uuid::new_v4()));

    let mut broken_input = crate::tests::hardening::post_input("missing-translation");
    broken_input.publish = true;
    let broken = post_service
        .create_post(
            rustok_api::StorageScope::try_from(tenant_id).unwrap(),
            admin.clone(),
            broken_input,
        )
        .await
        .expect("published post should be created");
    let mut healthy_input = crate::tests::hardening::post_input("healthy-translation");
    healthy_input.publish = true;
    let healthy = post_service
        .create_post(
            rustok_api::StorageScope::try_from(tenant_id).unwrap(),
            admin.clone(),
            healthy_input,
        )
        .await
        .expect("second published post should be created");
    post_service
        .pin_post(
            rustok_api::StorageScope::try_from(tenant_id).unwrap(),
            broken,
            admin,
        )
        .await
        .expect("the future damaged post is pinnable");

    blog_post_translation::Entity::delete_many()
        .filter(blog_post_translation::Column::PostId.eq(broken))
        .exec(&db)
        .await
        .expect("remove the damaged post's translation fixture");

    let page = post_service
        .list_public_visible_keyset(
            rustok_api::StorageScope::try_from(tenant_id).unwrap(),
            PublicPostsPageQuery {
                locale: Some("en".to_string()),
                per_page: Some(1),
                ..Default::default()
            },
            Some("en"),
            None,
        )
        .await
        .expect("public listing should succeed");

    assert_eq!(
        page.items.iter().map(|post| post.id).collect::<Vec<_>>(),
        vec![healthy],
        "damaged pinned post cannot consume the only slot of the first page"
    );
    assert!(
        page.next_cursor.is_none(),
        "the sole renderable post must not produce a phantom next page"
    );

    // The alternate Blog list has its own sort keys. Put the damaged post
    // first by publication time as well, so it would consume the first slot.
    for (id, seconds) in [(broken, 1_700_000_000), (healthy, 1_700_000_100)] {
        let published_at = chrono::DateTime::from_timestamp(seconds, 0)
            .expect("fixture timestamp is representable")
            .fixed_offset();
        blog_post::Entity::update_many()
            .col_expr(
                blog_post::Column::PublishedAt,
                sea_orm::sea_query::Expr::value(published_at),
            )
            .filter(blog_post::Column::Id.eq(id))
            .exec(&db)
            .await
            .expect("set deterministic list order");
    }
    for status in [None, Some(crate::BlogPostStatus::Published)] {
        let page = post_service
            .list_posts_with_locale_fallback_on_channel(
                rustok_api::StorageScope::try_from(tenant_id).unwrap(),
                SecurityContext::public_read(),
                PostListQuery {
                    status,
                    per_page: Some(1),
                    sort_by: Some(crate::dto::PostSortField::PublishedAt),
                    sort_order: Some(crate::dto::PostSortOrder::Asc),
                    ..Default::default()
                },
                Some("en"),
                None,
            )
            .await
            .expect("reader list should succeed");
        assert_eq!(
            page.items.iter().map(|post| post.id).collect::<Vec<_>>(),
            vec![healthy],
        );
        assert!(page.next_cursor.is_none());
    }
}

/// The authenticated post endpoints used to expose channel-restricted posts to
/// non-editor readers, even though the public Blog list hid them.
#[tokio::test]
async fn customer_channel_scope_applies_before_post_list_keyset() {
    let db = setup_test_db().await;
    ensure_blog_schema(&db).await;
    let event_bus = TransactionalEventBus::new(Arc::new(OutboxTransport::new(db.clone())));
    let service =
        PostService::new(db.clone(), event_bus).with_channel_runtime(native_channel_runtime(&db));
    let tenant_id = Uuid::new_v4();
    seed_tenant(&db, tenant_id).await;
    seed_channel(&db, tenant_id, "web").await;
    seed_channel(&db, tenant_id, "mobile").await;
    let admin = SecurityContext::new(UserRole::Admin, Some(Uuid::new_v4()));
    let customer = SecurityContext::new(UserRole::Customer, Some(Uuid::new_v4()));

    let mut restricted = crate::tests::hardening::post_input("mobile-secret");
    restricted.publish = true;
    restricted.channel_slugs = Some(vec!["mobile".to_string()]);
    let mobile_id = service
        .create_post(
            rustok_api::StorageScope::try_from(tenant_id).unwrap(),
            admin.clone(),
            restricted,
        )
        .await
        .expect("mobile published post should be created");

    let mut global = crate::tests::hardening::post_input("public-global");
    global.publish = true;
    let global_id = service
        .create_post(
            rustok_api::StorageScope::try_from(tenant_id).unwrap(),
            admin.clone(),
            global,
        )
        .await
        .expect("global published post should be created");

    assert!(
        service
            .get_post_with_locale_fallback_on_channel(
                rustok_api::StorageScope::try_from(tenant_id).unwrap(),
                customer.clone(),
                mobile_id,
                "en",
                Some("en"),
                Some("web"),
            )
            .await
            .is_err(),
        "a web reader must not read a mobile-only post by id"
    );
    assert!(
        service
            .get_post_with_locale_fallback(
                rustok_api::StorageScope::try_from(tenant_id).unwrap(),
                customer.clone(),
                mobile_id,
                "en",
                Some("en")
            )
            .await
            .is_err(),
        "an unscoped public reader may only see globally visible posts"
    );
    assert_eq!(
        service
            .get_post_with_locale_fallback_on_channel(
                rustok_api::StorageScope::try_from(tenant_id).unwrap(),
                admin.clone(),
                mobile_id,
                "en",
                Some("en"),
                Some("web"),
            )
            .await
            .expect("editor can inspect any channel")
            .id,
        mobile_id
    );

    let first = service
        .list_posts_with_locale_fallback_on_channel(
            rustok_api::StorageScope::try_from(tenant_id).unwrap(),
            customer.clone(),
            PostListQuery {
                locale: Some("en".to_string()),
                per_page: Some(1),
                ..Default::default()
            },
            Some("en"),
            Some("web"),
        )
        .await
        .expect("customer list should succeed");
    assert_eq!(first.items.len(), 1);
    assert_eq!(first.items[0].id, global_id);
    assert!(
        first.next_cursor.is_none(),
        "hidden rows cannot create a phantom next page"
    );

    let mobile = service
        .list_posts_with_locale_fallback_on_channel(
            rustok_api::StorageScope::try_from(tenant_id).unwrap(),
            customer,
            PostListQuery {
                locale: Some("en".to_string()),
                per_page: Some(10),
                ..Default::default()
            },
            Some("en"),
            Some("mobile"),
        )
        .await
        .expect("mobile scoped list should succeed");
    assert_eq!(mobile.items.len(), 2);

    let all_for_admin = service
        .list_posts_with_locale_fallback_on_channel(
            rustok_api::StorageScope::try_from(tenant_id).unwrap(),
            admin,
            PostListQuery::default(),
            Some("en"),
            Some("web"),
        )
        .await
        .expect("editor list should succeed");
    assert_eq!(all_for_admin.items.len(), 2);
}

/// Comments and post listings must agree on a canonical channel slug. A route
/// carrying an uppercase/space-padded slug must not turn a visible post into a
/// false 404 or mask a Channel owner failure as missing content.
#[tokio::test]
async fn public_comment_target_uses_same_normalized_channel_as_post_listing() {
    let db = setup_test_db().await;
    ensure_blog_schema(&db).await;
    let events = TransactionalEventBus::new(Arc::new(OutboxTransport::new(db.clone())));
    let posts =
        PostService::new(db.clone(), events).with_channel_runtime(native_channel_runtime(&db));
    let tenant_id = Uuid::new_v4();
    seed_tenant(&db, tenant_id).await;
    seed_channel(&db, tenant_id, "web").await;
    let mut input = crate::tests::hardening::post_input("channel-comments");
    input.publish = true;
    input.channel_slugs = Some(vec!["web".to_string()]);
    let post_id = posts
        .create_post(
            rustok_api::StorageScope::try_from(tenant_id).unwrap(),
            SecurityContext::new(UserRole::Admin, Some(Uuid::new_v4())),
            input,
        )
        .await
        .expect("channel restricted post should publish");

    let availability = crate::BlogChannelAvailability::from_port(
        rustok_channel::ports::in_process_active_selection_port(db.clone()),
    );
    let comments = crate::CommentService::from_runtime_capabilities(db, None, None)
        .with_channel_availability(availability);
    comments
        .ensure_public_post_visible(
            rustok_api::StorageScope::try_from(tenant_id).unwrap(),
            post_id,
            Some(" WEB "),
        )
        .await
        .expect("normalized channel permits the published post");
    assert!(
        matches!(
            comments
                .ensure_public_post_visible(
                    rustok_api::StorageScope::try_from(tenant_id).unwrap(),
                    post_id,
                    Some("other")
                )
                .await,
            Err(BlogError::PostNotFound(_))
        ),
        "unmatched channel must fail closed"
    );
    assert!(
        matches!(
            comments
                .ensure_public_post_visible(
                    rustok_api::StorageScope::try_from(tenant_id).unwrap(),
                    post_id,
                    Some("  ")
                )
                .await,
            Err(BlogError::PostNotFound(_))
        ),
        "empty channel does not inherit another channel's authorization"
    );
}

#[tokio::test]
async fn public_revision_recheck_rejects_unpublished_and_republished_snapshots() {
    let db = setup_test_db().await;
    ensure_blog_schema(&db).await;
    let event_bus = TransactionalEventBus::new(Arc::new(OutboxTransport::new(db.clone())));
    let service =
        PostService::new(db.clone(), event_bus).with_channel_runtime(native_channel_runtime(&db));
    let tenant_id = Uuid::new_v4();
    seed_tenant(&db, tenant_id).await;
    let admin = SecurityContext::new(UserRole::Admin, Some(Uuid::new_v4()));
    let mut input = crate::tests::hardening::post_input("public-revision-fence");
    input.publish = true;
    let post_id = service
        .create_post(
            rustok_api::StorageScope::try_from(tenant_id).unwrap(),
            admin.clone(),
            input,
        )
        .await
        .unwrap();
    let admitted = service
        .find_post(
            rustok_api::StorageScope::try_from(tenant_id).unwrap(),
            post_id,
        )
        .await
        .unwrap();

    let versions = service
        .current_public_post_versions(
            rustok_api::StorageScope::try_from(tenant_id).unwrap(),
            &[post_id],
            None,
        )
        .await
        .unwrap();
    assert_eq!(versions.get(&post_id), Some(&admitted.version));

    service
        .unpublish_post(
            rustok_api::StorageScope::try_from(tenant_id).unwrap(),
            post_id,
            admin.clone(),
        )
        .await
        .unwrap();
    let versions = service
        .current_public_post_versions(
            rustok_api::StorageScope::try_from(tenant_id).unwrap(),
            &[post_id],
            None,
        )
        .await
        .unwrap();
    assert!(!versions.contains_key(&post_id));

    service
        .publish_post(
            rustok_api::StorageScope::try_from(tenant_id).unwrap(),
            post_id,
            admin,
        )
        .await
        .unwrap();
    let versions = service
        .current_public_post_versions(
            rustok_api::StorageScope::try_from(tenant_id).unwrap(),
            &[post_id],
            None,
        )
        .await
        .unwrap();
    assert!(versions.contains_key(&post_id));
    assert_ne!(versions.get(&post_id), Some(&admitted.version));

    let foreign = service
        .current_public_post_versions(
            rustok_api::StorageScope::try_from(Uuid::new_v4()).unwrap(),
            &[post_id],
            None,
        )
        .await
        .unwrap();
    assert!(foreign.is_empty());
}
