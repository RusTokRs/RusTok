//! Blog-owned content for the editorial sections hosted by a published Pages layout.
use super::*;
use crate::core::editorial::{EditorialByline, EditorialPage};
use rustok_ui_leptos::{Button, ButtonVariant, Input, Size};

/// The host supplies only admitted slot identities and the canonical Blog index.
/// The document cannot choose tenant, channel, credentials or a data endpoint.
#[component]
pub fn BlogEditorialContent(
    locale: String,
    index_href: String,
    featured: Option<&'static str>,
    categories: Option<&'static str>,
    latest: Option<&'static str>,
    search: Option<&'static str>,
    search_category_id: Option<String>,
    rss: Option<&'static str>,
    tags: Option<&'static str>,
    archive: Option<&'static str>,
    archive_label: Option<String>,
    #[prop(default = 12)] tag_limit: usize,
    latest_limit: Option<usize>,
    latest_list: bool,
    latest_category_id: Option<String>,
    latest_tag: Option<String>,
    root_categories_only: bool,
    category_limit: Option<usize>,
    #[prop(optional)] published_categories_only: bool,
    featured_pinned_only: bool,
    featured_slug: Option<String>,
    featured_wide: bool,
    featured_byline: EditorialByline,
    latest_byline: EditorialByline,
    #[prop(optional)] featured_hide_excerpt: bool,
    #[prop(optional)] latest_hide_excerpt: bool,
) -> impl IntoView {
    let route_context = use_context::<UiRouteContext>().unwrap_or_default();
    let article_base = route_context.module_route_base(core::DEFAULT_ROUTE_SEGMENT);
    let hide_unfiltered_archive = archive.is_some();
    let archive_view = archive.map(|slot| {
        let href = core::editorial::archive_href(&index_href);
        // Authored text inherits the document language, unlike the UI fallback.
        let label_lang = archive_label.is_none().then(|| locale.clone());
        let label = archive_label.unwrap_or_else(|| {
            t(Some(&locale), "blog.editorial.openArchive", "Open the archive")
        });
        view! {
            <div data-rustok-blog-editorial-source=slot lang=label_lang>
                <a class="inline-flex rounded-xl border border-border px-4 py-2 text-sm font-medium hover:bg-muted focus-visible:underline"
                    href=href>{label}</a>
            </div>
        }
    });
    let search_view = search.map(|slot| {
        let form = core::editorial::search_category_scope(search_category_id.as_deref())
            .ok()
            .map(|category| view! {
                <EditorialSearch locale=locale.clone() index_href=index_href.clone()
                    filtered_archive=None category=category hide_unfiltered_archive=hide_unfiltered_archive />
            });
        view! { <div data-rustok-blog-editorial-source=slot lang=locale.clone()>{form}</div> }
    });
    let rss_view = rss.map(|slot| {
        view! {
            <div data-rustok-blog-editorial-source=slot lang=locale.clone()>
                <EditorialRss locale=locale.clone() />
            </div>
        }
    });
    let tags_view = tags.map(|slot| view! {
        <EditorialTags marker=slot locale=locale.clone() index_href=index_href.clone() limit=tag_limit />
    });
    // Old pages still place the form in Latest, Categories, or Featured, in that order.
    let embedded_search = if search.is_none() {
        latest.or(categories).or(featured)
    } else {
        None
    };
    let directory_locale = locale.clone();
    let directory_index = index_href.clone();
    let directory = categories.map(|slot| view! {
        <EditorialDirectory marker=slot locale=directory_locale index_href=directory_index
            show_search=embedded_search == Some(slot) hide_unfiltered_archive=hide_unfiltered_archive
            root_only=root_categories_only limit=category_limit
            published_only=published_categories_only />
    });
    view! {
        {search_view}
        {archive_view}
        {rss_view}
        {tags_view}
        {directory}
        <Suspense fallback=|| ()>
            {move || {
                let locale = locale.clone();
                let index_href = index_href.clone();
                let article_base = article_base.clone();
                let featured_slug = featured_slug.clone();
                let latest_category_id = latest_category_id.clone();
                let latest_tag = latest_tag.clone();
                Suspend::new(async move {
                    let latest_selection = rustok_blog::PublicLatestSelection::from_filters(
                        latest.is_some(), latest_category_id.as_deref(), latest_tag.as_deref(),
                    );
                    let (mut page, unavailable) = if featured.is_some() || latest.is_some() {
                        match transport::fetch_editorial_feed(
                            &locale,
                            rustok_blog::PublicFeaturedSelection::from_settings(
                                featured.map(|_| featured_pinned_only), featured_slug.as_deref(),
                            ),
                            latest_selection,
                        ).await {
                            Ok(page) => (page, false),
                            Err(_) => (EditorialPage::default(), true),
                        }
                    } else {
                        (EditorialPage::default(), false)
                    };
                    let category_id = latest_selection.category_id().map(|id| id.to_string());
                    let filtered_archive = if let Some(tag) = latest_selection.tag() {
                        page.latest_collection_archive_href(&index_href, category_id.as_deref(), tag)
                            .map(|href| (href, EditorialArchiveKind::Collection))
                    } else {
                        category_id.as_deref()
                            .and_then(|id| page.category_archive_href(&index_href, id))
                            .map(|href| (href, EditorialArchiveKind::Category))
                    };
                    page.limit_latest(latest_limit);
                    let message = if unavailable {
                        t(Some(&locale), "blog.editorial.unavailable", "Blog articles are temporarily unavailable.")
                    } else {
                        t(Some(&locale), "blog.editorial.empty", "No articles have been published here yet.")
                    };
                    let featured_view = featured.map(|slot| {
                        let featured_empty = if featured_slug.is_some() && !unavailable {
                            t(Some(&locale), "blog.editorial.manualUnavailable", "The selected article is not available here.")
                        } else if featured_pinned_only && !unavailable {
                            t(Some(&locale), "blog.editorial.noPinned", "No pinned articles yet.")
                        } else {
                            message.clone()
                        };
                        let content = page.featured.map(|post| view! {
                            <EditorialCard post locale=locale.clone() article_base=article_base.clone() index_href=index_href.clone() byline=featured_byline
                                featured=true wide=featured_wide hide_excerpt=featured_hide_excerpt />
                        }.into_any()).unwrap_or_else(|| view! {
                            <p class="text-sm text-muted-foreground">{featured_empty}</p>
                        }.into_any());
                        view! {
                            <div data-rustok-blog-editorial-source=slot lang=locale.clone()>
                                {content}
                                {(embedded_search == Some(slot)).then(|| view! {
                                    <EditorialSearch locale=locale.clone() index_href=index_href.clone()
                                        filtered_archive=None hide_unfiltered_archive=hide_unfiltered_archive />
                                })}
                            </div>
                        }
                    });
                    let latest_view = latest.map(|slot| {
                        let empty = page.latest.is_empty();
                        let posts = page.latest.into_iter().map(|post| view! {
                            <EditorialCard post locale=locale.clone() article_base=article_base.clone() index_href=index_href.clone() byline=latest_byline list=latest_list hide_excerpt=latest_hide_excerpt />
                        }).collect_view();
                        view! {
                            <div data-rustok-blog-editorial-source=slot lang=locale.clone()>
                                {(embedded_search == Some(slot)).then(|| view! {
                                    <EditorialSearch locale=locale.clone() index_href=index_href.clone()
                                        filtered_archive=filtered_archive.clone() hide_unfiltered_archive=hide_unfiltered_archive />
                                })}
                                {(embedded_search != Some(slot)).then(|| filtered_archive.map(|(href, kind)| view! {
                                    <div class="my-4">
                                        <EditorialArchiveLink locale=locale.clone() href kind />
                                    </div>
                                }))}
                                {if empty {
                                    view! { <p class="text-sm text-muted-foreground">{message}</p> }.into_any()
                                } else {
                                    let class = if latest_list {
                                        "grid gap-4"
                                    } else {
                                        "grid gap-5 sm:grid-cols-2 lg:grid-cols-3"
                                    };
                                    view! { <div class=class>{posts}</div> }.into_any()
                                }}
                            </div>
                        }
                    });
                    view! { {featured_view}{latest_view} }
                })
            }}
        </Suspense>
    }
}

#[component]
fn EditorialDirectory(
    marker: &'static str,
    locale: String,
    index_href: String,
    show_search: bool,
    hide_unfiltered_archive: bool,
    root_only: bool,
    limit: Option<usize>,
    published_only: bool,
) -> impl IntoView {
    view! {
        <Suspense fallback=|| ()>
            {move || {
                let locale = locale.clone();
                let index_href = index_href.clone();
                Suspend::new(async move {
                    let content = match transport::fetch_category_directory(&locale, root_only, published_only).await {
                        Ok(entries) if !entries.is_empty() => {
                            let items = entries.into_iter().take(limit.unwrap_or(usize::MAX)).map(|entry| {
                                let href = core::editorial::category_href(&index_href, &entry.id.to_string());
                                view! {
                                    <li lang=entry.effective_locale><a class="block rounded-xl border border-border bg-card px-4 py-3 font-medium hover:bg-muted" href=href>{entry.name}</a></li>
                                }
                            }).collect_view();
                            view! { <ul class="grid gap-3 sm:grid-cols-2 lg:grid-cols-3">{items}</ul> }.into_any()
                        }
                        Ok(_) => {
                            let empty = t(Some(&locale), "blog.editorial.categoriesEmpty", "No blog categories yet.");
                            view! { <p class="text-sm text-muted-foreground">{empty}</p> }.into_any()
                        }
                        Err(_) => {
                            let unavailable = t(Some(&locale), "blog.editorial.categoriesUnavailable", "Blog categories are temporarily unavailable.");
                            view! { <p class="text-sm text-muted-foreground">{unavailable}</p> }.into_any()
                        }
                    };
                    view! {
                        <div data-rustok-blog-editorial-source=marker lang=locale.clone()>
                            {content}
                            {show_search.then(|| view! {
                                <EditorialSearch locale=locale.clone() index_href=index_href.clone()
                                    filtered_archive=None hide_unfiltered_archive=hide_unfiltered_archive />
                            })}
                        </div>
                    }
                })
            }}
        </Suspense>
    }
}

#[component]
fn EditorialTags(
    marker: &'static str,
    locale: String,
    index_href: String,
    limit: usize,
) -> impl IntoView {
    view! {
        <Suspense fallback=|| ()>
            {move || {
                let locale = locale.clone();
                let index_href = index_href.clone();
                Suspend::new(async move {
                    let content = match transport::fetch_tag_directory(&locale).await {
                        Ok(tags) if !tags.is_empty() => {
                            let links = tags.into_iter().take(limit).map(|tag| {
                                let href = core::editorial::tag_href(&index_href, &tag.slug);
                                view! {
                                    <li lang=tag.effective_locale>
                                        <a href=href class="inline-flex rounded-full border border-border bg-card px-3 py-1.5 text-sm hover:bg-muted">
                                            {tag.name}
                                        </a>
                                    </li>
                                }
                            }).collect_view();
                            view! { <ul class="flex flex-wrap gap-2">{links}</ul> }.into_any()
                        }
                        Ok(_) => view! {
                            <p class="text-sm text-muted-foreground">
                                {t(Some(&locale), "blog.editorial.tagsEmpty", "No tags on published articles yet.")}
                            </p>
                        }.into_any(),
                        Err(_) => view! {
                            <p class="text-sm text-muted-foreground">
                                {t(Some(&locale), "blog.editorial.tagsUnavailable", "Blog tags are temporarily unavailable.")}
                            </p>
                        }.into_any(),
                    };
                    view! { <div data-rustok-blog-editorial-source=marker lang=locale>{content}</div> }
                })
            }}
        </Suspense>
    }
}

#[component]
fn EditorialRss(locale: String) -> impl IntoView {
    let help = t(
        Some(&locale),
        "blog.editorial.rssHelp",
        "Add the feed address to your RSS reader to receive new articles.",
    );
    let open = t(Some(&locale), "blog.editorial.rssOpen", "Open RSS feed");
    view! {
        <div class="flex flex-wrap items-center gap-3 rounded-2xl border border-border bg-card px-4 py-3">
            <p class="text-sm text-muted-foreground">{help}</p>
            <a href=core::feed_href(Some(&locale)) rel="alternate" type="application/rss+xml"
                class="rounded-xl border border-border px-3 py-2 text-sm font-medium hover:bg-muted">{open}</a>
        </div>
    }
}

#[component]
fn EditorialSearch(
    locale: String,
    index_href: String,
    filtered_archive: Option<(String, EditorialArchiveKind)>,
    #[prop(default = None)] category: Option<String>,
    #[prop(optional)] hide_unfiltered_archive: bool,
) -> impl IntoView {
    let label = t(
        Some(&locale),
        "blog.search.placeholder",
        "Search articles and tags...",
    );
    let search_label = t(Some(&locale), "blog.editorial.search", "Search");
    let (archive_href, kind) = category
        .as_deref()
        .map(|id| {
            (
                core::editorial::category_href(&index_href, id),
                EditorialArchiveKind::Category,
            )
        })
        .or(filtered_archive)
        .unwrap_or_else(|| {
            (
                core::editorial::archive_href(&index_href),
                EditorialArchiveKind::All,
            )
        });
    let value = RwSignal::new(String::new());
    view! {
        <div class="my-4 flex flex-wrap items-center justify-between gap-3">
            <form method="GET" action=index_href.clone() class="flex items-center gap-2">
                <input type="hidden" name="view" value="archive" />
                {category.map(|id| view! { <input type="hidden" name="category" value=id /> })}
                <label>
                    <span class="sr-only">{label.clone()}</span>
                    <Input r#type="search" name="q" value=value.read_only() set_value=value.write_only() placeholder=label />
                </label>
                <Button r#type="submit" variant=ButtonVariant::Outline size=Size::Sm>
                    {search_label}
                </Button>
            </form>
            {(!hide_unfiltered_archive || kind != EditorialArchiveKind::All).then(|| view! {
                <EditorialArchiveLink locale href=archive_href kind />
            })}
        </div>
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum EditorialArchiveKind {
    All,
    Category,
    Collection,
}

#[component]
fn EditorialArchiveLink(locale: String, href: String, kind: EditorialArchiveKind) -> impl IntoView {
    let label = match kind {
        EditorialArchiveKind::All => t(Some(&locale), "blog.layout.back", "Back to all articles"),
        EditorialArchiveKind::Category => t(
            Some(&locale),
            "blog.editorial.categoryArchive",
            "All articles in this category",
        ),
        EditorialArchiveKind::Collection => t(
            Some(&locale),
            "blog.editorial.collectionArchive",
            "All articles in this selection",
        ),
    };
    view! { <a class="text-sm font-medium text-primary hover:underline" href=href>{label}</a> }
}

#[component]
fn EditorialCard(
    post: BlogPostListItem,
    locale: String,
    article_base: String,
    index_href: String,
    byline: EditorialByline,
    #[prop(optional)] featured: bool,
    #[prop(optional)] wide: bool,
    #[prop(optional)] list: bool,
    #[prop(optional)] hide_excerpt: bool,
) -> impl IntoView {
    let has_thumbnail = post.featured_image_url.is_some();
    let has_cover = featured && has_thumbnail;
    let href = post
        .slug
        .as_deref()
        .filter(|slug| !slug.trim().is_empty())
        .map(|slug| core::module_href(&article_base, &core::percent_encode(slug)));
    let category_href = post
        .category_id
        .as_deref()
        .filter(|id| !id.is_empty())
        .map(|id| core::editorial::category_href(&index_href, id));
    let author = post
        .author_profile
        .filter(|_| byline.show_author)
        .map(|profile| profile.display_name)
        .filter(|name| !name.trim().is_empty());
    let publication_date = post
        .published_at
        .filter(|_| byline.show_date)
        .and_then(|date_time| {
            core::editorial::format_publication_date(&date_time, &locale)
                .map(|label| (date_time, label))
        });
    let cover = post.featured_image_url.map(|url| {
        let image = view! {
            <img src=url alt="" loading="lazy" class=if list {
                "aspect-video h-full w-full object-cover sm:aspect-auto"
            } else if wide {
                "aspect-video w-full object-cover md:aspect-[21/9]"
            } else {
                "aspect-video h-full w-full object-cover"
            } />
        };
        match href.clone() {
            Some(href) => view! {
                <a href=href aria-label=post.title.clone() lang=post.effective_locale.clone()
                    class="grid min-w-0 focus-visible:outline focus-visible:outline-2 focus-visible:-outline-offset-2 focus-visible:outline-primary">
                    {image}
                </a>
            }.into_any(),
            None => image.into_any(),
        }
    });
    view! {
        <article class=if has_cover && !wide {
            "overflow-hidden rounded-3xl border border-border bg-card md:grid md:grid-cols-2"
        } else if has_cover {
            "overflow-hidden rounded-3xl border border-border bg-card"
        } else if list && has_thumbnail {
            "overflow-hidden rounded-2xl border border-border bg-card sm:grid sm:grid-cols-[12rem_minmax(0,1fr)]"
        } else {
            "overflow-hidden rounded-2xl border border-border bg-card"
        }>
            {cover}
            <div class=if featured { "space-y-3 p-6 md:p-10" } else { "space-y-2 p-4" } lang=post.effective_locale>
                {post.category_name.map(|name| view! {
                    <p class="text-xs font-semibold uppercase tracking-wide text-primary">
                        {match category_href {
                            Some(href) => view! {
                                <a class="underline-offset-4 hover:underline focus-visible:underline" href=href>{name}</a>
                            }.into_any(),
                            None => name.into_any(),
                        }}
                    </p>
                })}
                <h3 class=if featured { "text-3xl font-bold tracking-tight" } else { "text-lg font-semibold" }>
                    {match href {
                        Some(href) => view! { <a class="hover:underline focus-visible:underline" href=href>{post.title}</a> }.into_any(),
                        None => post.title.into_any(),
                    }}
                </h3>
                {(author.is_some() || publication_date.is_some()).then(|| view! {
                    <div class="flex flex-wrap items-baseline gap-x-3 gap-y-1 text-xs text-muted-foreground">
                        {author.map(|name| view! { <span class="font-medium text-foreground">{name}</span> })}
                        {publication_date.map(|(date_time, label)| view! {
                            <time datetime=date_time lang=locale>{label}</time>
                        })}
                    </div>
                })}
                {post.excerpt.filter(|_| !hide_excerpt).map(|excerpt| view! {
                    <p class="line-clamp-3 text-sm leading-relaxed text-muted-foreground">{excerpt}</p>
                })}
            </div>
        </article>
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn standalone_archive_replaces_only_the_general_link_beside_search() {
        let render = |category: Option<String>, hide| {
            Owner::new().with(|| {
                view! {
                    <EditorialSearch locale="en".to_owned() index_href="/ru/stati".to_owned()
                        filtered_archive=None category=category hide_unfiltered_archive=hide />
                }
                .to_html()
            })
        };
        let ordinary = render(None, false);
        assert!(
            ordinary.contains(r#"href="/ru/stati?view=archive""#),
            "{ordinary}"
        );
        let standalone = render(None, true);
        assert!(
            !standalone.contains(r#"href="/ru/stati?view=archive""#),
            "{standalone}"
        );
        assert!(standalone.contains(r#"action="/ru/stati""#), "{standalone}");
        let scoped = render(Some("category".into()), true);
        assert!(
            scoped.contains(r#"href="/ru/stati?view=archive&amp;category=category""#),
            "{scoped}"
        );
        assert!(
            scoped.split('>').any(
                |tag| tag.contains(r#"name="category""#) && tag.contains(r#"value="category""#)
            ),
            "{scoped}"
        );
    }

    fn render_card(
        slug: Option<&str>,
        cover: Option<&str>,
        featured: bool,
        wide: bool,
        list: bool,
    ) -> String {
        let post = BlogPostListItem {
            id: "42".into(),
            title: "Article title".into(),
            effective_locale: "en".into(),
            slug: slug.map(str::to_owned),
            excerpt: None,
            status: "published".into(),
            published_at: None,
            tags: Vec::new(),
            featured_image_url: cover.map(str::to_owned),
            author_profile: None,
            category_id: Some("category-42".into()),
            category_name: Some("Topic".into()),
        };
        Owner::new().with(|| {
            view! {
                <EditorialCard post=post locale="ru".to_owned()
                    article_base="/ru/blog".to_owned() index_href="/ru/stati".to_owned()
                    byline=EditorialByline { show_author: false, show_date: false }
                    featured=featured wide=wide list=list />
            }
            .to_html()
        })
    }

    #[test]
    fn cover_opens_same_article_as_title_in_every_editorial_layout() {
        let article_href = r#"href="/ru/blog?slug=story%20slug""#;
        for (featured, wide, list) in [
            (true, false, false),
            (true, true, false),
            (false, false, false),
            (false, false, true),
        ] {
            let html = render_card(Some("story slug"), Some("/cover.jpg"), featured, wide, list);
            assert_eq!(html.matches(article_href).count(), 2, "{html}");
            let (cover_link, after) = html.split_once("</a>").expect("cover is the first link");
            assert!(cover_link.contains(article_href), "{cover_link}");
            assert!(
                cover_link.contains(r#"aria-label="Article title""#),
                "{cover_link}"
            );
            assert!(cover_link.contains(r#"lang="en""#), "{cover_link}");
            assert!(cover_link.contains("<img"), "{cover_link}");
            assert!(
                after.contains(r#"href="/ru/stati?view=archive&amp;category=category-42""#),
                "{after}"
            );
        }
    }

    #[test]
    fn editorial_card_has_no_empty_cover_link() {
        let no_cover = render_card(Some("story"), None, true, false, false);
        assert!(!no_cover.contains("<img"), "{no_cover}");
        assert!(!no_cover.contains("aria-label"), "{no_cover}");
        assert_eq!(no_cover.matches(r#"href="/ru/blog?slug=story""#).count(), 1);
        let no_slug = render_card(None, Some("/cover.jpg"), false, false, true);
        assert!(no_slug.contains("<img"), "{no_slug}");
        assert!(!no_slug.contains(r#"href="/ru/blog"#), "{no_slug}");
        assert!(!no_slug.contains("aria-label"), "{no_slug}");
    }
}
