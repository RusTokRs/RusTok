use serde::{Deserialize, Deserializer, Serialize, de::Error as _};
use serde_json::Value;

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct StarterRecoveryInput {
    pub key: String,
    pub name: String,
    pub category: String,
    pub locale: String,
    pub content_json: String,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct StarterPreview {
    pub html: Option<String>,
    pub missing_section_keys: Vec<String>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct StarterRecoveryPreview {
    pub html: String,
    pub page_index: u32,
    pub page_count: u32,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct StarterEditorSnapshot {
    pub revision: String,
    pub content_json: String,
}

#[derive(Clone, Debug, Deserialize, Serialize, PartialEq, Eq)]
pub struct PageStarterSummary {
    pub key: String,
    pub name: String,
    pub category: String,
    pub description: Option<String>,
    #[serde(rename = "thumbnailUrl")]
    pub thumbnail_url: Option<String>,
    #[serde(rename = "defaultTemplateKey")]
    pub default_template_key: String,
    pub revision: Option<String>,
}

#[derive(Clone, Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct PageStarterCopy {
    pub source_key: String,
    pub expected_source_revision: Option<String>,
    pub key: String,
    pub name: String,
}

#[derive(Clone, Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct PageStarterMetadataUpdate {
    pub key: String,
    pub category: String,
    pub name: String,
    pub description: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub thumbnail_url: Option<Option<String>>,
    pub default_template_key: String,
    pub expected_revision: String,
}

#[derive(Clone, Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct PageStarterReplacement {
    pub page_id: String,
    pub locale: String,
    pub key: String,
    pub expected_revision: String,
}

#[derive(Clone, Debug, Deserialize, Serialize)]
pub struct SavedStarterSnapshot {
    #[serde(rename = "sourceLocale")]
    pub source_locale: String,
    #[serde(rename = "sourceState")]
    pub source_state: String,
    #[serde(rename = "sourceRevision")]
    pub source_revision: String,
}

#[derive(Clone, Debug, Deserialize, Serialize)]
pub struct SiteSymbolUsagePage {
    pub id: String,
    pub title: Option<String>,
}

#[derive(Clone, Debug, Deserialize, Serialize)]
pub struct PageList {
    pub items: Vec<PageListItem>,
    pub total: u64,
}

#[derive(Clone, Debug, Deserialize, Serialize)]
pub struct PageListItem {
    pub id: String,
    #[serde(deserialize_with = "deserialize_page_status")]
    pub status: String,
    pub template: String,
    pub title: Option<String>,
    pub slug: Option<String>,
    #[serde(rename = "updatedAt")]
    pub updated_at: String,
}

fn deserialize_page_status<'de, D>(deserializer: D) -> Result<String, D::Error>
where
    D: Deserializer<'de>,
{
    let value = String::deserialize(deserializer)?;
    match value.as_str() {
        "draft" | "published" | "archived" => Ok(value),
        _ => Err(D::Error::custom(format!(
            "unsupported Pages status `{value}`"
        ))),
    }
}

#[derive(Clone, Debug, Deserialize, Serialize)]
pub struct PageTranslation {
    pub locale: String,
    pub title: Option<String>,
    pub slug: Option<String>,
    #[serde(rename = "metaTitle")]
    pub meta_title: Option<String>,
    #[serde(rename = "metaDescription")]
    pub meta_description: Option<String>,
}

#[derive(Clone, Debug, Deserialize, Serialize)]
pub struct PageBody {
    pub locale: String,
    pub content: String,
    pub format: String,
    #[serde(rename = "contentJson")]
    pub content_json: Option<Value>,
    #[serde(rename = "updatedAt")]
    pub updated_at: String,
    /// `current` or `draft`; `draft` is the unpublished working copy of a published page.
    pub state: String,
}

#[derive(Clone, Debug, Deserialize, Serialize)]
pub struct PageBodyRevision {
    pub id: String,
    pub locale: String,
    pub source: String,
    #[serde(rename = "bodyRevision")]
    pub body_revision: String,
    #[serde(rename = "createdAt")]
    pub created_at: String,
    #[serde(rename = "createdBy")]
    pub created_by: Option<String>,
}

#[derive(Clone, Debug, Deserialize, Serialize)]
pub struct PagePublishSchedule {
    pub id: String,
    #[serde(rename = "pageId")]
    pub page_id: String,
    #[serde(rename = "publishAt")]
    pub publish_at: String,
    pub state: String,
    pub attempts: i32,
    #[serde(rename = "lastErrorCode")]
    pub last_error_code: Option<String>,
    #[serde(rename = "lastErrorMessage")]
    pub last_error_message: Option<String>,
    #[serde(rename = "publishOperationId")]
    pub publish_operation_id: Option<String>,
    #[serde(rename = "createdBy")]
    pub created_by: Option<String>,
    #[serde(rename = "createdAt")]
    pub created_at: String,
    #[serde(rename = "updatedAt")]
    pub updated_at: String,
}

#[derive(Clone, Debug, Deserialize, Serialize)]
pub struct PageDetail {
    pub id: String,
    pub version: i32,
    pub status: String,
    pub template: String,
    #[serde(rename = "updatedAt")]
    pub updated_at: String,
    #[serde(rename = "availableLocales", default)]
    pub available_locales: Vec<String>,
    #[serde(rename = "channelSlugs", default)]
    pub channel_slugs: Vec<String>,
    pub translation: Option<PageTranslation>,
    pub body: Option<PageBody>,
    /// Whether the signed-in principal may read the authoring document of this page. With an
    /// absent `body`, `true` means the page has no document yet and `false` means the document
    /// is withheld: the editor must not present a starter document as if it were the page's.
    #[serde(rename = "documentReadable")]
    pub document_readable: bool,
    #[serde(rename = "savedDraftLocales", default)]
    pub saved_draft_locales: Option<Vec<String>>,
}

#[derive(Clone, Debug, Deserialize, Serialize)]
pub struct PageMutationResult {
    pub id: String,
    pub version: i32,
    pub status: String,
    #[serde(rename = "updatedAt")]
    pub updated_at: String,
    pub translation: Option<PageTranslation>,
}

impl From<&PageDetail> for PageMutationResult {
    fn from(page: &PageDetail) -> Self {
        Self {
            id: page.id.clone(),
            version: page.version,
            status: page.status.clone(),
            updated_at: page.updated_at.clone(),
            translation: page.translation.clone(),
        }
    }
}

#[derive(Clone, Debug, Deserialize, Serialize)]
pub struct PublishPageReceipt {
    #[serde(rename = "operationId")]
    pub operation_id: String,
    #[serde(rename = "pageId")]
    pub page_id: String,
    pub version: i32,
    #[serde(rename = "idempotencyKey")]
    pub idempotency_key: String,
    #[serde(rename = "reviewHash")]
    pub review_hash: String,
    #[serde(rename = "sanitizedSetHash")]
    pub sanitized_set_hash: String,
    #[serde(rename = "artifactSetHash")]
    pub artifact_set_hash: String,
    pub replayed: bool,
    #[serde(rename = "publishedAt")]
    pub published_at: String,
}

#[derive(Clone, Debug, Deserialize, Serialize)]
pub struct RollbackPageReceipt {
    #[serde(rename = "operationId")]
    pub operation_id: String,
    #[serde(rename = "pageId")]
    pub page_id: String,
    pub version: i32,
    #[serde(rename = "idempotencyKey")]
    pub idempotency_key: String,
    #[serde(rename = "targetPublishOperationId")]
    pub target_publish_operation_id: String,
    #[serde(rename = "sourceArtifactSetHash")]
    pub source_artifact_set_hash: String,
    #[serde(rename = "targetArtifactSetHash")]
    pub target_artifact_set_hash: String,
    pub replayed: bool,
    #[serde(rename = "rolledBackAt")]
    pub rolled_back_at: String,
}

#[derive(Clone, Debug)]
pub enum PagePublicationResult {
    Published(PublishPageReceipt),
    RolledBack(RollbackPageReceipt),
    Unpublished(PageMutationResult),
}

impl PagePublicationResult {
    pub fn page_id(&self) -> &str {
        match self {
            Self::Published(receipt) => &receipt.page_id,
            Self::RolledBack(receipt) => &receipt.page_id,
            Self::Unpublished(page) => &page.id,
        }
    }

    pub fn version(&self) -> i32 {
        match self {
            Self::Published(receipt) => receipt.version,
            Self::RolledBack(receipt) => receipt.version,
            Self::Unpublished(page) => page.version,
        }
    }
}

#[derive(Clone, Debug, Deserialize, Serialize, PartialEq)]
pub struct PageBuilderScenarioReleaseStatus {
    #[serde(rename = "pageId")]
    pub page_id: String,
    #[serde(rename = "baselinePresent")]
    pub baseline_present: bool,
    pub allowed: bool,
    pub status: String,
    #[serde(rename = "baselineId")]
    pub baseline_id: Option<String>,
    #[serde(rename = "baselineHash")]
    pub baseline_hash: Option<String>,
    #[serde(rename = "previousBaselineHash")]
    pub previous_baseline_hash: Option<String>,
    #[serde(rename = "promotedBy")]
    pub promoted_by: Option<String>,
    #[serde(rename = "promotionNote")]
    pub promotion_note: Option<String>,
    #[serde(rename = "promotedAt")]
    pub promoted_at: Option<String>,
    #[serde(rename = "visualChanges")]
    pub visual_changes: i32,
    #[serde(rename = "breakingChanges")]
    pub breaking_changes: i32,
    pub diagnostics: Value,
}

#[derive(Clone, Debug)]
pub struct CreatePageDraft {
    pub locale: String,
    pub title: String,
    pub slug: String,
    pub document: Value,
    pub template: Option<String>,
    pub channel_slugs: Vec<String>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PageMetadataPatch {
    pub token: Option<String>,
    pub tenant_slug: Option<String>,
    pub page_id: String,
    pub expected_version: i32,
    pub locale: String,
    pub title: String,
    pub slug: String,
    pub meta_title: Option<String>,
    pub meta_description: Option<String>,
    pub channel_slugs: Vec<String>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct PageTemplateSummary {
    pub key: String,
    pub locale: String,
    #[serde(rename = "headerSymbolIds", default)]
    pub header_symbol_ids: Vec<String>,
    #[serde(rename = "footerSymbolIds", default)]
    pub footer_symbol_ids: Vec<String>,
    pub revision: String,
}

#[cfg(feature = "ssr")]
#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct PageLayoutAssignmentOptions {
    pub(crate) page_id: String,
    pub(crate) version: i32,
    pub(crate) current_layout: String,
    pub(crate) locales: Vec<String>,
    pub(crate) layout_keys: Vec<String>,
}

#[derive(Clone, Debug, Deserialize, Serialize)]
pub(crate) struct LayoutUsagePage {
    pub(crate) locale: String,
    pub(crate) items: Vec<LayoutUsageEntry>,
    #[serde(rename = "nextAfter")]
    pub(crate) next_after: Option<String>,
}

#[derive(Clone, Copy, Debug, Default, Deserialize, Serialize)]
#[serde(rename_all = "SCREAMING_SNAKE_CASE")]
pub(crate) enum PublishedCompositionState {
    Current,
    Different,
    Blocked,
    #[default]
    #[serde(other)]
    Unverified,
}

#[derive(Clone, Debug, Deserialize, Serialize)]
pub(crate) struct LayoutUsageEntry {
    pub(crate) id: String,
    pub(crate) title: String,
    #[serde(rename = "compositionState", default)]
    pub(crate) composition_state: PublishedCompositionState,
}

#[derive(Clone, Debug, Deserialize, Serialize)]
pub(crate) struct LayoutDeletionReport {
    #[serde(rename = "preferredLocale")]
    pub(crate) preferred_locale: String,
    pub(crate) items: Vec<LayoutDeletionEntry>,
    #[serde(rename = "nextAfter")]
    pub(crate) next_after: Option<String>,
}

#[derive(Clone, Debug, Deserialize, Serialize)]
pub(crate) struct LayoutDeletionEntry {
    pub(crate) id: String,
    pub(crate) status: String,
    pub(crate) locale: Option<String>,
    pub(crate) title: Option<String>,
}

#[cfg(feature = "ssr")]
#[derive(Clone, Debug, Deserialize, Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct LayoutSymbolOption {
    pub(crate) symbol_id: String,
    pub(crate) locale: String,
    pub(crate) name: Option<String>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct SiteSymbolSummary {
    #[serde(rename = "symbolId")]
    pub symbol_id: String,
    pub locale: String,
    pub revision: String,
    pub name: Option<String>,
    #[serde(rename = "contentJson")]
    pub content_json: String,
    #[serde(rename = "createdAt", default)]
    pub created_at: String,
    #[serde(rename = "updatedAt", default)]
    pub updated_at: String,
}

#[derive(Clone, Debug, serde::Deserialize, serde::Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct HomepageChannel {
    pub id: uuid::Uuid,
    pub name: String,
    pub slug: String,
    pub targets: Vec<HomepageTarget>,
}

#[derive(Clone, Debug, serde::Deserialize, serde::Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct HomepageTarget {
    pub id: uuid::Uuid,
    pub target_type: String,
    pub label: String,
    pub is_web: bool,
    pub supports_pages: bool,
}

#[derive(Clone, Debug, serde::Deserialize, serde::Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct HomepageWorkspace {
    pub channel_id: uuid::Uuid,
    pub target_id: Option<uuid::Uuid>,
    pub revision: i32,
    pub locales: Vec<String>,
    pub sections: Vec<HomepageSection>,
    pub assignments: Vec<HomepageAssignment>,
}

#[derive(Clone, Debug, serde::Deserialize, serde::Serialize)]
pub(crate) struct HomepageSection {
    pub key: String,
}

#[derive(Clone, Debug, serde::Deserialize, serde::Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct HomepageAssignment {
    pub locale: String,
    pub section: String,
    pub page_id: Option<uuid::Uuid>,
    pub inherited_page_id: Option<uuid::Uuid>,
}

#[derive(Clone, Debug, PartialEq, Eq, serde::Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct HomepageAssignmentInput {
    #[serde(skip_serializing_if = "Option::is_none")]
    pub idempotency_key: Option<uuid::Uuid>,
    pub channel_id: uuid::Uuid,
    pub target_id: Option<uuid::Uuid>,
    pub expected_revision: i32,
    pub locale: String,
    pub section: String,
    pub page_id: Option<uuid::Uuid>,
}

#[derive(Clone, Debug, serde::Deserialize, serde::Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct HomepageWebRouting {
    pub channel_id: uuid::Uuid,
    pub target_id: Option<uuid::Uuid>,
    pub revision: i32,
    pub can_edit_routing: bool,
    pub can_edit_shop_urls: bool,
    pub can_edit_blog_segment: bool,
    pub can_edit_forum_segment: bool,
    pub hide_locale_prefix: Option<bool>,
    pub inherited_hide_locale_prefix: bool,
    pub routes: Vec<HomepageWebRoute>,
}

#[derive(Clone, Debug, serde::Deserialize, serde::Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct HomepageWebRoute {
    pub locale: String,
    pub segment: Option<String>,
    pub inherited_segment: String,
    pub explicit_blog_segment: Option<String>,
    pub effective_blog_segment: String,
    pub explicit_forum_segment: Option<String>,
    pub effective_forum_segment: String,
}

#[derive(Clone, Debug, PartialEq, Eq, serde::Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct HomepageWebRoutingInput {
    #[serde(skip_serializing_if = "Option::is_none")]
    pub idempotency_key: Option<uuid::Uuid>,
    pub channel_id: uuid::Uuid,
    pub target_id: Option<uuid::Uuid>,
    pub expected_revision: i32,
    pub locale: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub segment: Option<Option<String>>,
    pub hide_locale_prefix: Option<bool>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub blog_segment: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub forum_segment: Option<String>,
}

#[derive(Clone, Debug, serde::Deserialize, serde::Serialize)]
pub(crate) struct HomepagePageOption {
    pub id: uuid::Uuid,
    pub title: String,
    pub slug: String,
}

#[derive(Clone, Debug, serde::Deserialize, serde::Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct HomepagePageOptions {
    pub options: Vec<HomepagePageOption>,
    pub included: Vec<HomepagePageOption>,
    pub next_offset: Option<i32>,
}
