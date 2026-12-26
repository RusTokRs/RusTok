//! Find real, empty Blog slots in the reviewed artifact before loading Blog content.
use html5ever::{QualName, local_name, ns, parse_fragment, tendril::TendrilSink};
use markup5ever_rcdom::{NodeData, RcDom};
use rustok_page_builder_ports::blog_editorial_slot::{
    BLOG_ARCHIVE_LABEL_ATTRIBUTE, BLOG_CATEGORY_CONTENT_ATTRIBUTE, BLOG_CATEGORY_DEPTH_ATTRIBUTE,
    BLOG_CATEGORY_LIMIT_ATTRIBUTE, BLOG_EDITORIAL_ATTRIBUTE, BLOG_FEATURED_LAYOUT_ATTRIBUTE,
    BLOG_FEATURED_SLUG_ATTRIBUTE, BLOG_FEATURED_SOURCE_ATTRIBUTE, BLOG_LATEST_CATEGORY_ATTRIBUTE,
    BLOG_LATEST_LAYOUT_ATTRIBUTE, BLOG_LATEST_LIMIT_ATTRIBUTE, BLOG_LATEST_TAG_ATTRIBUTE,
    BLOG_SEARCH_CATEGORY_ATTRIBUTE, BLOG_STORY_BYLINE_ATTRIBUTE, BLOG_STORY_EXCERPT_ATTRIBUTE,
    BLOG_TAG_LIMIT_ATTRIBUTE, BlogCategoryContent, BlogCategoryDepth, BlogCategoryLimit,
    BlogFeaturedSource, BlogStoryExcerpt, BlogTagLimit, read_blog_archive_label,
};

pub use rustok_page_builder_ports::blog_editorial_slot::{
    BlogEditorialSlot, BlogFeaturedLayout, BlogLatestLayout, BlogLatestLimit, BlogStoryByline,
};

#[derive(Debug, Default, Eq, PartialEq)]
pub struct BlogEditorialPlan {
    pub slots: Vec<BlogEditorialSlot>,
    pub latest_limit: BlogLatestLimit,
    pub latest_layout: BlogLatestLayout,
    pub latest_category_id: Option<String>,
    pub latest_tag: Option<String>,
    pub search_category_id: Option<String>,
    pub archive_label: Option<String>,
    pub category_depth: BlogCategoryDepth,
    pub category_limit: BlogCategoryLimit,
    pub category_content: BlogCategoryContent,
    pub featured_source: BlogFeaturedSource,
    pub featured_slug: Option<String>,
    pub featured_layout: BlogFeaturedLayout,
    pub featured_byline: BlogStoryByline,
    pub latest_byline: BlogStoryByline,
    pub featured_hide_excerpt: bool,
    pub latest_hide_excerpt: bool,
    pub tag_limit: BlogTagLimit,
}

pub fn discover_blog_editorial_slots(markup: &str) -> BlogEditorialPlan {
    let needle = BLOG_EDITORIAL_ATTRIBUTE.as_bytes();
    if !markup
        .as_bytes()
        .windows(needle.len())
        .any(|window| window.eq_ignore_ascii_case(needle))
    {
        return BlogEditorialPlan::default();
    }
    let dom = parse_fragment(
        RcDom::default(),
        Default::default(),
        QualName::new(None, ns!(html), local_name!("div")),
        Vec::new(),
        true,
    )
    .one(markup);
    let mut plan = BlogEditorialPlan::default();
    // RcDom destroys descendant child lists when a parent is dropped.
    // Keep the document root alive until traversal of all slots is complete.
    let mut pending = vec![dom.document.clone()];
    while let Some(node) = pending.pop() {
        if let NodeData::Element { name, attrs, .. } = &node.data {
            let attrs = attrs.borrow();
            let attr = |key: &str| {
                attrs
                    .iter()
                    .find(|a| {
                        let local: &str = a.name.local.as_ref();
                        a.name.ns == ns!() && local == key
                    })
                    .map(|a| a.value.as_ref())
            };
            if name.local == local_name!("template")
                || attr("data-fly-page-body").is_some()
                || attr("data-rustok-page-builder-storefront").is_some()
            {
                continue;
            }
            if name.ns == ns!(html)
                && name.local == local_name!("div")
                && let Some(slot) =
                    attr(BLOG_EDITORIAL_ATTRIBUTE).and_then(BlogEditorialSlot::from_marker)
                && !plan.slots.contains(&slot)
                && rustok_page_builder_ports::published_slot::empty_slot(&node)
            {
                plan.slots.push(slot);
                match slot {
                    BlogEditorialSlot::Latest => {
                        plan.latest_hide_excerpt =
                            BlogStoryExcerpt::from_attribute(attr(BLOG_STORY_EXCERPT_ATTRIBUTE))
                                .is_hidden();
                        plan.latest_byline =
                            BlogStoryByline::from_attribute(attr(BLOG_STORY_BYLINE_ATTRIBUTE));
                        plan.latest_limit =
                            BlogLatestLimit::from_attribute(attr(BLOG_LATEST_LIMIT_ATTRIBUTE));
                        plan.latest_layout =
                            BlogLatestLayout::from_attribute(attr(BLOG_LATEST_LAYOUT_ATTRIBUTE));
                        plan.latest_category_id = attr(BLOG_LATEST_CATEGORY_ATTRIBUTE)
                            .map(str::trim)
                            .filter(|id| !id.is_empty())
                            .map(str::to_owned);
                        plan.latest_tag = attr(BLOG_LATEST_TAG_ATTRIBUTE)
                            .map(str::trim)
                            .filter(|tag| !tag.is_empty())
                            .map(str::to_owned);
                    }
                    BlogEditorialSlot::Categories => {
                        plan.category_depth =
                            BlogCategoryDepth::from_attribute(attr(BLOG_CATEGORY_DEPTH_ATTRIBUTE));
                        plan.category_limit =
                            BlogCategoryLimit::from_attribute(attr(BLOG_CATEGORY_LIMIT_ATTRIBUTE));
                        plan.category_content = BlogCategoryContent::from_attribute(attr(
                            BLOG_CATEGORY_CONTENT_ATTRIBUTE,
                        ));
                    }
                    BlogEditorialSlot::Featured => {
                        plan.featured_hide_excerpt =
                            BlogStoryExcerpt::from_attribute(attr(BLOG_STORY_EXCERPT_ATTRIBUTE))
                                .is_hidden();
                        plan.featured_layout = BlogFeaturedLayout::from_attribute(attr(
                            BLOG_FEATURED_LAYOUT_ATTRIBUTE,
                        ));
                        plan.featured_byline =
                            BlogStoryByline::from_attribute(attr(BLOG_STORY_BYLINE_ATTRIBUTE));
                        plan.featured_source = BlogFeaturedSource::from_attribute(attr(
                            BLOG_FEATURED_SOURCE_ATTRIBUTE,
                        ));
                        plan.featured_slug = attr(BLOG_FEATURED_SLUG_ATTRIBUTE)
                            .map(str::trim)
                            .filter(|slug| !slug.is_empty())
                            .map(str::to_owned);
                    }
                    BlogEditorialSlot::Tags => {
                        plan.tag_limit =
                            BlogTagLimit::from_attribute(attr(BLOG_TAG_LIMIT_ATTRIBUTE));
                    }
                    BlogEditorialSlot::Search => {
                        plan.search_category_id = attr(BLOG_SEARCH_CATEGORY_ATTRIBUTE)
                            .map(|value| value.trim().to_owned());
                    }
                    BlogEditorialSlot::Archive => {
                        plan.archive_label =
                            read_blog_archive_label(attr(BLOG_ARCHIVE_LABEL_ATTRIBUTE))
                                .map(str::to_owned);
                    }
                    BlogEditorialSlot::Rss => {}
                }
            }
        }
        pending.extend(node.children.borrow().iter().rev().cloned());
    }
    plan
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn latest_tag_uses_the_first_admitted_latest_slot() {
        let plan = discover_blog_editorial_slots(
            r#"
            <div data-rustok-blog-editorial="featured-v1" data-rustok-blog-latest-tag="Wrong slot"></div>
            <template><div data-rustok-blog-editorial="latest-v1" data-rustok-blog-latest-tag="Nested"></div></template>
            <div data-rustok-blog-editorial="latest-v1" data-rustok-blog-latest-tag=" Rust Core "></div>
            <div data-rustok-blog-editorial="latest-v1" data-rustok-blog-latest-tag="Duplicate"></div>
        "#,
        );
        assert_eq!(plan.latest_tag.as_deref(), Some("Rust Core"));
    }

    #[test]
    fn standalone_archive_needs_only_one_empty_marker() {
        let plan = discover_blog_editorial_slots(
            r#"
            <template><div data-rustok-blog-editorial="archive-v1"></div></template>
            <div data-rustok-page-builder-storefront>
                <div data-rustok-blog-editorial="archive-v1"></div>
            </div>
            <div data-rustok-blog-editorial="archive-v1">Authored content</div>
            <div data-rustok-blog-editorial="archive-v1"></div>
            <div data-rustok-blog-editorial="archive-v1"></div>
            "#,
        );
        assert_eq!(plan.slots, [BlogEditorialSlot::Archive]);
    }

    #[test]
    fn archive_label_cannot_come_from_other_or_rejected_markers() {
        let plan = discover_blog_editorial_slots(
            r#"
            <div data-rustok-blog-editorial="rss-v1" data-rustok-blog-archive-label="Wrong slot"></div>
            <div data-rustok-blog-editorial="archive-v1" data-rustok-blog-archive-label="Text">Not empty</div>
            <div data-rustok-blog-editorial="archive-v1" data-rustok-blog-archive-label=" Читать &amp; выбрать "></div>
            <div data-rustok-blog-editorial="archive-v1" data-rustok-blog-archive-label="Duplicate"></div>
            "#,
        );
        assert_eq!(plan.archive_label.as_deref(), Some("Читать & выбрать"));
        for invalid in [" ", "Line&#10;two", &"X".repeat(81)] {
            let markup = format!(
                r#"<div data-rustok-blog-editorial="archive-v1" data-rustok-blog-archive-label="{invalid}"></div>"#,
            );
            let plan = discover_blog_editorial_slots(&markup);
            assert_eq!(plan.slots, [BlogEditorialSlot::Archive]);
            assert_eq!(plan.archive_label, None);
        }
    }

    #[test]
    fn slots_are_unique_empty_and_local_to_this_artifact() {
        assert_eq!(
            discover_blog_editorial_slots(
                r#"
          <!-- <div data-rustok-blog-editorial="latest-v1"></div> -->
          <template><div data-rustok-blog-editorial="latest-v1"></div></template>
          <section data-fly-page-body><div data-rustok-blog-editorial="latest-v1"></div></section>
          <div data-rustok-blog-editorial="featured-v1"><b>not empty</b></div>
          <div data-rustok-blog-editorial="categories-v1"></div>
          <div data-rustok-blog-editorial="featured-v1"></div>
          <div data-rustok-blog-editorial="categories-v1"></div>
        "#
            ),
            BlogEditorialPlan {
                slots: vec![BlogEditorialSlot::Categories, BlogEditorialSlot::Featured],
                latest_limit: BlogLatestLimit::Auto,
                latest_layout: BlogLatestLayout::Grid,
                latest_category_id: None,
                latest_tag: None,
                search_category_id: None,
                archive_label: None,
                category_depth: BlogCategoryDepth::All,
                category_limit: BlogCategoryLimit::All,
                category_content: BlogCategoryContent::All,
                featured_source: BlogFeaturedSource::Auto,
                featured_slug: None,
                featured_layout: BlogFeaturedLayout::Split,
                featured_byline: BlogStoryByline::Both,
                latest_byline: BlogStoryByline::Both,
                featured_hide_excerpt: false,
                latest_hide_excerpt: false,
                tag_limit: BlogTagLimit::Twelve,
            }
        );
    }
    #[test]
    fn search_category_uses_the_first_empty_search_marker_and_keeps_explicit_blank_values() {
        let plan = discover_blog_editorial_slots(
            r#"
            <div data-rustok-blog-editorial="featured-v1" data-rustok-blog-search-category="wrong-slot"></div>
            <section data-fly-page-body>
                <div data-rustok-blog-editorial="search-v1" data-rustok-blog-search-category="nested"></div>
            </section>
            <div data-rustok-blog-editorial="search-v1" data-rustok-blog-search-category="static">Text</div>
            <div data-rustok-blog-editorial="search-v1" data-rustok-blog-search-category=" 00000000-0000-4000-8000-000000000003 "></div>
            <div data-rustok-blog-editorial="search-v1" data-rustok-blog-search-category="duplicate"></div>
            "#,
        );
        assert_eq!(
            plan.search_category_id.as_deref(),
            Some("00000000-0000-4000-8000-000000000003"),
        );

        let plan = discover_blog_editorial_slots(
            r#"<div data-rustok-blog-editorial="search-v1" data-rustok-blog-search-category=""></div>"#,
        );
        assert_eq!(plan.search_category_id.as_deref(), Some(""));
    }

    #[test]
    fn a_search_only_artifact_needs_one_real_empty_slot() {
        let plan = discover_blog_editorial_slots(
            r#"
            <template><div data-rustok-blog-editorial="search-v1"></div></template>
            <section data-rustok-page-builder-storefront>
              <div data-rustok-blog-editorial="search-v1"></div>
            </section>
            <div data-rustok-blog-editorial="search-v1">static content</div>
            <div data-rustok-blog-editorial="search-v1"></div>
            <div data-rustok-blog-editorial="search-v1"></div>
        "#,
        );
        assert_eq!(plan.slots, [BlogEditorialSlot::Search]);
        assert!(plan.search_category_id.is_none());
    }

    #[test]
    fn tags_can_be_published_without_any_other_editorial_slot() {
        let plan = discover_blog_editorial_slots(
            r#"
            <template><div data-rustok-blog-editorial="tags-v1"></div></template>
            <div data-rustok-blog-editorial="tags-v1">authored text</div>
            <div data-rustok-blog-editorial="tags-v1"></div>
            <div data-rustok-blog-editorial="tags-v1"></div>
        "#,
        );
        assert_eq!(plan.slots, [BlogEditorialSlot::Tags]);
    }

    #[test]
    fn rss_can_be_published_without_a_story_or_category_slot() {
        let plan = discover_blog_editorial_slots(
            r#"
            <template><div data-rustok-blog-editorial="rss-v1"></div></template>
            <div data-rustok-blog-editorial="rss-v1">not an empty slot</div>
            <div data-rustok-blog-editorial="rss-v1"></div>
            <div data-rustok-blog-editorial="rss-v1"></div>
        "#,
        );
        assert_eq!(plan.slots, [BlogEditorialSlot::Rss]);
    }

    #[test]
    fn first_live_featured_slot_owns_the_source() {
        let plan = discover_blog_editorial_slots(
            r#"
            <div data-rustok-blog-editorial="featured-v1" data-rustok-blog-featured-source="auto">not empty</div>
            <div data-rustok-blog-editorial="featured-v1" data-rustok-blog-featured-source="pinned" data-rustok-blog-featured-slug=" chosen-article "></div>
            <div data-rustok-blog-editorial="featured-v1" data-rustok-blog-featured-source="auto" data-rustok-blog-featured-slug="ignore-duplicate"></div>
        "#,
        );
        assert_eq!(plan.featured_source, BlogFeaturedSource::Pinned);
        assert_eq!(plan.featured_slug.as_deref(), Some("chosen-article"));
        let plan = discover_blog_editorial_slots(
            r#"<div data-rustok-blog-editorial="featured-v1" data-rustok-blog-featured-source="unknown"></div>"#,
        );
        assert_eq!(plan.featured_source, BlogFeaturedSource::Auto);
        assert_eq!(plan.featured_slug, None);
    }

    #[test]
    fn first_live_category_slot_owns_the_depth() {
        let plan = discover_blog_editorial_slots(
            r#"
            <div data-rustok-blog-editorial="categories-v1" data-rustok-blog-category-depth="all">not empty</div>
            <div data-rustok-blog-editorial="latest-v1" data-rustok-blog-category-depth="all"></div>
            <div data-rustok-blog-editorial="categories-v1" data-rustok-blog-category-depth="roots"></div>
            <div data-rustok-blog-editorial="categories-v1" data-rustok-blog-category-depth="all"></div>
        "#,
        );
        assert_eq!(plan.category_depth, BlogCategoryDepth::Roots);
        let plan = discover_blog_editorial_slots(
            r#"<div data-rustok-blog-editorial="categories-v1" data-rustok-blog-category-depth="invalid"></div>"#,
        );
        assert_eq!(plan.category_depth, BlogCategoryDepth::All);
    }

    #[test]
    fn only_the_first_eligible_featured_slot_can_select_the_wide_cover() {
        let plan = discover_blog_editorial_slots(
            r#"
            <div data-rustok-blog-editorial="featured-v1" data-rustok-blog-featured-layout="split">static content</div>
            <div data-rustok-blog-editorial="featured-v1" data-rustok-blog-featured-layout="wide"></div>
            <div data-rustok-blog-editorial="featured-v1" data-rustok-blog-featured-layout="split"></div>
        "#,
        );
        assert_eq!(plan.featured_layout, BlogFeaturedLayout::Wide);
        let plan = discover_blog_editorial_slots(
            r#"<div data-rustok-blog-editorial="featured-v1" data-rustok-blog-featured-layout="invalid"></div>"#,
        );
        assert_eq!(plan.featured_layout, BlogFeaturedLayout::Split);
    }

    #[test]
    fn only_the_first_live_tag_marker_can_set_the_tag_limit() {
        let plan = discover_blog_editorial_slots(
            r#"
            <div data-rustok-blog-editorial="tags-v1" data-rustok-blog-tag-limit="4">static content</div>
            <div data-rustok-blog-editorial="featured-v1" data-rustok-blog-tag-limit="4"></div>
            <div data-rustok-blog-editorial="tags-v1" data-rustok-blog-tag-limit="8"></div>
            <div data-rustok-blog-editorial="tags-v1" data-rustok-blog-tag-limit="4"></div>
        "#,
        );
        assert_eq!(plan.tag_limit, BlogTagLimit::Eight);
        let plan = discover_blog_editorial_slots(
            r#"<div data-rustok-blog-editorial="tags-v1" data-rustok-blog-tag-limit="0"></div>"#,
        );
        assert_eq!(plan.tag_limit, BlogTagLimit::Twelve);
    }

    #[test]
    fn category_limit_is_read_from_the_first_eligible_category_marker() {
        let plan = discover_blog_editorial_slots(
            r#"
            <div data-rustok-blog-editorial="categories-v1" data-rustok-blog-category-limit="3">static content</div>
            <div data-rustok-blog-editorial="latest-v1" data-rustok-blog-category-limit="3"></div>
            <div data-rustok-blog-editorial="categories-v1" data-rustok-blog-category-depth="roots" data-rustok-blog-category-limit="6" data-rustok-blog-category-content="published"></div>
            <div data-rustok-blog-editorial="categories-v1" data-rustok-blog-category-limit="9"></div>
        "#,
        );
        assert_eq!(plan.category_depth, BlogCategoryDepth::Roots);
        assert_eq!(plan.category_limit, BlogCategoryLimit::Six);
        assert_eq!(plan.category_content, BlogCategoryContent::Published);
        let plan = discover_blog_editorial_slots(
            r#"<div data-rustok-blog-editorial="categories-v1" data-rustok-blog-category-limit="0"></div>"#,
        );
        assert_eq!(plan.category_limit, BlogCategoryLimit::All);
        assert_eq!(plan.category_content, BlogCategoryContent::All);
    }

    #[test]
    fn excerpt_visibility_is_scoped_to_the_first_live_story_of_each_kind() {
        let plan = discover_blog_editorial_slots(
            r#"
            <div data-rustok-blog-editorial="latest-v1" data-rustok-blog-story-excerpt="hide">static text</div>
            <div data-rustok-blog-editorial="featured-v1" data-rustok-blog-story-excerpt="hide"></div>
            <div data-rustok-blog-editorial="featured-v1" data-rustok-blog-story-excerpt="show"></div>
            <div data-rustok-blog-editorial="latest-v1" data-rustok-blog-story-excerpt="unknown"></div>
        "#,
        );
        assert!(plan.featured_hide_excerpt);
        assert!(!plan.latest_hide_excerpt);
    }

    #[test]
    fn bylines_are_independent_and_only_the_first_live_story_slot_can_set_them() {
        let plan = discover_blog_editorial_slots(
            r#"
            <div data-rustok-blog-editorial="featured-v1" data-rustok-blog-story-byline="hidden">static content</div>
            <div data-rustok-blog-editorial="featured-v1" data-rustok-blog-story-byline="author"></div>
            <div data-rustok-blog-editorial="featured-v1" data-rustok-blog-story-byline="hidden"></div>
            <div data-rustok-blog-editorial="latest-v1" data-rustok-blog-story-byline="date"></div>
            <div data-rustok-blog-editorial="categories-v1" data-rustok-blog-story-byline="hidden"></div>
        "#,
        );
        assert_eq!(plan.featured_byline, BlogStoryByline::Author);
        assert_eq!(plan.latest_byline, BlogStoryByline::Date);
        let plan = discover_blog_editorial_slots(
            r#"<div data-rustok-blog-editorial="latest-v1" data-rustok-blog-story-byline="unknown"></div>"#,
        );
        assert_eq!(plan.latest_byline, BlogStoryByline::Both);
    }

    #[test]
    fn first_live_latest_slot_owns_the_limit_category_and_layout() {
        let plan = discover_blog_editorial_slots(
            r#"
            <div data-rustok-blog-editorial="latest-v1" data-rustok-blog-latest-limit="1" data-rustok-blog-latest-layout="grid">not empty</div>
            <div data-rustok-blog-editorial="latest-v1" data-rustok-blog-latest-limit="3" data-rustok-blog-latest-layout="list" data-rustok-blog-latest-category=" 00000000-0000-4000-8000-000000000003 "></div>
            <div data-rustok-blog-editorial="latest-v1" data-rustok-blog-latest-limit="5"></div>
        "#,
        );
        assert_eq!(plan.latest_limit, BlogLatestLimit::Three);
        assert_eq!(plan.latest_layout, BlogLatestLayout::List);
        assert_eq!(
            plan.latest_category_id.as_deref(),
            Some("00000000-0000-4000-8000-000000000003")
        );
        assert_eq!(plan.slots, [BlogEditorialSlot::Latest]);
        for value in ["", "auto", "0", "50", "2x", " 5", "5\n"] {
            let plan = discover_blog_editorial_slots(&format!(
                r#"<div data-rustok-blog-editorial="latest-v1" data-rustok-blog-latest-limit="{value}"></div>"#
            ));
            assert_eq!(plan.latest_limit, BlogLatestLimit::Auto);
            assert_eq!(plan.latest_layout, BlogLatestLayout::Grid);
            assert_eq!(plan.latest_category_id, None);
            assert_eq!(plan.slots, [BlogEditorialSlot::Latest]);
        }
    }
}
