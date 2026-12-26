//! Draft-only inspector for presentation options in public Blog slots.
use crate::{core, i18n::t};
use leptos::prelude::*;
use rustok_page_builder_admin::AdminCanvasController;
use rustok_page_builder_ports::blog_editorial_slot::{
    BLOG_ARCHIVE_LABEL_ATTRIBUTE, BLOG_ARCHIVE_LABEL_MAX_LENGTH, BLOG_CATEGORY_CONTENT_ATTRIBUTE,
    BLOG_CATEGORY_DEPTH_ATTRIBUTE, BLOG_CATEGORY_LIMIT_ATTRIBUTE, BLOG_EDITORIAL_ATTRIBUTE,
    BLOG_FEATURED_LAYOUT_ATTRIBUTE, BLOG_FEATURED_SLUG_ATTRIBUTE, BLOG_FEATURED_SOURCE_ATTRIBUTE,
    BLOG_LATEST_CATEGORY_ATTRIBUTE, BLOG_LATEST_LAYOUT_ATTRIBUTE, BLOG_LATEST_LIMIT_ATTRIBUTE,
    BLOG_LATEST_TAG_ATTRIBUTE, BLOG_SEARCH_CATEGORY_ATTRIBUTE, BLOG_STORY_BYLINE_ATTRIBUTE,
    BLOG_STORY_EXCERPT_ATTRIBUTE, BLOG_TAG_LIMIT_ATTRIBUTE, BlogCategoryContent, BlogCategoryDepth,
    BlogCategoryLimit, BlogEditorialSlot, BlogFeaturedLayout, BlogFeaturedSource, BlogLatestLayout,
    BlogLatestLimit, BlogStoryByline, BlogStoryExcerpt, BlogTagLimit,
};
use rustok_ui_leptos::{Button, ButtonVariant, Input, Select, SelectOption, Size};

/// Presentation-only reference to an existing published Blog article.
#[derive(Clone, Debug, serde::Serialize, serde::Deserialize)]
pub struct BlogArticleOption {
    pub slug: String,
    pub title: String,
}

pub type BlogArticleDirectoryFuture = std::pin::Pin<
    Box<dyn std::future::Future<Output = Result<Vec<BlogArticleOption>, String>> + Send>,
>;

/// Host-supplied integration. The Blog owner verifies the active admin and tenant.
#[derive(Clone, Copy)]
pub struct BlogArticleDirectory(pub fn(String, Option<String>) -> BlogArticleDirectoryFuture);

/// Same-document navigation keeps the already bound, owner-verified Fly draft.
pub(crate) struct BlogArticleLookup {
    pub page_id: String,
    pub draft: String,
    pub title: Option<String>,
    pub list_page: Option<String>,
    pub unpublished_edits: Option<String>,
}

/// A stable reference to a Blog category and its localized label.
#[derive(Clone, Debug, serde::Serialize, serde::Deserialize)]
pub struct BlogCategoryOption {
    pub id: String,
    pub name: String,
}

pub type BlogCategoryDirectoryFuture = std::pin::Pin<
    Box<dyn std::future::Future<Output = Result<Vec<BlogCategoryOption>, String>> + Send>,
>;

#[derive(Clone, Copy)]
pub struct BlogCategoryDirectory(pub fn(String) -> BlogCategoryDirectoryFuture);

/// A localized tag label and the slug accepted by the public Blog filter.
#[derive(Clone, Debug, serde::Serialize, serde::Deserialize)]
pub struct BlogTagOption {
    pub slug: String,
    pub name: String,
}

pub type BlogTagDirectoryFuture =
    std::pin::Pin<Box<dyn std::future::Future<Output = Result<Vec<BlogTagOption>, String>> + Send>>;

#[derive(Clone, Copy)]
pub struct BlogTagDirectory(pub fn(String) -> BlogTagDirectoryFuture);

type TagOptions = Resource<Result<Vec<BlogTagOption>, String>>;
type CategoryOptions = Resource<Result<Vec<BlogCategoryOption>, String>>;

pub(crate) fn blog_editorial_settings(
    controller: &AdminCanvasController,
    can_edit: bool,
    locale: Option<&str>,
    document_locale: &str,
    article_directory: Option<(BlogArticleDirectory, &BlogArticleLookup)>,
    category_directory: Option<BlogCategoryDirectory>,
    tag_directory: Option<BlogTagDirectory>,
) -> AnyView {
    let category_options = std::cell::OnceCell::new();
    let load_categories = || {
        category_directory.map(|loader| {
            *category_options.get_or_init(|| {
                let locale = document_locale.to_owned();
                Resource::new(|| (), move |_| (loader.0)(locale.clone()))
            })
        })
    };
    let featured = blog_slot_settings(
        controller,
        can_edit,
        locale,
        BlogEditorialSlot::Featured,
        article_directory.map(|(loader, lookup)| (loader, document_locale, lookup)),
        None,
        None,
    );
    let latest = blog_slot_settings(
        controller,
        can_edit,
        locale,
        BlogEditorialSlot::Latest,
        None,
        Some(&load_categories),
        tag_directory.map(|loader| (loader, document_locale)),
    );
    let categories = blog_slot_settings(
        controller,
        can_edit,
        locale,
        BlogEditorialSlot::Categories,
        None,
        None,
        None,
    );
    let tags = blog_slot_settings(
        controller,
        can_edit,
        locale,
        BlogEditorialSlot::Tags,
        None,
        None,
        None,
    );
    let search = blog_slot_settings(
        controller,
        can_edit,
        locale,
        BlogEditorialSlot::Search,
        None,
        Some(&load_categories),
        None,
    );
    let archive = blog_slot_settings(
        controller,
        can_edit,
        locale,
        BlogEditorialSlot::Archive,
        None,
        None,
        None,
    );
    view! { {featured}{latest}{categories}{search}{tags}{archive} }.into_any()
}

struct EditorialSettingsBlock {
    id: String,
    selected: &'static str,
    locked: bool,
    manual_slug: Option<String>,
    archive_label: Option<String>,
    latest_tag: Option<String>,
    category: Option<(&'static str, Option<String>)>,
    category_limit: Option<BlogCategoryLimit>,
    category_content: Option<BlogCategoryContent>,
    layout: Option<EditorialPresentation>,
    byline: Option<BlogStoryByline>,
    excerpt: Option<BlogStoryExcerpt>,
}

fn blog_slot_settings(
    controller: &AdminCanvasController,
    can_edit: bool,
    locale: Option<&str>,
    slot: BlogEditorialSlot,
    article_directory: Option<(BlogArticleDirectory, &str, &BlogArticleLookup)>,
    load_categories: Option<&dyn Fn() -> Option<CategoryOptions>>,
    tag_directory: Option<(BlogTagDirectory, &str)>,
) -> AnyView {
    let attribute = match slot {
        BlogEditorialSlot::Latest => BLOG_LATEST_LIMIT_ATTRIBUTE,
        BlogEditorialSlot::Categories => BLOG_CATEGORY_DEPTH_ATTRIBUTE,
        BlogEditorialSlot::Featured => BLOG_FEATURED_SOURCE_ATTRIBUTE,
        BlogEditorialSlot::Tags => BLOG_TAG_LIMIT_ATTRIBUTE,
        BlogEditorialSlot::Search => BLOG_SEARCH_CATEGORY_ATTRIBUTE,
        BlogEditorialSlot::Archive => BLOG_ARCHIVE_LABEL_ATTRIBUTE,
        BlogEditorialSlot::Rss => {
            return ().into_any();
        }
    };
    let document = controller.editor().document();
    let blocks = controller
        .layer_items()
        .into_iter()
        .filter_map(|item| {
            let component = document.component(&item.id)?;
            if component.component_type() != "container"
                || component.tag_name.as_deref() != Some("div")
                || !component.components.is_empty()
                || component
                    .extensions
                    .get("content")
                    .and_then(serde_json::Value::as_str)
                    .is_some_and(|content| !content.trim().is_empty())
                || component
                    .attributes
                    .get(BLOG_EDITORIAL_ATTRIBUTE)?
                    .as_str()?
                    != slot.marker()
            {
                return None;
            }
            let raw = component
                .attributes
                .get(attribute)
                .and_then(serde_json::Value::as_str);
            let selected = match slot {
                BlogEditorialSlot::Latest => BlogLatestLimit::from_attribute(raw).marker(),
                BlogEditorialSlot::Categories => BlogCategoryDepth::from_attribute(raw).marker(),
                BlogEditorialSlot::Featured => BlogFeaturedSource::from_attribute(raw).marker(),
                BlogEditorialSlot::Tags => BlogTagLimit::from_attribute(raw).marker(),
                BlogEditorialSlot::Search | BlogEditorialSlot::Archive => "",
                BlogEditorialSlot::Rss => {
                    return None;
                }
            };
            let manual_slug = (slot == BlogEditorialSlot::Featured).then(|| {
                component
                    .attributes
                    .get(BLOG_FEATURED_SLUG_ATTRIBUTE)
                    .and_then(serde_json::Value::as_str)
                    .unwrap_or_default()
                    .to_owned()
            });
            let read_attribute = |attribute| {
                component
                    .attributes
                    .get(attribute)
                    .and_then(serde_json::Value::as_str)
            };
            let archive_label = (slot == BlogEditorialSlot::Archive).then(|| {
                read_attribute(BLOG_ARCHIVE_LABEL_ATTRIBUTE)
                    .unwrap_or_default()
                    .to_owned()
            });
            let latest_tag = (slot == BlogEditorialSlot::Latest).then(|| {
                read_attribute(BLOG_LATEST_TAG_ATTRIBUTE)
                    .unwrap_or_default()
                    .to_owned()
            });
            let category = match slot {
                BlogEditorialSlot::Latest | BlogEditorialSlot::Search => {
                    let attribute = if slot == BlogEditorialSlot::Search {
                        BLOG_SEARCH_CATEGORY_ATTRIBUTE
                    } else {
                        BLOG_LATEST_CATEGORY_ATTRIBUTE
                    };
                    let saved = read_attribute(attribute)
                        .map(str::trim)
                        .filter(|value| slot == BlogEditorialSlot::Search || !value.is_empty())
                        .map(str::to_owned);
                    Some((attribute, saved))
                }
                _ => None,
            };
            let category_limit = (slot == BlogEditorialSlot::Categories).then(|| {
                BlogCategoryLimit::from_attribute(read_attribute(BLOG_CATEGORY_LIMIT_ATTRIBUTE))
            });
            let category_content = (slot == BlogEditorialSlot::Categories).then(|| {
                BlogCategoryContent::from_attribute(read_attribute(BLOG_CATEGORY_CONTENT_ATTRIBUTE))
            });
            let layout = match slot {
                BlogEditorialSlot::Featured => Some(EditorialPresentation::FeaturedLayout(
                    BlogFeaturedLayout::from_attribute(read_attribute(
                        BLOG_FEATURED_LAYOUT_ATTRIBUTE,
                    )),
                )),
                BlogEditorialSlot::Latest => Some(EditorialPresentation::LatestLayout(
                    BlogLatestLayout::from_attribute(read_attribute(BLOG_LATEST_LAYOUT_ATTRIBUTE)),
                )),
                _ => None,
            };
            let story_slot = matches!(
                slot,
                BlogEditorialSlot::Featured | BlogEditorialSlot::Latest
            );
            let byline = story_slot.then(|| {
                BlogStoryByline::from_attribute(read_attribute(BLOG_STORY_BYLINE_ATTRIBUTE))
            });
            let excerpt = story_slot.then(|| {
                BlogStoryExcerpt::from_attribute(read_attribute(BLOG_STORY_EXCERPT_ATTRIBUTE))
            });
            Some(EditorialSettingsBlock {
                id: item.id,
                selected,
                locked: item.is_locked,
                manual_slug,
                archive_label,
                latest_tag,
                category,
                category_limit,
                category_content,
                layout,
                byline,
                excerpt,
            })
        })
        .collect::<Vec<_>>();
    if blocks.is_empty() {
        return ().into_any();
    }
    // Load each directory once and only for its editable marker.
    let has_editable_block = can_edit && blocks.iter().any(|block| !block.locked);
    let article_directory = article_directory.filter(|_| has_editable_block);
    let searching_articles = article_directory.is_some_and(|(_, _, lookup)| lookup.title.is_some());
    let articles = article_directory.map(|(loader, document_locale, lookup)| {
        let locale = document_locale.to_owned();
        let title = lookup.title.clone();
        Resource::new(|| (), move |_| (loader.0)(locale.clone(), title.clone()))
    });
    let article_search = article_directory
        .map(|(_, document_locale, lookup)| article_search_form(lookup, document_locale, locale));
    let categories = load_categories
        .filter(|_| has_editable_block)
        .and_then(|load| load());
    let tag_options = tag_directory
        .filter(|_| has_editable_block)
        .map(|(loader, locale)| {
            let locale = locale.to_owned();
            Resource::new(|| (), move |_| (loader.0)(locale.clone()))
        });

    let (title, label, apply, help, options) = match slot {
        BlogEditorialSlot::Latest => {
            let automatic = t(locale, "pages-builder-blog-latest-auto", "Automatic");
            let options = BlogLatestLimit::ALL
                .into_iter()
                .map(|limit| {
                    let label = limit
                        .count()
                        .map_or_else(|| automatic.clone(), |count| count.to_string());
                    SelectOption::new(limit.marker(), label)
                })
                .collect::<Vec<_>>();
            (
                t(
                    locale,
                    "pages-builder-blog-latest-settings",
                    "Latest articles settings",
                ),
                t(
                    locale,
                    "pages-builder-blog-latest-count",
                    "Maximum number of articles",
                ),
                t(locale, "pages-builder-blog-latest-apply", "Apply count"),
                t(
                    locale,
                    "pages-builder-blog-latest-count-help",
                    "Applies after publishing the Blog homepage. Automatic shows up to six articles, or five when a featured story is displayed.",
                ),
                options,
            )
        }
        BlogEditorialSlot::Categories => (
            t(
                locale,
                "pages-builder-blog-categories-settings",
                "Blog categories settings",
            ),
            t(
                locale,
                "pages-builder-blog-category-depth",
                "Category depth",
            ),
            t(
                locale,
                "pages-builder-blog-category-depth-apply",
                "Apply depth",
            ),
            t(
                locale,
                "pages-builder-blog-category-depth-help",
                "Applies after publishing the Blog homepage. Top-level only hides subcategories from this block, not from the archive.",
            ),
            vec![
                SelectOption::new(
                    BlogCategoryDepth::All.marker(),
                    t(
                        locale,
                        "pages-builder-blog-category-depth-all",
                        "All levels",
                    ),
                ),
                SelectOption::new(
                    BlogCategoryDepth::Roots.marker(),
                    t(
                        locale,
                        "pages-builder-blog-category-depth-roots",
                        "Top-level only",
                    ),
                ),
            ],
        ),
        BlogEditorialSlot::Featured => (
            t(
                locale,
                "pages-builder-blog-featured-settings",
                "Editor’s pick settings",
            ),
            t(
                locale,
                "pages-builder-blog-featured-source",
                "Article source",
            ),
            t(locale, "pages-builder-blog-featured-apply", "Apply source"),
            t(
                locale,
                "pages-builder-blog-featured-help",
                "Applies after publishing the Blog homepage. With pinned only, ordinary articles are not shown in this block.",
            ),
            vec![
                SelectOption::new(
                    BlogFeaturedSource::Auto.marker(),
                    t(locale, "pages-builder-blog-featured-auto", "Automatic"),
                ),
                SelectOption::new(
                    BlogFeaturedSource::Pinned.marker(),
                    t(locale, "pages-builder-blog-featured-pinned", "Pinned only"),
                ),
            ],
        ),
        BlogEditorialSlot::Tags => (
            t(
                locale,
                "pages-builder-blog-tag-settings",
                "Blog tags settings",
            ),
            t(locale, "pages-builder-blog-tag-limit", "Number of tags"),
            t(
                locale,
                "pages-builder-blog-tag-limit-apply",
                "Apply tag limit",
            ),
            t(
                locale,
                "pages-builder-blog-tag-limit-help",
                "After publishing, show up to this many tags in popularity order.",
            ),
            BlogTagLimit::ALL
                .into_iter()
                .map(|limit| SelectOption::new(limit.marker(), limit.count().to_string()))
                .collect::<Vec<_>>(),
        ),
        BlogEditorialSlot::Search => (
            t(
                locale,
                "pages-builder-blog-search-settings",
                "Blog search settings",
            ),
            String::new(),
            String::new(),
            t(
                locale,
                "pages-builder-blog-search-help",
                "After publishing, the form and archive link can be limited to one category. This does not change site search.",
            ),
            Vec::new(),
        ),
        BlogEditorialSlot::Archive => (
            t(
                locale,
                "pages-builder-blog-archive-settings",
                "Archive link settings",
            ),
            String::new(),
            String::new(),
            t(
                locale,
                "pages-builder-blog-archive-help",
                "This only changes the button text. It always opens the Blog archive.",
            ),
            Vec::new(),
        ),
        BlogEditorialSlot::Rss => {
            return ().into_any();
        }
    };
    let slug_label = t(locale, "pages-builder-blog-featured-slug", "Article slug");
    let slug_help = t(
        locale,
        "pages-builder-blog-featured-slug-help",
        "Enter the last part of the article URL, such as my-article. Leave empty to use the article source above.",
    );
    let slug_apply = t(
        locale,
        "pages-builder-blog-featured-slug-apply",
        "Save article",
    );
    let options = StoredValue::new(options);
    view! {
        <section class="space-y-2 rounded border border-border p-2" data-pages-blog-editorial-settings=slot.marker()
            data-pages-blog-latest-settings={(slot == BlogEditorialSlot::Latest).then_some("true")}>
            <h3 class="text-sm font-semibold">{title}</h3>
            <p class="text-xs text-muted-foreground">{help}</p>
            {article_search}
            {blocks.into_iter().enumerate().map(|(index, block)| {
                let EditorialSettingsBlock {
                    id, selected, locked, manual_slug, archive_label, latest_tag, category, category_limit, category_content, layout, byline, excerpt,
                } = block;
                let label = format!("{} ({})", label, index + 1);
                let apply_label = apply.clone();
                let disabled = !can_edit || locked;
                let source_id = id.clone();
                let suggestions = if !disabled {
                    articles.map(|articles| article_picker(id.clone(), articles, searching_articles, locale))
                } else {
                    None
                };
                let category = category.map(|(attribute, selected)| {
                    category_picker(id.clone(), attribute, selected, categories, disabled, locale)
                });
                let category_content_control = category_content.map(|selected| {
                    appearance_picker(id.clone(), EditorialPresentation::CategoryContent(selected), disabled, locale)
                });
                let category_limit_control = category_limit.map(|selected| {
                    appearance_picker(id.clone(), EditorialPresentation::CategoryLimit(selected), disabled, locale)
                });
                let layout_control = layout.map(|selected| {
                    appearance_picker(id.clone(), selected, disabled, locale)
                });
                let byline_control = byline.map(|selected| {
                    appearance_picker(id.clone(), EditorialPresentation::Byline(selected), disabled, locale)
                });
                let excerpt_control = excerpt.map(|selected| {
                    appearance_picker(id.clone(), EditorialPresentation::Excerpt(selected), disabled, locale)
                });
                let archive_button = archive_label.map(|value| archive_label_editor(id.clone(), value, disabled, locale));
                let tag_picker = latest_tag.as_ref().filter(|_| !disabled).and_then(|value| {
                    tag_options.map(|options| latest_tag_picker(id.clone(), value.clone(), options, locale))
                });
                let tag_filter = latest_tag.map(|value| latest_tag_editor(id.clone(), value, disabled, locale));
                let manual = manual_slug.map(|value| {
                    let slug_label = slug_label.clone();
                    let slug_help = slug_help.clone();
                    let slug_apply = slug_apply.clone();
                    view! {
                        <form class="grid gap-2 pb-2" data-fly-intent-form="patch_component_property">
                            <input type="hidden" name="component_id" value=id />
                            <input type="hidden" name="kind" value="attribute" />
                            <input type="hidden" name="name" value=BLOG_FEATURED_SLUG_ATTRIBUTE />
                            <label class="grid gap-1 text-xs">
                                <span>{slug_label}</span>
                                <Input name="value" default_value=value render_value=true size=Size::Sm
                                    placeholder="my-article" disabled=disabled attr:maxlength="255"
                                    attr:pattern="[a-z0-9]+(-[a-z0-9]+)*" attr:spellcheck="false" />
                                <span class="text-muted-foreground">{slug_help}</span>
                            </label>
                            <Button variant=ButtonVariant::Outline size=Size::Sm r#type="submit"
                                class="w-fit" disabled=disabled>{slug_apply}</Button>
                        </form>
                    }
                });
                let primary = (!matches!(slot, BlogEditorialSlot::Search | BlogEditorialSlot::Archive)).then(|| view! {
                    <form class="grid gap-2 border-t border-border py-2" data-fly-intent-form="patch_component_property">
                        <input type="hidden" name="component_id" value=source_id />
                        <input type="hidden" name="kind" value="attribute" />
                        <input type="hidden" name="name" value=attribute />
                        <label class="grid gap-1 text-xs">
                            <span>{label}</span>
                            <Select name="value" size=Size::Sm options=Signal::derive(move || options.get_value())
                                default_value=selected disabled=disabled required=true />
                        </label>
                        <Button variant=ButtonVariant::Outline size=Size::Sm r#type="submit"
                            class="w-fit" disabled=disabled>{apply_label}</Button>
                    </form>
                });
                view! {
                    {primary}
                    {suggestions}
                    {manual}
                    {archive_button}
                    {category}
                    {tag_picker}
                    {tag_filter}
                    {category_content_control}
                    {category_limit_control}
                    {layout_control}
                    {byline_control}
                    {excerpt_control}
                }
            }).collect_view()}
        </section>
    }.into_any()
}

enum EditorialPresentation {
    Byline(BlogStoryByline),
    Excerpt(BlogStoryExcerpt),
    CategoryLimit(BlogCategoryLimit),
    CategoryContent(BlogCategoryContent),
    LatestLayout(BlogLatestLayout),
    FeaturedLayout(BlogFeaturedLayout),
}

fn appearance_picker(
    component: String,
    selected: EditorialPresentation,
    disabled: bool,
    locale: Option<&str>,
) -> AnyView {
    let (attribute, current, label, apply, options) = match selected {
        EditorialPresentation::Byline(byline) => (
            BLOG_STORY_BYLINE_ATTRIBUTE,
            byline.marker(),
            t(
                locale,
                "pages-builder-blog-byline-label",
                "Author and date on cards",
            ),
            t(locale, "pages-builder-blog-byline-apply", "Apply byline"),
            BlogStoryByline::ALL
                .into_iter()
                .map(|mode| {
                    let caption = match mode {
                        BlogStoryByline::Both => {
                            t(locale, "pages-builder-blog-byline-both", "Author and date")
                        }
                        BlogStoryByline::Author => {
                            t(locale, "pages-builder-blog-byline-author", "Author only")
                        }
                        BlogStoryByline::Date => {
                            t(locale, "pages-builder-blog-byline-date", "Date only")
                        }
                        BlogStoryByline::Hidden => {
                            t(locale, "pages-builder-blog-byline-hidden", "Hide both")
                        }
                    };
                    SelectOption::new(mode.marker(), caption)
                })
                .collect::<Vec<_>>(),
        ),
        EditorialPresentation::Excerpt(excerpt) => (
            BLOG_STORY_EXCERPT_ATTRIBUTE,
            excerpt.marker(),
            t(
                locale,
                "pages-builder-blog-excerpt-label",
                "Article excerpt",
            ),
            t(
                locale,
                "pages-builder-blog-excerpt-apply",
                "Apply excerpt setting",
            ),
            BlogStoryExcerpt::ALL
                .into_iter()
                .map(|mode| {
                    let caption = match mode {
                        BlogStoryExcerpt::Show => t(
                            locale,
                            "pages-builder-blog-excerpt-show",
                            "Show when available",
                        ),
                        BlogStoryExcerpt::Hide => {
                            t(locale, "pages-builder-blog-excerpt-hide", "Hide")
                        }
                    };
                    SelectOption::new(mode.marker(), caption)
                })
                .collect::<Vec<_>>(),
        ),
        EditorialPresentation::CategoryContent(content) => (
            BLOG_CATEGORY_CONTENT_ATTRIBUTE,
            content.marker(),
            t(
                locale,
                "pages-builder-blog-category-content-label",
                "Which categories to show",
            ),
            t(
                locale,
                "pages-builder-blog-category-content-apply",
                "Apply category filter",
            ),
            BlogCategoryContent::ALL
                .into_iter()
                .map(|mode| {
                    let caption = match mode {
                        BlogCategoryContent::All => t(
                            locale,
                            "pages-builder-blog-category-content-all",
                            "All categories",
                        ),
                        BlogCategoryContent::Published => t(
                            locale,
                            "pages-builder-blog-category-content-published",
                            "Only with published articles",
                        ),
                    };
                    SelectOption::new(mode.marker(), caption)
                })
                .collect::<Vec<_>>(),
        ),
        EditorialPresentation::CategoryLimit(limit) => (
            BLOG_CATEGORY_LIMIT_ATTRIBUTE,
            limit.marker(),
            t(
                locale,
                "pages-builder-blog-category-limit-label",
                "Number of categories",
            ),
            t(
                locale,
                "pages-builder-blog-category-limit-apply",
                "Apply category limit",
            ),
            BlogCategoryLimit::ALL
                .into_iter()
                .map(|mode| {
                    let caption = mode.count().map_or_else(
                        || {
                            t(
                                locale,
                                "pages-builder-blog-category-limit-all",
                                "All categories",
                            )
                        },
                        |count| count.to_string(),
                    );
                    SelectOption::new(mode.marker(), caption)
                })
                .collect::<Vec<_>>(),
        ),
        EditorialPresentation::FeaturedLayout(layout) => (
            BLOG_FEATURED_LAYOUT_ATTRIBUTE,
            layout.marker(),
            t(
                locale,
                "pages-builder-blog-featured-layout-label",
                "Cover placement",
            ),
            t(
                locale,
                "pages-builder-blog-featured-layout-apply",
                "Apply layout",
            ),
            BlogFeaturedLayout::ALL
                .into_iter()
                .map(|mode| {
                    let caption = match mode {
                        BlogFeaturedLayout::Split => t(
                            locale,
                            "pages-builder-blog-featured-layout-split",
                            "Beside the text",
                        ),
                        BlogFeaturedLayout::Wide => t(
                            locale,
                            "pages-builder-blog-featured-layout-wide",
                            "Above the text",
                        ),
                    };
                    SelectOption::new(mode.marker(), caption)
                })
                .collect::<Vec<_>>(),
        ),
        EditorialPresentation::LatestLayout(layout) => (
            BLOG_LATEST_LAYOUT_ATTRIBUTE,
            layout.marker(),
            t(
                locale,
                "pages-builder-blog-latest-layout-label",
                "Card layout",
            ),
            t(
                locale,
                "pages-builder-blog-latest-layout-apply",
                "Apply layout",
            ),
            BlogLatestLayout::ALL
                .into_iter()
                .map(|mode| {
                    let caption = match mode {
                        BlogLatestLayout::Grid => {
                            t(locale, "pages-builder-blog-latest-layout-grid", "Grid")
                        }
                        BlogLatestLayout::List => {
                            t(locale, "pages-builder-blog-latest-layout-list", "List")
                        }
                    };
                    SelectOption::new(mode.marker(), caption)
                })
                .collect::<Vec<_>>(),
        ),
    };
    let options = StoredValue::new(options);
    view! {
        <form class="grid gap-2 pb-2" data-fly-intent-form="patch_component_property"
            data-pages-blog-story-byline={(attribute == BLOG_STORY_BYLINE_ATTRIBUTE).then_some("true")}
            data-pages-blog-latest-layout={(attribute == BLOG_LATEST_LAYOUT_ATTRIBUTE).then_some("true")}
            data-pages-blog-featured-layout={(attribute == BLOG_FEATURED_LAYOUT_ATTRIBUTE).then_some("true")}
            data-pages-blog-story-excerpt={(attribute == BLOG_STORY_EXCERPT_ATTRIBUTE).then_some("true")}
            data-pages-blog-category-limit={(attribute == BLOG_CATEGORY_LIMIT_ATTRIBUTE).then_some("true")}
            data-pages-blog-category-content={(attribute == BLOG_CATEGORY_CONTENT_ATTRIBUTE).then_some("true")}>
            <input type="hidden" name="component_id" value=component />
            <input type="hidden" name="kind" value="attribute" />
            <input type="hidden" name="name" value=attribute />
            <label class="grid gap-1 text-xs">
                <span>{label}</span>
                <Select name="value" size=Size::Sm options=Signal::derive(move || options.get_value())
                    default_value=current disabled=disabled required=true />
            </label>
            <Button variant=ButtonVariant::Outline size=Size::Sm r#type="submit"
                class="w-fit" disabled=disabled>{apply}</Button>
        </form>
    }.into_any()
}

fn category_picker(
    component: String,
    attribute: &'static str,
    selected: Option<String>,
    categories: Option<CategoryOptions>,
    disabled: bool,
    locale: Option<&str>,
) -> AnyView {
    let label = t(locale, "pages-builder-blog-latest-category", "Category");
    let is_search = attribute == BLOG_SEARCH_CATEGORY_ATTRIBUTE;
    let all = if is_search {
        t(locale, "pages-builder-blog-search-all", "Entire blog")
    } else {
        t(
            locale,
            "pages-builder-blog-latest-category-all",
            "All categories",
        )
    };
    let apply = t(
        locale,
        "pages-builder-blog-latest-category-apply",
        "Apply category",
    );
    let clear = t(
        locale,
        "pages-builder-blog-latest-category-clear",
        "Clear category filter",
    );
    let unavailable = t(
        locale,
        "pages-builder-blog-latest-category-unavailable",
        "The Blog category list is unavailable.",
    );
    let missing = t(
        locale,
        "pages-builder-blog-latest-category-missing",
        "The saved category is unavailable. Choose another or clear the filter.",
    );
    let loading = t(
        locale,
        "pages-builder-blog-latest-category-loading",
        "Loading Blog categories…",
    );
    let choose = t(
        locale,
        "pages-builder-blog-latest-category-choose",
        "Choose a category",
    );
    let component = StoredValue::new(component);
    let selected = StoredValue::new(selected);
    let has_category = selected.with_value(Option::is_some);
    let clear_filter = !disabled && has_category;
    view! {
        <div class="grid gap-2 pb-2 text-xs"
            data-pages-blog-latest-category=(!is_search).then_some("true")
            data-pages-blog-search-category=is_search.then_some("true")>
            <p class="font-medium">{label.clone()}</p>
            {(!has_category).then_some(all)}
            {categories.map(|categories| view! {
                <Suspense fallback=move || view! { <p role="status">{loading.clone()}</p> }>
                    {move || match categories.get() {
                        None => ().into_any(),
                        Some(Err(_)) => view! { <p class="text-muted-foreground">{unavailable.clone()}</p> }.into_any(),
                        Some(Ok(items)) => {
                            let selected = selected.get_value();
                            let known = items.iter().any(|item| Some(item.id.as_str()) == selected.as_deref());
                            let options = StoredValue::new(items.into_iter()
                                .map(|item| SelectOption::new(item.id, item.name)).collect::<Vec<_>>());
                            let (label, choose, apply, missing) =
                                (label.clone(), choose.clone(), apply.clone(), missing.clone());
                            view! {
                                {(!known && selected.is_some()).then(|| view! {
                                    <p class="text-muted-foreground">{missing}</p>
                                })}
                                <form class="grid gap-2" data-fly-intent-form="patch_component_property">
                                    <input type="hidden" name="component_id" value=component.get_value() />
                                    <input type="hidden" name="kind" value="attribute" />
                                    <input type="hidden" name="name" value=attribute />
                                    <Select name="value" size=Size::Sm options=Signal::derive(move || options.get_value())
                                        aria_label=label placeholder=choose
                                        default_value=if known { selected.unwrap_or_default() } else { String::new() }
                                        disabled=disabled || options.with_value(Vec::is_empty) required=true />
                                    <Button variant=ButtonVariant::Outline size=Size::Sm r#type="submit"
                                        class="w-fit" disabled=disabled || options.with_value(Vec::is_empty)>{apply}</Button>
                                </form>
                            }.into_any()
                        }
                    }}
                </Suspense>
            })}
            {clear_filter.then(|| view! {
                <form data-fly-intent-form="patch_component_property">
                    <input type="hidden" name="component_id" value=component.get_value() />
                    <input type="hidden" name="kind" value="attribute" />
                    <input type="hidden" name="name" value=attribute />
                    <input type="checkbox" name="remove" hidden checked=true value="true" />
                    <Button variant=ButtonVariant::Outline size=Size::Sm r#type="submit" class="w-fit">{clear}</Button>
                </form>
            })}
        </div>
    }.into_any()
}

fn latest_tag_picker(
    component: String,
    selected: String,
    options: TagOptions,
    locale: Option<&str>,
) -> AnyView {
    let loading = t(
        locale,
        "pages-builder-blog-latest-tag-loading",
        "Loading Blog tags…",
    );
    let unavailable = t(
        locale,
        "pages-builder-blog-latest-tag-unavailable",
        "Tag suggestions are unavailable. You can enter a tag below.",
    );
    let empty = t(
        locale,
        "pages-builder-blog-latest-tag-empty",
        "No tags to suggest.",
    );
    let captions = (
        t(
            locale,
            "pages-builder-blog-latest-tag-picker",
            "Suggested Blog tags",
        ),
        t(
            locale,
            "pages-builder-blog-latest-tag-choose",
            "Choose by name",
        ),
        t(locale, "pages-builder-blog-latest-tag-use", "Use this tag"),
    );
    view! {
        <Suspense fallback=move || view! { <p class="text-xs" role="status">{loading.clone()}</p> }>
            {move || match options.get() {
                None => ().into_any(),
                Some(Err(_)) => view! { <p class="text-xs text-muted-foreground">{unavailable.clone()}</p> }.into_any(),
                Some(Ok(items)) if items.is_empty() =>
                    view! { <p class="text-xs text-muted-foreground">{empty.clone()}</p> }.into_any(),
                Some(Ok(items)) => latest_tag_picker_form(
                    component.clone(), &selected, items, captions.clone(),
                ),
            }}
        </Suspense>
    }.into_any()
}

fn latest_tag_picker_form(
    component: String,
    selected: &str,
    items: Vec<BlogTagOption>,
    (label, choose, apply): (String, String, String),
) -> AnyView {
    let selected = if items.iter().any(|item| item.slug == selected) {
        selected.to_owned()
    } else {
        String::new()
    };
    let options = StoredValue::new(
        items
            .into_iter()
            .map(|item| {
                let label = format!("{} ({})", item.name, item.slug);
                SelectOption::new(item.slug, label)
            })
            .collect::<Vec<_>>(),
    );
    view! {
        <form class="grid gap-2 pb-2" data-fly-intent-form="patch_component_property"
            data-pages-blog-latest-tag-picker="true">
            <input type="hidden" name="component_id" value=component />
            <input type="hidden" name="kind" value="attribute" />
            <input type="hidden" name="name" value=BLOG_LATEST_TAG_ATTRIBUTE />
            <label class="grid gap-1 text-xs">
                <span>{label}</span>
                <Select name="value" size=Size::Sm options=Signal::derive(move || options.get_value())
                    placeholder=choose default_value=selected required=true />
            </label>
            <Button variant=ButtonVariant::Outline size=Size::Sm r#type="submit"
                class="w-fit">{apply}</Button>
        </form>
    }.into_any()
}

fn latest_tag_editor(
    component_id: String,
    value: String,
    disabled: bool,
    locale: Option<&str>,
) -> AnyView {
    let label = t(
        locale,
        "pages-builder-blog-latest-tag",
        "Tag (name or slug)",
    );
    let help = t(
        locale,
        "pages-builder-blog-latest-tag-help",
        "If a category is set, articles must match both filters. Leave empty to remove the tag filter.",
    );
    let apply = t(
        locale,
        "pages-builder-blog-latest-tag-apply",
        "Save tag filter",
    );
    view! {
        <form class="grid gap-2 pb-2" data-fly-intent-form="patch_component_property">
            <input type="hidden" name="component_id" value=component_id />
            <input type="hidden" name="kind" value="attribute" />
            <input type="hidden" name="name" value=BLOG_LATEST_TAG_ATTRIBUTE />
            <label class="grid gap-1 text-xs">
                <span>{label}</span>
                <Input name="value" default_value=value render_value=true size=Size::Sm
                    disabled=disabled attr:maxlength="120" />
                <span class="text-muted-foreground">{help}</span>
            </label>
            <Button variant=ButtonVariant::Outline size=Size::Sm r#type="submit"
                class="w-fit" disabled=disabled>{apply}</Button>
        </form>
    }
    .into_any()
}

fn archive_label_editor(
    component_id: String,
    value: String,
    disabled: bool,
    locale: Option<&str>,
) -> AnyView {
    let label = t(locale, "pages-builder-blog-archive-label", "Button text");
    let placeholder = t(
        locale,
        "pages-builder-blog-archive-default",
        "Use the default button text",
    );
    let help = t(
        locale,
        "pages-builder-blog-archive-label-help",
        "Leave empty to use the default text in the storefront language. Publish the page to apply.",
    );
    let apply = t(
        locale,
        "pages-builder-blog-archive-apply",
        "Save button text",
    );
    view! {
        <form class="grid gap-2 pb-2" data-fly-intent-form="patch_component_property">
            <input type="hidden" name="component_id" value=component_id />
            <input type="hidden" name="kind" value="attribute" />
            <input type="hidden" name="name" value=BLOG_ARCHIVE_LABEL_ATTRIBUTE />
            <label class="grid gap-1 text-xs">
                <span>{label}</span>
                <Input name="value" default_value=value render_value=true size=Size::Sm
                    placeholder=placeholder disabled=disabled attr:maxlength=BLOG_ARCHIVE_LABEL_MAX_LENGTH />
                <span class="text-muted-foreground">{help}</span>
            </label>
            <Button variant=ButtonVariant::Outline size=Size::Sm r#type="submit"
                class="w-fit" disabled=disabled>{apply}</Button>
        </form>
    }.into_any()
}

fn article_search_form(
    lookup: &BlogArticleLookup,
    document_locale: &str,
    locale: Option<&str>,
) -> AnyView {
    let label = t(
        locale,
        "pages-builder-blog-featured-search-title",
        "Published article title",
    );
    let submit = t(
        locale,
        "pages-builder-blog-featured-search-submit",
        "Find articles",
    );
    let list_page = lookup.list_page.clone();
    let unpublished_edits = lookup.unpublished_edits.clone();
    view! {
        <form id="pages-blog-featured-article-search" method="get" action="#pages-blog-featured-article-search"
            class="grid gap-2 border-t border-border py-2">
            <input type="hidden" name=rustok_ui_core::AdminQueryKey::PageId.as_str() value=lookup.page_id.clone() />
            <input type="hidden" name=core::DOCUMENT_LOCALE_QUERY_KEY value=document_locale.to_owned() />
            <input type="hidden" name=core::FLY_DRAFT_QUERY_KEY value=lookup.draft.clone() />
            {list_page.map(|value| view! { <input type="hidden" name=core::LIST_PAGE_QUERY_KEY value=value /> })}
            {unpublished_edits.map(|value| view! { <input type="hidden" name=core::UNPUBLISHED_EDITS_QUERY_KEY value=value /> })}
            <label class="grid gap-1 text-xs">
                <span>{label}</span>
                <Input r#type="search" name=core::BLOG_ARTICLE_TITLE_QUERY_KEY
                    default_value=lookup.title.clone().unwrap_or_default() render_value=true
                    size=Size::Sm attr:maxlength="255" />
            </label>
            <Button variant=ButtonVariant::Outline size=Size::Sm r#type="submit" class="w-fit">{submit}</Button>
        </form>
    }.into_any()
}

fn article_picker(
    component: String,
    articles: Resource<Result<Vec<BlogArticleOption>, String>>,
    searching: bool,
    locale: Option<&str>,
) -> AnyView {
    let label = if searching {
        t(
            locale,
            "pages-builder-blog-featured-search-results",
            "Matching published articles",
        )
    } else {
        t(
            locale,
            "pages-builder-blog-featured-picker",
            "Recent published articles",
        )
    };
    let choose = t(
        locale,
        "pages-builder-blog-featured-picker-choose",
        "Choose by title",
    );
    let apply = t(
        locale,
        "pages-builder-blog-featured-picker-apply",
        "Use this article",
    );
    let loading = t(
        locale,
        "pages-builder-blog-featured-picker-loading",
        "Loading articles…",
    );
    let unavailable = t(
        locale,
        "pages-builder-blog-featured-picker-unavailable",
        "Article suggestions are unavailable. You can enter a slug below.",
    );
    let empty = if searching {
        t(
            locale,
            "pages-builder-blog-featured-search-empty",
            "No published articles match that title.",
        )
    } else {
        t(
            locale,
            "pages-builder-blog-featured-picker-empty",
            "No published articles to suggest.",
        )
    };
    view! {
        <Suspense fallback=move || view! { <p role="status" class="text-xs">{loading.clone()}</p> }>
            {move || match articles.get() {
                None => ().into_any(),
                Some(Err(_)) => view! { <p class="text-xs text-muted-foreground">{unavailable.clone()}</p> }.into_any(),
                Some(Ok(items)) if items.is_empty() => view! { <p class="text-xs text-muted-foreground">{empty.clone()}</p> }.into_any(),
                Some(Ok(items)) => featured_article_picker_form(
                    component.clone(), items, (label.clone(), choose.clone(), apply.clone()),
                ),
            }}
        </Suspense>
    }.into_any()
}

fn featured_article_picker_form(
    component: String,
    items: Vec<BlogArticleOption>,
    (label, choose, apply): (String, String, String),
) -> AnyView {
    let options = StoredValue::new(
        items
            .into_iter()
            .map(|article| {
                let label = format!("{} ({})", article.title, article.slug);
                SelectOption::new(article.slug, label)
            })
            .collect::<Vec<_>>(),
    );
    view! {
        <form class="grid gap-2 pb-2" data-fly-intent-form="patch_component_property"
            data-pages-blog-featured-article-picker="true">
            <input type="hidden" name="component_id" value=component />
            <input type="hidden" name="kind" value="attribute" />
            <input type="hidden" name="name" value=BLOG_FEATURED_SLUG_ATTRIBUTE />
            <label class="grid gap-1 text-xs">
                <span>{label}</span>
                <Select name="value" size=Size::Sm options=Signal::derive(move || options.get_value())
                    placeholder=choose required=true />
            </label>
            <Button variant=ButtonVariant::Outline size=Size::Sm r#type="submit" class="w-fit">
                {apply}
            </Button>
        </form>
    }.into_any()
}

#[cfg(test)]
mod tests {
    use super::*;
    use fly_browser::BrowserIntentEnvelope;
    use rustok_page_builder_admin::dispatch_browser_intent;
    use serde_json::json;

    #[cfg(feature = "ssr")]
    #[test]
    fn featured_article_picker_keeps_the_native_draft_patch_form() {
        let html = Owner::new().with(|| {
            featured_article_picker_form(
                "featured-card".into(),
                vec![BlogArticleOption {
                    slug: "design-systems".into(),
                    title: "Design & Systems".into(),
                }],
                (
                    "Published articles".into(),
                    "Choose by title".into(),
                    "Use this article".into(),
                ),
            )
            .to_html()
        });
        for expected in [
            r#"data-fly-intent-form="patch_component_property""#,
            r#"name="component_id" value="featured-card""#,
            &format!(r#"name="name" value="{BLOG_FEATURED_SLUG_ATTRIBUTE}""#),
            "Design &amp; Systems (design-systems)",
        ] {
            assert!(html.contains(expected), "missing {expected}: {html}");
        }
        let tags: Vec<_> = html
            .split('<')
            .filter_map(|tag| tag.split_once('>').map(|pair| pair.0))
            .collect();
        assert!(
            tags.iter().any(|tag| {
                tag.starts_with("select ")
                    && tag.contains(r#"data-slot="select""#)
                    && tag.contains(r#"name="value""#)
                    && tag.contains(" required")
            }),
            "{html}"
        );
        assert!(
            tags.iter().any(|tag| {
                tag.starts_with("option ")
                    && tag.contains(r#"value="""#)
                    && tag.contains(" disabled")
                    && tag.contains(" selected")
            }),
            "{html}"
        );
        assert!(
            tags.iter().any(|tag| {
                tag.starts_with("option ")
                    && tag.contains(r#"value="design-systems""#)
                    && !tag.contains(" selected")
            }),
            "{html}"
        );
    }

    #[cfg(feature = "ssr")]
    #[test]
    fn title_search_reuses_the_same_page_translation_and_draft_without_an_edit_intent() {
        let html = Owner::new().with(|| {
            article_search_form(
                &BlogArticleLookup {
                    page_id: "page-42".into(),
                    draft: "draft-42".into(),
                    title: Some("Older & published".into()),
                    list_page: Some("3".into()),
                    unpublished_edits: Some("true".into()),
                },
                "ru",
                Some("en"),
            )
            .to_html()
        });
        assert!(html.contains(r#"method="get""#), "{html}");
        assert!(
            html.contains(r##"action="#pages-blog-featured-article-search""##),
            "{html}"
        );
        assert!(!html.contains("data-fly-intent-form"), "{html}");
        for (name, value) in [
            (rustok_ui_core::AdminQueryKey::PageId.as_str(), "page-42"),
            (core::FLY_DRAFT_QUERY_KEY, "draft-42"),
            (core::DOCUMENT_LOCALE_QUERY_KEY, "ru"),
            (core::LIST_PAGE_QUERY_KEY, "3"),
            (core::UNPUBLISHED_EDITS_QUERY_KEY, "true"),
            (core::BLOG_ARTICLE_TITLE_QUERY_KEY, "Older &amp; published"),
        ] {
            assert!(
                html.split('>').any(|tag| tag.contains("<input")
                    && tag.contains(&format!(r#"name="{name}""#))
                    && tag.contains(&format!(r#"value="{value}""#))),
                "missing {name}: {html}",
            );
        }
    }

    #[cfg(feature = "ssr")]
    #[test]
    fn tag_picker_submits_the_slug_to_the_same_latest_tag_attribute() {
        let html = Owner::new().with(|| {
            latest_tag_picker_form(
                "recent-data".into(),
                "design-systems",
                vec![BlogTagOption {
                    slug: "design-systems".into(),
                    name: "Design & Systems".into(),
                }],
                ("Suggestions".into(), "Choose".into(), "Use this tag".into()),
            )
            .to_html()
        });
        for expected in [
            r#"data-fly-intent-form="patch_component_property""#,
            r#"value="recent-data""#,
            r#"value="data-rustok-blog-latest-tag""#,
            r#"name="value""#,
            "Design &amp; Systems (design-systems)",
        ] {
            assert!(html.contains(expected), "missing {expected}: {html}");
        }
        assert!(
            html.split('>').any(|tag| {
                tag.contains("<option")
                    && tag.contains(r#"value="design-systems""#)
                    && tag.contains("selected")
            }),
            "{html}"
        );
    }

    #[test]
    fn saves_editorial_settings_without_changing_slot_markers() {
        let featured = BlogEditorialSlot::Featured.section(Some("featured"), "Featured");
        let latest = BlogEditorialSlot::Latest.section(Some("recent"), "Latest");
        let categories = BlogEditorialSlot::Categories.section(Some("categories"), "Categories");
        let tags = BlogEditorialSlot::Tags.section(Some("topics"), "Tags");
        let search = BlogEditorialSlot::Search.section(Some("search"), "Search");
        let archive = BlogEditorialSlot::Archive.section(Some("archive"), "Archive");
        let mut controller = AdminCanvasController::new(
            "home",
            "revision-1",
            json!({
                "pages": [{ "id": "home", "component": {
                    "id": "root", "type": "wrapper", "components": [featured, latest, categories, tags, search, archive],
                }}],
            }),
        )
        .unwrap();
        for (id, slot, attribute, value) in [
            (
                "featured-data",
                BlogEditorialSlot::Featured,
                BLOG_FEATURED_SLUG_ATTRIBUTE,
                "example-article",
            ),
            (
                "featured-data",
                BlogEditorialSlot::Featured,
                BLOG_FEATURED_SLUG_ATTRIBUTE,
                "",
            ),
            (
                "featured-data",
                BlogEditorialSlot::Featured,
                BLOG_FEATURED_SOURCE_ATTRIBUTE,
                BlogFeaturedSource::Pinned.marker(),
            ),
            (
                "featured-data",
                BlogEditorialSlot::Featured,
                BLOG_FEATURED_SOURCE_ATTRIBUTE,
                BlogFeaturedSource::Auto.marker(),
            ),
            (
                "recent-data",
                BlogEditorialSlot::Latest,
                BLOG_LATEST_LIMIT_ATTRIBUTE,
                BlogLatestLimit::Three.marker(),
            ),
            (
                "recent-data",
                BlogEditorialSlot::Latest,
                BLOG_LATEST_LIMIT_ATTRIBUTE,
                BlogLatestLimit::Auto.marker(),
            ),
            (
                "recent-data",
                BlogEditorialSlot::Latest,
                BLOG_LATEST_CATEGORY_ATTRIBUTE,
                "00000000-0000-4000-8000-000000000003",
            ),
            (
                "featured-data",
                BlogEditorialSlot::Featured,
                BLOG_STORY_BYLINE_ATTRIBUTE,
                BlogStoryByline::Author.marker(),
            ),
            (
                "recent-data",
                BlogEditorialSlot::Latest,
                BLOG_STORY_BYLINE_ATTRIBUTE,
                BlogStoryByline::Date.marker(),
            ),
            (
                "recent-data",
                BlogEditorialSlot::Latest,
                BLOG_LATEST_LAYOUT_ATTRIBUTE,
                BlogLatestLayout::List.marker(),
            ),
            (
                "featured-data",
                BlogEditorialSlot::Featured,
                BLOG_FEATURED_LAYOUT_ATTRIBUTE,
                BlogFeaturedLayout::Wide.marker(),
            ),
            (
                "featured-data",
                BlogEditorialSlot::Featured,
                BLOG_STORY_EXCERPT_ATTRIBUTE,
                BlogStoryExcerpt::Hide.marker(),
            ),
            (
                "recent-data",
                BlogEditorialSlot::Latest,
                BLOG_STORY_EXCERPT_ATTRIBUTE,
                BlogStoryExcerpt::Hide.marker(),
            ),
            (
                "categories-data",
                BlogEditorialSlot::Categories,
                BLOG_CATEGORY_DEPTH_ATTRIBUTE,
                BlogCategoryDepth::Roots.marker(),
            ),
            (
                "categories-data",
                BlogEditorialSlot::Categories,
                BLOG_CATEGORY_LIMIT_ATTRIBUTE,
                BlogCategoryLimit::Six.marker(),
            ),
            (
                "archive-data",
                BlogEditorialSlot::Archive,
                BLOG_ARCHIVE_LABEL_ATTRIBUTE,
                "Browse all stories",
            ),
            (
                "archive-data",
                BlogEditorialSlot::Archive,
                BLOG_ARCHIVE_LABEL_ATTRIBUTE,
                "",
            ),
            (
                "search-data",
                BlogEditorialSlot::Search,
                BLOG_SEARCH_CATEGORY_ATTRIBUTE,
                "00000000-0000-4000-8000-000000000004",
            ),
            (
                "topics-data",
                BlogEditorialSlot::Tags,
                BLOG_TAG_LIMIT_ATTRIBUTE,
                BlogTagLimit::Eight.marker(),
            ),
            (
                "categories-data",
                BlogEditorialSlot::Categories,
                BLOG_CATEGORY_CONTENT_ATTRIBUTE,
                BlogCategoryContent::Published.marker(),
            ),
            (
                "categories-data",
                BlogEditorialSlot::Categories,
                BLOG_CATEGORY_DEPTH_ATTRIBUTE,
                BlogCategoryDepth::All.marker(),
            ),
        ] {
            let intent = BrowserIntentEnvelope::patch_component_property(
                "pages-test",
                id,
                "attribute",
                attribute,
                value,
                false,
            )
            .with_page_context(
                Some("home".to_string()),
                Some("revision-1".to_string()),
                Some(controller.editor().revision().project_hash.hex()),
            );
            dispatch_browser_intent(&mut controller, intent).unwrap();
            let component = controller.editor().document().component(id).unwrap();
            assert_eq!(
                component.attributes[BLOG_EDITORIAL_ATTRIBUTE].as_str(),
                Some(slot.marker())
            );
            assert_eq!(component.attributes[attribute].as_str(), Some(value));
        }
        for (id, attribute) in [
            ("recent-data", BLOG_LATEST_CATEGORY_ATTRIBUTE),
            ("search-data", BLOG_SEARCH_CATEGORY_ATTRIBUTE),
        ] {
            let remove_category = BrowserIntentEnvelope::patch_component_property(
                "pages-test",
                id,
                "attribute",
                attribute,
                "",
                true,
            )
            .with_page_context(
                Some("home".to_string()),
                Some("revision-1".to_string()),
                Some(controller.editor().revision().project_hash.hex()),
            );
            dispatch_browser_intent(&mut controller, remove_category).unwrap();
            let component = controller.editor().document().component(id).unwrap();
            assert!(!component.attributes.contains_key(attribute));
        }
        let latest = controller
            .editor()
            .document()
            .component("recent-data")
            .unwrap();
        assert_eq!(
            latest.attributes[BLOG_LATEST_LIMIT_ATTRIBUTE].as_str(),
            Some("auto")
        );
    }
}
