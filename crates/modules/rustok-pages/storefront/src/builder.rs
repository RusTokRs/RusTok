use crate::model::PublishedLanding;
use leptos::prelude::*;
use rustok_page_builder_storefront::{ShopCatalogSources, StaticLandingStorefront};

const PUBLISHED_LANDING_CLASS: &str = "rustok-pages-storefront__builder-body";

/// Renders the published landing of a page inline, without an iframe.
///
/// The markup and stylesheet come from the published landing artifact, so they are the output
/// of the reviewed publish. `StaticLandingStorefront` scopes the stylesheet to the landing
/// element and attaches the Fly action runtime when the markup uses it.
#[component]
pub fn PublishedLandingBody(
    landing: PublishedLanding,
    #[prop(optional)] class: Option<String>,
    #[prop(optional_no_strip)] shop_catalog: Option<ShopCatalogSources>,
    #[prop(optional_no_strip)] blog_editorial: Option<AnyView>,
    #[prop(optional_no_strip)] forum_workspace: Option<AnyView>,
    #[prop(default = false)] forum_categories_enabled: bool,
    #[prop(default = false)] forum_topics_enabled: bool,
    #[prop(default = false)] forum_opening_enabled: bool,
    #[prop(default = false)] forum_replies_enabled: bool,
    #[prop(default = false)] forum_outline_enabled: bool,
    #[prop(default = false)] forum_tags_enabled: bool,
    #[prop(default = false)] forum_composer_enabled: bool,
    #[prop(default = false)] forum_breadcrumbs_enabled: bool,
    #[prop(default = false)] forum_actions_enabled: bool,
    #[prop(default = false)] forum_new_topic_enabled: bool,
    #[prop(default = false)] forum_listing_header_enabled: bool,
    #[prop(default = false)] forum_feed_filters_enabled: bool,
    #[prop(default = false)] forum_related_topics_enabled: bool,
) -> impl IntoView {
    let class = class.unwrap_or_else(|| PUBLISHED_LANDING_CLASS.to_string());
    view! {
        <StaticLandingStorefront
            html=landing.html
            css=landing.css
            content_locale=landing.locale
            class=class
            shop_catalog
            blog_editorial
            forum_workspace
            forum_categories_enabled
            forum_topics_enabled
            forum_opening_enabled
            forum_replies_enabled
            forum_outline_enabled
            forum_tags_enabled
            forum_composer_enabled
            forum_breadcrumbs_enabled
            forum_actions_enabled
            forum_new_topic_enabled
            forum_listing_header_enabled
            forum_feed_filters_enabled
            forum_related_topics_enabled
        />
    }
}

/// Optional document decoration resolved and rendered directly on the hosted SSR path.
#[cfg(feature = "ssr")]
#[component]
pub fn PublishedStorefrontCategoryLayout(locale: String) -> impl IntoView {
    view! {
        <Suspense fallback=|| ()>
            {move || {
                let locale = locale.clone();
                Suspend::new(async move {
                    crate::transport::read_published_storefront_category_layout(&locale)
                        .await
                        .map(|landing| view! { <PublishedLandingBody landing=landing /> })
                })
            }}
        </Suspense>
    }
}

#[cfg(feature = "ssr")]
pub use rustok_page_builder_storefront::{
    BlogEditorialPlan, BlogEditorialSlot, ForumWorkspacePlan, ShopCatalogRequest, ShopCatalogSlot,
};

#[cfg(feature = "ssr")]
pub type ForumWorkspaceRenderer =
    std::sync::Arc<dyn Fn(ForumWorkspacePlan) -> AnyView + Send + Sync>;

#[cfg(feature = "ssr")]
pub type BlogEditorialSlotRenderer =
    std::sync::Arc<dyn Fn(BlogEditorialPlan) -> AnyView + Send + Sync>;

#[cfg(feature = "ssr")]
pub type ShopCatalogSlotRenderer = std::sync::Arc<
    dyn Fn(Vec<ShopCatalogRequest>) -> Vec<(ShopCatalogRequest, AnyView)> + Send + Sync,
>;

/// Render the Pages-owned artifact, leaving the surrounding section owned by
/// its normal module. This is only a trusted document SSR read.
#[cfg(feature = "ssr")]
#[component]
pub fn PublishedStorefrontSectionHome(
    locale: String,
    section: rustok_pages::StorefrontSection,
    #[prop(optional_no_strip)] fallback: Option<ChildrenFn>,
    #[prop(optional_no_strip)] shop_slot: Option<ShopCatalogSlotRenderer>,
    #[prop(optional_no_strip)] blog_slot: Option<BlogEditorialSlotRenderer>,
    #[prop(optional_no_strip)] forum_slot: Option<ForumWorkspaceRenderer>,
) -> impl IntoView {
    let can_mount_shop_catalog = section == rustok_pages::StorefrontSection::Shop
        && use_context::<rustok_ui_core::UiCspNonce>().is_some();
    let is_forum = matches!(
        section,
        rustok_pages::StorefrontSection::Forum
            | rustok_pages::StorefrontSection::ForumCategory
            | rustok_pages::StorefrontSection::ForumTopic
    );
    view! {
        <Suspense fallback=|| ()>
            {move || {
                let locale = locale.clone();
                let fallback = fallback.clone();
                let shop_slot = shop_slot.clone();
                let blog_slot = blog_slot.clone();
                let forum_slot = forum_slot.clone();
                Suspend::new(async move {
                    match crate::transport::read_published_storefront_section_home(&locale, section).await {
                        Ok(Some(landing)) => {
                            let shop_catalog = shop_slot.as_ref().filter(|_| can_mount_shop_catalog)
                                .and_then(|render| {
                                    let requests = rustok_page_builder_storefront::discover_shop_catalog_sources(&landing.html);
                                    (!requests.is_empty()).then(|| ShopCatalogSources {
                                        locale: locale.clone(),
                                        sections: render(requests),
                                    })
                                });
                            let blog_editorial = blog_slot.as_ref()
                                .filter(|_| section == rustok_pages::StorefrontSection::Blog)
                                .and_then(|render| {
                                    let plan = rustok_page_builder_storefront::discover_blog_editorial_slots(&landing.html);
                                    (!plan.slots.is_empty()).then(|| render(plan))
                                });
                            // Preserve generic Blog decorations followed by the archive;
                            // an editorial artifact with live slots owns its overview.
                            let mut plan = rustok_page_builder_storefront::discover_forum_workspace_slots(&landing.html);
                            if section == rustok_pages::StorefrontSection::ForumTopic {
                                plan.categories = false;
                                plan.topics = false;
                                plan.new_topic = false;
                                plan.listing_header = false;
                                plan.feed_filters = false;
                            } else {
                                plan.opening = false;
                                plan.replies = false;
                                plan.outline = false;
                                plan.tags = false;
                                plan.composer = false;
                                plan.actions = false;
                                plan.related_topics = false;
                            }
                            let forum_workspace = if is_forum && plan.any() {
                                forum_slot.as_ref().map(|render| {
                                    let body = render(plan);
                                    view! { <div lang=locale.clone()>{body}</div> }.into_any()
                                })
                            } else {
                                None
                            };
                            let archive = if (blog_slot.is_some() && blog_editorial.is_none())
                                || (is_forum && forum_workspace.is_none())
                            {
                                fallback.as_ref().map(|render| render())
                            } else {
                                None
                            };
                            view! {
                                <PublishedLandingBody landing shop_catalog blog_editorial forum_workspace
                                    forum_categories_enabled=plan.categories forum_topics_enabled=plan.topics
                                    forum_opening_enabled=plan.opening forum_replies_enabled=plan.replies forum_outline_enabled=plan.outline
                                    forum_tags_enabled=plan.tags forum_composer_enabled=plan.composer
                                    forum_breadcrumbs_enabled=plan.breadcrumbs forum_actions_enabled=plan.actions
                                    forum_new_topic_enabled=plan.new_topic forum_listing_header_enabled=plan.listing_header forum_feed_filters_enabled=plan.feed_filters
                                    forum_related_topics_enabled=plan.related_topics />
                                {archive}
                            }.into_any()
                        }
                        Ok(None) => fallback.as_ref().map_or_else(|| ().into_any(), |render| render()),
                        Err(()) if fallback.is_some() => {
                            let archive = if is_forum || section == rustok_pages::StorefrontSection::Blog {
                                fallback.as_ref().map(|render| render())
                            } else {
                                None
                            };
                            view! {
                                <div class="space-y-2">
                                    <p role="alert" class="text-sm text-destructive">
                                        {crate::i18n::t(Some(&locale), "pages-section-load-error", "The published section could not be loaded.")}
                                    </p>
                                    <a href="" class="text-sm underline">
                                        {crate::i18n::t(Some(&locale), "pages-section-retry", "Try again")}
                                    </a>
                                </div>
                                {archive}
                            }.into_any()
                        },
                        Err(()) => ().into_any(),
                    }
                })
            }}
        </Suspense>
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn published_landing_body_constructs_view() {
        let landing = PublishedLanding {
            locale: "en".to_string(),
            html: "<h1>Landing</h1>".to_string(),
            css: "h1 { color: red; }".to_string(),
            artifact_hash: "hash".to_string(),
        };
        let _view = view! { <PublishedLandingBody landing=landing /> };
    }

    #[cfg(feature = "ssr")]
    #[test]
    fn published_landing_marks_the_artifact_language_not_the_shell_language() {
        use rustok_ui_core::UiRouteContext;

        let html = Owner::new().with(|| {
            provide_context(UiRouteContext {
                locale: Some("fr".to_string()),
                ..UiRouteContext::default()
            });
            let landing = PublishedLanding {
                locale: "en".to_string(),
                html: "<h1>Fallback content</h1>".to_string(),
                css: String::new(),
                artifact_hash: "hash".to_string(),
            };
            view! { <PublishedLandingBody landing=landing /> }.to_html()
        });

        let (_, after_marker) = html
            .split_once("data-fly-page-body=\"true\"")
            .expect("landing scope root");
        let (attributes, body) = after_marker.split_once('>').expect("landing opening tag");
        assert!(attributes.contains("lang=\"en\""), "{html}");
        assert!(body.starts_with("<h1>Fallback content</h1>"), "{html}");
    }
}
