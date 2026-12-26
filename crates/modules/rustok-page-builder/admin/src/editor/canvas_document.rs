#[cfg(test)]
use fly::render_page;
use fly::{
    PageSelection, ProjectDocument, RenderPolicy, RenderedPage, render_page_with_runtime_context,
};
use fly_leptos::FLY_IFRAME_PROTOCOL;
use rustok_page_builder_ports::forum_workspace_slot::{
    FORUM_WORKSPACE_ATTRIBUTE, ForumSlotPlacement, ForumWorkspaceSlot,
};
use serde_json::Value;

const CANVAS_SCRIPT: &str = include_str!("canvas_runtime.js");
const CANVAS_MAX_GEOMETRY_COMPONENTS: usize = 4096;

#[cfg(test)]
pub fn render_canvas_srcdoc(document: &ProjectDocument, instance_id: &str) -> String {
    let rendered = render_page(document, &PageSelection::First, &canvas_render_policy());
    render_srcdoc(rendered, instance_id, 0, 0, None, None)
}

pub fn render_canvas_srcdoc_with_context(
    document: &ProjectDocument,
    instance_id: &str,
    context: &Value,
    csp_nonce: Option<&str>,
    ui_locale: Option<&str>,
) -> String {
    match render_page_with_runtime_context(
        document,
        &PageSelection::First,
        &canvas_render_policy(),
        context,
    ) {
        Ok(result) => render_srcdoc(
            Ok(result.page),
            instance_id,
            result.diagnostics.len(),
            result.repeated_nodes,
            csp_nonce,
            ui_locale,
        ),
        Err(error) => render_srcdoc(Err(error), instance_id, 0, 0, csp_nonce, ui_locale),
    }
}

fn canvas_render_policy() -> RenderPolicy {
    RenderPolicy {
        instrument_components: true,
        emit_style_hooks: true,
        ..RenderPolicy::default()
    }
}

fn render_srcdoc(
    rendered: fly::FlyResult<RenderedPage>,
    instance_id: &str,
    runtime_diagnostics: usize,
    repeated_nodes: usize,
    csp_nonce: Option<&str>,
    ui_locale: Option<&str>,
) -> String {
    let (head, canvas, project_styles) = match rendered {
        Ok(rendered) => (rendered.head.render_html(), rendered.html, rendered.css),
        Err(error) => (
            String::new(),
            format!(
                "<div class=\"fly-empty\">{}</div>",
                escape_html(&error.to_string())
            ),
            String::new(),
        ),
    };

    let protocol =
        serde_json::to_string(FLY_IFRAME_PROTOCOL).unwrap_or_else(|_| "\"fly_iframe\"".to_string());
    let instance =
        serde_json::to_string(instance_id).unwrap_or_else(|_| "\"fly-canvas\"".to_string());
    let geometry_limit = CANVAS_MAX_GEOMETRY_COMPONENTS.to_string();
    let script = CANVAS_SCRIPT
        .replace("__FLY_PROTOCOL__", &protocol)
        .replace("__FLY_INSTANCE__", &instance)
        .replace("__FLY_MAX_GEOMETRY_COMPONENTS__", &geometry_limit);
    // A `srcdoc` document inherits the policy of the document that embeds it. Under a host policy
    // that names a nonce, the `'unsafe-inline'` of the `<meta>` policy below is not enough: the
    // browser drops the canvas stylesheet and the canvas runtime unless they carry that nonce.
    let nonce_attribute = csp_nonce
        .map(|nonce| format!(" nonce=\"{}\"", nonce))
        .unwrap_or_default();

    format!(
        "<!doctype html><html><head><meta charset=\"utf-8\"><meta http-equiv=\"Content-Security-Policy\" content=\"default-src 'none'; script-src 'unsafe-inline'; style-src 'unsafe-inline'; img-src data: https: http:; media-src data: https: http:; font-src data: https: http:;\"><meta name=\"viewport\" content=\"width=device-width, initial-scale=1\">{head}<style{nonce_attribute}>{}{}{}</style></head><body data-runtime-diagnostics=\"{runtime_diagnostics}\" data-repeated-nodes=\"{repeated_nodes}\"><main id=\"fly-canvas-root\">{canvas}</main><script{nonce_attribute}>{script}</script></body></html>",
        canvas_styles(),
        forum_canvas_styles(&canvas, ui_locale),
        project_styles,
    )
}

fn escape_html(value: &str) -> String {
    value
        .replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('>', "&gt;")
        .replace('"', "&quot;")
        .replace('\'', "&#39;")
}

fn canvas_styles() -> &'static str {
    r#"html{box-sizing:border-box;background:#fff;color:#111827;font-family:Inter,ui-sans-serif,system-ui,sans-serif}*,*:before,*:after{box-sizing:inherit}body{margin:0;min-height:100vh}#fly-canvas-root{min-height:100vh}[data-fly-component-id]{position:relative;min-height:20px;outline:1px solid transparent;outline-offset:2px}[data-fly-component-id]:hover{outline-color:rgba(59,130,246,.45)}[data-fly-locked="true"]{outline:1px dashed #cbd5e1!important;position:relative}[data-fly-locked="true"]::before{content:"🔒 Layout (" attr(data-fly-layout-slot) ")";position:absolute;top:2px;right:6px;font-size:10px;font-weight:600;color:#64748b;background:rgba(241,245,249,.9);padding:1px 6px;border-radius:4px;pointer-events:none;z-index:10}img,video{max-width:100%}input,textarea,select,button{font:inherit}.fly-empty{display:grid;min-height:320px;place-items:center;border:1px dashed #94a3b8;border-radius:12px;color:#64748b}"#
}

/// The artifact has no placeholder children. The isolated authoring canvas
/// paints its own labels over true empty slots; public HTML stays untouched.
fn forum_canvas_styles(canvas: &str, locale: Option<&str>) -> String {
    let mut styles = String::new();
    let hint = crate::i18n::t(
        locale,
        "page_builder.forumPreview.liveHint",
        "Live forum data appears after publication",
    );
    for slot in ForumWorkspaceSlot::ALL {
        let marker = format!(r#"{FORUM_WORKSPACE_ATTRIBUTE}="{}""#, slot.marker());
        if !canvas.contains(&marker) {
            continue;
        }
        let message = match slot {
            ForumWorkspaceSlot::Workspace => "page_builder.forumPreview.workspace",
            ForumWorkspaceSlot::Categories => "page_builder.forumPreview.categories",
            ForumWorkspaceSlot::Topics => "page_builder.forumPreview.topics",
            ForumWorkspaceSlot::Opening => "page_builder.forumPreview.opening",
            ForumWorkspaceSlot::Replies => "page_builder.forumPreview.replies",
            ForumWorkspaceSlot::Outline => "page_builder.forumPreview.outline",
            ForumWorkspaceSlot::Tags => "page_builder.forumPreview.tags",
            ForumWorkspaceSlot::Composer => "page_builder.forumPreview.composer",
            ForumWorkspaceSlot::Breadcrumbs => "page_builder.forumPreview.breadcrumbs",
            ForumWorkspaceSlot::Actions => "page_builder.forumPreview.actions",
            ForumWorkspaceSlot::NewTopic => "page_builder.forumPreview.newTopic",
            ForumWorkspaceSlot::ListingHeader => "page_builder.forumPreview.listingHeader",
            ForumWorkspaceSlot::FeedFilters => "page_builder.forumPreview.feedFilters",
            ForumWorkspaceSlot::RelatedTopics => "page_builder.forumPreview.relatedTopics",
        };
        let title = crate::i18n::t(locale, message, slot.default_title());
        let (placement_message, fallback) = match slot.placement() {
            ForumSlotPlacement::AnyForumPage => {
                ("page_builder.forumPreview.anyForumPage", "Any Forum page")
            }
            ForumSlotPlacement::Listing => {
                ("page_builder.forumPreview.listing", "Forum home / category")
            }
            ForumSlotPlacement::Topic => ("page_builder.forumPreview.topic", "Topic page"),
        };
        let placement = crate::i18n::t(locale, placement_message, fallback);
        let hint = format!("{placement} · {hint}");
        let height = match slot {
            ForumWorkspaceSlot::Tags
            | ForumWorkspaceSlot::Breadcrumbs
            | ForumWorkspaceSlot::Actions => "64px",
            ForumWorkspaceSlot::Outline => "88px",
            _ => "112px",
        };
        let selector = format!(
            r#"#fly-canvas-root [data-fly-component-id][{marker}]:not([data-fly-locked="true"]):empty"#
        );
        // The same escaping is used by the Fly renderer for CSS strings embedded
        // in HTML. Translations are text, never stylesheet syntax.
        styles.push_str(&format!(
            r#"{selector}{{display:flex;flex-direction:column;justify-content:center;align-items:center;gap:4px;min-height:{height};padding:12px;text-align:center;border:1px dashed #64748b;border-radius:12px;background:#f8fafc;color:#1e293b}}{selector}::before{{content:"{}";font-size:14px;font-weight:600;pointer-events:none}}{selector}::after{{content:"{}";font-size:12px;color:#475569;pointer-events:none}}"#,
            fly::escape_css_attribute(&title),
            fly::escape_css_attribute(&hint),
        ));
    }
    styles
}

#[cfg(test)]
mod tests {
    use super::*;
    use fly::GrapesJsCodec;
    use rustok_ui_core::UiCspNonce;
    use serde_json::json;

    #[test]
    fn renderer_instruments_components_and_escapes_script_content() {
        let document = GrapesJsCodec::decode_value(json!({
            "pages": [{
                "id": "home",
                "component": {
                    "id": "root",
                    "type": "wrapper",
                    "components": [{
                        "id": "hero",
                        "type": "section",
                        "components": ["<script>alert(1)</script>Hello"]
                    }]
                }
            }]
        }))
        .expect("decode");
        let html = render_canvas_srcdoc(&document, "canvas-home");
        assert!(html.contains("data-fly-component-id=\"hero\""));
        assert!(!html.contains("<script>alert(1)</script>"));
        assert!(html.contains("geometry_snapshot"));
        assert!(html.contains("setTimeout(announce, 100)"));
        assert!(html.contains("const configuredGeometryLimit = 4096"));
        assert!(html.contains("geometry_components"));
        assert!(!html.contains("__FLY_MAX_GEOMETRY_COMPONENTS__"));
        assert!(html.contains("canvas-home"));
    }

    #[test]
    fn runtime_renderer_materializes_conditions_and_repeaters() {
        let document = GrapesJsCodec::decode_value(json!({
            "pages": [{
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
        }))
        .expect("decode");
        let html = render_canvas_srcdoc_with_context(
            &document,
            "canvas-home",
            &json!({
                "showBanner": false,
                "items": [{ "name": "One" }, { "name": "Two" }]
            }),
            None,
            None,
        );
        assert!(!html.contains("Banner"));
        assert!(html.contains("One"));
        assert!(html.contains("Two"));
        assert!(html.contains("data-repeated-nodes=\"2\""));
    }

    #[test]
    fn forum_canvas_labels_are_localized_and_not_published_content() {
        let document = GrapesJsCodec::decode_value(json!({
            "pages": [{
                "component": {
                    "id": "root",
                    "type": "wrapper",
                    "components": [{
                        "id": "forum-tags",
                        "type": "container",
                        "attributes": { "data-rustok-forum-workspace": "tags-v1" }
                    }]
                }
            }]
        }))
        .unwrap();
        let canvas = render_canvas_srcdoc_with_context(
            &document,
            "forum-editor",
            &json!({}),
            None,
            Some("ru"),
        );
        assert!(canvas.contains(&fly::escape_css_attribute("Теги темы форума")));
        assert!(canvas.contains(&fly::escape_css_attribute("Страница темы")));
        assert!(!canvas.contains(&fly::escape_css_attribute("Главная / категория форума")));
        assert!(canvas.contains(
            r#"[data-rustok-forum-workspace="tags-v1"]:not([data-fly-locked="true"]):empty::before"#
        ));
        assert!(!canvas.contains("[data-rustok-forum-workspace=\"topics-v1\"]"));

        let published =
            render_page(&document, &PageSelection::First, &RenderPolicy::default()).unwrap();
        assert!(
            published
                .html
                .contains("data-rustok-forum-workspace=\"tags-v1\"></div>")
        );
        assert!(!published.html.contains("Теги темы форума"));
        assert!(!published.html.contains("Страница темы"));
        assert!(!published.css.contains("data-rustok-forum-workspace"));
        assert!(forum_canvas_styles("<div></div>", Some("ru")).is_empty());
        let all_surfaces = forum_canvas_styles(
            concat!(
                r#"<div data-rustok-forum-workspace="v1"></div>"#,
                r#"<div data-rustok-forum-workspace="topics-v1"></div>"#,
                r#"<div data-rustok-forum-workspace="replies-v1"></div>"#,
            ),
            Some("en"),
        );
        for placement in ["Any Forum page", "Forum home / category", "Topic page"] {
            assert!(all_surfaces.contains(&fly::escape_css_attribute(placement)));
        }
    }

    #[test]
    fn renderer_rejects_event_attributes_and_javascript_urls() {
        let document = GrapesJsCodec::decode_value(json!({
            "pages": [{
                "component": {
                    "id": "root",
                    "type": "link",
                    "attributes": {
                        "onclick": "alert(1)",
                        "href": "javascript:alert(1)"
                    }
                }
            }]
        }))
        .expect("decode");
        let html = render_canvas_srcdoc(&document, "canvas-home");
        assert!(!html.contains("onclick="));
        assert!(!html.contains("href=\"javascript:"));
    }

    #[test]
    fn renderer_applies_component_media_rules_from_shared_renderer() {
        let document = GrapesJsCodec::decode_value(json!({
            "styles": [{
                "selectors": [{ "name": "hero", "type": 2 }],
                "style": { "padding": "24px" },
                "atRuleType": "media",
                "mediaText": "(max-width: 767px)",
                "flyComponentId": "hero"
            }],
            "pages": [{
                "component": {
                    "id": "root",
                    "type": "wrapper",
                    "components": [{ "id": "hero", "type": "section" }]
                }
            }]
        }))
        .expect("decode");
        let html = render_canvas_srcdoc(&document, "canvas-home");
        assert!(html.contains("@media (max-width: 767px)"));
        assert!(html.contains("[data-fly-style-id=\"hero\"]{padding:24px}"));
    }

    #[test]
    fn canvas_document_carries_the_host_nonce_on_its_inline_elements() {
        let document = GrapesJsCodec::decode_value(json!({
            "pages": [{
                "id": "home",
                "component": { "id": "root", "type": "wrapper", "components": [] }
            }]
        }))
        .expect("decode");
        let nonce = UiCspNonce::new("0f3a9c").expect("nonce");

        let html = render_canvas_srcdoc_with_context(
            &document,
            "canvas-home",
            &json!({}),
            Some(nonce.as_str()),
            None,
        );
        assert!(html.contains("<style nonce=\"0f3a9c\">"));
        assert!(html.contains("<script nonce=\"0f3a9c\">"));
        assert_eq!(html.matches(" nonce=\"").count(), 2);

        let without_host_policy =
            render_canvas_srcdoc_with_context(&document, "canvas-home", &json!({}), None, None);
        assert!(without_host_policy.contains("<style>"));
        assert!(without_host_policy.contains("<script>"));
        assert!(!without_host_policy.contains(" nonce=\""));
    }
}
