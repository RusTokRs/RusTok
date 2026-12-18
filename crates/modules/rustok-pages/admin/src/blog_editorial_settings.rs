//! Draft-only inspector for presentation options in public Blog slots.
use crate::i18n::t;
use leptos::prelude::*;
use rustok_page_builder::blog_editorial_slot::{
    BLOG_CATEGORY_DEPTH_ATTRIBUTE, BLOG_EDITORIAL_ATTRIBUTE, BLOG_FEATURED_SLUG_ATTRIBUTE,
    BLOG_FEATURED_SOURCE_ATTRIBUTE, BLOG_LATEST_LIMIT_ATTRIBUTE, BlogCategoryDepth,
    BlogEditorialSlot, BlogFeaturedSource, BlogLatestLimit,
};
use rustok_page_builder_admin::AdminCanvasController;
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
pub struct BlogArticleDirectory(pub fn(String) -> BlogArticleDirectoryFuture);

pub(crate) fn blog_editorial_settings(
    controller: &AdminCanvasController,
    can_edit: bool,
    locale: Option<&str>,
    article_locale: &str,
    directory: Option<BlogArticleDirectory>,
) -> AnyView {
    let featured = blog_slot_settings(
        controller,
        can_edit,
        locale,
        BlogEditorialSlot::Featured,
        directory.map(|loader| (loader, article_locale)),
    );
    let latest = blog_slot_settings(
        controller,
        can_edit,
        locale,
        BlogEditorialSlot::Latest,
        None,
    );
    let categories = blog_slot_settings(
        controller,
        can_edit,
        locale,
        BlogEditorialSlot::Categories,
        None,
    );
    view! { {featured}{latest}{categories} }.into_any()
}

fn blog_slot_settings(
    controller: &AdminCanvasController,
    can_edit: bool,
    locale: Option<&str>,
    slot: BlogEditorialSlot,
    directory: Option<(BlogArticleDirectory, &str)>,
) -> AnyView {
    let attribute = match slot {
        BlogEditorialSlot::Latest => BLOG_LATEST_LIMIT_ATTRIBUTE,
        BlogEditorialSlot::Categories => BLOG_CATEGORY_DEPTH_ATTRIBUTE,
        BlogEditorialSlot::Featured => BLOG_FEATURED_SOURCE_ATTRIBUTE,
        BlogEditorialSlot::Search | BlogEditorialSlot::Rss | BlogEditorialSlot::Tags => {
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
                BlogEditorialSlot::Search | BlogEditorialSlot::Rss | BlogEditorialSlot::Tags => {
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
            Some((item.id, selected, item.is_locked, manual_slug))
        })
        .collect::<Vec<_>>();
    if blocks.is_empty() {
        return ().into_any();
    }
    // Load once for the inspector, only if at least one Featured marker is editable.
    let articles = directory
        .filter(|_| can_edit && blocks.iter().any(|(_, _, locked, _)| !locked))
        .map(|(loader, article_locale)| {
            let article_locale = article_locale.to_owned();
            Resource::new(|| (), move |_| (loader.0)(article_locale.clone()))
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
        BlogEditorialSlot::Search | BlogEditorialSlot::Rss | BlogEditorialSlot::Tags => {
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
            {blocks.into_iter().enumerate().map(|(index, (id, selected, locked, manual_slug))| {
                let label = format!("{} ({})", label, index + 1);
                let apply_label = apply.clone();
                let disabled = !can_edit || locked;
                let source_id = id.clone();
                let suggestions = if !disabled {
                    articles.map(|articles| article_picker(id.clone(), articles, locale))
                } else {
                    None
                };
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
                view! {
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
                    {suggestions}
                    {manual}
                }
            }).collect_view()}
        </section>
    }.into_any()
}

fn article_picker(
    component: String,
    articles: Resource<Result<Vec<BlogArticleOption>, String>>,
    locale: Option<&str>,
) -> AnyView {
    let label = t(
        locale,
        "pages-builder-blog-featured-picker",
        "Recent published articles",
    );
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
    let empty = t(
        locale,
        "pages-builder-blog-featured-picker-empty",
        "No published articles to suggest.",
    );
    view! {
        <Suspense fallback=move || view! { <p role="status" class="text-xs">{loading.clone()}</p> }>
            {move || match articles.get() {
                None => ().into_any(),
                Some(Err(_)) => view! { <p class="text-xs text-muted-foreground">{unavailable.clone()}</p> }.into_any(),
                Some(Ok(items)) if items.is_empty() => view! { <p class="text-xs text-muted-foreground">{empty.clone()}</p> }.into_any(),
                Some(Ok(items)) => {
                    let (component, label, choose, apply) =
                        (component.clone(), label.clone(), choose.clone(), apply.clone());
                    let options = items.into_iter().map(|article| {
                        let title = format!("{} ({})", article.title, article.slug);
                        view! { <option value=article.slug>{title}</option> }
                    }).collect_view();
                    view! {
                        <form class="grid gap-2 pb-2" data-fly-intent-form="patch_component_property"
                            data-pages-blog-featured-article-picker="true">
                            <input type="hidden" name="component_id" value=component />
                            <input type="hidden" name="kind" value="attribute" />
                            <input type="hidden" name="name" value=BLOG_FEATURED_SLUG_ATTRIBUTE />
                            <label class="grid gap-1 text-xs">
                                <span>{label}</span>
                                <select name="value" required class="w-full rounded border border-border bg-background px-2 py-1">
                                    <option value="" disabled selected>{choose}</option>
                                    {options}
                                </select>
                            </label>
                            <Button variant=ButtonVariant::Outline size=Size::Sm r#type="submit" class="w-fit">
                                {apply}
                            </Button>
                        </form>
                    }.into_any()
                }
            }}
        </Suspense>
    }.into_any()
}

#[cfg(test)]
mod tests {
    use super::*;
    use fly_browser::BrowserIntentEnvelope;
    use rustok_page_builder_admin::dispatch_browser_intent;
    use serde_json::json;

    #[test]
    fn saves_editorial_settings_without_changing_slot_markers() {
        let featured = BlogEditorialSlot::Featured.section(Some("featured"), "Featured");
        let latest = BlogEditorialSlot::Latest.section(Some("recent"), "Latest");
        let categories = BlogEditorialSlot::Categories.section(Some("categories"), "Categories");
        let mut controller = AdminCanvasController::new(
            "home",
            "revision-1",
            json!({
                "pages": [{ "id": "home", "component": {
                    "id": "root", "type": "wrapper", "components": [featured, latest, categories],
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
                "categories-data",
                BlogEditorialSlot::Categories,
                BLOG_CATEGORY_DEPTH_ATTRIBUTE,
                BlogCategoryDepth::Roots.marker(),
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
    }
}
