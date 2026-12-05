use crate::browser_problem::BROWSER_SAVE_OUTCOME_UNKNOWN_CODE;
use crate::model::{PageDetail, PageMutationResult};
use crate::transport;
#[cfg(feature = "ssr")]
use crate::transport::TransportError;
use leptos::prelude::*;
use rustok_page_builder::dto::{
    PageBuilderCapabilityRequest, PageBuilderCapabilityResponse, PreviewPageBuilderInput,
    PublishPageBuilderInput,
};
use rustok_page_builder::rollout::BuilderCapabilityFlags;
use rustok_page_builder_admin::{
    AdminCanvasController, DraftSessionOwner, PageBuilderAdminFacade, PageBuilderAdminFacadeError,
    PageBuilderAdminFacadeFuture, PageBuilderAdminProviderStatus,
};
use serde_json::{Value, json};
#[cfg(feature = "ssr")]
use sha2::{Digest, Sha256};
use std::sync::Arc;

#[cfg(feature = "ssr")]
use async_trait::async_trait;
#[cfg(feature = "ssr")]
use fly::PageSelection;
#[cfg(feature = "ssr")]
use rustok_api::{Action, Permission, PortActor, PortContext, Resource};
#[cfg(feature = "ssr")]
use rustok_page_builder::adapters::FlyAdapterBackedPageBuilderService;
#[cfg(feature = "ssr")]
use rustok_page_builder::composition::compose_configured_fly_page_builder_handlers;
#[cfg(feature = "ssr")]
use rustok_page_builder::preview_port::PageBuilderPreviewRenderingPort;
#[cfg(feature = "ssr")]
use rustok_page_builder::render::PageBuilderRenderer;
#[cfg(feature = "ssr")]
use rustok_page_builder::runtime_telemetry::ProviderHealthRuntimeTelemetry;
#[cfg(feature = "ssr")]
use rustok_page_builder::service::{
    PageBuilderCapabilityAuthorizer, PageBuilderCapabilityPermissions,
    PageBuilderCapabilityPortPolicies, PageBuilderProjectSaveResult, PageBuilderProjectStore,
    PageBuilderRequestAuth, PageBuilderServiceError, PageBuilderServiceResult,
};
#[cfg(feature = "ssr")]
use rustok_page_builder::static_landing::static_publish_render_policy;
#[cfg(feature = "ssr")]
use std::time::Duration;

const REVISION_CONFLICT: &str = "REVISION_CONFLICT";
#[cfg(feature = "ssr")]
const PAGE_BUILDER_PORT_DEADLINE: Duration = Duration::from_secs(15);

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PagesBuilderSaveSnapshot {
    pub token: Option<String>,
    pub tenant_slug: Option<String>,
    pub page_id: String,
    /// Exact document translation. The default locale is presentation only.
    pub document_locale: Option<String>,
    pub default_locale: String,
    /// Owner binding for the browser-intent draft session (audit §2.5).
    /// `None` keeps the legacy unattributed behavior (internal paths,
    /// tests); the admin endpoint sets the verified user and tenant so
    /// draft sessions cannot be loaded or committed across users.
    pub owner: Option<DraftSessionOwner>,
}

type SnapshotProvider = Arc<dyn Fn() -> PagesBuilderSaveSnapshot + Send + Sync>;
type SavedHandler = Arc<dyn Fn(PageMutationResult, Value) + Send + Sync>;

#[derive(Clone)]
pub struct PagesBuilderFacade {
    snapshot: SnapshotProvider,
    on_saved: SavedHandler,
    provider_status: Option<PageBuilderAdminProviderStatus>,
}

impl PagesBuilderFacade {
    pub fn new(
        snapshot: impl Fn() -> PagesBuilderSaveSnapshot + Send + Sync + 'static,
        on_saved: impl Fn(PageMutationResult, Value) + Send + Sync + 'static,
    ) -> Self {
        Self {
            snapshot: Arc::new(snapshot),
            on_saved: Arc::new(on_saved),
            provider_status: None,
        }
    }

    pub fn with_provider_status(mut self, provider_status: PageBuilderAdminProviderStatus) -> Self {
        self.provider_status = Some(provider_status);
        self
    }

    /// Attach trusted rollout flags as an explicitly unobserved provider status.
    ///
    /// Flag-only consumers — ones that hold the server-owned rollout snapshot but no accepted
    /// deployment-health binding — must not claim an observed SLO state, so the status carries no
    /// health snapshot: the canvas then narrows capabilities from the flags alone and reports the
    /// provider as `unobserved` instead of fabricating health.
    // No host in this repository composes the facade this way yet: the Pages workspace binds the
    // health-aware `with_provider_status` path. The flag-only path is part of the pinned consumer
    // contract (the provider-status and provider-health gates name this method and the
    // `unobserved` status identity), so it is kept for hosts that hold only the server-owned
    // rollout flags. The expectation fails if a caller appears, which retires the attribute.
    #[expect(dead_code)]
    pub fn with_provider_flags(mut self, provider_flags: BuilderCapabilityFlags) -> Self {
        self.provider_status = Some(PageBuilderAdminProviderStatus::unobserved(provider_flags));
        self
    }
}

impl PageBuilderAdminFacade for PagesBuilderFacade {
    fn execute(&self, request: PageBuilderCapabilityRequest) -> PageBuilderAdminFacadeFuture {
        let snapshot = (self.snapshot)();
        let on_saved = Arc::clone(&self.on_saved);
        Box::pin(async move {
            match request {
                PageBuilderCapabilityRequest::Preview(input) => {
                    execute_preview(snapshot, input).await
                }
                PageBuilderCapabilityRequest::Publish(input) => {
                    execute_publish(snapshot, on_saved, input).await
                }
                request => Err(unsupported_request_error(&request)),
            }
        })
    }

    fn provider_status(&self) -> Option<PageBuilderAdminProviderStatus> {
        self.provider_status.clone()
    }
}

fn unsupported_request_error(
    request: &PageBuilderCapabilityRequest,
) -> PageBuilderAdminFacadeError {
    PageBuilderAdminFacadeError::new(format!(
        "Pages consumer facade does not support Page Builder `{}` requests",
        request.capability()
    ))
}

fn pages_request_page_id(
    request: &PageBuilderCapabilityRequest,
) -> Result<&str, PageBuilderAdminFacadeError> {
    match request {
        PageBuilderCapabilityRequest::Preview(input) => Ok(&input.page_id),
        PageBuilderCapabilityRequest::Publish(input) => Ok(&input.page_id),
        request => Err(unsupported_request_error(request)),
    }
}

fn ensure_requested_page(
    snapshot: &PagesBuilderSaveSnapshot,
    requested_page_id: &str,
) -> Result<(), PageBuilderAdminFacadeError> {
    if requested_page_id == snapshot.page_id {
        Ok(())
    } else {
        Err(PageBuilderAdminFacadeError::new(format!(
            "Page Builder requested page `{requested_page_id}`, but Pages is editing `{}`",
            snapshot.page_id
        )))
    }
}

fn noop_saved_handler() -> SavedHandler {
    Arc::new(|_, _| {})
}

#[server(prefix = "/api/fn", endpoint = "pages/page-builder-capability")]
async fn pages_page_builder_capability(
    token: Option<String>,
    tenant_slug: Option<String>,
    page_id: String,
    default_locale: String,
    document_locale: Option<String>,
    request: PageBuilderCapabilityRequest,
) -> Result<PageBuilderCapabilityResponse, ServerFnError> {
    #[cfg(feature = "ssr")]
    {
        dispatch_pages_page_builder_capability(
            PagesBuilderSaveSnapshot {
                token,
                tenant_slug,
                page_id,
                document_locale,
                default_locale,
                owner: None,
            },
            noop_saved_handler(),
            request,
        )
        .await
        .map_err(|error| ServerFnError::ServerError(error.to_string()))
    }
    #[cfg(not(feature = "ssr"))]
    {
        let _ = (
            token,
            tenant_slug,
            page_id,
            default_locale,
            document_locale,
            request,
        );
        Err(ServerFnError::new(
            "pages/page-builder-capability requires the `ssr` feature",
        ))
    }
}

/// The preview capability of this consumer, for a caller that has already resolved the principal.
///
/// The intent endpoint and the host preview route both reach the same render through this, so a
/// preview they answer cannot differ in policy, rollout gating or authorization.
pub(crate) async fn execute_preview_capability(
    snapshot: PagesBuilderSaveSnapshot,
    input: PreviewPageBuilderInput,
) -> Result<PageBuilderCapabilityResponse, PageBuilderAdminFacadeError> {
    execute_preview(snapshot, input).await
}

async fn execute_preview(
    snapshot: PagesBuilderSaveSnapshot,
    input: PreviewPageBuilderInput,
) -> Result<PageBuilderCapabilityResponse, PageBuilderAdminFacadeError> {
    let requested_page_id = input.page_id.clone();
    let requested_runtime_scenario_id = input.runtime.scenario_id.clone();
    let response = dispatch_pages_page_builder_capability(
        snapshot,
        noop_saved_handler(),
        PageBuilderCapabilityRequest::Preview(input),
    )
    .await?;
    match response {
        PageBuilderCapabilityResponse::Preview(result)
            if result.page_id == requested_page_id
                && result.runtime_scenario_id == requested_runtime_scenario_id =>
        {
            Ok(PageBuilderCapabilityResponse::Preview(result))
        }
        PageBuilderCapabilityResponse::Preview(result) if result.page_id != requested_page_id => {
            Err(PageBuilderAdminFacadeError::new(format!(
                "Page Builder preview returned page `{}`, but Pages requested `{requested_page_id}`",
                result.page_id
            )))
        }
        PageBuilderCapabilityResponse::Preview(result) => {
            Err(PageBuilderAdminFacadeError::new(format!(
                "Page Builder preview returned runtime scenario `{:?}`, but Pages requested `{:?}`",
                result.runtime_scenario_id, requested_runtime_scenario_id
            )))
        }
        response => Err(PageBuilderAdminFacadeError::new(format!(
            "Page Builder capability transport returned `{}` for a preview request",
            response.capability()
        ))),
    }
}

async fn execute_publish(
    snapshot: PagesBuilderSaveSnapshot,
    on_saved: SavedHandler,
    input: PublishPageBuilderInput,
) -> Result<PageBuilderCapabilityResponse, PageBuilderAdminFacadeError> {
    let requested_page_id = input.page_id.clone();
    let response = dispatch_pages_page_builder_capability(
        snapshot,
        on_saved,
        PageBuilderCapabilityRequest::Publish(input),
    )
    .await?;
    match response {
        PageBuilderCapabilityResponse::Publish(result) if result.page_id == requested_page_id => {
            Ok(PageBuilderCapabilityResponse::Publish(result))
        }
        PageBuilderCapabilityResponse::Publish(result) => Err(post_commit_facade_error(format!(
            "Page Builder publish returned page `{}`, but Pages requested `{requested_page_id}`",
            result.page_id
        ))),
        response => Err(post_commit_facade_error(format!(
            "Page Builder capability transport returned `{}` for a publish request",
            response.capability()
        ))),
    }
}

#[cfg(feature = "ssr")]
async fn dispatch_pages_page_builder_capability(
    snapshot: PagesBuilderSaveSnapshot,
    on_saved: SavedHandler,
    request: PageBuilderCapabilityRequest,
) -> Result<PageBuilderCapabilityResponse, PageBuilderAdminFacadeError> {
    let requested_page_id = pages_request_page_id(&request)?.to_string();
    ensure_requested_page(&snapshot, &requested_page_id)?;

    let token = required_snapshot_value(snapshot.token, "access token")?;
    let tenant_slug = required_snapshot_value(snapshot.tenant_slug, "tenant")?;
    let trusted_rollout = crate::builder_rollout_settings::fetch_pages_builder_rollout_snapshot(
        Some(token.clone()),
        Some(tenant_slug.clone()),
    )
    .await
    .map_err(|error| PageBuilderAdminFacadeError::new(error.to_string()))?;
    if tenant_slug != trusted_rollout.tenant_slug {
        return Err(PageBuilderAdminFacadeError::new(format!(
            "Pages tenant `{tenant_slug}` does not match routed tenant `{}`",
            trusted_rollout.tenant_slug
        )));
    }
    let verified_user =
        rustok_auth_ui::transport::fetch_current_user(token.clone(), tenant_slug.clone())
            .await
            .map_err(|error| PageBuilderAdminFacadeError::new(error.to_string()))?
            .ok_or_else(|| PageBuilderAdminFacadeError::new("Authenticated user was not found"))?;
    let permissions = page_builder_permissions_from_effective(&verified_user.permissions);
    let actor_id = verified_user.id;
    let auth = PageBuilderRequestAuth::new(permissions);
    let context = match &request {
        PageBuilderCapabilityRequest::Preview(input) => PortContext::new(
            tenant_slug.clone(),
            PortActor::user(actor_id.clone()),
            snapshot.default_locale.clone(),
            format!("page-builder-preview:{}", input.page_id),
        )
        .with_deadline(PAGE_BUILDER_PORT_DEADLINE),
        PageBuilderCapabilityRequest::Publish(input) => PortContext::new(
            tenant_slug.clone(),
            PortActor::user(actor_id.clone()),
            snapshot.default_locale.clone(),
            format!("page-builder:{}:{}", input.page_id, input.revision_id),
        )
        .with_deadline(PAGE_BUILDER_PORT_DEADLINE)
        // The port policy key must distinguish two different projects
        // submitted against the same revision. A revision-only key silently
        // conflates different attempted writes before Pages sees their
        // canonical idempotency hashes.
        .with_idempotency_key(document_save_attempt_key(
            &tenant_slug,
            &actor_id,
            &input.page_id,
            &input.revision_id,
            &snapshot.default_locale,
            &input.project_data,
        )),
        request => return Err(unsupported_request_error(request)),
    };

    let renderer = PagesPageBuilderRenderer {
        token: token.clone(),
        tenant_slug: tenant_slug.clone(),
        actor_id: actor_id.clone(),
        page_id: snapshot.page_id.clone(),
        document_locale: snapshot.document_locale.clone(),
    };
    let store = PagesPageBuilderProjectStore {
        token,
        tenant_slug,
        actor_id,
        page_id: snapshot.page_id,
        default_locale: snapshot.default_locale,
        document_locale: snapshot.document_locale,
        on_saved,
    };
    let expected_capability = request.capability();
    let effective_flags = trusted_rollout.effective_runtime_flags();
    // The Pages host routes the port's "Publish" capability to
    // `PageService::save_document`, which persists the working copy and
    // itself enforces `pages:update` (for a published page the public
    // body stays untouched until the separate publication flow). The
    // authorizer mirrors that backend contract: saving a draft requires
    // the update permission, while real publication (`publish_reviewed`)
    // keeps requiring `pages:publish` inside the Pages module. Hosts
    // whose store genuinely publishes keep the shared default mapping.
    let service = FlyAdapterBackedPageBuilderService::with_telemetry(
        store,
        renderer,
        ProviderHealthRuntimeTelemetry::default(),
    );
    let handlers = compose_configured_fly_page_builder_handlers(
        service,
        effective_flags,
        PageBuilderCapabilityPortPolicies::default(),
        PageBuilderCapabilityAuthorizer::new(PageBuilderCapabilityPermissions {
            preview: Permission::new(Resource::Pages, Action::Read),
            tree: Permission::new(Resource::Pages, Action::Read),
            properties: Permission::new(Resource::Pages, Action::Update),
            publish: Permission::new(Resource::Pages, Action::Update),
        }),
    )
    .map_err(|error| PageBuilderAdminFacadeError::new(error.to_string()))?;
    let response = handlers
        .handle(&context, &auth, request)
        .await
        .map_err(facade_service_error)?;
    if response.capability() != expected_capability {
        return Err(PageBuilderAdminFacadeError::new(format!(
            "Page Builder composition returned `{}` for a `{expected_capability}` request",
            response.capability()
        )));
    }
    Ok(response)
}

#[cfg(not(feature = "ssr"))]
async fn dispatch_pages_page_builder_capability(
    snapshot: PagesBuilderSaveSnapshot,
    on_saved: SavedHandler,
    request: PageBuilderCapabilityRequest,
) -> Result<PageBuilderCapabilityResponse, PageBuilderAdminFacadeError> {
    let requested_page_id = pages_request_page_id(&request)?.to_string();
    ensure_requested_page(&snapshot, &requested_page_id)?;
    let expected_capability = request.capability();
    let published_project = match &request {
        PageBuilderCapabilityRequest::Publish(input) => Some(input.project_data.clone()),
        PageBuilderCapabilityRequest::Preview(_) => None,
        request => return Err(unsupported_request_error(request)),
    };
    let token = snapshot.token.clone();
    let tenant_slug = snapshot.tenant_slug.clone();
    let response = pages_page_builder_capability(
        token.clone(),
        tenant_slug.clone(),
        snapshot.page_id.clone(),
        snapshot.default_locale,
        snapshot.document_locale.clone(),
        request,
    )
    .await
    .map_err(|error| facade_server_function_error(error, published_project.is_some()))?;
    if response.capability() != expected_capability {
        let message = format!(
            "Page Builder capability endpoint returned `{}` for a `{expected_capability}` request",
            response.capability()
        );
        return Err(if published_project.is_some() {
            post_commit_facade_error(message)
        } else {
            PageBuilderAdminFacadeError::new(message)
        });
    }
    if let Some(project_data) = published_project {
        let PageBuilderCapabilityResponse::Publish(result) = &response else {
            return Err(post_commit_facade_error(
                "Pages save endpoint returned a non-publish response for a publish request",
            ));
        };
        if result.page_id != requested_page_id || result.revision_id.trim().is_empty() {
            return Err(post_commit_facade_error(
                "Pages save response has an invalid page or revision identity",
            ));
        }
        let saved_page = transport::fetch_page_for_document(
            token,
            tenant_slug,
            requested_page_id.clone(),
            snapshot.document_locale.as_deref(),
        )
        .await
        .map_err(post_commit_facade_error)?
        .ok_or_else(|| {
            post_commit_facade_error("Pages document was not found after Page Builder publish")
        })?;
        let current_revision = persisted_revision(&saved_page, &requested_page_id)
            .map_err(post_commit_facade_error)?;
        ensure_publish_receipt_is_current(&result.revision_id, &current_revision)?;
        on_saved(PageMutationResult::from(&saved_page), project_data);
    }
    Ok(response)
}

fn page_locale(page: &PageDetail, default_locale: String) -> String {
    page.body
        .as_ref()
        .map(|body| body.locale.clone())
        .or_else(|| {
            page.translation
                .as_ref()
                .map(|translation| translation.locale.clone())
        })
        .unwrap_or(default_locale)
}

/// A receipt acknowledges the revision produced by that exact request, not whichever
/// revision happens to be current when the browser refreshes its surrounding page state.
#[cfg(any(not(feature = "ssr"), test))]
fn ensure_publish_receipt_is_current(
    receipt_revision: &str,
    current_revision: &str,
) -> Result<(), PageBuilderAdminFacadeError> {
    if receipt_revision == current_revision {
        return Ok(());
    }
    Err(PageBuilderAdminFacadeError::with_stable_code(
        format!(
            "Pages document advanced after this save receipt: committed revision `{receipt_revision}`, current revision `{current_revision}`; reload the latest document before editing again"
        ),
        REVISION_CONFLICT,
    ))
}

fn persisted_revision(
    page: &PageDetail,
    expected_page_id: &str,
) -> Result<String, PageBuilderAdminFacadeError> {
    if page.id != expected_page_id || !page.document_readable {
        return Err(PageBuilderAdminFacadeError::new(
            "Pages save observation has an invalid or unreadable page identity",
        ));
    }
    let revision = page_revision(page);
    if revision.starts_with("page:") {
        Err(PageBuilderAdminFacadeError::new(
            "Pages document save succeeded without a persisted body revision",
        ))
    } else {
        Ok(revision)
    }
}

fn post_commit_facade_error(error: impl std::fmt::Display) -> PageBuilderAdminFacadeError {
    PageBuilderAdminFacadeError::with_stable_code(
        format!("Unable to confirm the Pages save: {error}"),
        BROWSER_SAVE_OUTCOME_UNKNOWN_CODE,
    )
}

#[cfg(any(not(feature = "ssr"), test))]
fn facade_server_function_error(
    error: ServerFnError,
    is_save: bool,
) -> PageBuilderAdminFacadeError {
    // Only a server-returned application rejection is known to have
    // been classified by the server. A transport or decoding failure
    // may occur after the mutation and its receipt have committed.
    if is_save && !matches!(&error, ServerFnError::ServerError(_)) {
        post_commit_facade_error(error)
    } else {
        PageBuilderAdminFacadeError::new(error.to_string())
    }
}

#[cfg(feature = "ssr")]
fn required_snapshot_value(
    value: Option<String>,
    label: &str,
) -> Result<String, PageBuilderAdminFacadeError> {
    value
        .filter(|value| !value.trim().is_empty())
        .ok_or_else(|| PageBuilderAdminFacadeError::new(format!("Pages {label} is missing")))
}

#[cfg(feature = "ssr")]
fn page_builder_permissions_from_effective(effective: &[String]) -> Vec<Permission> {
    // The editor always needs to read the document it renders; write
    // capabilities mirror the user's effective Pages grants through the
    // single capability mapping in `access.rs`, so the UI capabilities and
    // the port authorization can never drift apart.
    let capabilities = crate::access::pages_editor_permissions_from_effective(effective);
    let mut permissions = vec![Permission::new(Resource::Pages, Action::Read)];
    if capabilities.edit {
        permissions.push(Permission::new(Resource::Pages, Action::Update));
    }
    if capabilities.publish {
        permissions.push(Permission::new(Resource::Pages, Action::Publish));
    }
    permissions
}

#[cfg(feature = "ssr")]
fn facade_service_error(error: PageBuilderServiceError) -> PageBuilderAdminFacadeError {
    let message = error.to_string();
    // A recovery error may contain the text of a lower-level conflict.
    // Its explicit unknown-outcome classification takes precedence.
    if message.contains(BROWSER_SAVE_OUTCOME_UNKNOWN_CODE) {
        return PageBuilderAdminFacadeError::with_stable_code(
            message,
            BROWSER_SAVE_OUTCOME_UNKNOWN_CODE,
        );
    }
    if message.contains(REVISION_CONFLICT) {
        return PageBuilderAdminFacadeError::with_stable_code(message, REVISION_CONFLICT);
    }
    PageBuilderAdminFacadeError::new(message)
}

#[cfg(feature = "ssr")]
#[derive(Clone)]
struct PagesPageBuilderProjectStore {
    token: String,
    tenant_slug: String,
    actor_id: String,
    page_id: String,
    default_locale: String,
    document_locale: Option<String>,
    on_saved: SavedHandler,
}

#[cfg(feature = "ssr")]
impl PagesPageBuilderProjectStore {
    fn ensure_context(&self, context: &PortContext) -> PageBuilderServiceResult<()> {
        ensure_port_context(context, &self.tenant_slug, &self.actor_id, "store")
    }

    fn ensure_page_id(&self, page_id: &str) -> PageBuilderServiceResult<()> {
        if page_id == self.page_id {
            Ok(())
        } else {
            Err(PageBuilderServiceError::Validation(format!(
                "Page Builder requested page `{page_id}`, but Pages store owns `{}`",
                self.page_id
            )))
        }
    }
}

#[cfg(feature = "ssr")]
#[async_trait]
impl PageBuilderProjectStore for PagesPageBuilderProjectStore {
    async fn load_project(
        &self,
        context: &PortContext,
        page_id: &str,
    ) -> PageBuilderServiceResult<Option<Value>> {
        self.ensure_context(context)?;
        self.ensure_page_id(page_id)?;
        let page = transport::fetch_page_for_document(
            Some(self.token.clone()),
            Some(self.tenant_slug.clone()),
            page_id.to_string(),
            self.document_locale.as_deref(),
        )
        .await
        .map_err(|error| PageBuilderServiceError::Runtime(error.to_string()))?;
        if let Some(page) = page {
            // The starter document must not stand in for a document this principal is not
            // shown: a capability that passed the preflight with read authority only stops
            // here instead of previewing a page that is not the stored one.
            ensure_document_readable(&page)?;
            let seed = crate::core::edit_form_seed_from_page(&page, &self.default_locale);
            let mut project = crate::core::parse_project_data(&seed.project_data_text)
                .map_err(|error| PageBuilderServiceError::Validation(error.to_string()))?;
            if !page.template.is_empty() && page.template != "default" {
                // A page that names a template is only meaningful composed into it. When
                // the composition fails, report it: silently falling back to the bare
                // project would preview — and let the author keep editing — a document
                // that is not the one being published (audit §6.2).
                let locale = page_locale(&page, self.default_locale.clone());
                let composed = transport::preview_page_template_document(
                    Some(self.token.clone()),
                    Some(self.tenant_slug.clone()),
                    page.template.clone(),
                    locale,
                    seed.project_data_text.clone(),
                )
                .await
                .map_err(|error| {
                    PageBuilderServiceError::Runtime(format!(
                        "Pages template `{}` could not be composed for the builder: {error}",
                        page.template
                    ))
                })?;
                project = serde_json::from_str::<Value>(&composed).map_err(|error| {
                    PageBuilderServiceError::Runtime(format!(
                        "Pages template `{}` returned an invalid composed document: {error}",
                        page.template
                    ))
                })?;
            }
            let canonical = canonicalize_builder_project(project)
                .map_err(|error| PageBuilderServiceError::Validation(error.to_string()))?;
            Ok(Some(canonical))
        } else {
            Ok(None)
        }
    }

    async fn save_project(
        &self,
        context: &PortContext,
        page_id: &str,
        revision_id: &str,
        project_data: Value,
    ) -> PageBuilderServiceResult<PageBuilderProjectSaveResult> {
        self.ensure_context(context)?;
        self.ensure_page_id(page_id)?;
        let document_locale = self.document_locale.as_deref().ok_or_else(|| {
            PageBuilderServiceError::Validation("Saving requires an exact document locale".into())
        })?;
        let current_page = transport::fetch_page_for_document(
            Some(self.token.clone()),
            Some(self.tenant_slug.clone()),
            page_id.to_string(),
            self.document_locale.as_deref(),
        )
        .await
        .map_err(|error| PageBuilderServiceError::Runtime(error.to_string()))?
        .ok_or_else(|| {
            PageBuilderServiceError::Runtime("Pages document no longer exists".into())
        })?;
        // A withheld document has no readable revision: comparing against it would report
        // lost authority (for example a permission revoked during the session) as a
        // revision conflict, which invites a reload-and-retry that cannot succeed.
        ensure_document_readable(&current_page)?;
        // Never pre-empt the Pages receipt lookup with a stale-revision
        // rejection. After a committed save loses its response, the persisted
        // page revision has advanced but the original stable request ID must
        // still recover its *original* acknowledgement. Pages enforces CAS for
        // every genuinely new request inside its own write transaction.
        let project_data = canonicalize_builder_project(project_data)
            .map_err(|error| PageBuilderServiceError::Validation(error.to_string()))?;
        let locale = document_locale.to_string();
        let request_id = document_save_attempt_key(
            &self.tenant_slug,
            &self.actor_id,
            page_id,
            revision_id,
            &locale,
            &project_data,
        );
        // An HTTP timeout can happen *after* Pages committed the body and its
        // receipt. Query that exact operation before reporting failure or
        // allowing another edit. Do not probe deterministic GraphQL rejections,
        // auth failures, or HTTP 4xx validation errors: those remain failures.
        let saved_page = match transport::save_page_document_with_key(
            Some(self.token.clone()),
            Some(self.tenant_slug.clone()),
            page_id.to_string(),
            revision_id.to_string(),
            locale,
            project_data.clone(),
            Some(request_id.clone()),
        )
        .await
        {
            Ok(page) => page,
            Err(error) if document_save_might_have_committed(&error) => {
                match transport::fetch_page_document_save_receipt(
                    Some(self.token.clone()),
                    Some(self.tenant_slug.clone()),
                    page_id.to_string(),
                    request_id,
                )
                .await
                {
                    Ok(Some(receipt)) => receipt,
                    Ok(None) => {
                        return Err(PageBuilderServiceError::Runtime(format!(
                            "{BROWSER_SAVE_OUTCOME_UNKNOWN_CODE}: {error}; the save receipt is not yet visible; preserve the draft and reconcile before a new save"
                        )));
                    }
                    Err(probe_error) => {
                        return Err(PageBuilderServiceError::Runtime(format!(
                            "{BROWSER_SAVE_OUTCOME_UNKNOWN_CODE}: {error}; save receipt lookup also failed: {probe_error}; preserve the draft"
                        )));
                    }
                }
            }
            Err(error) => {
                return Err(PageBuilderServiceError::Runtime(error.to_string()));
            }
        };
        if crate::core::document_locale(&saved_page) != Some(document_locale)
            || saved_page
                .body
                .as_ref()
                .is_none_or(|body| body.locale != document_locale)
        {
            return Err(post_commit_observation_error(
                "Save receipt belongs to a different document locale",
            ));
        }
        let saved_revision =
            persisted_revision(&saved_page, page_id).map_err(post_commit_observation_error)?;

        // The initial read above is needed for locale and permission checks, but it cannot
        // prove that a replayed receipt is still current: another session may commit after
        // that read and before this save/receipt lookup completes. Re-read after resolving the
        // receipt so a delayed retry cannot publish an older acknowledgement as current.
        let current_page = transport::fetch_page_for_document(
            Some(self.token.clone()),
            Some(self.tenant_slug.clone()),
            page_id.to_string(),
            self.document_locale.as_deref(),
        )
        .await
        .map_err(post_commit_observation_error)?
        .ok_or_else(|| post_commit_observation_error("Pages document no longer exists"))?;
        ensure_document_readable(&current_page).map_err(post_commit_observation_error)?;
        if current_page.id != page_id {
            return Err(post_commit_observation_error(
                "Pages observation returned a different page",
            ));
        }
        ensure_receipt_not_superseded(revision_id, &page_revision(&current_page), &saved_revision)?;
        let result = PageBuilderProjectSaveResult {
            page_id: current_page.id.clone(),
            revision_id: saved_revision,
            published: current_page.status.eq_ignore_ascii_case("published"),
        };
        (self.on_saved)(PageMutationResult::from(&current_page), project_data);
        Ok(result)
    }
}

#[cfg(feature = "ssr")]
#[derive(Debug, Clone)]
struct PagesPageBuilderRenderer {
    token: String,
    tenant_slug: String,
    actor_id: String,
    page_id: String,
    document_locale: Option<String>,
}

#[cfg(feature = "ssr")]
#[async_trait]
impl PageBuilderPreviewRenderingPort for PagesPageBuilderRenderer {
    async fn render_preview(
        &self,
        context: &PortContext,
        input: &PreviewPageBuilderInput,
    ) -> PageBuilderServiceResult<String> {
        ensure_port_context(context, &self.tenant_slug, &self.actor_id, "renderer")?;
        if input.page_id != self.page_id {
            return Err(PageBuilderServiceError::Validation(format!(
                "Page Builder preview requested page `{}`, but Pages renderer owns `{}`",
                input.page_id, self.page_id
            )));
        }
        let page = transport::fetch_page_for_document(
            Some(self.token.clone()),
            Some(self.tenant_slug.clone()),
            self.page_id.clone(),
            self.document_locale.as_deref(),
        )
        .await
        .map_err(|error| PageBuilderServiceError::Runtime(error.to_string()))?
        .ok_or_else(|| {
            PageBuilderServiceError::Runtime("Pages document no longer exists".into())
        })?;
        ensure_document_readable(&page)?;
        // The preview is rendered with the publish compiler's own policy, so it never
        // shows a resource (for example an `http://` image) that the static publication
        // of this page would then reject (audit §6.2).
        PageBuilderRenderer
            .render_runtime_document_html(
                input.project_data.clone(),
                PageSelection::First,
                static_publish_render_policy(),
                input.runtime.context.clone(),
            )
            .map_err(|error| PageBuilderServiceError::Runtime(error.to_string()))
    }
}

/// Once a save/receipt has succeeded, an unavailable observation cannot
/// establish that the write failed. Preserve the prepared operation so a
/// later retry can recover the same idempotent receipt.
#[cfg(feature = "ssr")]
fn post_commit_observation_error(error: impl std::fmt::Display) -> PageBuilderServiceError {
    PageBuilderServiceError::Runtime(format!(
        "{BROWSER_SAVE_OUTCOME_UNKNOWN_CODE}: unable to verify committed page: {error}"
    ))
}

/// A retry may replay an older successful receipt after a later session has saved.
/// Do not present that old acknowledgement as the current document revision.
#[cfg(feature = "ssr")]
fn ensure_receipt_not_superseded(
    expected_revision: &str,
    observed_revision: &str,
    receipt_revision: &str,
) -> PageBuilderServiceResult<()> {
    // This check runs after a fresh page read. Only the exact committed revision
    // proves that the receipt still describes the current document; seeing the old
    // expected revision is either a stale read or a superseded/uncertain save.
    if observed_revision == receipt_revision {
        return Ok(());
    }
    Err(PageBuilderServiceError::Runtime(format!(
        "{REVISION_CONFLICT}: save receipt committed revision `{receipt_revision}`, but the current page is `{observed_revision}` (request expected `{expected_revision}`)"
    )))
}

/// Whether the transport error might have happened after the server commit.
/// GraphQL business rejections and authorization errors are final, not receipt
/// recovery candidates; HTTP 408/429/5xx and network failures may be ambiguous.
#[cfg(all(test, feature = "ssr"))]
mod ssr_save_receipt_revision_tests {
    use super::*;

    #[test]
    fn post_commit_observation_failure_remains_unknown_even_with_nested_conflict_text() {
        let error = post_commit_observation_error("REVISION_CONFLICT: observation failed");
        let facade = facade_service_error(error);
        assert_eq!(
            facade.stable_code.as_deref(),
            Some(BROWSER_SAVE_OUTCOME_UNKNOWN_CODE)
        );
    }

    #[test]
    fn a_receipt_is_current_only_when_the_fresh_page_read_matches_its_committed_revision() {
        assert!(ensure_receipt_not_superseded("rev-1", "rev-2", "rev-2").is_ok());

        let stale = ensure_receipt_not_superseded("rev-1", "rev-1", "rev-2")
            .expect_err("the submitted revision cannot prove that a committed receipt is current");
        assert!(stale.to_string().contains(REVISION_CONFLICT));
    }

    #[test]
    fn a_replayed_receipt_is_rejected_after_a_later_session_commits() {
        let error = ensure_receipt_not_superseded("rev-1", "rev-3", "rev-2")
            .expect_err("a superseded receipt must not acknowledge the stale editor");
        assert!(error.to_string().contains(REVISION_CONFLICT));
        assert!(error.to_string().contains("rev-3"));
    }
}

#[cfg(test)]
mod save_receipt_revision_tests {
    use super::*;

    #[test]
    fn post_commit_failure_does_not_become_a_definite_rejection() {
        let error = post_commit_facade_error("PAGE_DOCUMENT_REVISION_CONFLICT: observation failed");
        assert_eq!(
            error.stable_code.as_deref(),
            Some(BROWSER_SAVE_OUTCOME_UNKNOWN_CODE)
        );
        let roundtrip = PageBuilderAdminFacadeError::new(error.to_string());
        assert_eq!(
            roundtrip.stable_code.as_deref(),
            Some(BROWSER_SAVE_OUTCOME_UNKNOWN_CODE)
        );
    }

    #[test]
    fn server_function_application_rejections_keep_their_classification() {
        let conflict = facade_server_function_error(
            ServerFnError::ServerError("stale revision (REVISION_CONFLICT)".to_string()),
            true,
        );
        assert_eq!(conflict.stable_code.as_deref(), Some(REVISION_CONFLICT));
        let rejected = facade_server_function_error(
            ServerFnError::ServerError("document validation failed".to_string()),
            true,
        );
        assert!(rejected.stable_code.is_none());
    }

    #[test]
    fn replayed_receipt_is_not_acknowledged_as_a_newer_page_revision() {
        assert!(ensure_publish_receipt_is_current("rev-2", "rev-2").is_ok());

        let error = ensure_publish_receipt_is_current("rev-2", "rev-3")
            .expect_err("a later page revision must fence the stale save receipt");
        assert_eq!(error.stable_code.as_deref(), Some(REVISION_CONFLICT));
        assert!(error.message.contains("rev-2"));
        assert!(error.message.contains("rev-3"));
    }
}

#[cfg(feature = "ssr")]
fn document_save_might_have_committed(error: &TransportError) -> bool {
    match error {
        TransportError::Network => true,
        TransportError::Http(status) => {
            let code = status.split_whitespace().next().unwrap_or("");
            matches!(code, "408" | "429")
                || code
                    .parse::<u16>()
                    .is_ok_and(|code| (500..=599).contains(&code))
        }
        TransportError::Graphql(_) | TransportError::Unauthorized => false,
    }
}

/// Stable across retries of the same canonical save, but changes when the
/// actor, page, observed revision or document changes. PageService still
/// verifies the full normalized payload hash before accepting a replay.
#[cfg(feature = "ssr")]
fn document_save_attempt_key(
    tenant_slug: &str,
    actor_id: &str,
    page_id: &str,
    observed_revision: &str,
    locale: &str,
    project: &Value,
) -> String {
    let mut digest = Sha256::new();
    for field in [tenant_slug, actor_id, page_id, observed_revision, locale] {
        digest.update(field.as_bytes());
        digest.update([0]);
    }
    digest.update(project.to_string().as_bytes());
    format!("fly-save-v1:{}", hex::encode(digest.finalize()))
}

#[cfg(feature = "ssr")]
fn ensure_port_context(
    context: &PortContext,
    tenant_slug: &str,
    actor_id: &str,
    port: &str,
) -> PageBuilderServiceResult<()> {
    if context.tenant_id.as_str() != tenant_slug {
        return Err(PageBuilderServiceError::Forbidden(format!(
            "Page Builder context tenant `{}` does not match Pages {port} tenant `{tenant_slug}`",
            context.tenant_id
        )));
    }
    if context.actor.id.as_str() != actor_id {
        return Err(PageBuilderServiceError::Forbidden(format!(
            "Page Builder context actor `{}` does not match verified Pages {port} actor `{actor_id}`",
            context.actor.id
        )));
    }
    Ok(())
}

pub fn controller_from_project(
    page_id: &str,
    revision_id: &str,
    raw_project: &str,
) -> Result<AdminCanvasController, PageBuilderAdminFacadeError> {
    let project = crate::core::parse_project_data(raw_project)
        .map_err(|error| PageBuilderAdminFacadeError::new(error.to_string()))?;
    let project = canonicalize_builder_project(project)?;
    AdminCanvasController::new(page_id, revision_id, project)
        .map_err(|error| PageBuilderAdminFacadeError::new(error.to_string()))
}

/// Refuses a page whose authoring document is withheld from the principal.
///
/// The project store reads a page before it loads or saves its document. A
/// withheld document arrives as an absent body, which is also how a page with
/// no document yet arrives; only `document_readable` tells them apart. Both
/// store operations stop here, so the starter document is never loaded in
/// place of a withheld one and a save is never compared against a revision the
/// principal cannot read.
#[cfg(feature = "ssr")]
fn ensure_document_readable(page: &PageDetail) -> PageBuilderServiceResult<()> {
    if page.document_readable {
        Ok(())
    } else {
        Err(PageBuilderServiceError::Forbidden(
            crate::core::DOCUMENT_UNAVAILABLE_MESSAGE.to_string(),
        ))
    }
}

pub fn page_revision(page: &PageDetail) -> String {
    page.body
        .as_ref()
        .map(|body| body.updated_at.clone())
        .filter(|revision| !revision.trim().is_empty())
        .unwrap_or_else(|| format!("page:{}:initial", page.id))
}

pub fn canonicalize_builder_project(
    mut project: Value,
) -> Result<Value, PageBuilderAdminFacadeError> {
    let project_object = project.as_object_mut().ok_or_else(|| {
        PageBuilderAdminFacadeError::new("Page Builder project root must be an object")
    })?;
    let pages = project_object
        .entry("pages".to_string())
        .or_insert_with(|| Value::Array(Vec::new()));
    let pages = pages.as_array_mut().ok_or_else(|| {
        PageBuilderAdminFacadeError::new("Page Builder project `pages` must be an array")
    })?;
    if pages.is_empty() {
        pages.push(default_page());
    }

    for (page_index, page) in pages.iter_mut().enumerate() {
        let page = page.as_object_mut().ok_or_else(|| {
            PageBuilderAdminFacadeError::new(format!(
                "Page Builder page at index {page_index} must be an object"
            ))
        })?;
        if page.get("component").is_none_or(Value::is_null) {
            page.insert("component".to_string(), default_root_component());
        }
        if page.get("id").is_none_or(Value::is_null) {
            page.insert(
                "id".to_string(),
                Value::String(format!("page-{page_index}")),
            );
        }
    }

    Ok(project)
}

fn default_page() -> Value {
    json!({
        "id": "main",
        "component": default_root_component()
    })
}

fn default_root_component() -> Value {
    json!({
        "id": "root",
        "type": "wrapper",
        "components": []
    })
}

#[cfg(all(test, feature = "ssr"))]
mod document_gate_tests {
    use super::*;

    fn page_without_body(document_readable: bool) -> PageDetail {
        PageDetail {
            id: "page-1".to_string(),
            version: 3,
            status: "published".to_string(),
            template: "default".to_string(),
            updated_at: "2026-11-10T00:00:00Z".to_string(),
            available_locales: vec!["en".to_string()],
            saved_draft_locales: None,
            channel_slugs: Vec::new(),
            translation: None,
            body: None,
            document_readable,
        }
    }

    #[test]
    fn save_observation_requires_the_requested_readable_page_and_body_revision() {
        let page = page_without_body(true);
        assert!(persisted_revision(&page, "another-page").is_err());
        assert!(persisted_revision(&page, "page-1").is_err());
        let withheld = page_without_body(false);
        assert!(persisted_revision(&withheld, "page-1").is_err());
    }

    #[test]
    fn a_page_with_no_document_yet_passes_the_document_gate() {
        assert!(ensure_document_readable(&page_without_body(true)).is_ok());
    }

    #[test]
    fn a_withheld_document_is_refused_as_forbidden() {
        let error = ensure_document_readable(&page_without_body(false))
            .expect_err("a withheld document must not be loaded or saved");
        match error {
            PageBuilderServiceError::Forbidden(message) => {
                assert_eq!(message, crate::core::DOCUMENT_UNAVAILABLE_MESSAGE);
            }
            other => panic!("expected Forbidden, got {other:?}"),
        }
    }

    #[test]
    fn a_withheld_document_reports_the_same_revision_as_an_empty_page() {
        // This is why the gate runs before the revision comparison: without
        // it a save against a withheld document would be judged by a revision
        // token that only says "no body".
        assert_eq!(
            page_revision(&page_without_body(false)),
            page_revision(&page_without_body(true))
        );
    }
}

#[cfg(all(test, feature = "ssr"))]
mod document_save_attempt_key_tests {
    use super::{document_save_attempt_key, document_save_might_have_committed};
    use crate::transport::TransportError;
    use serde_json::json;

    #[test]
    fn write_identity_separates_actor_revision_and_payload() {
        let document = json!({"pages": [{"id": "home"}]});
        let key = document_save_attempt_key("tenant", "actor", "page", "r1", "en", &document);
        assert_eq!(
            key,
            "fly-save-v1:b88a4db353d8e5fa23ed194bab8f77ac988fe4667b37620b0d06091bf751e401"
        );
        assert_eq!(
            key,
            document_save_attempt_key("tenant", "actor", "page", "r1", "en", &document),
        );
        assert_ne!(
            key,
            document_save_attempt_key("tenant", "actor-other", "page", "r1", "en", &document),
        );
        assert_ne!(
            key,
            document_save_attempt_key("tenant", "actor", "page", "r2", "en", &document),
        );
        assert_ne!(
            key,
            document_save_attempt_key("tenant", "actor", "page", "r1", "en", &json!({"pages": []})),
        );
        assert_ne!(
            key,
            document_save_attempt_key("tenant", "actor", "page", "r1", "fr", &document),
        );
        assert!(key.len() <= 128, "ID must fit the Pages receipt key limit");
    }

    #[test]
    fn ambiguous_transport_errors_are_probed_but_deterministic_rejections_are_not() {
        assert!(document_save_might_have_committed(&TransportError::Network));
        assert!(document_save_might_have_committed(&TransportError::Http(
            "503 Service Unavailable".to_string(),
        )));
        assert!(document_save_might_have_committed(&TransportError::Http(
            "408 Request Timeout".to_string(),
        )));
        assert!(document_save_might_have_committed(&TransportError::Http(
            "429 Too Many Requests".to_string(),
        )));
        assert!(!document_save_might_have_committed(&TransportError::Http(
            "400 Bad Request".to_string(),
        )));
        assert!(!document_save_might_have_committed(
            &TransportError::Unauthorized
        ));
        assert!(!document_save_might_have_committed(
            &TransportError::Graphql("PAGE_DOCUMENT_SAVE_IDEMPOTENCY_CONFLICT".to_string(),)
        ));
    }
}
