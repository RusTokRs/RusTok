use crate::model::PublishedLanding;
use leptos::prelude::*;
use rustok_page_builder_storefront::StaticLandingStorefront;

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
    #[prop(optional_no_strip)] shop_catalog: Option<(AnyView, String)>,
) -> impl IntoView {
    let class = class.unwrap_or_else(|| PUBLISHED_LANDING_CLASS.to_string());
    view! {
        <StaticLandingStorefront
            html=landing.html
            css=landing.css
            content_locale=landing.locale
            class=class
            shop_catalog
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

/// Render the Pages-owned artifact, leaving the surrounding section owned by
/// its normal module. This is only a trusted document SSR read.
#[cfg(feature = "ssr")]
#[component]
pub fn PublishedStorefrontSectionHome(
    locale: String,
    section: rustok_pages::StorefrontSection,
    #[prop(optional_no_strip)] fallback: Option<ChildrenFn>,
) -> impl IntoView {
    let can_mount_shop_catalog = section == rustok_pages::StorefrontSection::Shop
        && use_context::<rustok_ui_core::UiCspNonce>().is_some();
    view! {
        <Suspense fallback=|| ()>
            {move || {
                let locale = locale.clone();
                let fallback = fallback.clone();
                Suspend::new(async move {
                    match crate::transport::read_published_storefront_section_home(&locale, section).await {
                        Ok(Some(landing)) => {
                            // This cheap prefilter only decides whether to read the Product
                            // preview. The existing browser bridge verifies the actual element.
                            let shop_catalog = (can_mount_shop_catalog
                                && rustok_page_builder_storefront::may_contain_shop_catalog_slot(&landing.html))
                                .then(|| fallback.as_ref().map(|render| (render(), locale.clone())))
                                .flatten();
                            view! { <PublishedLandingBody landing shop_catalog /> }.into_any()
                        }
                        Ok(None) => fallback.as_ref().map_or_else(|| ().into_any(), |render| render()),
                        Err(()) if fallback.is_some() => view! {
                            <div class="space-y-2">
                                <p role="alert" class="text-sm text-destructive">
                                    {crate::i18n::t(Some(&locale), "pages-section-load-error", "The published section could not be loaded.")}
                                </p>
                                <a href="" class="text-sm underline">
                                    {crate::i18n::t(Some(&locale), "pages-section-retry", "Try again")}
                                </a>
                            </div>
                        }.into_any(),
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
