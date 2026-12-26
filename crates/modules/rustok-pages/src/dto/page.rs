use serde::{Deserialize, Serialize};
use serde_json::Value;
use utoipa::ToSchema;
use uuid::Uuid;

use rustok_page_builder_ports::{
    PageBuilderPublishRuntimeReviewError, PageBuilderReviewedPublishRuntime,
};

/// Lifecycle state of the Pages aggregate. This is a Pages-owned API value,
/// not the Content module's database enum.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, ToSchema)]
#[serde(rename_all = "lowercase")]
pub enum PageStatus {
    Draft,
    Published,
    Archived,
}

impl PageStatus {
    pub const fn as_str(&self) -> &'static str {
        match self {
            Self::Draft => "draft",
            Self::Published => "published",
            Self::Archived => "archived",
        }
    }
}

/// A page to review after a shared-symbol change in the requested locale.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SiteSymbolUsagePage {
    pub id: Uuid,
    pub title: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize, ToSchema)]
pub struct CreatePageInput {
    pub translations: Vec<PageTranslationInput>,
    pub template: Option<String>,
    pub body: Option<PageBodyInput>,
    pub channel_slugs: Option<Vec<String>>,
    #[serde(default)]
    pub publish: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize, ToSchema)]
pub struct PageTranslationInput {
    pub locale: String,
    pub title: String,
    pub slug: Option<String>,
    pub meta_title: Option<String>,
    pub meta_description: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize, ToSchema)]
#[serde(deny_unknown_fields)]
pub struct PageBodyInput {
    pub locale: String,
    pub document: Value,
}

/// Metadata-only write contract.
///
/// This command cannot carry a page body, Fly project or lifecycle transition.
#[derive(Debug, Clone, Serialize, Deserialize, ToSchema)]
pub struct PatchPageMetadataInput {
    pub expected_version: i32,
    pub translations: Option<Vec<PageTranslationInput>>,
    pub template: Option<String>,
    pub channel_slugs: Option<Vec<String>>,
}

/// Current visual-document write contract.
///
/// The expected revision is the working-copy `updated_at` value (the page body draft while
/// the page is published, otherwise the current body), or `page:<page_id>:initial` while
/// the locale has no working copy yet.
#[derive(Debug, Clone, Serialize, Deserialize, ToSchema)]
pub struct SavePageDocumentInput {
    pub expected_revision: String,
    pub body: PageBodyInput,
}

/// Restores one journaled body revision into the working copy of its locale.
///
/// The expected revision follows the same working-copy contract as
/// [`SavePageDocumentInput::expected_revision`].
#[derive(Debug, Clone, Serialize, Deserialize, ToSchema)]
pub struct RestorePageBodyRevisionInput {
    pub expected_revision: String,
    pub revision_id: Uuid,
}

/// Which copy of a localized body a [`PageBodyResponse`] carries.
///
/// `current` is the publicly served body; `draft` is the unpublished working copy that only
/// update-capable readers can observe while the page is published.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, ToSchema)]
#[serde(rename_all = "snake_case")]
pub enum PageBodyState {
    Current,
    Draft,
}

/// Mutation that produced one journaled body revision.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, ToSchema)]
#[serde(rename_all = "snake_case")]
pub enum PageBodyRevisionSource {
    Create,
    Save,
    DraftSave,
    Promote,
    Restore,
    Duplicate,
}

impl PageBodyRevisionSource {
    pub fn as_str(&self) -> &'static str {
        match self {
            Self::Create => "create",
            Self::Save => "save",
            Self::DraftSave => "draft_save",
            Self::Promote => "promote",
            Self::Restore => "restore",
            Self::Duplicate => "duplicate",
        }
    }

    pub fn parse(value: &str) -> Option<Self> {
        match value {
            "create" => Some(Self::Create),
            "save" => Some(Self::Save),
            "draft_save" => Some(Self::DraftSave),
            "promote" => Some(Self::Promote),
            "restore" => Some(Self::Restore),
            "duplicate" => Some(Self::Duplicate),
            _ => None,
        }
    }
}

/// Metadata of one append-only body revision.
///
/// History never exposes stored body content; restoring uses `revision_id`.
#[derive(Debug, Clone, Serialize, Deserialize, ToSchema)]
pub struct PageBodyRevisionResponse {
    pub id: Uuid,
    pub locale: String,
    pub source: PageBodyRevisionSource,
    pub body_revision: String,
    pub created_at: String,
    pub created_by: Option<Uuid>,
}

/// One exact localized document revision reviewed by the publish actor.
#[derive(Debug, Clone, Serialize, Deserialize, ToSchema)]
pub struct PageBodyRevisionInput {
    pub locale: String,
    pub revision: String,
}

/// Transport-safe reviewed runtime used by the atomic Pages publish command.
///
/// The runtime context is transient input. Pages persists only the hashes and snapshots produced by
/// materialization plus the durable publish receipt.
#[derive(Debug, Clone, Serialize, Deserialize, ToSchema)]
pub struct ReviewedPagePublishRuntimeInput {
    pub format: String,
    pub scenario_id: String,
    pub context: Value,
    pub review_hash: String,
}

impl TryFrom<ReviewedPagePublishRuntimeInput> for PageBuilderReviewedPublishRuntime {
    type Error = PageBuilderPublishRuntimeReviewError;

    fn try_from(value: ReviewedPagePublishRuntimeInput) -> Result<Self, Self::Error> {
        let reviewed = Self {
            format: value.format,
            scenario_id: value.scenario_id,
            context: value.context,
            review_hash: value.review_hash,
        };
        reviewed.validate()?;
        Ok(reviewed)
    }
}

/// One idempotent reviewed publication request.
#[derive(Debug, Clone, Serialize, Deserialize, ToSchema)]
pub struct PublishPageInput {
    pub expected_version: i32,
    pub expected_body_revisions: Vec<PageBodyRevisionInput>,
    pub idempotency_key: String,
    pub runtime: ReviewedPagePublishRuntimeInput,
}

/// Durable receipt returned by the atomic reviewed publication service.
#[derive(Debug, Clone, Serialize, Deserialize, ToSchema)]
pub struct PublishPageResult {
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

/// Explicit tenant-admin request to rebuild one immutable artifact source without switching bindings.
#[derive(Debug, Clone, Serialize, Deserialize, ToSchema)]
pub struct RebuildPageArtifactInput {
    pub source_id: Uuid,
    pub expected_provenance_hash: String,
    pub idempotency_key: String,
    pub runtime: ReviewedPagePublishRuntimeInput,
}

/// Durable receipt for one append-only immutable artifact rebuild.
#[derive(Debug, Clone, Serialize, Deserialize, ToSchema)]
pub struct RebuildPageArtifactResult {
    pub operation_id: Uuid,
    pub page_id: Uuid,
    pub source_id: Uuid,
    pub source_publish_operation_id: Uuid,
    pub locale: String,
    pub source_artifact_id: Uuid,
    pub rebuilt_artifact_id: Uuid,
    pub artifact_instance_key: String,
    pub artifact_hash: String,
    pub materialization_hash: String,
    pub replayed: bool,
    pub rebuilt_at: String,
}

/// Idempotent command that restores the previous distinct immutable publish artifact set.
#[derive(Debug, Clone, Serialize, Deserialize, ToSchema)]
pub struct RollbackPageInput {
    pub expected_version: i32,
    pub idempotency_key: String,
}

/// Durable receipt returned by the atomic page rollback service.
#[derive(Debug, Clone, Serialize, Deserialize, ToSchema)]
pub struct RollbackPageResult {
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

/// Execution state of one scheduled page publication job.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, ToSchema)]
#[serde(rename_all = "snake_case")]
pub enum PagePublishJobState {
    Scheduled,
    Executing,
    Published,
    Canceled,
    Failed,
}

impl PagePublishJobState {
    pub fn as_str(&self) -> &'static str {
        match self {
            Self::Scheduled => "scheduled",
            Self::Executing => "executing",
            Self::Published => "published",
            Self::Canceled => "canceled",
            Self::Failed => "failed",
        }
    }

    pub fn parse(value: &str) -> Option<Self> {
        match value {
            "scheduled" => Some(Self::Scheduled),
            "executing" => Some(Self::Executing),
            "published" => Some(Self::Published),
            "canceled" => Some(Self::Canceled),
            "failed" => Some(Self::Failed),
            _ => None,
        }
    }
}

/// One scheduled reviewed page publication.
///
/// `command` is captured at scheduling time and replayed unchanged at the due time; see
/// the scheduled page publishing decision record for the drift semantics.
#[derive(Debug, Clone, Serialize, Deserialize, ToSchema)]
pub struct PagePublishScheduleResponse {
    pub id: Uuid,
    pub page_id: Uuid,
    pub publish_at: String,
    pub state: PagePublishJobState,
    pub attempts: i32,
    pub last_error_code: Option<String>,
    pub last_error_message: Option<String>,
    pub publish_operation_id: Option<Uuid>,
    pub created_by: Option<Uuid>,
    pub created_at: String,
    pub updated_at: String,
}

/// One schedule request: when to publish plus the exact reviewed publish command.
#[derive(Debug, Clone, Serialize, Deserialize, ToSchema)]
pub struct SchedulePagePublishInput {
    /// RFC 3339 timestamp truncated to microseconds.
    pub publish_at: String,
    pub command: PublishPageInput,
}

#[derive(Debug, Clone, Serialize, Deserialize, Default, ToSchema, utoipa::IntoParams)]
pub struct ListPagesFilter {
    /// Include only pages with a persisted draft the caller may review.
    #[serde(default)]
    pub has_unpublished_edits: bool,
    pub status: Option<PageStatus>,
    pub template: Option<String>,
    pub locale: Option<String>,
    #[serde(default = "default_page")]
    pub page: u64,
    #[serde(default = "default_per_page")]
    pub per_page: u64,
}

fn default_page() -> u64 {
    1
}

fn default_per_page() -> u64 {
    20
}

#[cfg(test)]
mod tests {
    use super::{ListPagesFilter, PageBodyInput, PageStatus};

    #[test]
    fn page_status_preserves_wire_values_and_rejects_unknown_status() {
        for (status, wire) in [
            (PageStatus::Draft, "draft"),
            (PageStatus::Published, "published"),
            (PageStatus::Archived, "archived"),
        ] {
            assert_eq!(status.as_str(), wire);
            let encoded = serde_json::to_value(status).expect("serialize page status");
            assert_eq!(encoded, serde_json::json!(wire));
            assert_eq!(
                serde_json::from_value::<PageStatus>(encoded).expect("decode page status"),
                status
            );
            let filter: ListPagesFilter =
                serde_json::from_value(serde_json::json!({"status": wire}))
                    .expect("decode status filter");
            assert_eq!(filter.status, Some(status));
        }
        assert!(serde_json::from_value::<PageStatus>(serde_json::json!("unknown")).is_err());
    }

    #[test]
    fn page_body_input_accepts_only_the_canonical_document_field() {
        let document = serde_json::json!({"pages": []});
        let input: PageBodyInput = serde_json::from_value(serde_json::json!({
            "locale": "en",
            "document": document,
        }))
        .expect("canonical Page Builder body");

        assert_eq!(input.locale, "en");
        assert_eq!(input.document, document);
        assert!(
            serde_json::from_value::<PageBodyInput>(serde_json::json!({
                "locale": "en",
                "content": "{}",
                "content_json": {"pages": []},
            }))
            .is_err()
        );
        assert!(
            serde_json::from_value::<PageBodyInput>(serde_json::json!({
                "locale": "en",
                "document": {"pages": []},
                "content": "{}",
            }))
            .is_err()
        );
    }
}

#[derive(Debug, Clone, Serialize, Deserialize, ToSchema)]
pub struct PageResponse {
    pub id: Uuid,
    pub version: i32,
    pub status: PageStatus,
    pub requested_locale: Option<String>,
    pub effective_locale: Option<String>,
    pub available_locales: Vec<String>,
    pub template: String,
    pub created_at: String,
    pub updated_at: String,
    pub published_at: Option<String>,
    pub translation: Option<PageTranslationResponse>,
    pub translations: Vec<PageTranslationResponse>,
    /// Authoring document of the effective locale. Present only for a reader that may save or
    /// publish this document (`pages:update` or `pages:publish` over this page); public readers
    /// and customers get `None` and render the published landing artifact instead.
    pub body: Option<PageBodyResponse>,
    /// Whether this reader may read the authoring document of this page. It tells the two
    /// meanings of an absent `body` apart: `true` means the page has no document in the
    /// effective locale, `false` means the document, if any, is withheld from this reader.
    #[serde(default)]
    pub document_readable: bool,
    /// Exact locale identities of persisted working drafts, when the source read included them.
    /// None means they were withheld or the route only requested published/current state.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub saved_draft_locales: Option<Vec<String>>,
    pub channel_slugs: Vec<String>,
    pub metadata: Value,
}

#[derive(Debug, Clone, Serialize, Deserialize, ToSchema)]
pub struct PageTranslationResponse {
    pub locale: String,
    pub title: Option<String>,
    pub slug: Option<String>,
    pub meta_title: Option<String>,
    pub meta_description: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize, ToSchema)]
pub struct PageBodyResponse {
    pub locale: String,
    pub content: String,
    pub format: String,
    pub content_json: Option<Value>,
    /// Working-copy revision token of this body state.
    pub updated_at: String,
    pub state: PageBodyState,
}

#[derive(Debug, Clone, Serialize, Deserialize, ToSchema)]
pub struct PageListItem {
    pub id: Uuid,
    pub version: i32,
    pub status: PageStatus,
    pub template: String,
    pub title: Option<String>,
    pub slug: Option<String>,
    /// Locale that actually supplied the title and slug, after fallback.
    pub effective_locale: Option<String>,
    pub channel_slugs: Vec<String>,
    pub updated_at: String,
}
