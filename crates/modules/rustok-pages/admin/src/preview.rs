//! Server-rendered preview of a Page Builder draft.
//!
//! The preview is one render reached from two places: the editor's `render_server_preview` intent,
//! which answers with the document through the browser-intent endpoint, and a host preview route,
//! which answers with the document as its own response and its own policy — the shape a faithful
//! preview needs, because a `srcdoc` frame inherits the policy of the console it is displayed in.
//!
//! Both need the same three things: the draft session or the saved page, the active page's
//! one-page project, and the runtime context the editor holds. They are assembled once, here.
//!
//! A preview never writes. It reads the session the caller already owns and renders it; it does
//! not advance a revision, commit a draft, or publish.
//!
//! The host owns attribution. A preview route runs in the process that verified the caller, and it
//! passes the owner it verified; this module never guesses one. A preview of a session without an
//! owner would be a preview of whoever's draft the token names, which is why there is no
//! unattributed entry point here.

#[cfg(feature = "ssr")]
use crate::browser_intent::PagesBrowserIntentError;
#[cfg(feature = "ssr")]
use crate::builder::{self, PagesBuilderSaveSnapshot};
#[cfg(feature = "ssr")]
use crate::model::PageDetail;
#[cfg(feature = "ssr")]
use rustok_page_builder_admin::SsrDraftSessionSnapshot;
use rustok_page_builder_admin::SsrDraftSessionStore;
#[cfg(feature = "ssr")]
use rustok_page_builder_ports::dto::{
    PageBuilderCapabilityResponse, PageBuilderPreviewRuntime, PreviewPageBuilderInput,
};
use serde::{Deserialize, Serialize};
#[cfg(feature = "ssr")]
use serde_json::Value;

/// What a preview render produced.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct PagesServerPreview {
    pub page_id: String,
    /// The complete document, as the renderer composed it.
    pub html: String,
    /// The project hash the render answers: a client compares it to the document it holds to know
    /// whether the preview is of the draft it is looking at.
    pub project_hash: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub runtime_scenario_id: Option<String>,
}

/// The store the host resolves for draft sessions.
pub fn pages_server_preview_store() -> &'static dyn SsrDraftSessionStore {
    crate::browser_intent::pages_browser_draft_store()
}

/// Renders the preview of the page `snapshot` addresses.
///
/// `draft_token` names the session the editor is using; without one the saved page is previewed,
/// which is what a first render before any edit shows. An unavailable supplied token is an
/// error, not a fallback to the saved page. `snapshot.owner` is the caller the host verified;
/// a session bound to another owner is refused by the store rather than read.
///
/// Nothing is committed: a preview is a read of the draft, and the revision the session carries is
/// left exactly as it was.
#[cfg(feature = "ssr")]
pub async fn render_server_preview(
    snapshot: PagesBuilderSaveSnapshot,
    draft_store: &dyn SsrDraftSessionStore,
    draft_token: Option<&str>,
    runtime_context: Value,
    runtime_scenario_id: Option<String>,
) -> Result<PagesServerPreview, PagesBrowserIntentError> {
    let page_id = snapshot.page_id.clone();
    // A preview route must carry the identity verified by its host. Do not
    // expose the unattributed legacy-session path through a public preview API.
    if snapshot.owner.is_none() {
        return Err(rustok_page_builder_admin::SsrDraftSessionError::OwnerMismatch.into());
    }

    // A draft token is not an authorization grant. Re-read the page on every
    // preview, even when a session is supplied, so permission revocation,
    // ownership changes, or page deletion take effect immediately.
    let page = crate::transport::fetch_page_for_document(
        snapshot.token.clone(),
        snapshot.tenant_slug.clone(),
        page_id.clone(),
        snapshot.document_locale.as_deref(),
    )
    .await?
    .ok_or(PagesBrowserIntentError::PageNotFound)?;
    let loaded_session = load_preview_session(&snapshot, &page, draft_store, draft_token)?;

    let (controller, runtime_context) = match loaded_session {
        Some(session) => {
            crate::browser_intent::ensure_draft_locale(
                &session,
                snapshot.document_locale.as_deref(),
            )?;
            (session.controller, session.runtime_context)
        }
        None => {
            let revision_id = builder::page_revision(&page);
            (
                crate::browser_intent::controller_from_page(
                    &page,
                    &revision_id,
                    &snapshot.default_locale,
                )?,
                runtime_context,
            )
        }
    };
    render_preview_document(snapshot, controller, runtime_context, runtime_scenario_id).await
}

#[cfg(feature = "ssr")]
fn load_preview_session(
    snapshot: &PagesBuilderSaveSnapshot,
    page: &PageDetail,
    draft_store: &dyn SsrDraftSessionStore,
    draft_token: Option<&str>,
) -> Result<Option<SsrDraftSessionSnapshot>, PagesBrowserIntentError> {
    ensure_preview_page_access(page, &snapshot.page_id)?;
    match draft_token {
        Some(token) => Ok(Some(
            draft_store
                .load(token, &snapshot.page_id, snapshot.owner.as_ref())?
                .ok_or(PagesBrowserIntentError::DraftUnavailable)?,
        )),
        None => Ok(None),
    }
}

/// Render the persisted working document for an explicit locale. No editor
/// session is consulted, and a GraphQL translation fallback is never displayed.
#[cfg(feature = "ssr")]
pub async fn render_saved_locale_preview(
    mut snapshot: PagesBuilderSaveSnapshot,
    locale: &str,
) -> Result<PagesServerPreview, PagesBrowserIntentError> {
    if snapshot.owner.is_none() {
        return Err(rustok_page_builder_admin::SsrDraftSessionError::OwnerMismatch.into());
    }
    let locale = rustok_api::TenantLocale::new(locale)
        .map_err(|_| PagesBrowserIntentError::Preview("Invalid document locale".to_string()))?
        .into_inner();
    let preview = crate::transport::fetch_saved_page_preview(
        snapshot.token.clone(),
        snapshot.tenant_slug.clone(),
        snapshot.page_id.clone(),
        locale.clone(),
    )
    .await
    .map_err(saved_page_preview_error)?
    .ok_or(PagesBrowserIntentError::LocalizedDocumentNotFound)?;
    let page = preview.page;
    ensure_preview_page_access(&page, &snapshot.page_id)?;
    exact_preview_body(&page, &locale)?;
    let controller = builder::controller_from_project(
        &page.id,
        &builder::page_revision(&page),
        &preview.document,
    )?;
    let mut runtime_context = crate::browser_intent::generated_runtime_context(&page, &locale);
    if let Some(context) = runtime_context.as_object_mut() {
        context.insert(
            fly::RUNTIME_LOCALE_FIELD.to_string(),
            Value::String(locale.clone()),
        );
    }
    snapshot.default_locale = locale.clone();
    snapshot.document_locale = Some(locale);
    render_preview_document(snapshot, controller, runtime_context, None).await
}

#[cfg(feature = "ssr")]
fn saved_page_preview_error(
    error: rustok_graphql::GraphqlOperationError,
) -> PagesBrowserIntentError {
    match error
        .extensions
        .as_ref()
        .and_then(|extensions| extensions.code.as_deref())
    {
        Some("PAGE_NOT_FOUND") => PagesBrowserIntentError::PageNotFound,
        Some("PAGES_PERMISSION_DENIED") => PagesBrowserIntentError::DocumentUnavailable,
        _ => error.error.into(),
    }
}

#[cfg(feature = "ssr")]
pub(crate) fn exact_preview_body<'a>(
    page: &'a PageDetail,
    locale: &str,
) -> Result<&'a crate::model::PageBody, PagesBrowserIntentError> {
    page.body
        .as_ref()
        .filter(|body| {
            body.locale == locale
                && body.format == rustok_page_builder_ports::document::PAGE_BUILDER_DOCUMENT_FORMAT
        })
        .ok_or(PagesBrowserIntentError::LocalizedDocumentNotFound)
}

#[cfg(feature = "ssr")]
async fn render_preview_document(
    snapshot: PagesBuilderSaveSnapshot,
    controller: rustok_page_builder_admin::AdminCanvasController,
    runtime_context: Value,
    runtime_scenario_id: Option<String>,
) -> Result<PagesServerPreview, PagesBrowserIntentError> {
    let page_id = snapshot.page_id.clone();
    let project_hash = controller.editor().revision().project_hash.hex();

    let response = crate::builder::execute_preview_capability(
        snapshot,
        PreviewPageBuilderInput::new(page_id, controller.active_page_project()?).with_runtime(
            PageBuilderPreviewRuntime::new(runtime_context, runtime_scenario_id),
        ),
    )
    .await?;
    let PageBuilderCapabilityResponse::Preview(result) = response else {
        return Err(PagesBrowserIntentError::Preview(format!(
            "the Page Builder transport answered a preview request with `{}`",
            response.capability()
        )));
    };
    Ok(PagesServerPreview {
        page_id: result.page_id,
        html: result.html,
        project_hash,
        runtime_scenario_id: result.runtime_scenario_id,
    })
}

/// A preview must be scoped to the requested page and to a document the current
/// principal may read. Pages computes document_readable from current RBAC and
/// page-owner scope, not from possession of a draft token.
#[cfg(feature = "ssr")]
fn ensure_preview_page_access(
    page: &PageDetail,
    expected_page_id: &str,
) -> Result<(), PagesBrowserIntentError> {
    if page.id != expected_page_id {
        return Err(PagesBrowserIntentError::PageMismatch {
            expected: expected_page_id.to_string(),
            actual: page.id.clone(),
        });
    }
    if !page.document_readable {
        return Err(PagesBrowserIntentError::DocumentUnavailable);
    }
    Ok(())
}

/// The response that serves a preview document, with the policy its own bytes require.
///
/// This is the published artifact's policy — `default-src 'none'`, and a `style-src` naming the
/// hash of the stylesheet the document carries — so a preview cannot load anything the published
/// page could not, and the two cannot drift into disagreeing about what a page may contain.
///
/// The document is `no-store`: its body is the caller's working copy, which a proxy must never
/// hand to another caller, and only this origin may frame it ([`PREVIEW_FRAME_ANCESTORS`]).
///
/// A document that does not carry the Page Builder envelope is refused: its policy cannot be
/// derived from what it contains, and guessing one would either blank the preview or admit more
/// than the page may use.
#[cfg(feature = "ssr")]
pub fn pages_server_preview_response(html: &str) -> Result<axum::response::Response, PreviewError> {
    let stylesheet = fly::document_html_stylesheet(html).ok_or(PreviewError::MissingEnvelope)?;
    Ok(pages_server_preview_response_with_policy(
        html,
        &pages_server_preview_policy(stylesheet),
    ))
}

/// Detached, noninteractive comparison. Unlike the editor's runtime
/// preview it makes no network requests and cannot follow links or forms.
#[cfg(feature = "ssr")]
pub(crate) fn isolated_layout_preview_response(
    html: &str,
) -> Result<axum::response::Response, PreviewError> {
    let stylesheet = fly::document_html_stylesheet(html).ok_or(PreviewError::MissingEnvelope)?;
    let policy = pages_server_preview_policy(stylesheet);
    let html = html.replacen("</style></head><body>", "</style></head><body inert>", 1);
    let mut response = pages_server_preview_response_with_policy(&html, &policy);
    response.headers_mut().append(
        axum::http::header::CONTENT_SECURITY_POLICY,
        axum::http::HeaderValue::from_static(
            "sandbox; form-action 'none'; frame-ancestors 'none'; img-src data:; media-src 'none'; font-src 'none'; connect-src 'none'",
        ),
    );
    response.headers_mut().insert(
        "x-dns-prefetch-control",
        axum::http::HeaderValue::from_static("off"),
    );
    Ok(response)
}

#[cfg(feature = "ssr")]
fn pages_server_preview_response_with_policy(html: &str, policy: &str) -> axum::response::Response {
    use axum::http::{StatusCode, header};
    use axum::response::IntoResponse;
    // INVARIANT: All static HTTP headers and status code passed to builder are well-formed.
    axum::response::Response::builder()
        .status(StatusCode::OK)
        .header(header::CONTENT_TYPE, "text/html; charset=utf-8")
        .header(header::CACHE_CONTROL, "no-store")
        .header(header::VARY, "Authorization, X-Tenant-Slug, X-Channel-Slug")
        .header(header::CONTENT_SECURITY_POLICY, policy)
        .header(header::REFERRER_POLICY, "no-referrer")
        .header("x-content-type-options", "nosniff")
        .body(axum::body::Body::from(html.to_string()))
        .unwrap_or_else(|_| {
            (
                StatusCode::INTERNAL_SERVER_ERROR,
                "failed to build preview response",
            )
                .into_response()
        })
}

/// Why a preview document could not be served.
#[cfg(feature = "ssr")]
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum PreviewError {
    #[error(
        "the preview document does not carry the Page Builder envelope, so the policy of its \
         response cannot be derived from the bytes it serves"
    )]
    MissingEnvelope,
}

/// The only origin allowed to frame a preview document.
///
/// A preview is served by the admin host and embedded by the same host, so another origin cannot
/// open the frame. It is deliberately not `'none'`: the policy governs the document, and the one
/// legitimate embedder is the console that asked for it.
#[cfg(feature = "ssr")]
pub const PREVIEW_FRAME_ANCESTORS: &str = "'self'";

#[cfg(feature = "ssr")]
pub fn pages_server_preview_policy(stylesheet: &str) -> String {
    use base64::{Engine as _, engine::general_purpose::STANDARD as BASE64};
    use sha2::{Digest, Sha256};
    let style_hash = BASE64.encode(Sha256::digest(stylesheet.as_bytes()));
    format!(
        "default-src 'none'; style-src 'sha256-{style_hash}'; img-src 'self' https: data:; \
         media-src 'self' https:; font-src 'self' https: data:; connect-src 'self'; \
         form-action 'self'; base-uri 'none'; frame-ancestors {PREVIEW_FRAME_ANCESTORS}"
    )
}

#[cfg(all(test, feature = "ssr"))]
mod tests {
    use crate::model::PageDetail;

    fn page(document_readable: bool) -> PageDetail {
        PageDetail {
            id: "home".to_string(),
            version: 1,
            status: "published".to_string(),
            template: "default".to_string(),
            updated_at: "2026-11-26T00:00:00Z".to_string(),
            available_locales: vec!["en".to_string()],
            saved_draft_locales: None,
            channel_slugs: Vec::new(),
            translation: None,
            body: None,
            document_readable,
        }
    }

    #[test]
    fn preview_requires_current_page_source_access_and_exact_page_identity() {
        assert!(super::ensure_preview_page_access(&page(true), "home").is_ok());
        assert!(matches!(
            super::ensure_preview_page_access(&page(false), "home"),
            Err(crate::browser_intent::PagesBrowserIntentError::DocumentUnavailable)
        ));
        assert!(matches!(
            super::ensure_preview_page_access(&page(true), "other"),
            Err(crate::browser_intent::PagesBrowserIntentError::PageMismatch { expected, actual })
                if expected == "other" && actual == "home"
        ));
    }

    #[test]
    fn saved_preview_never_substitutes_another_locale_or_a_starter() {
        let mut localized = page(true);
        assert!(matches!(
            super::exact_preview_body(&localized, "fr"),
            Err(crate::browser_intent::PagesBrowserIntentError::LocalizedDocumentNotFound)
        ));
        localized.body = Some(crate::model::PageBody {
            locale: "en".to_string(),
            content: "{}".to_string(),
            format: rustok_page_builder_ports::document::PAGE_BUILDER_DOCUMENT_FORMAT.to_string(),
            content_json: None,
            updated_at: localized.updated_at.clone(),
            state: "draft".to_string(),
        });
        assert!(super::exact_preview_body(&localized, "en").is_ok());
        assert!(super::exact_preview_body(&localized, "en-GB").is_err());
        assert!(super::exact_preview_body(&localized, "fr").is_err());
        localized.body.as_mut().unwrap().format = "html".to_string();
        assert!(super::exact_preview_body(&localized, "en").is_err());
    }

    #[tokio::test]
    async fn preview_requires_a_verified_owner_before_reading_a_draft_token() {
        use rustok_page_builder_admin::InMemorySsrDraftSessionStore;
        let snapshot = crate::builder::PagesBuilderSaveSnapshot {
            token: None,
            tenant_slug: None,
            page_id: "home".to_string(),
            document_locale: None,
            default_locale: "en".to_string(),
            owner: None,
        };
        let result = super::render_server_preview(
            snapshot,
            &InMemorySsrDraftSessionStore::editor_default(),
            Some("legacy-token"),
            serde_json::json!({}),
            None,
        )
        .await;
        assert!(matches!(
            result,
            Err(crate::browser_intent::PagesBrowserIntentError::Draft(
                rustok_page_builder_admin::SsrDraftSessionError::OwnerMismatch
            ))
        ));
    }

    #[test]
    fn preview_refuses_missing_draft_instead_of_showing_saved_document() {
        use rustok_page_builder_admin::InMemorySsrDraftSessionStore;
        let snapshot = crate::builder::PagesBuilderSaveSnapshot {
            token: None,
            tenant_slug: None,
            page_id: "home".to_string(),
            document_locale: None,
            default_locale: "en".to_string(),
            owner: Some(rustok_page_builder_admin::DraftSessionOwner {
                tenant_id: "tenant".to_string(),
                user_id: "user".to_string(),
            }),
        };
        let draft_store = InMemorySsrDraftSessionStore::editor_default();
        assert!(matches!(
            super::load_preview_session(&snapshot, &page(false), &draft_store, Some("gone-token")),
            Err(crate::browser_intent::PagesBrowserIntentError::DocumentUnavailable)
        ));
        let authorized_page = page(true);
        assert!(matches!(
            super::load_preview_session(
                &snapshot,
                &authorized_page,
                &draft_store,
                Some("gone-token")
            ),
            Err(crate::browser_intent::PagesBrowserIntentError::DraftUnavailable)
        ));
        assert!(
            super::load_preview_session(&snapshot, &authorized_page, &draft_store, None)
                .expect("an authorized preview without a token needs no draft")
                .is_none()
        );
    }

    use super::{PREVIEW_FRAME_ANCESTORS, pages_server_preview_policy};

    fn directive<'a>(policy: &'a str, name: &str) -> &'a str {
        policy
            .split(';')
            .map(str::trim)
            .find(|item| item.starts_with(name))
            .unwrap_or_else(|| panic!("no {name} in {policy}"))
    }

    fn object_sources_denied(policy: &str) -> bool {
        let directives = policy.split(';').map(str::trim).collect::<Vec<_>>();
        let objects = directives
            .iter()
            .copied()
            .filter(|item| item.split_ascii_whitespace().next() == Some("object-src"))
            .collect::<Vec<_>>();
        if objects.is_empty() {
            let defaults = directives
                .iter()
                .copied()
                .filter(|item| item.split_ascii_whitespace().next() == Some("default-src"))
                .collect::<Vec<_>>();
            defaults.len() == 1 && defaults[0] == "default-src 'none'"
        } else {
            objects.len() == 1 && objects[0] == "object-src 'none'"
        }
    }

    #[test]
    fn object_source_check_handles_default_fallback_and_explicit_override() {
        for (policy, denied) in [
            ("default-src 'none'", true),
            ("default-src 'none'; object-src 'none'", true),
            ("default-src 'self'; object-src 'none'", true),
            ("default-src 'none'; object-src https:", false),
            ("default-src 'self'", false),
            ("default-src 'none'; object-src", false),
            ("default-src 'self'; default-src 'none'", false),
            (
                "default-src 'none'; object-src https:; object-src 'none'",
                false,
            ),
        ] {
            assert_eq!(object_sources_denied(policy), denied, "{policy}");
        }
    }

    #[test]
    fn the_policy_names_the_hash_of_the_stylesheet_the_document_carries() {
        let policy = pages_server_preview_policy("body{margin:0}");
        // The base64 of SHA-256("body{margin:0}"), so the assertion names the value a browser
        // computes rather than the shape of an expression.
        let expected = {
            use base64::{Engine as _, engine::general_purpose::STANDARD as BASE64};
            use sha2::{Digest, Sha256};
            BASE64.encode(Sha256::digest(b"body{margin:0}"))
        };
        assert_eq!(
            directive(&policy, "style-src"),
            format!("style-src 'sha256-{expected}'")
        );
        assert_ne!(
            pages_server_preview_policy("body{margin:1px}"),
            policy,
            "a different stylesheet must name a different hash"
        );
    }

    #[test]
    fn the_policy_admits_nothing_the_published_page_could_not_load() {
        let policy = pages_server_preview_policy("");
        assert_eq!(directive(&policy, "default-src"), "default-src 'none'");
        // No script source at all: a preview is a document, not an application.
        assert_eq!(
            policy
                .split(';')
                .map(str::trim)
                .filter(|item| item.starts_with("script-src"))
                .count(),
            0,
            "{policy}"
        );
        // An absent object-src inherits the already-checked default-src 'none'. An explicit
        // object-src must be at least as restrictive, rather than override that fallback.
        assert!(
            object_sources_denied(&policy),
            "object-src must deny plugins explicitly or inherit default-src: {policy}"
        );
        assert_eq!(directive(&policy, "base-uri"), "base-uri 'none'");
    }

    #[test]
    fn the_policy_lets_only_the_console_frame_it() {
        let policy = pages_server_preview_policy("");
        assert_eq!(PREVIEW_FRAME_ANCESTORS, "'self'");
        assert_eq!(
            directive(&policy, "frame-ancestors"),
            "frame-ancestors 'self'"
        );
        assert!(!policy.contains("*"), "{policy}");
    }

    #[test]
    fn a_document_without_the_envelope_is_refused_rather_than_policied() {
        // The policy is derived from the stylesheet the document carries. Markup that carries
        // none cannot be policied from its own bytes, and guessing would either blank the preview
        // or admit a source the page may not use.
        let foreign = "<html><head><style>a{b:c}</style></head><body></body></html>";
        assert_eq!(
            super::pages_server_preview_response(foreign).unwrap_err(),
            super::PreviewError::MissingEnvelope
        );
    }

    #[tokio::test]
    async fn detached_layout_comparison_has_inert_body_and_restrictive_csp() {
        use axum::{body::to_bytes, http::header};
        let stylesheet = "body{margin:0}";
        let html =
            fly::compose_document_html(&fly::PageHead::default(), stylesheet, "<p>Example</p>");
        let response =
            super::isolated_layout_preview_response(&html).expect("canonical renderer envelope");
        let headers = response.headers();
        assert_eq!(headers[header::CACHE_CONTROL], "no-store");
        assert_eq!(headers[header::REFERRER_POLICY], "no-referrer");
        assert_eq!(headers["x-dns-prefetch-control"], "off");
        let policies: Vec<_> = headers
            .get_all(header::CONTENT_SECURITY_POLICY)
            .iter()
            .map(|value| value.to_str().unwrap())
            .collect();
        assert_eq!(policies[0], super::pages_server_preview_policy(stylesheet));
        for rule in [
            "sandbox",
            "form-action 'none'",
            "frame-ancestors 'none'",
            "img-src data:",
            "font-src 'none'",
            "media-src 'none'",
            "connect-src 'none'",
        ] {
            assert!(
                policies[1]
                    .split(';')
                    .map(str::trim)
                    .any(|directive| directive == rule)
            );
        }
        let bytes = to_bytes(response.into_body(), 4096).await.unwrap();
        let body = std::str::from_utf8(&bytes).unwrap();
        assert!(body.contains("</style></head><body inert><p>Example</p>"));
    }

    #[test]
    fn a_composed_document_is_served_under_the_hash_of_its_own_stylesheet() {
        let html = fly::compose_document_html(&fly::PageHead::default(), "body{margin:0}", "<p/>");
        let response = super::pages_server_preview_response(&html).expect("preview response");
        let headers = response.headers();
        assert_eq!(headers.get("cache-control").unwrap(), "no-store");
        assert_eq!(headers.get("referrer-policy").unwrap(), "no-referrer");
        assert_eq!(headers.get("x-content-type-options").unwrap(), "nosniff");
        let policy = headers
            .get("content-security-policy")
            .unwrap()
            .to_str()
            .unwrap();
        assert!(
            policy.contains(&super::pages_server_preview_policy("body{margin:0}")),
            "{policy}"
        );
    }

    #[test]
    fn the_policy_is_a_header_value() {
        // A policy that cannot be sent is a policy that does not exist: `HttpError` falls back to
        // the API deny policy on an invalid header, which would blank the preview silently.
        let policy = pages_server_preview_policy("a{b:c}");
        assert!(axum::http::HeaderValue::try_from(policy.as_str()).is_ok());
    }
}
