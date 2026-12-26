use crate::LandingBridgeFeedback;
use fly::{
    GrapesJsCodec, LocalizedPageRouteResolution, RenderPolicy, RuntimeRenderResult,
    render_page_with_runtime_context_with_providers, resolve_localized_page_route,
};
use leptos::prelude::*;
use rustok_page_builder::HostFormProviderEndpoints;
use rustok_page_builder_ports::locale::PageBuilderLocaleContext;
use serde::{Deserialize, Serialize};
use serde_json::{Map, Value};

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct StorefrontLocalizedRouteOutput {
    pub route: LocalizedPageRouteResolution,
    pub result: RuntimeRenderResult,
}

impl StorefrontLocalizedRouteOutput {
    pub fn document_html(&self) -> String {
        self.result.document_html()
    }

    pub fn canonical_redirect_needed(&self) -> bool {
        self.route.canonical_redirect_needed()
    }
}

pub fn render_storefront_localized_slug(
    project_data: Value,
    requested_slug: &str,
    mut policy: RenderPolicy,
    context: Value,
) -> fly::FlyResult<StorefrontLocalizedRouteOutput> {
    policy.instrument_components = false;
    let document = GrapesJsCodec::decode_value(project_data)?;
    let route = resolve_localized_page_route(&document, requested_slug, &context)?;
    // Host-served provider forms are lowered to their intake endpoints here; Fly itself only
    // materializes the `data-fly-form-provider` marker.
    let result = render_page_with_runtime_context_with_providers(
        &document,
        &route.selection(),
        &policy,
        &route.context,
        &HostFormProviderEndpoints,
    )?;
    Ok(StorefrontLocalizedRouteOutput { route, result })
}

pub fn render_storefront_localized_request(
    project_data: Value,
    requested_slug: &str,
    policy: RenderPolicy,
    business_context: Value,
    locale: &PageBuilderLocaleContext,
) -> fly::FlyResult<StorefrontLocalizedRouteOutput> {
    render_storefront_localized_slug(
        project_data,
        requested_slug,
        policy,
        locale.apply_to_context(&business_context),
    )
}

/// Renders a locale-aware slug through the same Fly runtime used by the public storefront.
///
/// The component exposes route resolution metadata as data attributes so an SSR host can issue a
/// canonical redirect before sending the final response. The body HTML remains sanitizer-owned.
#[component]
pub fn LocalizedPageBuilderStorefront(
    project_data: Value,
    requested_slug: String,
    #[prop(optional)] policy: Option<RenderPolicy>,
    #[prop(optional)] context: Option<Value>,
    #[prop(optional)] class: Option<String>,
) -> impl IntoView {
    let policy = policy.unwrap_or_default();
    let context = context.unwrap_or_else(|| Value::Object(Map::new()));
    let class = class.unwrap_or_else(|| "rustok-page-builder-storefront".to_string());
    match render_storefront_localized_slug(project_data, &requested_slug, policy, context) {
        Ok(output) => {
            let diagnostic_count = output.result.diagnostics.len();
            let repeated_nodes = output.result.repeated_nodes;
            let page = output.result.page;
            let page_id = page.page_id.unwrap_or_default();
            let canonical_redirect = output.route.canonical_redirect_needed();
            let matched_locale = output.route.matched_locale.unwrap_or_default();
            let canonical_slug = output.route.canonical_slug;
            let scoped_css = crate::storefront_scoped_css(&page.css);
            let html = page.html;
            let has_actions = html.contains("data-fly-action");
            let style_nonce = crate::storefront_csp_nonce();
            let runtime_nonce = style_nonce.clone();
            let bridge_nonce = style_nonce.clone();
            view! {
                <section
                    class=class
                    data-rustok-page-builder-storefront="true"
                    data-fly-localized-route="true"
                    data-page-id=page_id
                    data-matched-locale=matched_locale
                    data-canonical-slug=canonical_slug
                    data-canonical-redirect=canonical_redirect
                    data-runtime-diagnostics=diagnostic_count
                    data-repeated-nodes=repeated_nodes
                >
                    <style data-fly-project-styles="true" nonce=style_nonce>{scoped_css}</style>
                    <div data-fly-page-body="true" inner_html=html></div>
                    <LandingBridgeFeedback />
                    {has_actions.then(|| view! {
                        <script data-fly-actions="true" nonce=runtime_nonce inner_html=fly_browser::FLY_ACTIONS_JS></script>
                    })}
                    <script data-fly-storefront-bridge="true" nonce=bridge_nonce inner_html=crate::FLY_STOREFRONT_BRIDGE_JS></script>
                </section>
            }
            .into_any()
        }
        Err(error) => view! {
            <section
                class=class
                data-rustok-page-builder-storefront="true"
                data-fly-localized-route="true"
                data-render-error="true"
                role="alert"
            >
                <p>{error.to_string()}</p>
            </section>
        }
        .into_any(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn project() -> Value {
        json!({
            "flyLocales": {
                "default_locale": "en",
                "supported_locales": ["en", "ru"],
                "fallback_locales": ["en"]
            },
            "flyTranslations": [{
                "id": "hero",
                "values": { "en": "Welcome", "ru": "Добро пожаловать" }
            }],
            "pages": [{
                "id": "home",
                "flyPageMeta": {
                    "slug": { "$localized": { "en": "home", "ru": "glavnaya" } },
                    "title": { "$localized": { "en": "Home", "ru": "Главная" } }
                },
                "component": {
                    "id": "root",
                    "type": "wrapper",
                    "components": [{
                        "id": "heading",
                        "type": "heading",
                        "content": "Static"
                    }]
                }
            }],
            "flyRuntimeBindings": [{
                "id": "heading-content",
                "component_id": "heading",
                "path": "translations.hero",
                "target": "field",
                "name": "content"
            }]
        })
    }

    #[test]
    fn localized_slug_renders_body_and_head_with_matched_locale() {
        let output = render_storefront_localized_slug(
            project(),
            "glavnaya",
            RenderPolicy::default(),
            json!({ "$locale": "ru-RU" }),
        )
        .expect("localized storefront route");
        assert_eq!(output.route.matched_locale.as_deref(), Some("ru"));
        assert_eq!(output.route.canonical_slug, "glavnaya");
        assert_eq!(
            output.result.page.metadata.title.as_deref(),
            Some("Главная")
        );
        assert!(output.result.page.html.contains("Добро пожаловать"));
        assert!(output.document_html().contains("<title>Главная</title>"));
    }

    #[test]
    fn request_locale_context_preserves_business_data() {
        let locale = PageBuilderLocaleContext::new(Some("ru-RU"), ["en"]);
        let output = render_storefront_localized_request(
            project(),
            "glavnaya",
            RenderPolicy::default(),
            json!({ "customer": { "name": "Ada" } }),
            &locale,
        )
        .expect("localized storefront request");
        assert_eq!(output.route.context["customer"]["name"], "Ada");
        assert_eq!(output.route.context["$locale"], "ru");
    }
}
