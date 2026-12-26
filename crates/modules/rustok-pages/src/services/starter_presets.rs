#[cfg(test)]
use fly::UniqueIdGenerator;
use fly::{DocumentKind, GrapesJsCodec, ProjectDocument};
use serde_json::{Value, json};

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PageStarterDescriptor {
    pub id: String,
    pub title: String,
    pub description: String,
    pub category: String,
    pub template_key: String,
}

fn page_starters() -> Vec<PageStarterDescriptor> {
    vec![
        PageStarterDescriptor {
            id: "blank".to_string(),
            title: "Start Blank".to_string(),
            description: "Start with an empty canvas and build custom sections from scratch.".to_string(),
            category: "general".to_string(),
            template_key: "default".to_string(),
        },
        PageStarterDescriptor {
            id: "saas_landing".to_string(),
            title: "SaaS Landing Page".to_string(),
            description: "Complete modern product landing with hero, features grid, pricing table, FAQ accordion, and CTA.".to_string(),
            category: "landing".to_string(),
            template_key: "default".to_string(),
        },
        PageStarterDescriptor {
            id: "ecommerce_showcase".to_string(),
            title: "Product Showcase".to_string(),
            description: "Editable store landing with a hero, a link to the catalog, and a live catalog block for published Shop homepages.".to_string(),
            category: "ecommerce".to_string(),
            template_key: "default".to_string(),
        },
        PageStarterDescriptor {
            id: "editorial_blog".to_string(),
            title: "Editorial Blog".to_string(),
            description: "Blog homepage with movable featured story, categories, and recent articles sections.".to_string(),
            category: "blog".to_string(),
            template_key: "default".to_string(),
        },
        PageStarterDescriptor {
            id: "forum_home".to_string(),
            title: "Forum Homepage".to_string(),
            description: "Movable forum category directory, topic feed and discussion workspace.".to_string(),
            category: "forum".to_string(),
            template_key: "default".to_string(),
        },
        PageStarterDescriptor {
            id: "forum_category".to_string(),
            title: "Forum Category".to_string(),
            description: "A reusable layout for a category or subcategory and its topic feed.".to_string(),
            category: "forum".to_string(),
            template_key: "default".to_string(),
        },
        PageStarterDescriptor {
            id: "forum_topic".to_string(),
            title: "Forum Topic".to_string(),
            description: "Topic opening post, tags, replies, reply composer and reading timeline.".to_string(),
            category: "forum".to_string(),
            template_key: "default".to_string(),
        },
        PageStarterDescriptor {
            id: "lead_capture".to_string(),
            title: "Lead Generation & Webinar".to_string(),
            description: "Focused conversion landing page with value proposition, contact capture form, and social proof.".to_string(),
            category: "lead_generation".to_string(),
            template_key: "default".to_string(),
        },
        PageStarterDescriptor {
            id: "link_in_bio".to_string(),
            title: "Link in Bio Hub".to_string(),
            description: "Mobile-first creator or brand hub with avatar, biography, and interactive link action cards.".to_string(),
            category: "personal".to_string(),
            template_key: "default".to_string(),
        },
        PageStarterDescriptor {
            id: "company_contact".to_string(),
            title: "Company & Contact".to_string(),
            description: "Corporate company overview with contact form, mission statement, and FAQ accordion.".to_string(),
            category: "company".to_string(),
            template_key: "default".to_string(),
        },
    ]
}

/// Server-owned built-ins formerly used only by the Leptos create form.
/// Their text is an editable starting point, not a substitution into tenant content.
pub(super) fn catalog() -> crate::error::PagesResult<Vec<super::page_starter::PageStarterRecord>> {
    page_starters()
        .into_iter()
        .map(|starter| {
            let document = build_starter_preset(&starter.id, "New Page").map_err(|error| {
                crate::error::PagesError::validation(format!("Invalid built-in starter: {error}"))
            })?;
            let content = GrapesJsCodec::encode_value(&document).map_err(|error| {
                crate::error::PagesError::validation(format!(
                    "Cannot encode built-in starter: {error}"
                ))
            })?;
            Ok(super::page_starter::PageStarterRecord {
                id: uuid::Uuid::nil(),
                key: starter.id,
                category: starter.category,
                name: starter.title,
                description: Some(starter.description),
                thumbnail_url: None,
                default_template_key: starter.template_key,
                content,
                revision: None,
            })
        })
        .collect()
}

#[derive(Debug, thiserror::Error)]
enum StarterPresetError {
    #[error("Unknown starter preset `{0}`")]
    UnknownStarter(String),
    #[error(transparent)]
    Fly(#[from] fly::FlyError),
}

fn build_starter_preset(
    starter_id: &str,
    title: &str,
) -> Result<ProjectDocument, StarterPresetError> {
    let title = title.trim();
    let title = if title.is_empty() { "New Page" } else { title };

    let mut doc = match starter_id {
        "blank" => build_blank_doc(title),
        "saas_landing" => build_saas_landing_doc(title),
        "ecommerce_showcase" => build_ecommerce_showcase_doc(title),
        "editorial_blog" => build_editorial_blog_doc(title),
        "forum_home" => build_forum_home_doc(title),
        "forum_category" => build_forum_category_doc(title),
        "forum_topic" => build_forum_topic_doc(title),
        "lead_capture" => build_lead_capture_doc(title),
        "link_in_bio" => build_link_in_bio_doc(title),
        "company_contact" => build_company_contact_doc(title),
        _ => return Err(StarterPresetError::UnknownStarter(starter_id.to_string())),
    }?;

    doc.set_document_kind(DocumentKind::StarterPreset);
    Ok(doc)
}

#[cfg(test)]
fn instantiate_starter_preset(starter_id: &str, title: &str) -> Result<Value, StarterPresetError> {
    let preset = build_starter_preset(starter_id, title)?;
    let mut generator = UniqueIdGenerator::new("page");
    let page_doc = preset.clone_as_page(&mut generator)?;
    Ok(GrapesJsCodec::encode_value(&page_doc)?)
}

fn wrap_page_document(title: &str, components: Vec<Value>) -> fly::FlyResult<ProjectDocument> {
    let val = json!({
        "assets": [],
        "styles": [],
        "pages": [
            {
                "id": "main",
                "name": title,
                "component": {
                    "id": "root",
                    "type": "wrapper",
                    "components": components
                }
            }
        ]
    });
    GrapesJsCodec::decode_value(val)
}

fn build_blank_doc(title: &str) -> fly::FlyResult<ProjectDocument> {
    wrap_page_document(
        title,
        vec![
            json!({
                "id": "heading",
                "type": "heading",
                "tagName": "h1",
                "content": title
            }),
            json!({
                "id": "intro",
                "type": "text",
                "tagName": "p",
                "content": "Build this page with Fly."
            }),
        ],
    )
}

fn build_saas_landing_doc(title: &str) -> fly::FlyResult<ProjectDocument> {
    let hero = json!({
        "id": "sec-hero",
        "type": "section",
        "style": { "padding": "96px 24px", "background": "#f8fafc", "text-align": "center" },
        "components": [{
            "id": "cont-hero",
            "type": "container",
            "style": { "max-width": "960px", "margin": "0 auto" },
            "components": [
                { "id": "hero-headline", "type": "heading", "tagName": "h1", "content": title, "style": { "font-size": "56px", "line-height": "1.1", "margin": "0 0 20px", "color": "#0f172a" } },
                { "id": "hero-subhead", "type": "text", "content": "The unified platform for high-performance websites and digital commerce.", "style": { "font-size": "20px", "line-height": "1.6", "color": "#475569", "margin": "0 auto 32px", "max-width": "720px" } },
                { "id": "hero-cta", "type": "button", "tagName": "a", "content": "Get Started Free", "style": { "display": "inline-block", "padding": "14px 32px", "background": "#2563eb", "color": "#ffffff", "border-radius": "10px", "font-weight": "600", "text-decoration": "none" } }
            ]
        }]
    });

    let features = json!({
        "id": "sec-features",
        "type": "section",
        "style": { "padding": "80px 24px", "background": "#ffffff" },
        "components": [{
            "id": "cont-features",
            "type": "container",
            "style": { "max-width": "1120px", "margin": "0 auto" },
            "components": [
                { "id": "feat-head", "type": "heading", "content": "Engineered for speed and flexibility", "style": { "text-align": "center", "font-size": "36px", "margin": "0 0 48px", "color": "#0f172a" } },
                {
                    "id": "feat-grid",
                    "type": "grid",
                    "style": { "display": "grid", "grid-template-columns": "repeat(auto-fit, minmax(280px, 1fr))", "gap": "28px" },
                    "components": [
                        feature_card("card-1", "Lightning Fast SSR", "Compiled Rust components and headless edge rendering delivering sub-10ms TTFB."),
                        feature_card("card-2", "Fluid Architecture", "Zero domain logic in UI adapters: robust, testable, and maintainable across frameworks."),
                        feature_card("card-3", "Enterprise Security", "Tenant isolation, role-based access control, and cryptographic tamper-evident audits.")
                    ]
                }
            ]
        }]
    });

    let pricing = json!({
        "id": "sec-pricing",
        "type": "section",
        "style": { "padding": "80px 24px", "background": "#f8fafc" },
        "components": [{
            "id": "cont-pricing",
            "type": "container",
            "style": { "max-width": "1120px", "margin": "0 auto" },
            "components": [
                { "id": "price-head", "type": "heading", "content": "Transparent Pricing", "style": { "text-align": "center", "font-size": "36px", "margin": "0 0 12px", "color": "#0f172a" } },
                { "id": "price-sub", "type": "text", "content": "Scale effortlessly from your first launch to millions of visitors.", "style": { "text-align": "center", "color": "#64748b", "margin": "0 0 48px" } },
                pricing_table_node("pricing-table")
            ]
        }]
    });

    let faq = json!({
        "id": "sec-faq",
        "type": "section",
        "style": { "padding": "80px 24px", "background": "#ffffff" },
        "components": [{
            "id": "cont-faq",
            "type": "container",
            "style": { "max-width": "800px", "margin": "0 auto" },
            "components": [
                { "id": "faq-head", "type": "heading", "content": "Frequently Asked Questions", "style": { "text-align": "center", "font-size": "36px", "margin": "0 0 40px", "color": "#0f172a" } },
                faq_accordion_node("faq-accordion")
            ]
        }]
    });

    let cta = json!({
        "id": "sec-cta",
        "type": "section",
        "style": { "padding": "80px 24px", "background": "#2563eb", "color": "#ffffff", "text-align": "center" },
        "components": [{
            "id": "cont-cta",
            "type": "container",
            "style": { "max-width": "800px", "margin": "0 auto" },
            "components": [
                { "id": "cta-head", "type": "heading", "content": "Ready to transform your digital experience?", "style": { "font-size": "40px", "margin": "0 0 16px", "color": "#ffffff" } },
                { "id": "cta-sub", "type": "text", "content": "Join hundreds of fast-growing teams building with RusToK today.", "style": { "font-size": "18px", "color": "#bfdbfe", "margin": "0 0 32px" } },
                { "id": "cta-btn", "type": "button", "tagName": "a", "content": "Start Building Today", "style": { "display": "inline-block", "padding": "16px 36px", "background": "#ffffff", "color": "#2563eb", "border-radius": "10px", "font-weight": "700", "text-decoration": "none" } }
            ]
        }]
    });

    wrap_page_document(title, vec![hero, features, pricing, faq, cta])
}

fn build_ecommerce_showcase_doc(title: &str) -> fly::FlyResult<ProjectDocument> {
    let hero = json!({
        "id": "sec-eco-hero",
        "type": "section",
        "style": { "padding": "clamp(40px, 8vw, 96px) 24px", "background": "#ffcc33", "color": "#171717" },
        "components": [{
            "id": "cont-eco-hero",
            "type": "container",
            "style": { "max-width": "1120px", "margin": "0 auto" },
            "components": [
                { "id": "eco-badge", "type": "text", "tagName": "span", "content": "THE STOREFRONT", "style": { "font-size": "13px", "font-weight": "700", "letter-spacing": "0.08em" } },
                { "id": "eco-head", "type": "heading", "tagName": "h1", "content": title, "style": { "font-size": "clamp(36px, 7vw, 72px)", "line-height": "1.06", "margin": "12px 0 16px" } },
                { "id": "eco-body", "type": "text", "tagName": "p", "content": "Explore the catalog to find products, compare options, and see available offers.", "style": { "font-size": "18px", "line-height": "1.6", "max-width": "36em", "margin": "0 0 24px" } },
                {
                    "id": "eco-catalog",
                    "type": "button",
                    "tagName": "button",
                    "attributes": { "type": "button" },
                    "content": "Browse catalog",
                    "flyAction": { "kind": "emit_event", "event": "catalog:open" },
                    "style": { "padding": "12px 24px", "background": "#171717", "color": "#ffffff", "border": "0", "border-radius": "6px", "font-weight": "700", "cursor": "pointer" }
                }
            ]
        }]
    });

    let highlights = json!({
        "id": "sec-eco-highlights",
        "type": "section",
        "style": { "padding": "40px 24px", "background": "#f8fafc" },
        "components": [{
            "id": "cont-eco-highlights",
            "type": "container",
            "style": { "max-width": "1120px", "margin": "0 auto" },
            "components": [
                { "id": "eco-highlights-title", "type": "heading", "tagName": "h2", "content": "Explore the shop", "style": { "font-size": "28px", "margin": "0 0 20px", "color": "#171717" } },
                {
                    "id": "eco-highlights-grid",
                    "type": "grid",
                    "style": { "display": "grid", "grid-template-columns": "repeat(auto-fit, minmax(min(100%, 220px), 1fr))", "gap": "16px" },
                    "components": [
                        feature_card("eco-feature-categories", "Browse by category", "Find products by category or use search to narrow your results."),
                        feature_card("eco-feature-details", "See product details", "Open a product to compare its options and see any available price.")
                    ]
                }
            ]
        }]
    });

    // The Product storefront supplies data only at delivery time. The authored
    // Pages document keeps a movable, inert component with no record snapshot.
    let catalog = json!(
        rustok_page_builder_ports::shop_catalog_slot::shop_catalog_slot_component(Some(
            "eco-live-catalog".to_string()
        ),)
    );
    wrap_page_document(title, vec![hero, catalog, highlights])
}

fn build_editorial_blog_doc(title: &str) -> fly::FlyResult<ProjectDocument> {
    use rustok_page_builder_ports::blog_editorial_slot::BlogEditorialSlot;

    wrap_page_document(
        title,
        vec![
            json!({
                "id": "editorial-title", "type": "heading", "tagName": "h1",
                "content": "Stories",
                "style": { "font-size": "clamp(34px, 6vw, 64px)", "line-height": "1.1" }
            }),
            json!(BlogEditorialSlot::Featured.section(
                Some("editorial-featured"),
                BlogEditorialSlot::Featured.default_title()
            )),
            json!(BlogEditorialSlot::Categories.section(
                Some("editorial-categories"),
                BlogEditorialSlot::Categories.default_title()
            )),
            json!(BlogEditorialSlot::Latest.section(
                Some("editorial-latest"),
                BlogEditorialSlot::Latest.default_title()
            )),
        ],
    )
}

fn forum_slot_node(
    slot: rustok_page_builder_ports::forum_workspace_slot::ForumWorkspaceSlot,
) -> Value {
    let mut node = json!(slot.component());
    node["id"] = json!(format!("forum-{}", slot.marker()));
    node
}

// A released layout is also an independently readable static page. Keep an
// authored H1 for that case, and let the Forum route hide only its matching
// fallback after the owner-provided category/topic heading is rendered.
fn forum_fallback_heading(title: &str, kind: &str) -> Value {
    json!({
        "id": "forum-fallback-heading",
        "type": "heading",
        "tagName": "h1",
        "content": title,
        "attributes": {"data-rustok-forum-heading-fallback": kind}
    })
}

fn build_forum_home_doc(title: &str) -> fly::FlyResult<ProjectDocument> {
    use rustok_page_builder_ports::forum_workspace_slot::ForumWorkspaceSlot as Slot;

    wrap_page_document(
        title,
        vec![
            forum_slot_node(Slot::Breadcrumbs),
            forum_fallback_heading(title, "home-v1"),
            forum_slot_node(Slot::ListingHeader),
            forum_slot_node(Slot::NewTopic),
            forum_slot_node(Slot::FeedFilters),
            forum_slot_node(Slot::Categories),
            json!({
                "id": "forum-discussions", "type": "container",
                "style": { "display": "flex", "flex-wrap": "wrap", "gap": "24px", "padding": "24px 0" },
                "components": [
                    {
                        "id": "forum-feed-column", "type": "container",
                        "style": { "flex": "2 1 28rem", "min-width": "0" },
                        "components": [forum_slot_node(Slot::Topics)]
                    },
                    {
                        "id": "forum-preview-column", "type": "container",
                        "style": { "flex": "1 1 18rem", "min-width": "0" },
                        "components": [forum_slot_node(Slot::Workspace)]
                    }
                ]
            }),
        ],
    )
}

fn build_forum_category_doc(title: &str) -> fly::FlyResult<ProjectDocument> {
    use rustok_page_builder_ports::forum_workspace_slot::ForumWorkspaceSlot as Slot;

    // The current category's header, direct children and cursor-backed feed
    // can be placed independently of the preview workspace.
    wrap_page_document(
        title,
        vec![
            forum_slot_node(Slot::Breadcrumbs),
            forum_fallback_heading(title, "category-v1"),
            forum_slot_node(Slot::ListingHeader),
            forum_slot_node(Slot::NewTopic),
            forum_slot_node(Slot::FeedFilters),
            forum_slot_node(Slot::Workspace),
            forum_slot_node(Slot::Topics),
        ],
    )
}

fn build_forum_topic_doc(title: &str) -> fly::FlyResult<ProjectDocument> {
    use rustok_page_builder_ports::forum_workspace_slot::ForumWorkspaceSlot as Slot;

    wrap_page_document(
        title,
        vec![
            forum_slot_node(Slot::Breadcrumbs),
            forum_fallback_heading(title, "topic-v1"),
            forum_slot_node(Slot::Actions),
            forum_slot_node(Slot::Workspace),
            json!({
                "id": "forum-topic-layout", "type": "container",
                "style": { "display": "flex", "flex-direction": "row-reverse", "flex-wrap": "wrap", "gap": "24px", "padding": "24px 0" },
                "components": [
                    {
                        "id": "forum-outline-column", "type": "container",
                        "style": { "flex": "1 1 14rem", "min-width": "0" },
                        "components": [forum_slot_node(Slot::Outline)]
                    },
                    {
                        "id": "forum-reading-column", "type": "container",
                        "style": { "flex": "3 1 32rem", "min-width": "0", "display": "flex", "flex-direction": "column", "gap": "24px" },
                        "components": [
                            forum_slot_node(Slot::Opening),
                            forum_slot_node(Slot::Tags),
                            forum_slot_node(Slot::Replies),
                            forum_slot_node(Slot::Composer),
                            forum_slot_node(Slot::RelatedTopics)
                        ]
                    }
                ]
            }),
        ],
    )
}

fn build_lead_capture_doc(title: &str) -> fly::FlyResult<ProjectDocument> {
    let hero = json!({
        "id": "sec-lead-hero",
        "type": "section",
        "style": { "padding": "96px 24px", "background": "#0f172a", "color": "#ffffff", "text-align": "center" },
        "components": [{
            "id": "cont-lead-hero",
            "type": "container",
            "style": { "max-width": "800px", "margin": "0 auto" },
            "components": [
                { "id": "lead-badge", "type": "text", "tagName": "span", "content": "EXCLUSIVE MASTERCLASS", "style": { "display": "inline-block", "padding": "4px 14px", "background": "#1e293b", "color": "#38bdf8", "border-radius": "9999px", "font-size": "13px", "font-weight": "700", "margin-bottom": "20px" } },
                { "id": "lead-head", "type": "heading", "tagName": "h1", "content": title, "style": { "font-size": "48px", "line-height": "1.15", "margin": "0 0 20px", "color": "#ffffff" } },
                { "id": "lead-sub", "type": "text", "content": "Reserve your spot to discover how leading engineering teams scale multi-tenant architectures without technical debt.", "style": { "font-size": "18px", "line-height": "1.6", "color": "#94a3b8", "margin": "0 auto 36px", "max-width": "640px" } }
            ]
        }]
    });

    let form_section = json!({
        "id": "sec-lead-form",
        "type": "section",
        "style": { "padding": "64px 24px", "background": "#f8fafc" },
        "components": [{
            "id": "cont-lead-form",
            "type": "container",
            "style": { "max-width": "600px", "margin": "0 auto", "padding": "40px", "background": "#ffffff", "border-radius": "16px", "box-shadow": "0 10px 25px -5px rgba(0,0,0,0.06)", "border": "1px solid #e2e8f0" },
            "components": [
                { "id": "form-title", "type": "heading", "content": "Register for Access", "style": { "font-size": "24px", "margin": "0 0 8px", "color": "#0f172a" } },
                { "id": "form-desc", "type": "text", "content": "Instant invitation sent to your corporate inbox.", "style": { "font-size": "14px", "color": "#64748b", "margin": "0 0 24px" } },
                {
                    "id": "capture-form",
                    "type": "form",
                    "tagName": "form",
                    "flyForm": {
                        "id": "lead-capture",
                        "method": "post",
                        "encoding": "url_encoded",
                        "provider": "forms",
                        "action": "submit"
                    },
                    "attributes": {
                        "action": "/api/forms/lead-capture/submit/form",
                        "method": "POST"
                    },
                    "style": { "display": "flex", "flex-direction": "column", "gap": "16px" },
                    "components": [
                        {
                            "id": "f-website",
                            "type": "input",
                            "tagName": "input",
                            "attributes": {
                                "type": "text",
                                "name": "website",
                                "tabindex": "-1",
                                "autocomplete": "off",
                                "aria-hidden": "true"
                            },
                            "style": { "display": "none", "position": "absolute", "left": "-9999px" }
                        },
                        { "id": "f-name", "type": "input", "tagName": "input", "attributes": { "type": "text", "name": "name", "placeholder": "Full Name", "required": "true" }, "style": { "padding": "12px 16px", "border": "1px solid #cbd5e1", "border-radius": "8px", "font-size": "15px" } },
                        { "id": "f-email", "type": "input", "tagName": "input", "attributes": { "type": "email", "name": "email", "placeholder": "Work Email", "required": "true" }, "style": { "padding": "12px 16px", "border": "1px solid #cbd5e1", "border-radius": "8px", "font-size": "15px" } },
                        { "id": "f-sub", "type": "submit", "tagName": "button", "attributes": { "type": "submit" }, "content": "Claim Free Seat", "style": { "padding": "14px 24px", "background": "#2563eb", "color": "#ffffff", "border": "0", "border-radius": "8px", "font-size": "16px", "font-weight": "600", "cursor": "pointer" } }
                    ]
                }
            ]
        }]
    });

    wrap_page_document(title, vec![hero, form_section])
}

fn build_link_in_bio_doc(title: &str) -> fly::FlyResult<ProjectDocument> {
    let container = json!({
        "id": "bio-container",
        "type": "container",
        "style": { "max-width": "460px", "margin": "0 auto", "text-align": "center" },
        "components": [
            {
                "id": "bio-avatar",
                "type": "image",
                "tagName": "img",
                "attributes": {
                    "src": "/assets/avatar.webp",
                    "alt": "Profile avatar"
                },
                "style": { "width": "96px", "height": "96px", "border-radius": "9999px", "margin": "0 auto 20px", "border": "3px solid #38bdf8" }
            },
            { "id": "bio-title", "type": "heading", "tagName": "h1", "content": title, "style": { "font-size": "26px", "color": "#ffffff", "margin": "0 0 8px" } },
            { "id": "bio-desc", "type": "text", "content": "Software architect, systems engineer & digital craftsman.", "style": { "font-size": "15px", "color": "#94a3b8", "margin": "0 0 32px", "line-height": "1.5" } },
            {
                "id": "bio-links",
                "type": "container",
                "style": { "display": "flex", "flex-direction": "column", "gap": "14px" },
                "components": [
                    link_card_button("link-1", "🚀 Latest Project Launch", "https://example.com/project"),
                    link_card_button("link-2", "📖 Engineering Architecture Blog", "https://example.com/blog"),
                    link_card_button("link-3", "🎙️ Systems & Rust Podcast", "https://example.com/podcast"),
                    link_card_button("link-4", "✉️ Contact & Inquiries", "mailto:hello@example.com")
                ]
            }
        ]
    });

    let val = json!({
        "assets": [],
        "styles": [],
        "pages": [
            {
                "id": "main",
                "name": title,
                "component": {
                    "id": "root",
                    "type": "wrapper",
                    "style": { "background": "#0f172a", "min-height": "100vh", "padding": "64px 20px" },
                    "components": [container]
                }
            }
        ]
    });
    GrapesJsCodec::decode_value(val)
}

fn build_company_contact_doc(title: &str) -> fly::FlyResult<ProjectDocument> {
    let hero = json!({
        "id": "sec-corp-hero",
        "type": "section",
        "style": { "padding": "80px 24px", "background": "#f8fafc", "text-align": "center" },
        "components": [{
            "id": "cont-corp-hero",
            "type": "container",
            "style": { "max-width": "800px", "margin": "0 auto" },
            "components": [
                { "id": "corp-head", "type": "heading", "tagName": "h1", "content": title, "style": { "font-size": "44px", "margin": "0 0 16px", "color": "#0f172a" } },
                { "id": "corp-sub", "type": "text", "content": "We partner with visionary enterprises worldwide. Reach out to discuss your technical challenges and custom deployments.", "style": { "font-size": "18px", "color": "#475569", "line-height": "1.6" } }
            ]
        }]
    });

    let content = json!({
        "id": "sec-corp-content",
        "type": "section",
        "style": { "padding": "72px 24px", "background": "#ffffff" },
        "components": [{
            "id": "cont-corp-content",
            "type": "container",
            "style": { "max-width": "1120px", "margin": "0 auto" },
            "components": [{
                "id": "row-corp",
                "type": "row",
                "style": { "display": "flex", "gap": "56px", "flex-wrap": "wrap" },
                "components": [
                    {
                        "id": "col-corp-info",
                        "type": "column",
                        "style": { "flex": "1 1 420px" },
                        "components": [
                            { "id": "info-h2", "type": "heading", "content": "Headquarters & Support", "style": { "font-size": "24px", "margin": "0 0 16px", "color": "#0f172a" } },
                            { "id": "info-p1", "type": "text", "content": "Global Technology Center\n100 Innovation Way\nSan Francisco, CA 94105", "style": { "line-height": "1.7", "color": "#64748b", "margin": "0 0 24px" } },
                            { "id": "info-p2", "type": "text", "content": "Email: enterprise@rustok.dev\nPhone: +1 (800) 555-0199", "style": { "line-height": "1.7", "color": "#64748b" } }
                        ]
                    },
                    {
                        "id": "col-corp-form",
                        "type": "column",
                        "style": { "flex": "1 1 480px" },
                        "components": [
                            {
                                "id": "corp-contact-form",
                                "type": "form",
                                "tagName": "form",
                                "flyForm": {
                                    "id": "contact-form",
                                    "method": "post",
                                    "encoding": "url_encoded",
                                    "provider": "forms",
                                    "action": "submit"
                                },
                                "attributes": {
                                    "action": "/api/forms/contact-form/submit/form",
                                    "method": "POST"
                                },
                                "style": { "display": "flex", "flex-direction": "column", "gap": "16px" },
                                "components": [
                                    {
                                        "id": "cf-website",
                                        "type": "input",
                                        "tagName": "input",
                                        "attributes": {
                                            "type": "text",
                                            "name": "website",
                                            "tabindex": "-1",
                                            "autocomplete": "off",
                                            "aria-hidden": "true"
                                        },
                                        "style": { "display": "none", "position": "absolute", "left": "-9999px" }
                                    },
                                    { "id": "cf-name", "type": "input", "tagName": "input", "attributes": { "type": "text", "name": "name", "placeholder": "Your Name", "required": "true" }, "style": { "padding": "12px", "border": "1px solid #cbd5e1", "border-radius": "8px" } },
                                    { "id": "cf-email", "type": "input", "tagName": "input", "attributes": { "type": "email", "name": "email", "placeholder": "Work Email", "required": "true" }, "style": { "padding": "12px", "border": "1px solid #cbd5e1", "border-radius": "8px" } },
                                    { "id": "cf-msg", "type": "textarea", "tagName": "textarea", "attributes": { "name": "message", "placeholder": "How can we help your organization?", "rows": 4 }, "style": { "padding": "12px", "border": "1px solid #cbd5e1", "border-radius": "8px" } },
                                    { "id": "cf-btn", "type": "submit", "tagName": "button", "attributes": { "type": "submit" }, "content": "Send Inquiry", "style": { "padding": "14px 28px", "background": "#2563eb", "color": "#ffffff", "border": "0", "border-radius": "8px", "font-weight": "600", "cursor": "pointer" } }
                                ]
                            }
                        ]
                    }
                ]
            }]
        }]
    });

    wrap_page_document(title, vec![hero, content])
}

fn feature_card(id: &str, title: &str, body: &str) -> Value {
    json!({
        "id": id,
        "type": "column",
        "style": { "padding": "28px", "border": "1px solid #e2e8f0", "border-radius": "16px", "background": "#ffffff" },
        "components": [
            { "id": format!("{id}-title"), "type": "heading", "content": title, "style": { "font-size": "20px", "margin": "0 0 10px", "color": "#0f172a" } },
            { "id": format!("{id}-body"), "type": "text", "content": body, "style": { "color": "#64748b", "line-height": "1.6", "font-size": "15px" } }
        ]
    })
}

fn link_card_button(id: &str, label: &str, href: &str) -> Value {
    json!({
        "id": id,
        "type": "button",
        "tagName": "a",
        "content": label,
        "attributes": { "href": href, "target": "_blank", "rel": "noopener noreferrer" },
        "style": {
            "display": "block",
            "padding": "16px 20px",
            "background": "#1e293b",
            "color": "#ffffff",
            "border-radius": "12px",
            "font-weight": "600",
            "font-size": "15px",
            "text-decoration": "none",
            "transition": "all 0.2s ease",
            "border": "1px solid #334155"
        }
    })
}

/// Pricing amount and period as sibling Fly text components. The renderer
/// escapes `content`, so HTML in the text would be shown literally. Keeping
/// the style on the period component lets static publication compile it into
/// the stylesheet instead of relying on inline attributes in public HTML.
fn price_node(id: &str, amount: &str) -> Value {
    json!({
        "id": id,
        "type": "container",
        "tagName": "div",
        "style": { "font-size": "32px", "font-weight": "700", "margin": "0 0 16px" },
        "components": [
            { "id": format!("{id}-value"), "type": "text", "tagName": "span", "content": amount },
            { "id": format!("{id}-period"), "type": "text", "tagName": "span", "content": " / month", "style": { "font-size": "14px", "font-weight": "400", "color": "#64748b" } }
        ]
    })
}

fn pricing_table_node(id: &str) -> Value {
    json!({
        "id": id,
        "type": "pricing_table",
        "tagName": "div",
        "style": { "display": "grid", "grid-template-columns": "repeat(auto-fit, minmax(280px, 1fr))", "gap": "24px", "width": "100%" },
        "components": [
            {
                "id": format!("{id}-tier-1"),
                "type": "column",
                "tagName": "div",
                "style": { "padding": "32px", "border": "1px solid #e2e8f0", "border-radius": "16px", "background": "#ffffff" },
                "components": [
                    { "id": format!("{id}-t1-name"), "type": "heading", "content": "Starter", "style": { "font-size": "20px", "margin": "0 0 8px", "color": "#0f172a" } },
                    price_node(&format!("{id}-t1-price"), "$29"),
                    { "id": format!("{id}-t1-btn"), "type": "button", "tagName": "a", "content": "Choose Starter", "style": { "display": "block", "text-align": "center", "padding": "10px", "background": "#f1f5f9", "color": "#0f172a", "border-radius": "8px", "font-weight": "600", "text-decoration": "none" } }
                ]
            },
            {
                "id": format!("{id}-tier-2"),
                "type": "column",
                "tagName": "div",
                "style": { "padding": "32px", "border": "2px solid #2563eb", "border-radius": "16px", "background": "#ffffff", "position": "relative" },
                "components": [
                    { "id": format!("{id}-t2-name"), "type": "heading", "content": "Professional", "style": { "font-size": "20px", "margin": "0 0 8px", "color": "#2563eb" } },
                    price_node(&format!("{id}-t2-price"), "$99"),
                    { "id": format!("{id}-t2-btn"), "type": "button", "tagName": "a", "content": "Choose Pro", "style": { "display": "block", "text-align": "center", "padding": "10px", "background": "#2563eb", "color": "#ffffff", "border-radius": "8px", "font-weight": "600", "text-decoration": "none" } }
                ]
            }
        ]
    })
}

fn faq_accordion_node(id: &str) -> Value {
    json!({
        "id": id,
        "type": "accordion",
        "tagName": "div",
        "style": { "display": "flex", "flex-direction": "column", "gap": "12px", "width": "100%" },
        "components": [
            {
                "id": format!("{id}-item-1"),
                "type": "container",
                "tagName": "div",
                "style": { "border": "1px solid #e2e8f0", "border-radius": "12px", "overflow": "hidden" },
                "components": [
                    {
                        "id": format!("{id}-trigger-1"),
                        "type": "button",
                        "tagName": "button",
                        "content": "Can I customize the code and design?",
                        "attributes": { "type": "button", "aria-expanded": "true" },
                        "flyAction": { "kind": "toggle_accordion", "target_id": format!("{id}-body-1"), "exclusive": true },
                        "style": { "display": "flex", "width": "100%", "justify-content": "space-between", "padding": "16px 20px", "background": "#f8fafc", "border": "0", "font-size": "16px", "font-weight": "600", "cursor": "pointer", "text-align": "left" }
                    },
                    {
                        "id": format!("{id}-body-1"),
                        "type": "container",
                        "tagName": "div",
                        "attributes": { "data-fly-accordion-body": "true" },
                        "style": { "padding": "16px 20px", "background": "#ffffff", "border-top": "1px solid #f1f5f9", "color": "#475569", "font-size": "15px", "line-height": "1.6" },
                        "components": [
                            { "id": format!("{id}-p-1"), "type": "text", "content": "Yes, every component is fully interactive and customizable via visual canvas or direct code." }
                        ]
                    }
                ]
            },
            {
                "id": format!("{id}-item-2"),
                "type": "container",
                "tagName": "div",
                "style": { "border": "1px solid #e2e8f0", "border-radius": "12px", "overflow": "hidden" },
                "components": [
                    {
                        "id": format!("{id}-trigger-2"),
                        "type": "button",
                        "tagName": "button",
                        "content": "Is multi-tenant and multi-locale supported?",
                        "attributes": { "type": "button", "aria-expanded": "false" },
                        "flyAction": { "kind": "toggle_accordion", "target_id": format!("{id}-body-2"), "exclusive": true },
                        "style": { "display": "flex", "width": "100%", "justify-content": "space-between", "padding": "16px 20px", "background": "#f8fafc", "border": "0", "font-size": "16px", "font-weight": "600", "cursor": "pointer", "text-align": "left" }
                    },
                    {
                        "id": format!("{id}-body-2"),
                        "type": "container",
                        "tagName": "div",
                        "attributes": { "data-fly-accordion-body": "true" },
                        "style": { "display": "none", "padding": "16px 20px", "background": "#ffffff", "border-top": "1px solid #f1f5f9", "color": "#475569", "font-size": "15px", "line-height": "1.6" },
                        "components": [
                            { "id": format!("{id}-p-2"), "type": "text", "content": "Yes, RusToK natively isolates tenants and manages locale-keyed translations and landing revisions." }
                        ]
                    }
                ]
            }
        ]
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use fly::{
        PageCommand, PageLocator, PageMetadata, RegistrySet, ValidationLimits, apply_page_command,
        validate_project,
    };
    use rustok_page_builder::static_landing::{
        PageBuilderStaticLandingEngine, StaticLandingCompiler,
    };
    use rustok_page_builder_ports::landing_artifact::StaticLandingArtifact;
    use rustok_page_builder_ports::static_landing::PageBuilderStaticLandingPort;
    use std::collections::HashSet;

    fn publish_starter_fixture(project: Value) -> StaticLandingArtifact {
        let mut document = GrapesJsCodec::decode_value(project).unwrap();
        // A starter supplies the body; an author sets the public title and route before publish.
        let metadata = PageMetadata {
            title: Some("Public starter example".into()),
            slug: Some("starter-example".into()),
            ..PageMetadata::default()
        };
        apply_page_command(
            &mut document,
            &PageCommand::Patch {
                locator: PageLocator::by_index(0),
                patch: metadata.into_page_patch(),
            },
        )
        .unwrap();
        let project = GrapesJsCodec::encode_value(&document).unwrap();
        let sanitized = PageBuilderStaticLandingEngine
            .sanitize_static_landing_project(&project)
            .unwrap();
        StaticLandingCompiler::default()
            .compile_publish(sanitized.project_data())
            .unwrap()
    }

    fn assert_no_raw_html_content(value: &Value) {
        match value {
            Value::Object(map) => {
                if let Some(Value::String(content)) = map.get("content") {
                    let has_raw_tag = ["<span", "<strong", "<h1", "<p"]
                        .iter()
                        .any(|tag| content.contains(tag));
                    assert!(!has_raw_tag, "starter content contains raw HTML: {content}");
                    assert!(
                        !content.contains(" style="),
                        "starter content contains an inline style attribute: {content}"
                    );
                }
                for child in map.values() {
                    assert_no_raw_html_content(child);
                }
            }
            Value::Array(items) => {
                for item in items {
                    assert_no_raw_html_content(item);
                }
            }
            _ => {}
        }
    }

    #[test]
    fn starter_content_uses_typed_components_instead_of_raw_html() {
        for starter in page_starters() {
            let value = instantiate_starter_preset(&starter.id, "Test <Title> & More")
                .expect("starter must instantiate");
            assert_no_raw_html_content(&value);
        }
    }

    #[test]
    fn pricing_starter_publishes_separate_price_text_without_inline_styles() {
        let project = instantiate_starter_preset("saas_landing", "Pricing").unwrap();
        let artifact = publish_starter_fixture(project);
        let html = &artifact.pages[0].body_html;

        for amount in ["$29", "$99"] {
            assert!(html.contains(&format!(">{amount}</span>")), "{html}");
        }
        assert_eq!(html.matches("> / month</span>").count(), 2, "{html}");
        assert!(!html.contains(" style="), "{html}");
    }

    #[test]
    fn starter_catalog_has_all_canonical_presets() {
        let starters = page_starters();
        assert_eq!(starters.len(), 10);
        let ids: Vec<&str> = starters.iter().map(|s| s.id.as_str()).collect();
        assert!(ids.contains(&"blank"));
        assert!(ids.contains(&"saas_landing"));
        assert!(ids.contains(&"ecommerce_showcase"));
        assert!(ids.contains(&"editorial_blog"));
        assert!(ids.contains(&"forum_home"));
        assert!(ids.contains(&"forum_category"));
        assert!(ids.contains(&"forum_topic"));
        assert!(ids.contains(&"lead_capture"));
        assert!(ids.contains(&"link_in_bio"));
        assert!(ids.contains(&"company_contact"));
    }

    #[test]
    fn forum_starter_layouts_publish_only_their_route_bound_markers() {
        use rustok_page_builder_ports::forum_workspace_slot::{
            FORUM_WORKSPACE_ATTRIBUTE, ForumWorkspaceSlot as Slot,
        };

        for (key, expected) in [
            (
                "forum_home",
                &[
                    Slot::Breadcrumbs,
                    Slot::ListingHeader,
                    Slot::NewTopic,
                    Slot::FeedFilters,
                    Slot::Categories,
                    Slot::Topics,
                    Slot::Workspace,
                ][..],
            ),
            (
                "forum_category",
                &[
                    Slot::Breadcrumbs,
                    Slot::ListingHeader,
                    Slot::NewTopic,
                    Slot::FeedFilters,
                    Slot::Workspace,
                    Slot::Topics,
                ][..],
            ),
            (
                "forum_topic",
                &[
                    Slot::Breadcrumbs,
                    Slot::Actions,
                    Slot::Workspace,
                    Slot::Outline,
                    Slot::Opening,
                    Slot::Tags,
                    Slot::Replies,
                    Slot::Composer,
                    Slot::RelatedTopics,
                ][..],
            ),
        ] {
            let project = instantiate_starter_preset(key, "Forum").unwrap();
            let artifact = publish_starter_fixture(project);
            let html = &artifact.pages[0].body_html;
            let heading_kind = match key {
                "forum_home" => "home-v1",
                "forum_category" => "category-v1",
                "forum_topic" => "topic-v1",
                _ => unreachable!(),
            };
            assert_eq!(html.matches("<h1").count(), 1, "{html}");
            assert!(html.contains(">Forum</h1>"), "{html}");
            assert!(
                html.contains(&format!(
                    r#"data-rustok-forum-heading-fallback="{heading_kind}""#
                )),
                "{html}"
            );
            let mut previous = 0;
            for slot in expected {
                let marker = format!(r#"{FORUM_WORKSPACE_ATTRIBUTE}="{}""#, slot.marker());
                assert_eq!(html.matches(&marker).count(), 1, "{html}");
                let current = html.find(&marker).unwrap();
                assert!(current > previous, "{html}");
                previous = current;
            }
            for slot in Slot::ALL
                .into_iter()
                .filter(|slot| !expected.contains(slot))
            {
                let marker = format!(r#"{FORUM_WORKSPACE_ATTRIBUTE}="{}""#, slot.marker());
                assert!(!html.contains(&marker), "{html}");
            }
            assert!(!html.contains("data-rustok-forum-workspace-source"));
        }
    }

    #[test]
    fn editorial_starter_publishes_empty_ordered_blog_slots() {
        use rustok_page_builder_ports::blog_editorial_slot::{
            BLOG_EDITORIAL_ATTRIBUTE, BlogEditorialSlot,
        };
        let project = instantiate_starter_preset("editorial_blog", "Stories").unwrap();
        let artifact = publish_starter_fixture(project);
        let html = &artifact.pages[0].body_html;
        let mut previous = 0;
        for slot in [
            BlogEditorialSlot::Featured,
            BlogEditorialSlot::Categories,
            BlogEditorialSlot::Latest,
        ] {
            let marker = format!(r#"{BLOG_EDITORIAL_ATTRIBUTE}="{}""#, slot.marker());
            assert_eq!(html.matches(&marker).count(), 1, "{html}");
            let current = html.find(&marker).unwrap();
            assert!(current > previous, "{html}");
            previous = current;
        }
        assert!(!html.contains(BlogEditorialSlot::Search.marker()));
        assert!(!html.contains(BlogEditorialSlot::Rss.marker()));
        assert!(!html.contains(BlogEditorialSlot::Tags.marker()));
        assert!(!html.contains(BlogEditorialSlot::Archive.marker()));
        assert!(!html.contains("data-rustok-blog-editorial-source"));
    }

    #[test]
    fn ecommerce_starter_materializes_the_portable_catalog_action() {
        let doc = build_starter_preset("ecommerce_showcase", "Storefront").unwrap();
        let materialized = fly::materialize_component_actions(&doc, &Value::Null);
        let cta = materialized.document.component("eco-catalog").unwrap();
        assert_eq!(cta.tag_name.as_deref(), Some("button"));
        let action_payload = cta.attributes["data-fly-action"]
            .as_str()
            .expect("the materialized action is a serialized attribute");
        let action: Value = serde_json::from_str(action_payload).unwrap();
        assert_eq!(action["kind"], "emit_event");
        assert_eq!(action["event"], "catalog:open");
    }

    #[test]
    fn ecommerce_starter_preserves_one_inert_catalog_slot_in_static_publish() {
        use rustok_page_builder_ports::shop_catalog_slot::may_contain_shop_catalog_slot;

        let project = instantiate_starter_preset("ecommerce_showcase", "Store").unwrap();
        let artifact = publish_starter_fixture(project);
        let html = &artifact.pages[0].body_html;
        assert!(may_contain_shop_catalog_slot(html), "{html}");
        assert_eq!(html.matches("data-rustok-shop-catalog=\"v1\"").count(), 1);
        assert!(!html.contains("data-rustok-shop-catalog-source"));
    }

    #[test]
    fn reviewed_static_shop_markup_preserves_each_catalog_marker() {
        use rustok_page_builder_ports::shop_catalog_slot::ShopCatalogSlot;

        let mut nodes =
            vec![json!({"id":"heading","type":"heading","tagName":"h1","content":"Store"})];
        nodes.extend(
            ShopCatalogSlot::ALL
                .into_iter()
                .map(|slot| json!(slot.component(Some(format!("catalog-{}", slot.marker()))))),
        );
        let document = wrap_page_document("Store", nodes).unwrap();
        let project = GrapesJsCodec::encode_value(&document).unwrap();
        let artifact = publish_starter_fixture(project);
        let html = &artifact.pages[0].body_html;
        for slot in ShopCatalogSlot::ALL {
            let token = format!("data-rustok-shop-catalog=\"{}\"", slot.marker());
            assert_eq!(html.matches(token.as_str()).count(), 1, "{html}");
        }
    }

    #[test]
    fn each_starter_preset_validates_as_valid_fly_document() {
        let registries = RegistrySet::with_builtins();
        for starter in page_starters() {
            let doc = build_starter_preset(&starter.id, "Test Title").expect("starter must decode");
            assert_eq!(doc.document_kind(), DocumentKind::StarterPreset);
            let report = validate_project(&doc, &registries, ValidationLimits::default());
            assert!(
                report.is_valid(),
                "Starter preset `{}` failed validation: {:?}",
                starter.id,
                report.diagnostics
            );
        }
    }

    #[test]
    fn instantiate_starter_preset_sets_page_kind_and_mints_fresh_unique_ids() {
        let value1 = instantiate_starter_preset("saas_landing", "My SaaS").unwrap();
        let doc1 = GrapesJsCodec::decode_value(value1).expect("instantiated doc must decode");

        assert_eq!(doc1.document_kind(), DocumentKind::Page);

        let mut ids1 = HashSet::new();
        doc1.project().visit_components(|c, _, _| {
            if let Some(id) = c.id.as_ref() {
                assert!(
                    ids1.insert(id.clone()),
                    "Duplicate id {id} in instantiated page"
                );
                assert!(!id.starts_with("sec-"), "Preset ID {id} was not remapped");
            }
        });

        let value2 = instantiate_starter_preset("saas_landing", "My SaaS").unwrap();
        let doc2 =
            GrapesJsCodec::decode_value(value2).expect("second instantiated doc must decode");

        let mut ids2 = HashSet::new();
        doc2.project().visit_components(|c, _, _| {
            if let Some(id) = c.id.as_ref() {
                ids2.insert(id.clone());
            }
        });

        // Intersection between two separate instantiations must be completely empty!
        let shared: Vec<_> = ids1.intersection(&ids2).collect();
        assert!(
            shared.is_empty(),
            "Instantiations must share zero IDs, but found shared: {shared:?}"
        );
    }

    #[test]
    fn instantiate_starter_preset_contains_no_page_content_slot() {
        let registries = RegistrySet::with_builtins();
        for starter in page_starters() {
            let val = instantiate_starter_preset(&starter.id, "Demo").unwrap();
            let doc = GrapesJsCodec::decode_value(val).unwrap();
            let report = validate_project(&doc, &registries, ValidationLimits::default());
            assert!(
                report.is_valid(),
                "Instantiated page `{}` failed validation: {:?}",
                starter.id,
                report.diagnostics
            );
        }
    }
}
