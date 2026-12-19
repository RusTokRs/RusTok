use super::*;

#[test]
fn storefront_route_state_normalizes_slug_and_segment_contract() {
    let route_state = build_storefront_route_state(
        Some("  release-notes  ".to_string()),
        Some("  stories  ".to_string()),
    );

    assert_eq!(route_state.selected_slug, "release-notes".to_string());
    assert_eq!(route_state.selected_slug_query_key, SELECTED_POST_QUERY_KEY);
    assert_eq!(route_state.route_segment, "stories".to_string());

    let fallback_state = build_storefront_route_state(Some("   ".to_string()), None);
    assert_eq!(fallback_state.selected_slug, DEFAULT_POST_SLUG.to_string());
    assert_eq!(
        fallback_state.route_segment,
        DEFAULT_ROUTE_SEGMENT.to_string()
    );
}

#[test]
fn storefront_shell_view_model_resolves_copy_from_effective_locale() {
    let view = build_storefront_shell_view_model(Some("en"));

    assert_eq!(view.badge, "blog".to_string());
    assert_eq!(
        view.title,
        "Stories published from the module package".to_string()
    );
    assert_eq!(
        view.load_error,
        "Failed to load blog storefront data".to_string()
    );
    assert!(view.subtitle.contains("GraphQL"));
}

#[test]
fn storefront_fetch_request_uses_core_route_state_and_host_locale() {
    let route_state = build_storefront_route_state(
        Some("  release-notes  ".to_string()),
        Some("blog".to_string()),
    );

    let filtered_state = route_state
        .clone()
        .with_filters(Some("  rust  ".to_string()), Some("  cat-1  ".to_string()));
    assert_eq!(filtered_state.tag.as_deref(), Some("rust"));
    assert_eq!(filtered_state.category_id.as_deref(), Some("cat-1"));

    let filtered_request = build_storefront_fetch_request(&filtered_state, Some("ru".to_string()));
    assert_eq!(filtered_request.tag.as_deref(), Some("rust"));
    assert_eq!(filtered_request.category_id.as_deref(), Some("cat-1"));

    let request = build_storefront_fetch_request(&route_state, Some("  ru  ".to_string()));

    assert_eq!(request.post_slug, "release-notes".to_string());
    assert_eq!(request.locale.as_deref(), Some("ru"));
    assert_eq!(request.tag, None);
    assert_eq!(request.category_id, None);

    let empty_locale_request =
        build_storefront_fetch_request(&route_state, Some("   ".to_string()));
    assert_eq!(empty_locale_request.locale, None);
}

#[test]
fn fallback_text_returns_fallback_for_none() {
    assert_eq!(fallback_text(None, "fallback"), "fallback".to_string());
}

#[test]
fn selected_post_empty_state_view_returns_payload_tuple() {
    assert_eq!(
        selected_post_empty_state_view(
            "Pick a published post".to_string(),
            "Open a post from the list below.".to_string(),
        ),
        (
            "Pick a published post".to_string(),
            "Open a post from the list below.".to_string(),
        )
    );
}

#[test]
fn selected_post_empty_state_typed_view_builds_struct() {
    let view = selected_post_empty_state_typed_view(
        "Pick a published post".to_string(),
        "Open a post from the list below.".to_string(),
    );
    assert_eq!(view.title, "Pick a published post".to_string());
    assert_eq!(view.body, "Open a post from the list below.".to_string());
}

#[test]
fn published_posts_empty_state_typed_view_builds_struct() {
    let view = published_posts_empty_state_typed_view("No items".to_string());
    assert_eq!(view.message, "No items".to_string());
}

#[test]
fn status_badge_typed_view_builds_struct() {
    let view = status_badge_typed_view(" archived ".to_string(), "unknown");
    assert_eq!(view.label, "archived".to_string());
    assert_eq!(
        view.badge_css,
        "inline-flex rounded-full border border-border bg-muted px-2.5 py-0.5 text-xs font-medium uppercase tracking-[0.18em] text-muted-foreground"
    );
}

#[test]
fn post_link_typed_view_builds_struct() {
    let view = post_link_typed_view("/store/modules/blog", "hello-world", "Open");
    assert_eq!(
        view.href,
        "/store/modules/blog?slug=hello-world".to_string()
    );
    assert_eq!(view.open_label, "Open hello-world".to_string());
}

#[test]
fn published_posts_ready_typed_view_maps_items_and_empty_state() {
    let items_view = published_posts_ready_typed_view(vec!["a".to_string()], "empty".to_string());
    match items_view {
        PublishedPostsReadyView::Items(items) => assert_eq!(items, vec!["a".to_string()]),
        PublishedPostsReadyView::Empty(_) => panic!("expected items variant"),
    }

    let empty_view = published_posts_ready_typed_view::<String>(vec![], "empty".to_string());
    match empty_view {
        PublishedPostsReadyView::Items(_) => panic!("expected empty variant"),
        PublishedPostsReadyView::Empty(empty_state) => {
            assert_eq!(empty_state.message, "empty".to_string())
        }
    }
}

#[test]
fn selected_post_meta_view_builds_meta_payload() {
    let view = selected_post_meta_view(
        "slug",
        "hello-world",
        "locale",
        "en",
        "published",
        "2026-01-01T00:00:00Z",
    );
    assert_eq!(view.slug_meta, "slug: hello-world".to_string());
    assert_eq!(view.locale_meta, "locale: en".to_string());
    assert_eq!(
        view.published_meta,
        "published: 2026-01-01T00:00:00Z".to_string()
    );
    assert_eq!(view.separator, "·");
}

#[test]
fn selected_post_tags_view_maps_non_empty_tags() {
    assert!(selected_post_tags_view(vec![]).is_none());
    let view = selected_post_tags_view(vec!["news".to_string(), "release".to_string()])
        .expect("expected tags view");
    assert_eq!(view.items, vec!["news".to_string(), "release".to_string()]);
}

#[test]
fn selected_post_content_view_returns_excerpt_and_body() {
    let view = selected_post_content_view(
        "No excerpt yet.".to_string(),
        "No body content yet.".to_string(),
    );
    assert_eq!(view.excerpt, "No excerpt yet.".to_string());
    assert_eq!(view.body, "No body content yet.".to_string());
}

#[test]
fn selected_post_status_view_returns_status_and_unknown_label() {
    let view = selected_post_status_view("published".to_string(), "unknown".to_string());
    assert_eq!(view.status, "published".to_string());
    assert_eq!(view.unknown_label, "unknown".to_string());
}

#[test]
fn selected_post_header_view_groups_title_meta_and_status() {
    let header = selected_post_header_view(
        "Hello".to_string(),
        selected_post_meta_view(
            "slug",
            "hello-world",
            "locale",
            "en",
            "published",
            "2026-01-01T00:00:00Z",
        ),
        selected_post_status_view("published".to_string(), "unknown".to_string()),
    );
    assert_eq!(header.title, "Hello".to_string());
    assert_eq!(header.meta.slug_meta, "slug: hello-world".to_string());
    assert_eq!(header.status.status, "published".to_string());
}

#[test]
fn published_post_card_view_maps_tuple_to_typed_payload() {
    let view = published_post_card_view(PublishedPostCardInput {
        slug: None,
        missing_slug_fallback: "missing-slug",
        excerpt: None,
        excerpt_fallback: "No excerpt yet.",
        module_route_base: "/store/modules/blog",
        open_label: "Open",
        locale_label: "locale",
        effective_locale: "en",
        status: "published".to_string(),
    });
    assert_eq!(view.status, "published".to_string());
    assert_eq!(view.excerpt, "No excerpt yet.".to_string());
    assert_eq!(
        view.href,
        "/store/modules/blog?slug=missing-slug".to_string()
    );
    assert_eq!(view.open_label, "Open missing-slug".to_string());
    assert_eq!(view.locale_meta, "locale: en".to_string());
}

#[test]
fn error_and_href_helpers_format_expected_values() {
    assert_eq!(
        error_with_context("Failed to load", "timeout"),
        "Failed to load: timeout"
    );
    assert_eq!(
        module_href("/store/modules/blog", "hello-world"),
        "/store/modules/blog?slug=hello-world"
    );
    assert_eq!(
        fallback_slug(None, "missing-slug"),
        "missing-slug".to_string()
    );
    assert_eq!(
        fallback_excerpt(None, "No excerpt yet."),
        "No excerpt yet.".to_string()
    );
    assert_eq!(
        selected_slug_or_default(None, "latest"),
        "latest".to_string()
    );
    assert_eq!(route_segment_or_default(None, "blog"), "blog".to_string());
    assert_eq!(
        post_link("/store/modules/blog", "hello-world", "Open"),
        (
            "/store/modules/blog?slug=hello-world".to_string(),
            "Open hello-world".to_string()
        )
    );
    assert_eq!(
        post_meta_pairs(
            "slug",
            "hello-world",
            "locale",
            "en",
            "published",
            "2026-01-01T00:00:00Z",
        ),
        [
            "slug: hello-world".to_string(),
            "locale: en".to_string(),
            "published: 2026-01-01T00:00:00Z".to_string(),
        ]
    );
    assert_eq!(meta_separator(), "·");
    assert_eq!(
        selected_post_meta_row(
            "slug",
            "hello-world",
            "locale",
            "en",
            "published",
            "2026-01-01T00:00:00Z",
        ),
        (
            "slug: hello-world".to_string(),
            "locale: en".to_string(),
            "published: 2026-01-01T00:00:00Z".to_string(),
            "·",
        )
    );
    assert_eq!(
        selected_post_fallback_fields(
            None,
            "missing-slug",
            None,
            "No excerpt yet.",
            None,
            "Unscheduled",
        ),
        (
            "missing-slug".to_string(),
            "No excerpt yet.".to_string(),
            "Unscheduled".to_string(),
        )
    );
    assert_eq!(
        list_post_summary(
            None,
            "missing-slug",
            None,
            "No excerpt yet.",
            "/store/modules/blog",
            "Open",
        ),
        (
            "No excerpt yet.".to_string(),
            "/store/modules/blog?slug=missing-slug".to_string(),
            "Open missing-slug".to_string(),
        )
    );
    assert_eq!(
        list_post_locale_meta("locale", "en"),
        "locale: en".to_string()
    );
    let card = published_post_card_view(PublishedPostCardInput {
        slug: None,
        missing_slug_fallback: "missing-slug",
        excerpt: None,
        excerpt_fallback: "No excerpt yet.",
        module_route_base: "/store/modules/blog",
        open_label: "Open",
        locale_label: "locale",
        effective_locale: "en",
        status: "published".to_string(),
    });
    assert_eq!(card.status, "published");
    assert_eq!(card.excerpt, "No excerpt yet.");
    assert_eq!(card.href, "/store/modules/blog?slug=missing-slug");
    assert_eq!(card.open_label, "Open missing-slug");
    assert_eq!(card.locale_meta, "locale: en");
}

#[test]
fn post_status_tone_maps_semantic_variants() {
    assert_eq!(
        super::post_status_tone("published"),
        super::PostStatusTone::Published
    );
    assert_eq!(
        super::post_status_tone("  Published  "),
        super::PostStatusTone::Published
    );
    assert_eq!(
        super::post_status_tone("archived"),
        super::PostStatusTone::Archived
    );
    assert_eq!(
        super::post_status_tone("draft"),
        super::PostStatusTone::Default
    );
    assert_eq!(super::post_status_tone(""), super::PostStatusTone::Default);
}

#[test]
fn status_badge_css_maps_known_statuses() {
    assert_eq!(
        status_badge_css("published"),
        "inline-flex rounded-full border border-emerald-300/50 bg-emerald-50 px-2.5 py-0.5 text-xs font-medium uppercase tracking-[0.18em] text-emerald-800 dark:border-emerald-700/40 dark:bg-emerald-900/25 dark:text-emerald-300"
    );
    assert_eq!(
        status_badge_css("archived"),
        "inline-flex rounded-full border border-border bg-muted px-2.5 py-0.5 text-xs font-medium uppercase tracking-[0.18em] text-muted-foreground"
    );
    assert_eq!(
        status_badge_css("draft"),
        "inline-flex rounded-full border border-primary/30 bg-primary/10 px-2.5 py-0.5 text-xs font-medium uppercase tracking-[0.18em] text-primary"
    );
    assert_eq!(
        status_badge_css("  Published  "),
        "inline-flex rounded-full border border-emerald-300/50 bg-emerald-50 px-2.5 py-0.5 text-xs font-medium uppercase tracking-[0.18em] text-emerald-800 dark:border-emerald-700/40 dark:bg-emerald-900/25 dark:text-emerald-300"
    );
}

#[test]
fn status_label_trims_and_falls_back() {
    assert_eq!(
        status_label("  published  ", "unknown"),
        "published".to_string()
    );
    assert_eq!(status_label("   ", "unknown"), "unknown".to_string());
}

#[test]
fn has_items_detects_non_empty_collection() {
    assert!(!has_items::<u8>(&[]));
    assert!(has_items(&[1_u8]));
}

#[test]
fn status_presentation_returns_label_and_css() {
    let (label, css) = status_presentation("  published  ", "unknown");
    assert_eq!(label, "published".to_string());
    assert_eq!(
        css,
        "inline-flex rounded-full border border-emerald-300/50 bg-emerald-50 px-2.5 py-0.5 text-xs font-medium uppercase tracking-[0.18em] text-emerald-800 dark:border-emerald-700/40 dark:bg-emerald-900/25 dark:text-emerald-300"
    );
}

#[test]
fn status_badge_view_maps_owned_status() {
    let (label, css) = status_badge_view(" archived ".to_string(), "unknown");
    assert_eq!(label, "archived".to_string());
    assert_eq!(
        css,
        "inline-flex rounded-full border border-border bg-muted px-2.5 py-0.5 text-xs font-medium uppercase tracking-[0.18em] text-muted-foreground"
    );
}

#[test]
fn selected_post_tag_items_filters_empty_vectors() {
    assert_eq!(selected_post_tag_items(vec![]), None);
    assert_eq!(
        selected_post_tag_items(vec!["news".to_string(), "release".to_string()]),
        Some(vec!["news".to_string(), "release".to_string()])
    );
}

#[test]
fn published_posts_or_empty_message_maps_empty_and_non_empty() {
    assert_eq!(
        published_posts_or_empty_message(vec!["a".to_string()], "empty".to_string()),
        Ok(vec!["a".to_string()])
    );
    assert_eq!(
        published_posts_or_empty_message::<String>(vec![], "empty".to_string()),
        Err("empty".to_string())
    );
}

#[test]
fn published_posts_view_state_maps_to_option_pair() {
    assert_eq!(
        published_posts_view_state(vec!["a".to_string()], "empty".to_string()),
        (Some(vec!["a".to_string()]), None)
    );
    assert_eq!(
        published_posts_view_state::<String>(vec![], "empty".to_string()),
        (None, Some("empty".to_string()))
    );
}

#[test]
fn published_posts_items_or_default_returns_empty_for_none() {
    assert_eq!(
        published_posts_items_or_default::<String>(None),
        Vec::<String>::new()
    );
    assert_eq!(
        published_posts_items_or_default(Some(vec!["x".to_string()])),
        vec!["x".to_string()]
    );
}

#[test]
fn published_posts_ready_items_maps_to_result() {
    assert_eq!(
        published_posts_ready_items(vec!["x".to_string()], "empty".to_string()),
        Ok(vec!["x".to_string()])
    );
    assert_eq!(
        published_posts_ready_items::<String>(vec![], "empty".to_string()),
        Err("empty".to_string())
    );
}

#[test]
fn published_posts_empty_state_message_passthrough() {
    assert_eq!(
        published_posts_empty_state_message("No items".to_string()),
        "No items".to_string()
    );
}

#[test]
fn published_posts_empty_state_view_wraps_message() {
    assert_eq!(
        published_posts_empty_state_view("No items".to_string()),
        ("No items".to_string(),)
    );
}

#[test]
fn reading_time_helpers_calculate_and_format_correctly() {
    assert_eq!(super::calculate_reading_time(""), 1);
    let text_100_words = "word ".repeat(100);
    assert_eq!(super::calculate_reading_time(&text_100_words), 1);
    let text_250_words = "word ".repeat(250);
    assert_eq!(super::calculate_reading_time(&text_250_words), 2);

    assert_eq!(visible_reading_time(1, "en"), "1 min read");
    assert_eq!(visible_reading_time(5, "en"), "5 min read");
    assert_eq!(visible_reading_time(1, "ru"), "1 минута чтения");
    assert_eq!(visible_reading_time(3, "ru"), "3 минуты чтения");
    assert_eq!(visible_reading_time(3, "ru-RU"), "3 минуты чтения");
    assert_eq!(visible_reading_time(5, "ru"), "5 минут чтения");
}

#[test]
fn share_url_helpers_generate_valid_escaped_urls() {
    assert_eq!(super::percent_encode("hello world"), "hello%20world");
    assert_eq!(super::percent_encode("abc-123_.~"), "abc-123_.~");

    let tg = super::telegram_share_url("/blog?slug=post-1", "My Post");
    assert_eq!(
        tg,
        "https://t.me/share/url?url=%2Fblog%3Fslug%3Dpost-1&text=My%20Post"
    );

    let vk = super::vk_share_url("/blog?slug=post-1", "My Post");
    assert_eq!(
        vk,
        "https://vk.com/share.php?url=%2Fblog%3Fslug%3Dpost-1&title=My%20Post"
    );

    let tw = super::twitter_share_url("/blog?slug=post-1", "My Post");
    assert_eq!(
        tw,
        "https://twitter.com/intent/tweet?url=%2Fblog%3Fslug%3Dpost-1&text=My%20Post"
    );
}

#[test]
fn filter_links_preserve_independent_filters_and_drop_stale_pagination() {
    assert_eq!(
        filter_query_href(
            Some("release-notes"),
            Some("новости"),
            Some("e291c5a6-09ea-455c-99b3-80618aba8b25"),
            Some("hello world"),
        ),
        "?slug=release-notes&tag=%D0%BD%D0%BE%D0%B2%D0%BE%D1%81%D1%82%D0%B8&category=e291c5a6-09ea-455c-99b3-80618aba8b25&q=hello%20world",
    );
    assert_eq!(
        filter_query_href(Some("release-notes"), None, None, None),
        "?slug=release-notes",
    );
    assert_eq!(filter_query_href(None, None, None, None), "?");
}

#[test]
fn parse_preview_token_from_fragment_handles_various_formats() {
    assert_eq!(
        super::parse_preview_token_from_fragment("#token=secret-token-123"),
        Some("secret-token-123".to_string())
    );
    assert_eq!(
        super::parse_preview_token_from_fragment("token=secret-token-123"),
        Some("secret-token-123".to_string())
    );
    assert_eq!(
        super::parse_preview_token_from_fragment("#foo=bar&token=secret-token-123&baz=qux"),
        Some("secret-token-123".to_string())
    );
    assert_eq!(
        super::parse_preview_token_from_fragment("  #token=trimmed-token   "),
        Some("trimmed-token".to_string())
    );
    assert_eq!(super::parse_preview_token_from_fragment(""), None);
    assert_eq!(super::parse_preview_token_from_fragment("#"), None);
    assert_eq!(super::parse_preview_token_from_fragment("#token="), None);
    assert_eq!(super::parse_preview_token_from_fragment("#other=1"), None);
    // Oversized tokens (> 128 chars) are rejected
    let long_token = format!("#token={}", "a".repeat(129));
    assert_eq!(super::parse_preview_token_from_fragment(&long_token), None);
}

#[test]
fn draft_preview_copy_resolves_localized_strings() {
    let copy_en = super::build_draft_preview_copy(Some("en"));
    assert_eq!(copy_en.badge, "Draft preview");
    assert_eq!(copy_en.title, "Draft preview");
    assert_eq!(copy_en.button_open, "Open preview");

    let copy_ru = super::build_draft_preview_copy(Some("ru"));
    assert_eq!(copy_ru.badge, "Предпросмотр черновика");
    assert_eq!(copy_ru.title, "Предпросмотр черновика");
    assert_eq!(copy_ru.button_open, "Открыть");
}

fn visible_reading_time(minutes: u32, locale: &str) -> String {
    super::format_reading_time(minutes, Some(locale)).replace(['\u{2068}', '\u{2069}'], "")
}

#[test]
fn related_articles_keep_category_priority_and_never_recommend_the_selected_article() {
    use crate::model::{BlogPostDetail, BlogPostListItem};
    let selected = BlogPostDetail {
        id: "current".into(),
        version: 1,
        effective_locale: "en".into(),
        title: "Current".into(),
        slug: Some("current".into()),
        excerpt: None,
        content: None,
        content_plain_text: None,
        status: "published".into(),
        published_at: None,
        tags: Vec::new(),
        featured_image_url: None,
        author_profile: None,
        category_id: Some("category".into()),
        category_name: None,
        public_comments: Default::default(),
    };
    let candidate = |id: &str, slug: Option<&str>| BlogPostListItem {
        id: id.into(),
        title: id.into(),
        effective_locale: "en".into(),
        slug: slug.map(str::to_owned),
        excerpt: None,
        status: "published".into(),
        published_at: None,
        tags: Vec::new(),
        featured_image_url: None,
        author_profile: None,
        category_id: None,
        category_name: None,
    };
    let mut related = Vec::new();
    add_related_posts(
        &selected,
        &mut related,
        [
            candidate("current", Some("current")),
            candidate("category-first", Some("category-first")),
            candidate("no-slug", None),
        ],
    );
    add_related_posts(
        &selected,
        &mut related,
        [
            candidate("alias", Some("current")),
            candidate("category-first", Some("retired")),
            candidate("global-first", Some("global-first")),
            candidate("duplicate-slug", Some("global-first")),
            candidate("global-second", Some("global-second")),
            candidate("over-limit", Some("over-limit")),
        ],
    );
    assert_eq!(
        related
            .iter()
            .map(|post| post.id.as_str())
            .collect::<Vec<_>>(),
        ["category-first", "global-first", "global-second"],
    );
}
