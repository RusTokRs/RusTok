use crate::HostFormProviderEndpoints;
use fly::{
    FlyResult, GrapesJsCodec, materialize_component_actions_with_providers,
    materialize_internal_page_links, render_page, render_page_with_runtime_context_with_providers,
};
use rustok_page_builder_ports::render::{
    PageBuilderDocumentRenderingPort, PageBuilderRenderRequest, PageBuilderRenderResponse,
    PageBuilderRuntimeRenderRequest, PageBuilderRuntimeRenderResponse,
};
use serde_json::Value;

#[derive(Debug, Clone, Copy, Default)]
pub struct PageBuilderRenderer;

impl PageBuilderDocumentRenderingPort for PageBuilderRenderer {
    fn render(&self, request: PageBuilderRenderRequest) -> FlyResult<PageBuilderRenderResponse> {
        let document = GrapesJsCodec::decode_value(request.project_data)?;
        let linked = materialize_internal_page_links(&document, &Value::Null);
        let action = materialize_component_actions_with_providers(
            &linked.document,
            &Value::Null,
            Some(&HostFormProviderEndpoints),
        );
        let page = render_page(&action.document, &request.selection, &request.policy)?;
        Ok(PageBuilderRenderResponse { page })
    }

    fn render_runtime(
        &self,
        request: PageBuilderRuntimeRenderRequest,
    ) -> FlyResult<PageBuilderRuntimeRenderResponse> {
        let document = GrapesJsCodec::decode_value(request.project_data)?;
        let result = render_page_with_runtime_context_with_providers(
            &document,
            &request.selection,
            &request.policy,
            &request.context,
            &HostFormProviderEndpoints,
        )?;
        Ok(PageBuilderRuntimeRenderResponse { result })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use fly::{PageSelection, RenderPolicy};
    use rustok_page_builder_ports::locale::PageBuilderLocaleContext;
    use serde_json::json;

    #[test]
    fn render_api_decodes_selects_and_renders_project_data() {
        let renderer: &dyn PageBuilderDocumentRenderingPort = &PageBuilderRenderer;
        let response = renderer
            .render(PageBuilderRenderRequest {
                project_data: json!({
                    "pages": [{
                        "id": "home",
                        "flyPageMeta": { "title": "Home", "slug": "home" },
                        "component": {
                            "id": "root",
                            "type": "wrapper",
                            "components": [{
                                "id": "heading",
                                "type": "heading",
                                "tagName": "h1",
                                "content": "Hello"
                            }]
                        }
                    }]
                }),
                selection: PageSelection::Slug("home".to_string()),
                policy: RenderPolicy::default(),
            })
            .expect("render response");
        assert_eq!(response.page.page_id.as_deref(), Some("home"));
        assert!(response.page.html.contains("<h1"));
        assert!(response.document_html().contains("<title>Home</title>"));
    }

    #[test]
    fn runtime_api_materializes_conditions_and_repeaters() {
        let renderer: &dyn PageBuilderDocumentRenderingPort = &PageBuilderRenderer;
        let response = renderer
            .render_runtime(PageBuilderRuntimeRenderRequest {
                project_data: json!({
                    "pages": [{
                        "id": "home",
                        "component": {
                            "id": "root",
                            "type": "wrapper",
                            "components": [{
                                "id": "banner",
                                "type": "text",
                                "content": "Banner"
                            }, {
                                "id": "row",
                                "type": "text",
                                "content": "{{item.name}}"
                            }]
                        }
                    }],
                    "flyRuntimeConditions": [{
                        "id": "show-banner",
                        "component_id": "banner",
                        "path": "showBanner",
                        "operator": "truthy"
                    }],
                    "flyRuntimeRepeaters": [{
                        "id": "rows",
                        "component_id": "row",
                        "path": "items"
                    }]
                }),
                selection: PageSelection::First,
                policy: RenderPolicy::default(),
                context: json!({
                    "showBanner": false,
                    "items": [{ "name": "One" }, { "name": "Two" }]
                }),
            })
            .expect("runtime response");
        assert_eq!(response.result.hidden_components, 1);
        assert_eq!(response.result.repeated_nodes, 2);
        assert!(!response.result.page.html.contains("Banner"));
        assert!(response.result.page.html.contains("One"));
        assert!(response.result.page.html.contains("Two"));
    }

    #[test]
    fn localized_runtime_render_uses_project_translation_catalog() {
        let html = PageBuilderRenderer
            .render_localized_runtime_document_html(
                json!({
                    "pages": [{
                        "id": "home",
                        "component": {
                            "id": "root",
                            "type": "wrapper",
                            "components": [{
                                "id": "heading",
                                "type": "heading",
                                "tagName": "h1",
                                "content": "Static"
                            }]
                        }
                    }],
                    "flyTranslations": [{
                        "id": "hero_title",
                        "values": {
                            "en": "Welcome",
                            "ru": "Добро пожаловать"
                        },
                        "fallback_locale": "en"
                    }],
                    "flyRuntimeBindings": [{
                        "id": "heading-content",
                        "component_id": "heading",
                        "path": "translations.hero_title",
                        "target": "field",
                        "name": "content"
                    }]
                }),
                PageSelection::First,
                RenderPolicy::default(),
                json!({ "customer": { "name": "Ada" } }),
                &PageBuilderLocaleContext::new(Some("ru-RU"), ["en"]),
            )
            .expect("localized render");
        assert!(html.contains("Добро пожаловать"));
        assert!(!html.contains("Welcome"));
    }

    #[test]
    fn render_api_rejects_unknown_page_selection() {
        let error = PageBuilderRenderer
            .render(PageBuilderRenderRequest {
                project_data: json!({ "pages": [] }),
                selection: PageSelection::Id("missing".to_string()),
                policy: RenderPolicy::default(),
            })
            .expect_err("missing page");
        assert!(matches!(error, fly::FlyError::PageNotFound(_)));
    }
}
