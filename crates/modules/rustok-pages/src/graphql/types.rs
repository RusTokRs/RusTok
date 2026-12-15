use async_graphql::{ComplexObject, Context, InputObject, Result, SimpleObject};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use uuid::Uuid;

#[derive(Clone, Debug, SimpleObject)]
pub struct GqlSiteSymbolUsagePage {
    pub id: Uuid,
    pub title: Option<String>,
}

#[derive(Clone, Debug, SimpleObject)]
#[graphql(complex)]
pub struct GqlPage {
    pub id: Uuid,
    pub version: i32,
    pub status: String,
    pub requested_locale: Option<String>,
    pub effective_locale: Option<String>,
    pub available_locales: Vec<String>,
    pub template: String,
    pub created_at: String,
    pub updated_at: String,
    pub published_at: Option<String>,
    pub translation: Option<GqlPageTranslation>,
    pub translations: Vec<GqlPageTranslation>,
    /// Authoring document of the effective locale, for a caller that may save or publish it
    /// (`pages:update` or `pages:publish` over this page). `null` for everyone else, including
    /// public readers and customers: the document is not sanitized for rendering; use `landing`.
    pub body: Option<GqlPageBody>,
    /// Whether the caller may read the authoring document of this page. With `body: null`,
    /// `true` means the page has no document in the effective locale and `false` means the
    /// document is withheld from this caller.
    pub document_readable: bool,
    /// Locales with saved, unpublished document edits. Null if the draft projection was not read.
    pub saved_draft_locales: Option<Vec<String>>,
    pub channel_slugs: Vec<String>,
    pub metadata: String,
}

#[ComplexObject]
impl GqlPage {
    /// Published landing of this page for the effective locale: the sanitized markup and
    /// stylesheet stored by the reviewed publish. This is what a storefront renders.
    ///
    /// `null` when the page is not published, is not visible on the request channel, or has
    /// no published landing for the effective locale, the tenant default locale or the
    /// platform fallback locale.
    async fn landing(&self, ctx: &Context<'_>) -> Result<Option<GqlPublishedLanding>> {
        super::query::published_landing(ctx, self).await
    }
}

/// Sanitized, composed working document for a single persisted page locale.
#[derive(Clone, Debug, SimpleObject)]
pub struct GqlSavedPagePreview {
    pub page: GqlPage,
    pub document: String,
}

/// Published static landing artifact of one page locale.
///
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, SimpleObject)]
#[serde(deny_unknown_fields)]
pub struct GqlPublishedLanding {
    /// Locale the landing was published for; it can differ from the requested locale when a
    /// fallback locale was used.
    pub locale: String,
    /// Sanitized body markup.
    pub html: String,
    /// Stylesheet of the landing, not yet scoped to a host element.
    pub css: String,
    /// Identity of the artifact; changes whenever the markup or the stylesheet changes.
    pub artifact_hash: String,
}

/// Published content assigned to the storefront root in this tenant.
#[derive(Debug, SimpleObject)]
pub struct GqlPublishedHomePage {
    pub title: Option<String>,
    pub description: Option<String>,
    pub landing: GqlPublishedLanding,
}

impl From<crate::PublishedHomePage> for GqlPublishedHomePage {
    fn from(home: crate::PublishedHomePage) -> Self {
        Self {
            title: home.title,
            description: home.description,
            landing: home.landing.into(),
        }
    }
}

impl From<crate::PublishedLandingArtifact> for GqlPublishedLanding {
    fn from(artifact: crate::PublishedLandingArtifact) -> Self {
        Self {
            locale: artifact.locale,
            html: artifact.body_html,
            css: artifact.css,
            artifact_hash: artifact.artifact_hash,
        }
    }
}

#[derive(Clone, Debug, SimpleObject)]
pub struct GqlPageTranslation {
    pub locale: String,
    pub title: Option<String>,
    pub slug: Option<String>,
    pub meta_title: Option<String>,
    pub meta_description: Option<String>,
}

#[derive(Clone, Debug, SimpleObject)]
pub struct GqlPageBody {
    pub locale: String,
    pub content: String,
    pub format: String,
    pub content_json: Option<Value>,
    pub updated_at: String,
    /// `current` or `draft`; `draft` is the unpublished working copy of a published page.
    pub state: String,
}

#[derive(Clone, Debug, SimpleObject)]
pub struct GqlPageBodyRevision {
    pub id: Uuid,
    pub locale: String,
    pub source: String,
    pub body_revision: String,
    pub created_at: String,
    pub created_by: Option<Uuid>,
}

#[derive(Clone, Debug, SimpleObject)]
pub struct GqlPagePublishSchedule {
    pub id: Uuid,
    pub page_id: Uuid,
    pub publish_at: String,
    pub state: String,
    pub attempts: i32,
    pub last_error_code: Option<String>,
    pub last_error_message: Option<String>,
    pub publish_operation_id: Option<Uuid>,
    pub created_by: Option<Uuid>,
    pub created_at: String,
    pub updated_at: String,
}

#[derive(Clone, Debug, SimpleObject)]
pub struct GqlPageListItem {
    pub id: Uuid,
    pub version: i32,
    pub status: String,
    pub template: String,
    pub title: Option<String>,
    pub slug: Option<String>,
    pub effective_locale: Option<String>,
    pub channel_slugs: Vec<String>,
    pub updated_at: String,
}

#[derive(Clone, Debug, SimpleObject)]
pub struct GqlPageList {
    pub items: Vec<GqlPageListItem>,
    pub total: u64,
}

#[derive(Clone, Debug, SimpleObject)]
pub struct GqlPublishPageResult {
    pub operation_id: Uuid,
    pub page_id: Uuid,
    pub version: i32,
    pub idempotency_key: String,
    pub review_hash: String,
    pub sanitized_set_hash: String,
    pub artifact_set_hash: String,
    pub replayed: bool,
    pub published_at: String,
}

#[derive(Clone, Debug, SimpleObject)]
pub struct GqlRollbackPageResult {
    pub operation_id: Uuid,
    pub page_id: Uuid,
    pub version: i32,
    pub idempotency_key: String,
    pub target_publish_operation_id: Uuid,
    pub source_artifact_set_hash: String,
    pub target_artifact_set_hash: String,
    pub replayed: bool,
    pub rolled_back_at: String,
}

#[derive(InputObject)]
pub struct CreateGqlPageInput {
    pub translations: Vec<GqlPageTranslationInput>,
    pub template: Option<String>,
    pub body: Option<GqlPageBodyInput>,
    pub channel_slugs: Option<Vec<String>>,
    pub publish: Option<bool>,
    /// Stable caller-generated identity reused for retries of one page creation.
    pub idempotency_key: Option<String>,
}

#[derive(InputObject)]
pub struct PatchGqlPageMetadataInput {
    pub expected_version: i32,
    pub translations: Option<Vec<GqlPageTranslationInput>>,
    pub template: Option<String>,
    pub channel_slugs: Option<Vec<String>>,
}

#[derive(InputObject)]
pub struct SaveGqlPageDocumentInput {
    pub expected_revision: String,
    pub body: GqlPageBodyInput,
    /// Stable caller-generated identity, reused for retries of one request.
    pub idempotency_key: Option<String>,
}

#[derive(InputObject)]
pub struct RestoreGqlPageBodyRevisionInput {
    pub expected_revision: String,
    pub revision_id: Uuid,
}

#[derive(InputObject)]
pub struct GqlPageBodyRevisionInput {
    pub locale: String,
    pub revision: String,
}

#[derive(InputObject)]
pub struct ReviewedGqlPagePublishRuntimeInput {
    pub format: String,
    pub scenario_id: String,
    pub context: Value,
    pub review_hash: String,
}

#[derive(InputObject)]
pub struct PublishGqlPageInput {
    pub expected_version: i32,
    pub expected_body_revisions: Vec<GqlPageBodyRevisionInput>,
    pub idempotency_key: String,
    pub runtime: ReviewedGqlPagePublishRuntimeInput,
}

#[derive(InputObject)]
pub struct RollbackGqlPageInput {
    pub expected_version: i32,
    pub idempotency_key: String,
}

#[derive(InputObject)]
pub struct GqlPageTranslationInput {
    pub locale: String,
    pub title: String,
    pub slug: Option<String>,
    pub meta_title: Option<String>,
    pub meta_description: Option<String>,
}

#[derive(InputObject)]
pub struct GqlPageBodyInput {
    pub locale: String,
    pub document: Value,
}

#[derive(InputObject)]
pub struct ListGqlPagesFilter {
    /// Filter by reviewable saved drafts before pagination. No matches for public readers.
    pub has_unpublished_edits: Option<bool>,
    pub locale: Option<String>,
    pub template: Option<String>,
    pub page: Option<u64>,
    /// Number of items per page (default 20, clamped to 1–100).
    pub per_page: Option<u64>,
}

impl From<crate::PageResponse> for GqlPage {
    fn from(r: crate::PageResponse) -> Self {
        Self {
            id: r.id,
            version: r.version,
            status: content_status_str(&r.status),
            requested_locale: r.requested_locale,
            effective_locale: r.effective_locale,
            available_locales: r.available_locales,
            template: r.template,
            created_at: r.created_at,
            updated_at: r.updated_at,
            published_at: r.published_at,
            translation: r.translation.map(Into::into),
            translations: r.translations.into_iter().map(Into::into).collect(),
            body: r.body.map(Into::into),
            document_readable: r.document_readable,
            saved_draft_locales: r.saved_draft_locales,
            channel_slugs: r.channel_slugs,
            metadata: r.metadata.to_string(),
        }
    }
}

impl From<crate::PublishPageResult> for GqlPublishPageResult {
    fn from(result: crate::PublishPageResult) -> Self {
        Self {
            operation_id: result.operation_id,
            page_id: result.page_id,
            version: result.version,
            idempotency_key: result.idempotency_key,
            review_hash: result.review_hash,
            sanitized_set_hash: result.sanitized_set_hash,
            artifact_set_hash: result.artifact_set_hash,
            replayed: result.replayed,
            published_at: result.published_at,
        }
    }
}

impl From<crate::RollbackPageResult> for GqlRollbackPageResult {
    fn from(result: crate::RollbackPageResult) -> Self {
        Self {
            operation_id: result.operation_id,
            page_id: result.page_id,
            version: result.version,
            idempotency_key: result.idempotency_key,
            target_publish_operation_id: result.target_publish_operation_id,
            source_artifact_set_hash: result.source_artifact_set_hash,
            target_artifact_set_hash: result.target_artifact_set_hash,
            replayed: result.replayed,
            rolled_back_at: result.rolled_back_at,
        }
    }
}

impl From<crate::PageTranslationResponse> for GqlPageTranslation {
    fn from(r: crate::PageTranslationResponse) -> Self {
        Self {
            locale: r.locale,
            title: r.title,
            slug: r.slug,
            meta_title: r.meta_title,
            meta_description: r.meta_description,
        }
    }
}

impl From<crate::PageBodyResponse> for GqlPageBody {
    fn from(r: crate::PageBodyResponse) -> Self {
        Self {
            locale: r.locale,
            content: r.content,
            format: r.format,
            content_json: r.content_json,
            updated_at: r.updated_at,
            state: page_body_state_str(&r.state).to_string(),
        }
    }
}

impl From<crate::PageBodyRevisionResponse> for GqlPageBodyRevision {
    fn from(r: crate::PageBodyRevisionResponse) -> Self {
        Self {
            id: r.id,
            locale: r.locale,
            source: r.source.as_str().to_string(),
            body_revision: r.body_revision,
            created_at: r.created_at,
            created_by: r.created_by,
        }
    }
}

impl From<crate::PagePublishScheduleResponse> for GqlPagePublishSchedule {
    fn from(r: crate::PagePublishScheduleResponse) -> Self {
        Self {
            id: r.id,
            page_id: r.page_id,
            publish_at: r.publish_at,
            state: r.state.as_str().to_string(),
            attempts: r.attempts,
            last_error_code: r.last_error_code,
            last_error_message: r.last_error_message,
            publish_operation_id: r.publish_operation_id,
            created_by: r.created_by,
            created_at: r.created_at,
            updated_at: r.updated_at,
        }
    }
}

impl From<crate::PageListItem> for GqlPageListItem {
    fn from(r: crate::PageListItem) -> Self {
        Self {
            id: r.id,
            version: r.version,
            status: content_status_str(&r.status),
            template: r.template,
            title: r.title,
            slug: r.slug,
            effective_locale: r.effective_locale,
            channel_slugs: r.channel_slugs,
            updated_at: r.updated_at,
        }
    }
}

fn content_status_str(status: &rustok_content::entities::node::ContentStatus) -> String {
    use rustok_content::entities::node::ContentStatus;
    match status {
        ContentStatus::Draft => "draft".to_string(),
        ContentStatus::Published => "published".to_string(),
        ContentStatus::Archived => "archived".to_string(),
    }
}

fn page_body_state_str(state: &crate::PageBodyState) -> &'static str {
    match state {
        crate::PageBodyState::Current => "current",
        crate::PageBodyState::Draft => "draft",
    }
}
