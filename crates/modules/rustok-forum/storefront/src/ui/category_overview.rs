use super::category_media::{ForumCategoryCover, ForumCategoryImage};
use std::collections::{HashMap, HashSet};

use leptos::prelude::*;
use rustok_api::normalize_locale_tag;
use rustok_ui_core::css_hex_accent_class;

use crate::core::{category_href, forum_storefront_feed_href};
use crate::i18n::{count_message, t};
use crate::model::ForumCategoryListItem;

fn forum_storefront_content_lang(locale: &str) -> String {
    normalize_locale_tag(locale).unwrap_or_else(|| "und".to_string())
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct CategoryPathSegment {
    pub name: String,
    pub effective_locale: String,
}

impl From<&ForumCategoryListItem> for CategoryPathSegment {
    fn from(category: &ForumCategoryListItem) -> Self {
        Self {
            name: category.name.clone(),
            effective_locale: forum_storefront_content_lang(&category.effective_locale),
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct CategoryHierarchyChild {
    pub category: ForumCategoryListItem,
    pub display_name: String,
    pub display_path: Vec<CategoryPathSegment>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct CategoryHierarchyNode {
    pub category: ForumCategoryListItem,
    pub subcategories: Vec<CategoryHierarchyChild>,
    pub total_topic_count: i64,
    pub total_reply_count: i64,
}

/// Build one card per root while retaining every visible descendant as a
/// breadcrumb-labelled child. Owner trees are bounded and acyclic; the visited
/// set also makes the UI robust if a stale or malformed flat projection arrives.
pub fn build_category_hierarchy(items: &[ForumCategoryListItem]) -> Vec<CategoryHierarchyNode> {
    let category_ids = items
        .iter()
        .map(|item| item.id.clone())
        .collect::<HashSet<_>>();
    let mut children_by_parent = HashMap::<String, Vec<ForumCategoryListItem>>::new();
    for item in items {
        if let Some(parent_id) = item.parent_id.as_ref()
            && category_ids.contains(parent_id)
        {
            children_by_parent
                .entry(parent_id.clone())
                .or_default()
                .push(item.clone());
        }
    }

    let mut visited = HashSet::with_capacity(items.len());
    let mut hierarchy = Vec::new();
    for root in items.iter().filter(|item| match item.parent_id.as_deref() {
        Some(parent_id) => !category_ids.contains(parent_id),
        None => true,
    }) {
        if visited.insert(root.id.clone()) {
            hierarchy.push(build_category_group(
                root.clone(),
                &children_by_parent,
                &mut visited,
            ));
        }
    }

    // A malformed cycle has no root. Promote the first remaining node to a
    // display root so a bad projection never silently hides an otherwise
    // audience-visible category.
    for item in items {
        if visited.insert(item.id.clone()) {
            hierarchy.push(build_category_group(
                item.clone(),
                &children_by_parent,
                &mut visited,
            ));
        }
    }
    hierarchy
}

fn build_category_group(
    root: ForumCategoryListItem,
    children_by_parent: &HashMap<String, Vec<ForumCategoryListItem>>,
    visited: &mut HashSet<String>,
) -> CategoryHierarchyNode {
    let mut subcategories = Vec::new();
    let mut total_topic_count = i64::from(root.topic_count);
    let mut total_reply_count = i64::from(root.reply_count);
    collect_category_descendants(
        &root.id,
        &[CategoryPathSegment::from(&root)],
        children_by_parent,
        visited,
        &mut subcategories,
        &mut total_topic_count,
        &mut total_reply_count,
    );
    CategoryHierarchyNode {
        category: root,
        subcategories,
        total_topic_count,
        total_reply_count,
    }
}

fn collect_category_descendants(
    parent_id: &str,
    parent_path: &[CategoryPathSegment],
    children_by_parent: &HashMap<String, Vec<ForumCategoryListItem>>,
    visited: &mut HashSet<String>,
    output: &mut Vec<CategoryHierarchyChild>,
    total_topic_count: &mut i64,
    total_reply_count: &mut i64,
) {
    for child in children_by_parent.get(parent_id).into_iter().flatten() {
        if !visited.insert(child.id.clone()) {
            continue;
        }
        let mut display_path = parent_path.to_vec();
        display_path.push(CategoryPathSegment::from(child));
        let display_name = display_path
            .iter()
            .map(|segment| segment.name.as_str())
            .collect::<Vec<_>>()
            .join(" / ");
        *total_topic_count = (*total_topic_count).saturating_add(i64::from(child.topic_count));
        *total_reply_count = (*total_reply_count).saturating_add(i64::from(child.reply_count));
        output.push(CategoryHierarchyChild {
            category: child.clone(),
            display_name,
            display_path: display_path.clone(),
        });
        collect_category_descendants(
            child.id.as_str(),
            &display_path,
            children_by_parent,
            visited,
            output,
            total_topic_count,
            total_reply_count,
        );
    }
}

/// A root match keeps the full branch; a descendant match keeps its root as
/// navigation context and only the matching descendants.
pub fn filter_category_hierarchy(
    hierarchy: &[CategoryHierarchyNode],
    search_query: &str,
) -> Vec<CategoryHierarchyNode> {
    let query = search_query.trim().to_lowercase();
    if query.is_empty() {
        return hierarchy.to_vec();
    }

    hierarchy
        .iter()
        .filter_map(|node| {
            let root = &node.category;
            let matches_root = root.name.to_lowercase().contains(&query)
                || root.slug.to_lowercase().contains(&query)
                || root
                    .description
                    .as_deref()
                    .is_some_and(|description| description.to_lowercase().contains(&query));
            if matches_root {
                return Some(node.clone());
            }

            let subcategories = node
                .subcategories
                .iter()
                .filter(|child| {
                    child.display_name.to_lowercase().contains(&query)
                        || child.category.slug.to_lowercase().contains(&query)
                        || child
                            .category
                            .description
                            .as_deref()
                            .is_some_and(|description| description.to_lowercase().contains(&query))
                })
                .cloned()
                .collect::<Vec<_>>();
            (!subcategories.is_empty()).then(|| CategoryHierarchyNode {
                category: node.category.clone(),
                subcategories,
                total_topic_count: node.total_topic_count,
                total_reply_count: node.total_reply_count,
            })
        })
        .collect()
}

#[component]
fn CategoryOverviewLink(
    href: Option<String>,
    category_id: String,
    class: &'static str,
    on_select: Callback<String>,
    children: Children,
) -> impl IntoView {
    match href {
        Some(href) => view! { <a href=href class=class>{children()}</a> }.into_any(),
        None => view! {
            <button type="button" class=class on:click=move |_| on_select.run(category_id.clone())>
                {children()}
            </button>
        }
        .into_any(),
    }
}

#[component]
pub fn CategoryOverview(
    items: Vec<ForumCategoryListItem>,
    total: u64,
    locale: Option<String>,
    tag_id: Option<uuid::Uuid>,
    search: StoredValue<Option<String>>,
    feed_tab: Option<&'static str>,
    on_select_category: Callback<String>,
) -> impl IntoView {
    let (search_query, set_search_query) = signal(String::new());
    let hierarchy = build_category_hierarchy(&items);
    let total_categories = total;
    let total_subcategories: usize = hierarchy.iter().map(|node| node.subcategories.len()).sum();
    let aggregate_topics: i64 = hierarchy.iter().map(|node| node.total_topic_count).sum();
    let root_count = hierarchy.len();
    let overview_locale = StoredValue::new(locale);
    let label = |key: &str, fallback: &str| {
        overview_locale.with_value(|locale| t(locale.as_deref(), key, fallback))
    };
    let filter_label = label(
        "forum.categories.overviewFilter",
        "Filter categories or subcategories…",
    );
    let clear_label = StoredValue::new(label("forum.categories.overviewClear", "Clear"));
    let totals_hint = label(
        "forum.categories.overviewTotalsHint",
        "Category totals include topics and replies that may not be visible to you.",
    );

    let filtered_hierarchy = move || filter_category_hierarchy(&hierarchy, &search_query.get());

    view! {
        <div class="space-y-6">
            // Header stats banner and search input
            <div class="flex flex-col gap-4 sm:flex-row sm:flex-wrap sm:items-center sm:justify-between rounded-2xl border border-border bg-card p-4 shadow-sm">
                <div class="flex flex-wrap items-center gap-3 text-xs font-medium text-muted-foreground">
                    <span class="inline-flex items-center gap-1.5 rounded-full bg-primary/10 px-3 py-1 font-semibold text-primary">
                        <span class="h-2 w-2 rounded-full bg-primary"></span>
                        {overview_locale.with_value(|locale| count_message(locale.as_deref(), "forum.categories.overviewRootCount", "Root categories: {count}", root_count as u64))}
                    </span>
                    <span class="inline-flex items-center gap-1.5 rounded-full bg-muted px-3 py-1 text-muted-foreground">
                        {overview_locale.with_value(|locale| count_message(locale.as_deref(), "forum.categories.overviewTotalCount", "All categories: {count}", total_categories))}
                    </span>
                    {if total_subcategories > 0 {
                        Some(view! {
                            <span class="inline-flex items-center gap-1.5 rounded-full bg-muted px-3 py-1 text-muted-foreground">
                                {overview_locale.with_value(|locale| count_message(locale.as_deref(), "forum.categories.overviewSubcategoryCount", "Subcategories: {count}", total_subcategories as u64))}
                            </span>
                        })
                    } else {
                        None
                    }}
                    <span class="inline-flex items-center gap-1.5 rounded-full bg-muted px-3 py-1 text-muted-foreground">
                        {overview_locale.with_value(|locale| count_message(locale.as_deref(), "forum.categories.overviewTopicCount", "Topics: {count}", aggregate_topics))}
                    </span>
                    <span class="text-xs text-muted-foreground">{totals_hint}</span>
                </div>

                <div class="relative w-full min-w-0 max-w-sm sm:flex-1 sm:basis-48 flex items-center gap-2">
                    <input
                        type="search"
                        placeholder=filter_label.clone()
                        aria-label=filter_label
                        prop:value=move || search_query.get()
                        on:input=move |ev| set_search_query.set(event_target_value(&ev))
                        class="min-w-0 flex-1 rounded-xl border border-border bg-background px-3.5 py-2 text-sm outline-none transition placeholder:text-muted-foreground focus:border-primary focus:ring-1 focus:ring-primary"
                    />
                    <Show when=move || !search_query.get().is_empty()>
                        <button type="button" class="shrink-0 text-xs text-muted-foreground hover:text-foreground"
                            on:click=move |_| set_search_query.set(String::new())>{clear_label.get_value()}</button>
                    </Show>
                </div>
            </div>

            // Category cards grid
            {move || {
                let nodes = filtered_hierarchy();
                if nodes.is_empty() {
                    view! {
                        <div class="rounded-[1.75rem] border border-dashed border-border p-12 text-center">
                            <div class="mx-auto flex h-12 w-12 items-center justify-center rounded-2xl bg-muted text-muted-foreground">
                                "📁"
                            </div>
                            <h3 class="mt-4 text-base font-semibold text-foreground">
                                {overview_locale.with_value(|locale| t(locale.as_deref(), "forum.categories.overviewEmpty", "No matching categories found"))}
                            </h3>
                            <p class="mt-1 text-sm text-muted-foreground">
                                {overview_locale.with_value(|locale| t(locale.as_deref(), "forum.categories.overviewEmptyHint", "Try searching with a different term or clear the filter."))}
                            </p>
                        </div>
                    }.into_any()
                } else {
                    view! {
                        <div class="grid gap-6 md:grid-cols-2">
                            {nodes.into_iter().map(|node| {
                                let category = node.category;
                                let subcategories = node.subcategories;
                                let total_topics = node.total_topic_count;
                                let total_replies = node.total_reply_count;
                                let cat_id = category.id.clone();
                                let browse_id = category.id.clone();
                                let href = category_href(&category.effective_locale, &category.slug)
                                    .map(|href| search.with_value(|query| forum_storefront_feed_href(&href, tag_id, query.as_deref(), feed_tab)));
                                let accent_class = css_hex_accent_class(category.color.as_deref());
                                let icon_display = category.icon.clone().unwrap_or_else(|| {
                                    category.name.chars().take(2).collect::<String>().to_uppercase()
                                });
                                let content_lang = forum_storefront_content_lang(category.effective_locale.as_str());
                                let title_lang = content_lang.clone();
                                let description = category.description.clone().filter(|value| !value.trim().is_empty());
                                let description_lang = description.as_ref().map(|_| content_lang.clone());
                                let description_dir = description.as_ref().map(|_| "auto");
                                let description_text = description.unwrap_or_else(|| overview_locale.with_value(|locale| t(locale.as_deref(), "forum.categories.noDescription", "No description yet.")));

                                view! {
                                    <div class="group relative flex min-w-0 flex-col justify-between overflow-hidden rounded-[1.75rem] border border-border bg-card p-4 shadow-sm transition hover:border-primary/40 hover:shadow-md sm:p-6">
                                        <span class=format!("absolute inset-y-0 start-0 w-1.5 transition-all group-hover:w-2 {accent_class}")></span>

                                        <div class="ps-3">
                                            <ForumCategoryCover url=category.cover_url.clone() />
                                            <div class="flex flex-wrap items-start justify-between gap-3">
                                                <div class="flex min-w-0 grow basis-40 items-start gap-3">
                                                    <ForumCategoryImage url=category.image_url.clone() fallback=icon_display
                                                        class="h-11 w-11 rounded-2xl bg-primary/10 text-lg font-bold text-primary shadow-sm".to_string() />
                                                    <div class="min-w-0 flex-1">
                                                        <CategoryOverviewLink
                                                            href=href.clone()
                                                            category_id=cat_id
                                                            on_select=on_select_category
                                                            class="text-start text-lg font-semibold text-card-foreground transition hover:text-primary [overflow-wrap:anywhere]"
                                                        >
                                                            <bdi lang=title_lang dir="auto">{category.name.clone()}</bdi>
                                                        </CategoryOverviewLink>
                                                        <div class="mt-0.5 flex items-center gap-2">
                                                            <bdi dir="ltr" class="font-mono text-xs text-muted-foreground [overflow-wrap:anywhere]">
                                                                {format!("/{}", category.slug)}
                                                            </bdi>
                                                        </div>
                                                    </div>
                                                </div>

                                                <CategoryOverviewLink
                                                    href
                                                    category_id=browse_id
                                                    on_select=on_select_category
                                                    class="ms-auto max-w-full rounded-full border border-border bg-background px-3 py-1.5 text-xs font-medium text-foreground transition hover:border-primary hover:bg-muted [overflow-wrap:anywhere]"
                                                >
                                                    {overview_locale.with_value(|locale| t(locale.as_deref(), "forum.categories.overviewBrowse", "Browse"))} " " <span aria-hidden="true" class="inline-block rtl:rotate-180">"→"</span>
                                                </CategoryOverviewLink>
                                            </div>

                                            <p lang=description_lang dir=description_dir class="mt-3 text-sm leading-6 text-muted-foreground line-clamp-2 [overflow-wrap:anywhere]">
                                                {description_text}
                                            </p>

                                            {if !subcategories.is_empty() {
                                                Some(view! {
                                                    <div class="mt-5 space-y-2 border-t border-border/60 pt-4">
                                                        <p class="text-[11px] font-semibold uppercase tracking-[0.2em] text-muted-foreground">
                                                            {overview_locale.with_value(|locale| t(locale.as_deref(), "forum.categories.subcategories", "Subcategories"))}
                                                        </p>
                                                        <div class="flex flex-wrap gap-2">
                                                            {subcategories.into_iter().map(|sub| {
                                                                let category = sub.category;
                                                                let display_path = sub.display_path;
                                                                let sub_id = category.id.clone();
                                                                let sub_accent = css_hex_accent_class(category.color.as_deref());
                                                                let href = category_href(&category.effective_locale, &category.slug)
                                                                    .map(|href| search.with_value(|query| forum_storefront_feed_href(&href, tag_id, query.as_deref(), feed_tab)));

                                                                view! {
                                                                    <CategoryOverviewLink
                                                                        href
                                                                        category_id=sub_id
                                                                        on_select=on_select_category
                                                                        class="group/sub inline-flex min-w-0 max-w-full items-center gap-1.5 rounded-full border border-border/80 bg-background/80 px-3 py-1 text-xs font-medium text-foreground transition hover:border-primary/50 hover:bg-muted hover:shadow-sm"
                                                                    >
                                                                        <ForumCategoryImage url=category.image_url.clone()
                                                                            fallback=category.icon.clone().unwrap_or_else(|| category.name.chars().take(1).collect::<String>().to_uppercase())
                                                                            class=format!("h-5 w-5 rounded-full text-[10px] text-primary-foreground {sub_accent}") />
                                                                        <span class="min-w-0 [overflow-wrap:anywhere]">
                                                                            {display_path.into_iter().enumerate().map(|(index, segment)| view! {
                                                                                {(index > 0).then_some(" / ")}
                                                                                <bdi lang=segment.effective_locale dir="auto">{segment.name}</bdi>
                                                                            }).collect_view()}
                                                                        </span>
                                                                        <span class="shrink-0 text-[10px] text-muted-foreground">
                                                                            {category.topic_count}
                                                                        </span>
                                                                    </CategoryOverviewLink>
                                                                }
                                                            }).collect_view()}
                                                        </div>
                                                    </div>
                                                })
                                            } else {
                                                None
                                            }}
                                        </div>

                                        <div class="mt-6 flex flex-wrap items-center justify-between gap-2 border-t border-border/40 ps-3 pt-4 text-xs font-medium text-muted-foreground">
                                            <div class="flex flex-wrap items-center gap-x-4 gap-y-1">
                                                <span class="flex items-center gap-1">
                                                    <span class="font-semibold text-foreground">{overview_locale.with_value(|locale| count_message(locale.as_deref(), "forum.categories.overviewTopicCount", "Topics: {count}", total_topics))}</span>
                                                </span>
                                                <span class="flex items-center gap-1">
                                                    <span class="font-semibold text-foreground">{overview_locale.with_value(|locale| count_message(locale.as_deref(), "forum.categories.overviewReplyCount", "Replies: {count}", total_replies))}</span>
                                                </span>
                                            </div>
                                            <span class="text-[11px] text-muted-foreground">
                                                {overview_locale.with_value(|locale| t(locale.as_deref(), "forum.categories.overviewLanguage", "Language"))} ": " <bdi>{content_lang}</bdi>
                                            </span>
                                        </div>
                                    </div>
                                }
                            }).collect_view()}
                        </div>
                    }.into_any()
                }
            }}
        </div>
    }
}

#[cfg(test)]
mod tests {
    use super::{build_category_hierarchy, filter_category_hierarchy};
    use crate::model::ForumCategoryListItem;

    fn category(
        id: &str,
        name: &str,
        parent_id: Option<&str>,
        topic_count: i32,
        reply_count: i32,
    ) -> ForumCategoryListItem {
        ForumCategoryListItem {
            id: id.into(),
            effective_locale: "en".into(),
            name: name.into(),
            slug: id.into(),
            description: None,
            icon: None,
            color: None,
            image_url: None,
            cover_url: None,
            parent_id: parent_id.map(ToOwned::to_owned),
            topic_count,
            reply_count,
        }
    }

    #[test]
    fn overview_includes_all_descendants_and_aggregates_every_level() {
        let items = vec![
            category("root", "Community", None, 1, 2),
            category("child", "Guides", Some("root"), 2, 3),
            category("leaf", "Setup", Some("child"), 3, 4),
            category("deep", "Install", Some("leaf"), 4, 5),
            category("other", "Announcements", None, 5, 6),
        ];
        let hierarchy = build_category_hierarchy(&items);
        assert_eq!(
            hierarchy
                .iter()
                .map(|node| node.category.id.as_str())
                .collect::<Vec<_>>(),
            ["root", "other"]
        );
        assert_eq!(
            hierarchy[0]
                .subcategories
                .iter()
                .map(|child| child.display_name.as_str())
                .collect::<Vec<_>>(),
            [
                "Community / Guides",
                "Community / Guides / Setup",
                "Community / Guides / Setup / Install",
            ]
        );
        assert_eq!(hierarchy[0].total_topic_count, 10);
        assert_eq!(hierarchy[0].total_reply_count, 14);
        assert_eq!(hierarchy[1].total_topic_count, 5);
    }

    #[test]
    fn mixed_language_breadcrumbs_keep_each_segments_content_locale() {
        let mut root = category("root", "Сообщество", None, 1, 2);
        root.effective_locale = "ru".into();
        let mut child = category("child", "أدلة", Some("root"), 2, 3);
        child.effective_locale = "ar".into();
        let leaf = category("leaf", "Setup", Some("child"), 3, 4);
        let hierarchy = build_category_hierarchy(&[root, child, leaf]);
        let matched = filter_category_hierarchy(&hierarchy, "أدلة / setup");
        let path = &matched[0].subcategories[0];
        assert_eq!(path.display_name, "Сообщество / أدلة / Setup");
        assert_eq!(
            path.display_path
                .iter()
                .map(|segment| (segment.name.as_str(), segment.effective_locale.as_str()))
                .collect::<Vec<_>>(),
            [("Сообщество", "ru"), ("أدلة", "ar"), ("Setup", "en")]
        );
    }

    #[test]
    fn missing_parents_and_cycles_do_not_drop_visible_categories() {
        let items = vec![
            category("orphan", "Orphan", Some("missing"), 1, 1),
            category("cycle-a", "A", Some("cycle-b"), 1, 1),
            category("cycle-b", "B", Some("cycle-a"), 1, 1),
        ];
        let hierarchy = build_category_hierarchy(&items);
        let mut ids = hierarchy
            .iter()
            .flat_map(|node| {
                std::iter::once(node.category.id.clone()).chain(
                    node.subcategories
                        .iter()
                        .map(|child| child.category.id.clone()),
                )
            })
            .collect::<Vec<_>>();
        ids.sort();
        assert_eq!(
            ids,
            vec![
                "cycle-a".to_string(),
                "cycle-b".to_string(),
                "orphan".to_string()
            ]
        );
    }

    #[test]
    fn search_preserves_full_branch_for_root_matches_and_breadcrumbs_for_children() {
        let items = vec![
            category("root", "Community", None, 1, 2),
            category("child", "Guides", Some("root"), 2, 3),
            category("leaf", "API", Some("child"), 3, 4),
            category("other", "Announcements", Some("root"), 4, 5),
            category("unrelated", "Elsewhere", None, 5, 6),
        ];
        let hierarchy = build_category_hierarchy(&items);
        let root_match = filter_category_hierarchy(&hierarchy, "  ROOT ");
        assert_eq!(root_match.len(), 1);
        assert_eq!(root_match[0].subcategories.len(), 3);

        let leaf_match = filter_category_hierarchy(&hierarchy, "community / guides / api");
        assert_eq!(leaf_match.len(), 1);
        assert_eq!(leaf_match[0].subcategories.len(), 1);
        assert_eq!(leaf_match[0].subcategories[0].category.id, "leaf");
        assert!(filter_category_hierarchy(&hierarchy, "not-found").is_empty());
    }
}
