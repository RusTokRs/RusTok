use std::collections::BTreeMap;

use fly::ProjectHash;
use rustok_graphql::{GraphqlHttpError, GraphqlRequest, execute as execute_graphql, graphql_url};
use rustok_page_builder::runtime_scenario_release::RuntimeScenarioReleaseBaseline;
use rustok_page_builder_admin::{load_publish_scenario_selection, resolve_publish_scenario};
use rustok_page_builder_ports::PageBuilderReviewedPublishRuntime;
use serde::{Deserialize, Serialize};
use serde_json::Value;

#[cfg(not(target_arch = "wasm32"))]
use crate::model::RollbackPageReceipt;
use crate::model::{
    CreatePageDraft, PageDetail, PageList, PageMetadataPatch, PageMutationResult,
    PublishPageReceipt,
};

use rustok_graphql::{GraphqlOperationError, execute_with_metadata};

pub type ApiError = GraphqlHttpError;

const PAGES_QUERY: &str = "query PagesAdmin($filter: ListGqlPagesFilter) { pages(filter: $filter) { total items { id status template title slug updatedAt } } }";
const PAGE_QUERY: &str = "query PageAdmin($id: UUID!, $locale: String) { page(id: $id, locale: $locale) { id version status template updatedAt availableLocales savedDraftLocales channelSlugs translation { locale title slug metaTitle metaDescription } body { locale content format contentJson updatedAt state } documentReadable } }";
#[cfg(feature = "ssr")]
const PREVIEW_PAGE_LAYOUT_DRAFT_QUERY: &str = "query PreviewPageLayoutDraft($locale: String!, $header: [String!]!, $footer: [String!]!) { previewPageLayoutDraft(locale: $locale, headerSymbolIds: $header, footerSymbolIds: $footer) }";
#[cfg(feature = "ssr")]
const SAVED_PAGE_PREVIEW_QUERY: &str = "query SavedPagePreview($id: UUID!, $locale: String!) { savedPagePreview(id: $id, locale: $locale) { document page { id version status template updatedAt availableLocales savedDraftLocales channelSlugs translation { locale title slug metaTitle metaDescription } body { locale content format contentJson updatedAt state } documentReadable } } }";
const PAGE_BUILDER_SCENARIO_BASELINE_QUERY: &str = "query PageBuilderScenarioBaseline($pageId: UUID!) { pageBuilderScenarioBaseline(pageId: $pageId) { baseline } }";
// Exactly the save response projection, so the recovered result cannot
// silently omit fields the Page Builder needs to acknowledge a save.
#[cfg(feature = "ssr")]
const PAGE_DOCUMENT_SAVE_RECEIPT_QUERY: &str = "query PageDocumentSaveReceipt($id: UUID!, $idempotencyKey: String!) { pageDocumentSaveReceipt(id: $id, idempotencyKey: $idempotencyKey) { id version status template updatedAt availableLocales channelSlugs translation { locale title slug } body { locale content format contentJson updatedAt state } documentReadable } }";
const PAGE_BODY_REVISIONS_QUERY: &str = "query PageBodyRevisions($id: UUID!, $locale: String!) { pageBodyRevisions(id: $id, locale: $locale) { id locale source bodyRevision createdAt createdBy } }";
const CREATE_PAGE_MUTATION: &str = "mutation CreatePage($input: CreateGqlPageInput!) { createPage(input: $input) { id version status updatedAt translation { locale title slug } } }";
const COPY_PAGE_STARTER_MUTATION: &str = "mutation CopyPageStarter($input: CopyGqlPageStarterInput!) { copyPageStarter(input: $input) { key name category description thumbnailUrl defaultTemplateKey revision } }";
const UPDATE_STARTER_METADATA_MUTATION: &str = "mutation UpdatePageStarterMetadata($input: UpdateGqlPageStarterMetadataInput!) { updatePageStarterMetadata(input: $input) }";
const DELETE_STARTER_MUTATION: &str = "mutation DeletePageStarter($key: String!, $expectedRevision: UUID!) { deletePageStarter(key: $key, expectedRevision: $expectedRevision) }";
const REPLACE_STARTER_FROM_PAGE_MUTATION: &str = "mutation ReplaceStarterFromPage($input: ReplacePageStarterFromPageGqlInput!) { replacePageStarterFromPage(input: $input) { sourceLocale sourceState sourceRevision } }";
const STARTER_EDITOR_DOCUMENT_QUERY: &str = "query StarterEditorDocument($key: String!, $expectedRevision: UUID, $locale: String!) { pageStarterEditorDocument(key: $key, expectedRevision: $expectedRevision, locale: $locale) { revision contentJson } }";
const PREVIEW_STARTER_RECOVERY_QUERY: &str = "query PreviewPageStarterRecovery($contentJson: String!, $locale: String!, $pageIndex: Int!) { previewPageStarterRecovery(contentJson: $contentJson, locale: $locale, pageIndex: $pageIndex) { html pageIndex pageCount } }";
const RECOVER_STARTER_MUTATION: &str = "mutation RecoverPageStarter($input: RecoverPageStarterGqlInput!) { recoverPageStarter(input: $input) { key revision } }";
const SAVE_STARTER_DOCUMENT_MUTATION: &str = "mutation SaveStarterDocument($input: SavePageStarterDocumentGqlInput!) { savePageStarterDocument(input: $input) }";
const SAVE_STARTER_FROM_PAGE_MUTATION: &str = "mutation SaveStarterFromPage($input: SavePageStarterFromPageGqlInput!) { savePageStarterFromPage(input: $input) { sourceLocale sourceState sourceRevision } }";
const PAGE_STARTERS_QUERY: &str = "query PageStarters { pageStarters { key name category description thumbnailUrl defaultTemplateKey revision } }";
const PREVIEW_PAGE_STARTER_QUERY: &str = "query PreviewPageStarter($key: String!, $expectedRevision: UUID, $locale: String!, $layoutKey: String!) { previewPageStarter(key: $key, expectedRevision: $expectedRevision, locale: $locale, layoutKey: $layoutKey) { html missingSectionKeys } }";
const INSTANTIATE_PAGE_STARTER_MUTATION: &str = "mutation InstantiatePageStarter($key: String!, $expectedRevision: UUID, $locale: String!) { instantiatePageStarter(key: $key, expectedRevision: $expectedRevision, locale: $locale) }";
const PATCH_PAGE_METADATA_MUTATION: &str = "mutation PatchPageMetadata($id: UUID!, $input: PatchGqlPageMetadataInput!) { patchPageMetadata(id: $id, input: $input) { id version status template updatedAt availableLocales channelSlugs translation { locale title slug metaTitle metaDescription } body { locale content format contentJson updatedAt state } documentReadable } }";
#[cfg(feature = "ssr")]
const SAVE_PAGE_DOCUMENT_MUTATION: &str = "mutation SavePageDocument($id: UUID!, $input: SaveGqlPageDocumentInput!) { savePageDocument(id: $id, input: $input) { id version status template updatedAt availableLocales channelSlugs translation { locale title slug } body { locale content format contentJson updatedAt state } documentReadable } }";
const RESTORE_PAGE_BODY_REVISION_MUTATION: &str = "mutation RestorePageBodyRevision($id: UUID!, $input: RestoreGqlPageBodyRevisionInput!) { restorePageBodyRevision(id: $id, input: $input) { id version status template updatedAt availableLocales channelSlugs translation { locale title slug } body { locale content format contentJson updatedAt state } documentReadable } }";
const DUPLICATE_PAGE_MUTATION: &str = "mutation DuplicatePage($id: UUID!) { duplicatePage(id: $id) { id version status updatedAt translation { locale title slug } } }";
const PAGE_PUBLISH_SCHEDULE_QUERY: &str = "query PagePublishSchedule($id: UUID!) { pagePublishSchedule(id: $id) { id pageId publishAt state attempts lastErrorCode lastErrorMessage publishOperationId createdBy createdAt updatedAt } }";
const SCHEDULE_PAGE_PUBLISH_MUTATION: &str = "mutation SchedulePagePublish($id: UUID!, $input: PublishGqlPageInput!, $publishAt: String!) { schedulePagePublish(id: $id, input: $input, publishAt: $publishAt) { id pageId publishAt state attempts lastErrorCode lastErrorMessage publishOperationId createdBy createdAt updatedAt } }";
const CANCEL_PAGE_PUBLISH_MUTATION: &str = "mutation CancelPagePublish($id: UUID!) { cancelPagePublish(id: $id) { id pageId publishAt state attempts lastErrorCode lastErrorMessage publishOperationId createdBy createdAt updatedAt } }";
const PUBLISH_PAGE_MUTATION: &str = "mutation PublishPage($id: UUID!, $input: PublishGqlPageInput!) { publishPage(id: $id, input: $input) { operationId pageId version idempotencyKey reviewHash sanitizedSetHash artifactSetHash replayed publishedAt } }";
#[cfg(not(target_arch = "wasm32"))]
const ROLLBACK_PAGE_MUTATION: &str = "mutation RollbackPage($id: UUID!, $input: RollbackGqlPageInput!) { rollbackPage(id: $id, input: $input) { operationId pageId version idempotencyKey targetPublishOperationId sourceArtifactSetHash targetArtifactSetHash replayed rolledBackAt } }";
const UNPUBLISH_PAGE_MUTATION: &str = "mutation UnpublishPage($id: UUID!) { unpublishPage(id: $id) { id version status updatedAt translation { locale title slug } } }";
const DELETE_PAGE_MUTATION: &str = "mutation DeletePage($id: UUID!) { deletePage(id: $id) }";
const PAGE_TEMPLATE_KEYS_QUERY: &str =
    "query PageTemplateKeys($locale: String!) { pageTemplateKeys(locale: $locale) }";
const PAGE_TEMPLATE_PUBLISHED_USAGE_QUERY: &str = "query PageTemplatePublishedUsage($key: String!, $locale: String!, $after: UUID) { pageTemplatePublishedUsage(key: $key, locale: $locale, after: $after) { locale items { id title compositionState } nextAfter } }";
const PAGE_TEMPLATES_QUERY: &str = "query PageTemplates($locale: String!) { pageTemplates(locale: $locale) { key locale headerSymbolIds footerSymbolIds revision } }";
#[cfg(feature = "ssr")]
const PREVIEW_ASSIGNED_PAGE_LAYOUT_QUERY: &str = "query PreviewAssignedPageLayout($id: UUID!, $locale: String!, $document: String!) { previewAssignedPageLayout(id: $id, locale: $locale, document: $document) }";
const SITE_SYMBOLS_QUERY: &str = "query SiteSymbols($locale: String!) { siteSymbols(locale: $locale) { symbolId locale name contentJson createdAt updatedAt revision } }";
const SITE_SYMBOL_USAGE_QUERY: &str = "query SiteSymbolUsage($symbolId: String!, $locale: String!) { siteSymbolUsage(symbolId: $symbolId, locale: $locale) }";
const SITE_SYMBOL_USAGE_PAGES_QUERY: &str = "query SiteSymbolUsagePages($symbolId: String!, $locale: String!) { siteSymbolUsagePages(symbolId: $symbolId, locale: $locale) { id title } }";
const SAVE_PAGE_TEMPLATE_MUTATION: &str = "mutation SavePageTemplate($key: String!, $locale: String!, $headerSymbolIds: [String!]!, $footerSymbolIds: [String!]!, $expectedRevision: UUID) { savePageTemplate(key: $key, locale: $locale, headerSymbolIds: $headerSymbolIds, footerSymbolIds: $footerSymbolIds, expectedRevision: $expectedRevision) { key locale headerSymbolIds footerSymbolIds revision } }";
const DELETE_PAGE_TEMPLATE_MUTATION: &str = "mutation DeletePageTemplate($key: String!, $locale: String!, $expectedRevision: UUID!) { deletePageTemplate(key: $key, locale: $locale, expectedRevision: $expectedRevision) }";
const SAVE_SITE_SYMBOL_MUTATION: &str = "mutation SaveSiteSymbol($input: SaveGqlSiteSymbolInput!) { saveSiteSymbol(input: $input) { symbolId locale name contentJson createdAt updatedAt revision } }";
const DELETE_SITE_SYMBOL_MUTATION: &str = "mutation DeleteSiteSymbol($symbolId: String!, $locale: String!, $expectedRevision: String!) { deleteSiteSymbol(symbolId: $symbolId, locale: $locale, expectedRevision: $expectedRevision) }";
const PUBLISH_IDEMPOTENCY_FORMAT: &str = "pages_admin_publish_v1";
#[cfg(not(target_arch = "wasm32"))]
const ROLLBACK_IDEMPOTENCY_FORMAT: &str = "pages_admin_rollback_v1";

#[derive(Debug, Deserialize)]
struct PagesResponse {
    pages: PageList,
}

#[derive(Debug, Deserialize)]
struct PageStartersResponse {
    #[serde(rename = "pageStarters")]
    page_starters: Vec<crate::model::PageStarterSummary>,
}

#[derive(Debug, Serialize)]
struct CopyPageStarterVariables {
    input: crate::model::PageStarterCopy,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
struct CopyPageStarterResponse {
    copy_page_starter: crate::model::PageStarterSummary,
}

#[derive(Debug, Deserialize)]
struct UpdateStarterMetadataResponse {
    #[serde(rename = "updatePageStarterMetadata")]
    revision: String,
}

#[derive(Debug, Deserialize)]
struct DeleteStarterResponse {
    #[serde(rename = "deletePageStarter")]
    deleted: bool,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
struct ReplaceStarterFromPageResponse {
    replace_page_starter_from_page: crate::model::SavedStarterSnapshot,
}

#[derive(Debug, Deserialize)]
struct SaveStarterFromPageResponse {
    #[serde(rename = "savePageStarterFromPage")]
    snapshot: crate::model::SavedStarterSnapshot,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
struct PreviewPageStarterResponse {
    preview_page_starter: crate::model::StarterPreview,
}

#[derive(Debug, Deserialize)]
struct InstantiatePageStarterResponse {
    #[serde(rename = "instantiatePageStarter")]
    instantiate_page_starter: String,
}

#[derive(Debug, Serialize)]
struct StarterSelectionVariables {
    locale: String,
    key: String,
    #[serde(rename = "expectedRevision")]
    expected_revision: Option<String>,
}

#[derive(Debug, Deserialize)]
struct CreatePageResponse {
    #[serde(rename = "createPage")]
    create_page: PageMutationResult,
}

#[derive(Debug, Deserialize)]
struct PageResponse {
    page: Option<PageDetail>,
}

#[cfg(feature = "ssr")]
#[derive(Debug, Deserialize)]
pub(crate) struct SavedPagePreview {
    pub(crate) page: PageDetail,
    pub(crate) document: String,
}

#[cfg(feature = "ssr")]
#[derive(Debug, Deserialize)]
struct SavedPagePreviewResponse {
    #[serde(rename = "savedPagePreview")]
    saved_page_preview: Option<SavedPagePreview>,
}

#[derive(Debug, Deserialize)]
struct PageBuilderScenarioBaselinePayload {
    baseline: Value,
}

#[derive(Debug, Deserialize)]
struct PageBuilderScenarioBaselineResponse {
    #[serde(rename = "pageBuilderScenarioBaseline")]
    page_builder_scenario_baseline: Option<PageBuilderScenarioBaselinePayload>,
}

#[derive(Debug, Deserialize)]
struct PatchPageMetadataResponse {
    #[serde(rename = "patchPageMetadata")]
    patch_page_metadata: PageDetail,
}

#[cfg(feature = "ssr")]
#[derive(Debug, Deserialize)]
struct SavePageDocumentResponse {
    #[serde(rename = "savePageDocument")]
    save_page_document: PageDetail,
}

#[cfg(feature = "ssr")]
#[derive(Debug, Deserialize)]
struct PageDocumentSaveReceiptResponse {
    #[serde(rename = "pageDocumentSaveReceipt")]
    page_document_save_receipt: Option<PageDetail>,
}

#[derive(Debug, Deserialize)]
struct PageBodyRevisionsResponse {
    #[serde(rename = "pageBodyRevisions")]
    page_body_revisions: Vec<crate::model::PageBodyRevision>,
}

#[derive(Debug, Deserialize)]
struct RestorePageBodyRevisionResponse {
    #[serde(rename = "restorePageBodyRevision")]
    restore_page_body_revision: PageDetail,
}

#[derive(Debug, Deserialize)]
struct DuplicatePageResponse {
    #[serde(rename = "duplicatePage")]
    duplicate_page: PageMutationResult,
}

#[derive(Debug, Serialize)]
struct PageBodyRevisionsVariables {
    id: String,
    locale: String,
}

#[derive(Debug, Serialize)]
struct RestorePageBodyRevisionInput {
    #[serde(rename = "expectedRevision")]
    expected_revision: String,
    #[serde(rename = "revisionId")]
    revision_id: String,
}

#[derive(Debug, Deserialize)]
struct PublishPageResponse {
    #[serde(rename = "publishPage")]
    publish_page: PublishPageReceipt,
}

#[cfg(not(target_arch = "wasm32"))]
#[derive(Debug, Deserialize)]
struct RollbackPageResponse {
    #[serde(rename = "rollbackPage")]
    rollback_page: RollbackPageReceipt,
}

#[derive(Debug, Deserialize)]
struct UnpublishPageResponse {
    #[serde(rename = "unpublishPage")]
    unpublish_page: PageMutationResult,
}

#[derive(Debug, Deserialize)]
struct DeletePageResponse {
    #[serde(rename = "deletePage")]
    delete_page: bool,
}

#[derive(Debug, Deserialize)]
struct PagePublishScheduleResponse {
    #[serde(rename = "pagePublishSchedule")]
    page_publish_schedule: Option<crate::model::PagePublishSchedule>,
}

#[derive(Debug, Deserialize)]
struct SchedulePagePublishResponse {
    #[serde(rename = "schedulePagePublish")]
    schedule_page_publish: crate::model::PagePublishSchedule,
}

#[derive(Debug, Deserialize)]
struct CancelPagePublishResponse {
    #[serde(rename = "cancelPagePublish")]
    cancel_page_publish: crate::model::PagePublishSchedule,
}

#[derive(Debug, Deserialize)]
struct PageTemplateKeysResponse {
    #[serde(rename = "pageTemplateKeys")]
    page_template_keys: Vec<String>,
}

#[derive(Debug, Deserialize)]
struct PageTemplatesResponse {
    #[serde(rename = "pageTemplates")]
    page_templates: Vec<crate::model::PageTemplateSummary>,
}

#[cfg(feature = "ssr")]
#[derive(Debug, Deserialize)]
struct PreviewAssignedPageLayoutResponse {
    #[serde(rename = "previewAssignedPageLayout")]
    preview_assigned_page_layout: Option<String>,
}

#[derive(Debug, Deserialize)]
struct SiteSymbolsResponse {
    #[serde(rename = "siteSymbols")]
    site_symbols: Vec<crate::model::SiteSymbolSummary>,
}

#[derive(Debug, Deserialize)]
struct SavePageTemplateResponse {
    #[serde(rename = "savePageTemplate")]
    save_page_template: crate::model::PageTemplateSummary,
}

#[derive(Debug, Deserialize)]
struct DeletePageTemplateResponse {
    #[serde(rename = "deletePageTemplate")]
    delete_page_template: bool,
}

#[derive(Debug, Deserialize)]
struct SaveSiteSymbolResponse {
    #[serde(rename = "saveSiteSymbol")]
    save_site_symbol: crate::model::SiteSymbolSummary,
}

#[derive(Debug, Deserialize)]
struct DeleteSiteSymbolResponse {
    #[serde(rename = "deleteSiteSymbol")]
    delete_site_symbol: bool,
}

#[derive(Debug, Serialize)]
struct SchedulePagePublishVariables {
    id: String,
    input: PublishPageInput,
    #[serde(rename = "publishAt")]
    publish_at: String,
}

#[derive(Debug, Serialize)]
struct PagesVariables {
    filter: ListPagesFilter,
}

#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
struct ListPagesFilter {
    page: u32,
    per_page: u32,
    has_unpublished_edits: bool,
}

#[derive(Debug, Serialize)]
struct CreatePageVariables {
    input: CreatePageInput,
}

#[derive(Debug, Serialize)]
struct PageWriteVariables<T> {
    id: String,
    input: T,
}

#[derive(Debug, Serialize)]
struct PageVariables {
    id: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    locale: Option<String>,
}

#[derive(Debug, Serialize)]
struct CreatePageInput {
    translations: Vec<PageTranslationWriteInput>,
    template: Option<String>,
    body: Option<PageBodyWriteInput>,
    #[serde(rename = "channelSlugs", skip_serializing_if = "Option::is_none")]
    channel_slugs: Option<Vec<String>>,
    publish: Option<bool>,
}

#[derive(Debug, Serialize)]
struct PatchPageMetadataInput {
    #[serde(rename = "expectedVersion")]
    expected_version: i32,
    translations: Option<Vec<PageTranslationWriteInput>>,
    #[serde(rename = "channelSlugs", skip_serializing_if = "Option::is_none")]
    channel_slugs: Option<Vec<String>>,
}

#[cfg(feature = "ssr")]
#[derive(Debug, Serialize)]
struct SavePageDocumentInput {
    #[serde(rename = "expectedRevision")]
    expected_revision: String,
    body: PageBodyWriteInput,
    #[serde(rename = "idempotencyKey", skip_serializing_if = "Option::is_none")]
    idempotency_key: Option<String>,
}

#[derive(Debug, Serialize)]
struct PublishPageInput {
    #[serde(rename = "expectedVersion")]
    expected_version: i32,
    #[serde(rename = "expectedBodyRevisions")]
    expected_body_revisions: Vec<PageBodyRevisionInput>,
    #[serde(rename = "idempotencyKey")]
    idempotency_key: String,
    runtime: ReviewedPagePublishRuntimeInput,
}

#[cfg(not(target_arch = "wasm32"))]
#[derive(Debug, Serialize)]
struct RollbackPageInput {
    #[serde(rename = "expectedVersion")]
    expected_version: i32,
    #[serde(rename = "idempotencyKey")]
    idempotency_key: String,
}

#[derive(Debug, Serialize)]
struct PageBodyRevisionInput {
    locale: String,
    revision: String,
}

#[derive(Debug, Serialize)]
struct ReviewedPagePublishRuntimeInput {
    format: String,
    #[serde(rename = "scenarioId")]
    scenario_id: String,
    context: Value,
    #[serde(rename = "reviewHash")]
    review_hash: String,
}

#[derive(Debug, Serialize)]
struct PageTranslationWriteInput {
    locale: String,
    title: String,
    slug: Option<String>,
    #[serde(rename = "metaTitle")]
    meta_title: Option<String>,
    #[serde(rename = "metaDescription")]
    meta_description: Option<String>,
}

#[derive(Debug, Serialize)]
struct PageBodyWriteInput {
    locale: String,
    document: Value,
}

#[derive(Debug, Serialize)]
struct PageIdVariables {
    id: String,
}

#[derive(Debug, Serialize)]
struct PageBuilderScenarioBaselineVariables {
    #[serde(rename = "pageId")]
    page_id: String,
}

#[derive(Debug, Serialize)]
struct LocaleVariables {
    locale: String,
}

#[cfg(feature = "ssr")]
#[derive(Debug, Serialize)]
struct PreviewAssignedPageLayoutVariables {
    id: String,
    locale: String,
    document: String,
}

#[derive(Debug, Serialize)]
struct SavePageTemplateVariables {
    key: String,
    locale: String,
    #[serde(rename = "headerSymbolIds")]
    header_symbol_ids: Vec<String>,
    #[serde(rename = "footerSymbolIds")]
    footer_symbol_ids: Vec<String>,
    #[serde(rename = "expectedRevision")]
    expected_revision: Option<String>,
}

#[derive(Debug, Serialize)]
struct DeletePageTemplateVariables {
    key: String,
    locale: String,
    #[serde(rename = "expectedRevision")]
    expected_revision: String,
}

#[derive(Debug, Serialize)]
struct SaveSiteSymbolVariables {
    input: SaveSiteSymbolInputPayload,
}

#[derive(Debug, Serialize)]
struct SaveSiteSymbolInputPayload {
    #[serde(rename = "symbolId")]
    symbol_id: String,
    locale: String,
    name: Option<String>,
    #[serde(rename = "contentJson")]
    content_json: String,
    #[serde(rename = "expectedRevision")]
    expected_revision: Option<String>,
}

#[derive(Debug, Serialize)]
struct DeleteSiteSymbolVariables {
    #[serde(rename = "symbolId")]
    symbol_id: String,
    locale: String,
    #[serde(rename = "expectedRevision")]
    expected_revision: String,
}

async fn request<V, T>(
    query: &str,
    variables: V,
    token: Option<String>,
    tenant_slug: Option<String>,
) -> Result<T, ApiError>
where
    V: Serialize,
    T: for<'de> Deserialize<'de>,
{
    execute_graphql(
        &graphql_url(),
        GraphqlRequest::new(query, Some(variables)),
        token,
        tenant_slug,
        None,
    )
    .await
}

const HOMEPAGE_CHANNELS_QUERY: &str = "query PagesHomepageChannels { pagesHomepageChannels { id name slug targets { id targetType label isWeb supportsPages } } }";
const HOMEPAGE_WORKSPACE_QUERY: &str = "query PagesHomepageWorkspace($channelId: UUID!, $targetId: UUID) { pagesHomepageWorkspace(channelId: $channelId, targetId: $targetId) { channelId targetId revision locales sections { key } assignments { locale section pageId inheritedPageId } } }";
const HOMEPAGE_ASSIGNMENT_MUTATION: &str = "mutation SetPagesHomepageAssignment($input: SetPagesHomepageAssignmentInput!) { setPagesHomepageAssignment(input: $input) { channelId targetId revision locales sections { key } assignments { locale section pageId inheritedPageId } } }";

const HOMEPAGE_PAGE_OPTIONS_QUERY: &str = "query PagesHomepagePageOptions($channelId: UUID!, $locale: String!, $search: String, $offset: Int, $includePageIds: [UUID!]) { pagesHomepagePageOptions(channelId: $channelId, locale: $locale, search: $search, offset: $offset, includePageIds: $includePageIds) { options { id title slug } included { id title slug } nextOffset } }";

pub(crate) async fn fetch_homepage_page_options(
    token: Option<String>,
    tenant_slug: String,
    channel_id: uuid::Uuid,
    locale: String,
    search: Option<String>,
    offset: i32,
    include_page_ids: Vec<uuid::Uuid>,
) -> Result<crate::model::HomepagePageOptions, ApiError> {
    #[derive(Deserialize)]
    #[serde(rename_all = "camelCase")]
    struct Response {
        pages_homepage_page_options: crate::model::HomepagePageOptions,
    }
    let response: Response = request(
        HOMEPAGE_PAGE_OPTIONS_QUERY,
        serde_json::json!({
            "channelId": channel_id, "locale": locale, "search": search, "offset": offset,
            "includePageIds": include_page_ids,
        }),
        token,
        Some(tenant_slug),
    )
    .await?;
    Ok(response.pages_homepage_page_options)
}

pub(crate) async fn fetch_homepage_channels(
    token: Option<String>,
    tenant_slug: Option<String>,
) -> Result<Vec<crate::model::HomepageChannel>, ApiError> {
    #[derive(Deserialize)]
    #[serde(rename_all = "camelCase")]
    struct Response {
        pages_homepage_channels: Vec<crate::model::HomepageChannel>,
    }
    let response: Response = request(
        HOMEPAGE_CHANNELS_QUERY,
        serde_json::json!({}),
        token,
        tenant_slug,
    )
    .await?;
    Ok(response.pages_homepage_channels)
}

pub(crate) async fn fetch_homepage_workspace(
    token: Option<String>,
    tenant_slug: Option<String>,
    channel_id: uuid::Uuid,
    target_id: Option<uuid::Uuid>,
) -> Result<crate::model::HomepageWorkspace, ApiError> {
    #[derive(Deserialize)]
    #[serde(rename_all = "camelCase")]
    struct Response {
        pages_homepage_workspace: crate::model::HomepageWorkspace,
    }
    let response: Response = request(
        HOMEPAGE_WORKSPACE_QUERY,
        serde_json::json!({ "channelId": channel_id, "targetId": target_id }),
        token,
        tenant_slug,
    )
    .await?;
    Ok(response.pages_homepage_workspace)
}

pub(crate) async fn save_homepage_assignment(
    token: Option<String>,
    tenant_slug: Option<String>,
    input: crate::model::HomepageAssignmentInput,
) -> Result<crate::model::HomepageWorkspace, GraphqlOperationError> {
    #[derive(Deserialize)]
    #[serde(rename_all = "camelCase")]
    struct Response {
        set_pages_homepage_assignment: crate::model::HomepageWorkspace,
    }
    let response: Response = execute_with_metadata(
        &graphql_url(),
        GraphqlRequest::new(
            HOMEPAGE_ASSIGNMENT_MUTATION,
            Some(serde_json::json!({ "input": input })),
        ),
        token,
        tenant_slug,
        None,
    )
    .await?;
    Ok(response.set_pages_homepage_assignment)
}

const HOMEPAGE_WEB_ROUTING_QUERY: &str = "query PagesHomepageWebRouting($channelId: UUID!, $targetId: UUID) { pagesHomepageWebRouting(channelId: $channelId, targetId: $targetId) { channelId targetId revision canEditRouting canEditShopUrls canEditBlogSegment canEditForumSegment hideLocalePrefix inheritedHideLocalePrefix routes { locale segment inheritedSegment explicitBlogSegment effectiveBlogSegment explicitForumSegment effectiveForumSegment } } }";
const HOMEPAGE_WEB_ROUTING_MUTATION: &str = "mutation SetPagesHomepageWebRouting($input: SetPagesHomepageWebRoutingInput!) { setPagesHomepageWebRouting(input: $input) { channelId targetId revision canEditRouting canEditShopUrls canEditBlogSegment canEditForumSegment hideLocalePrefix inheritedHideLocalePrefix routes { locale segment inheritedSegment explicitBlogSegment effectiveBlogSegment explicitForumSegment effectiveForumSegment } } }";

pub(crate) async fn fetch_homepage_web_routing(
    token: Option<String>,
    tenant_slug: String,
    channel_id: uuid::Uuid,
    target_id: Option<uuid::Uuid>,
) -> Result<crate::model::HomepageWebRouting, ApiError> {
    #[derive(Deserialize)]
    #[serde(rename_all = "camelCase")]
    struct Response {
        pages_homepage_web_routing: crate::model::HomepageWebRouting,
    }
    let response: Response = request(
        HOMEPAGE_WEB_ROUTING_QUERY,
        serde_json::json!({ "channelId": channel_id, "targetId": target_id }),
        token,
        Some(tenant_slug),
    )
    .await?;
    Ok(response.pages_homepage_web_routing)
}

pub(crate) async fn save_homepage_web_routing(
    token: Option<String>,
    tenant_slug: String,
    input: crate::model::HomepageWebRoutingInput,
) -> Result<crate::model::HomepageWebRouting, ApiError> {
    #[derive(Deserialize)]
    #[serde(rename_all = "camelCase")]
    struct Response {
        set_pages_homepage_web_routing: crate::model::HomepageWebRouting,
    }
    let response: Response = request(
        HOMEPAGE_WEB_ROUTING_MUTATION,
        serde_json::json!({ "input": input }),
        token,
        Some(tenant_slug),
    )
    .await?;
    Ok(response.set_pages_homepage_web_routing)
}

pub(crate) async fn starter_editor_document(
    token: Option<String>,
    tenant_slug: Option<String>,
    key: &str,
    expected_revision: Option<&str>,
    locale: &str,
) -> Result<crate::model::StarterEditorSnapshot, ApiError> {
    #[derive(Deserialize)]
    #[serde(rename_all = "camelCase")]
    struct Response {
        page_starter_editor_document: crate::model::StarterEditorSnapshot,
    }
    let response: Response = request(
        STARTER_EDITOR_DOCUMENT_QUERY,
        serde_json::json!({ "key": key, "expectedRevision": expected_revision, "locale": locale }),
        token,
        tenant_slug,
    )
    .await?;
    Ok(response.page_starter_editor_document)
}

pub(crate) async fn preview_starter_recovery(
    token: Option<String>,
    tenant_slug: Option<String>,
    locale: String,
    content_json: String,
    page_index: u32,
) -> Result<crate::model::StarterRecoveryPreview, ApiError> {
    #[derive(Deserialize)]
    #[serde(rename_all = "camelCase")]
    struct Response {
        preview_page_starter_recovery: crate::model::StarterRecoveryPreview,
    }
    let response: Response = request(
        PREVIEW_STARTER_RECOVERY_QUERY,
        serde_json::json!({ "locale": locale, "contentJson": content_json, "pageIndex": page_index }),
        token,
        tenant_slug,
    )
    .await?;
    Ok(response.preview_page_starter_recovery)
}

pub(crate) async fn recover_starter(
    token: Option<String>,
    tenant_slug: Option<String>,
    input: crate::model::StarterRecoveryInput,
) -> Result<(String, String), ApiError> {
    #[derive(Deserialize)]
    struct CreatedStarter {
        key: String,
        revision: String,
    }
    #[derive(Deserialize)]
    #[serde(rename_all = "camelCase")]
    struct Response {
        recover_page_starter: CreatedStarter,
    }
    let response: Response = request(
        RECOVER_STARTER_MUTATION,
        serde_json::json!({ "input": input }),
        token,
        tenant_slug,
    )
    .await?;
    let created = response.recover_page_starter;
    Ok((created.key, created.revision))
}

pub(crate) async fn save_starter_document(
    token: Option<String>,
    tenant_slug: Option<String>,
    key: &str,
    expected_revision: &str,
    locale: &str,
    content_json: String,
) -> Result<String, ApiError> {
    #[derive(Deserialize)]
    #[serde(rename_all = "camelCase")]
    struct Response {
        save_page_starter_document: String,
    }
    let response: Response = request(
        SAVE_STARTER_DOCUMENT_MUTATION,
        serde_json::json!({ "input": {
            "key": key, "expectedRevision": expected_revision, "locale": locale, "contentJson": content_json
        } }),
        token, tenant_slug
    ).await?;
    Ok(response.save_page_starter_document)
}

#[cfg(feature = "ssr")]
pub(crate) async fn fetch_layout_assignment_options(
    token: Option<String>,
    tenant_slug: Option<String>,
    page_id: &str,
) -> Result<crate::model::PageLayoutAssignmentOptions, ApiError> {
    #[derive(Deserialize)]
    #[serde(rename_all = "camelCase")]
    struct Response {
        page_layout_assignment_options: crate::model::PageLayoutAssignmentOptions,
    }
    let response: Response = request(
        "query PageLayoutAssignmentOptions($pageId: UUID!) { pageLayoutAssignmentOptions(pageId: $pageId) { pageId version currentLayout locales layoutKeys } }",
        serde_json::json!({ "pageId": page_id }), token, tenant_slug
    ).await?;
    Ok(response.page_layout_assignment_options)
}

#[cfg(feature = "ssr")]
pub(crate) async fn preview_page_layout_assignment(
    token: Option<String>,
    tenant_slug: Option<String>,
    page_id: &str,
    key: &str,
    locale: &str,
    expected_version: i32,
) -> Result<Option<String>, GraphqlOperationError> {
    #[derive(Deserialize)]
    #[serde(rename_all = "camelCase")]
    struct Response {
        preview_page_layout_assignment: Option<String>,
    }
    let response: Response = execute_with_metadata(
        &graphql_url(),
        GraphqlRequest::new("query PreviewPageLayoutAssignment($pageId: UUID!, $key: String!, $locale: String!, $expectedVersion: Int!) { previewPageLayoutAssignment(pageId: $pageId, key: $key, locale: $locale, expectedVersion: $expectedVersion) }",
        Some(serde_json::json!({ "pageId": page_id, "key": key, "locale": locale, "expectedVersion": expected_version }))),
        token,
        tenant_slug,
        None,
    ).await?;
    Ok(response.preview_page_layout_assignment)
}

#[cfg(feature = "ssr")]
pub(crate) async fn save_page_layout_assignment(
    token: Option<String>,
    tenant_slug: Option<String>,
    page_id: &str,
    expected_version: i32,
    key: &str,
) -> Result<(String, i32, String), ApiError> {
    #[derive(Deserialize)]
    struct Assignment {
        id: String,
        version: i32,
        template: String,
    }
    #[derive(Deserialize)]
    #[serde(rename_all = "camelCase")]
    struct Response {
        patch_page_metadata: Assignment,
    }
    let response: Response = request(
        "mutation AssignPageLayout($id: UUID!, $input: PatchGqlPageMetadataInput!) { patchPageMetadata(id: $id, input: $input) { id version template } }",
        serde_json::json!({ "id": page_id, "input": { "expectedVersion": expected_version, "template": key } }),
        token, tenant_slug,
    ).await?;
    let assignment = response.patch_page_metadata;
    Ok((assignment.id, assignment.version, assignment.template))
}

pub async fn fetch_page_starters(
    token: Option<String>,
    tenant_slug: Option<String>,
) -> Result<Vec<crate::model::PageStarterSummary>, ApiError> {
    let response: PageStartersResponse = request(
        PAGE_STARTERS_QUERY,
        serde_json::json!({}),
        token,
        tenant_slug,
    )
    .await?;
    Ok(response.page_starters)
}

pub(super) async fn copy_page_starter(
    token: Option<String>,
    tenant_slug: Option<String>,
    input: crate::model::PageStarterCopy,
) -> Result<crate::model::PageStarterSummary, ApiError> {
    let response: CopyPageStarterResponse = request(
        COPY_PAGE_STARTER_MUTATION,
        CopyPageStarterVariables { input },
        token,
        tenant_slug,
    )
    .await?;
    if response.copy_page_starter.revision.is_none() {
        return Err(GraphqlHttpError::Graphql(
            "Starter copy was not acknowledged".into(),
        ));
    }
    Ok(response.copy_page_starter)
}

pub async fn update_starter_metadata(
    token: Option<String>,
    tenant_slug: Option<String>,
    input: crate::model::PageStarterMetadataUpdate,
) -> Result<String, ApiError> {
    let response: UpdateStarterMetadataResponse = request(
        UPDATE_STARTER_METADATA_MUTATION,
        serde_json::json!({"input": input}),
        token,
        tenant_slug,
    )
    .await?;
    Ok(response.revision)
}

pub async fn delete_starter(
    token: Option<String>,
    tenant_slug: Option<String>,
    key: String,
    expected_revision: String,
) -> Result<bool, ApiError> {
    let response: DeleteStarterResponse = request(
        DELETE_STARTER_MUTATION,
        serde_json::json!({"key": key, "expectedRevision": expected_revision}),
        token,
        tenant_slug,
    )
    .await?;
    Ok(response.deleted)
}

pub(super) async fn replace_starter_from_page(
    token: Option<String>,
    tenant_slug: Option<String>,
    input: crate::model::PageStarterReplacement,
) -> Result<crate::model::SavedStarterSnapshot, ApiError> {
    let response: ReplaceStarterFromPageResponse = request(
        REPLACE_STARTER_FROM_PAGE_MUTATION,
        serde_json::json!({ "input": input }),
        token,
        tenant_slug,
    )
    .await?;
    Ok(response.replace_page_starter_from_page)
}

pub async fn save_starter_from_page(
    token: Option<String>,
    tenant_slug: Option<String>,
    page_id: String,
    locale: String,
    key: String,
    name: String,
    category: String,
) -> Result<crate::model::SavedStarterSnapshot, ApiError> {
    let response: SaveStarterFromPageResponse = request(
        SAVE_STARTER_FROM_PAGE_MUTATION,
        serde_json::json!({"input": {"pageId": page_id, "locale": locale, "key": key, "name": name, "category": category}}),
        token, tenant_slug,
    ).await?;
    Ok(response.snapshot)
}

pub(super) async fn preview_page_starter(
    token: Option<String>,
    tenant_slug: Option<String>,
    key: String,
    expected_revision: Option<String>,
    locale: String,
    layout_key: String,
) -> Result<crate::model::StarterPreview, ApiError> {
    let response: PreviewPageStarterResponse = request(
        PREVIEW_PAGE_STARTER_QUERY,
        serde_json::json!({ "key": key, "expectedRevision": expected_revision, "locale": locale, "layoutKey": layout_key }),
        token,
        tenant_slug,
    )
    .await?;
    Ok(response.preview_page_starter)
}

pub async fn instantiate_page_starter(
    token: Option<String>,
    tenant_slug: Option<String>,
    key: String,
    expected_revision: Option<String>,
    locale: String,
) -> Result<Value, ApiError> {
    let response: InstantiatePageStarterResponse = request(
        INSTANTIATE_PAGE_STARTER_MUTATION,
        StarterSelectionVariables {
            key,
            expected_revision,
            locale,
        },
        token,
        tenant_slug,
    )
    .await?;
    let document: Value =
        serde_json::from_str(&response.instantiate_page_starter).map_err(|error| {
            GraphqlHttpError::Graphql(format!("Invalid instantiated starter JSON: {error}"))
        })?;
    if !document.is_object() {
        return Err(GraphqlHttpError::Graphql(
            "The starter returned an invalid document".to_string(),
        ));
    }
    Ok(document)
}

pub async fn fetch_pages(
    token: Option<String>,
    tenant_slug: Option<String>,
    page: u32,
    has_unpublished_edits: bool,
) -> Result<PageList, ApiError> {
    let response: PagesResponse = request(
        PAGES_QUERY,
        PagesVariables {
            filter: ListPagesFilter {
                page,
                per_page: crate::core::LIST_PAGE_SIZE,
                has_unpublished_edits,
            },
        },
        token,
        tenant_slug,
    )
    .await?;
    Ok(response.pages)
}

pub async fn fetch_page(
    token: Option<String>,
    tenant_slug: Option<String>,
    id: String,
) -> Result<Option<PageDetail>, ApiError> {
    fetch_page_at_locale(token, tenant_slug, id, None).await
}

pub(super) async fn fetch_page_at_locale(
    token: Option<String>,
    tenant_slug: Option<String>,
    id: String,
    locale: Option<String>,
) -> Result<Option<PageDetail>, ApiError> {
    let response: PageResponse =
        request(PAGE_QUERY, PageVariables { id, locale }, token, tenant_slug).await?;
    Ok(response.page)
}

pub async fn fetch_page_builder_scenario_baseline(
    token: Option<String>,
    tenant_slug: Option<String>,
    page_id: String,
) -> Result<Option<RuntimeScenarioReleaseBaseline>, ApiError> {
    let response: PageBuilderScenarioBaselineResponse = request(
        PAGE_BUILDER_SCENARIO_BASELINE_QUERY,
        PageBuilderScenarioBaselineVariables { page_id },
        token,
        tenant_slug,
    )
    .await?;
    response
        .page_builder_scenario_baseline
        .map(|payload| serde_json::from_value(payload.baseline))
        .transpose()
        .map_err(|error| {
            GraphqlHttpError::Graphql(format!(
                "Invalid Page Builder scenario baseline response: {error}"
            ))
        })
}

pub async fn create_page(
    token: Option<String>,
    tenant_slug: Option<String>,
    draft: CreatePageDraft,
) -> Result<PageMutationResult, ApiError> {
    let response: CreatePageResponse = request(
        CREATE_PAGE_MUTATION,
        CreatePageVariables {
            input: CreatePageInput {
                translations: vec![PageTranslationWriteInput {
                    locale: draft.locale.clone(),
                    title: draft.title,
                    slug: Some(draft.slug),
                    meta_title: None,
                    meta_description: None,
                }],
                template: draft.template,
                body: Some(PageBodyWriteInput {
                    locale: draft.locale,
                    document: draft.document,
                }),
                channel_slugs: Some(draft.channel_slugs),
                publish: Some(false),
            },
        },
        token,
        tenant_slug,
    )
    .await?;
    Ok(response.create_page)
}

pub async fn patch_page_metadata(patch: PageMetadataPatch) -> Result<PageDetail, ApiError> {
    let response: PatchPageMetadataResponse = request(
        PATCH_PAGE_METADATA_MUTATION,
        PageWriteVariables {
            id: patch.page_id,
            input: PatchPageMetadataInput {
                expected_version: patch.expected_version,
                translations: Some(vec![PageTranslationWriteInput {
                    locale: patch.locale,
                    title: patch.title,
                    slug: Some(patch.slug),
                    meta_title: patch.meta_title,
                    meta_description: patch.meta_description,
                }]),
                channel_slugs: Some(patch.channel_slugs),
            },
        },
        patch.token,
        patch.tenant_slug,
    )
    .await?;
    Ok(response.patch_page_metadata)
}

/// Submit the Pages-owned save, retaining any stable retry identity.
#[cfg(feature = "ssr")]
pub async fn save_page_document_with_key(
    token: Option<String>,
    tenant_slug: Option<String>,
    id: String,
    expected_revision: String,
    locale: String,
    project_data: Value,
    idempotency_key: Option<String>,
) -> Result<PageDetail, ApiError> {
    let response: SavePageDocumentResponse = request(
        SAVE_PAGE_DOCUMENT_MUTATION,
        PageWriteVariables {
            id,
            input: SavePageDocumentInput {
                expected_revision,
                body: PageBodyWriteInput {
                    locale,
                    document: project_data,
                },
                idempotency_key,
            },
        },
        token,
        tenant_slug,
    )
    .await?;
    Ok(response.save_page_document)
}

/// Read a committed document save receipt. None is an unknown outcome, not
/// proof that an in-flight mutation will never commit.
#[cfg(feature = "ssr")]
pub async fn fetch_page_document_save_receipt(
    token: Option<String>,
    tenant_slug: Option<String>,
    id: String,
    idempotency_key: String,
) -> Result<Option<PageDetail>, ApiError> {
    let response: PageDocumentSaveReceiptResponse = request(
        PAGE_DOCUMENT_SAVE_RECEIPT_QUERY,
        serde_json::json!({"id": id, "idempotencyKey": idempotency_key}),
        token,
        tenant_slug,
    )
    .await?;
    Ok(response.page_document_save_receipt)
}

pub async fn fetch_page_body_revision_history(
    token: Option<String>,
    tenant_slug: Option<String>,
    id: String,
    locale: String,
) -> Result<Vec<crate::model::PageBodyRevision>, ApiError> {
    let response: PageBodyRevisionsResponse = request(
        PAGE_BODY_REVISIONS_QUERY,
        PageBodyRevisionsVariables { id, locale },
        token,
        tenant_slug,
    )
    .await?;
    Ok(response.page_body_revisions)
}

pub async fn restore_page_body_revision(
    token: Option<String>,
    tenant_slug: Option<String>,
    id: String,
    expected_revision: String,
    revision_id: String,
) -> Result<PageDetail, ApiError> {
    let response: RestorePageBodyRevisionResponse = request(
        RESTORE_PAGE_BODY_REVISION_MUTATION,
        PageWriteVariables {
            id,
            input: RestorePageBodyRevisionInput {
                expected_revision,
                revision_id,
            },
        },
        token,
        tenant_slug,
    )
    .await?;
    Ok(response.restore_page_body_revision)
}

pub async fn duplicate_page(
    token: Option<String>,
    tenant_slug: Option<String>,
    id: String,
) -> Result<PageMutationResult, ApiError> {
    let response: DuplicatePageResponse = request(
        DUPLICATE_PAGE_MUTATION,
        PageVariables { id, locale: None },
        token,
        tenant_slug,
    )
    .await?;
    Ok(response.duplicate_page)
}

pub async fn fetch_page_publish_schedule(
    token: Option<String>,
    tenant_slug: Option<String>,
    id: String,
) -> Result<Option<crate::model::PagePublishSchedule>, ApiError> {
    let response: PagePublishScheduleResponse = request(
        PAGE_PUBLISH_SCHEDULE_QUERY,
        PageVariables { id, locale: None },
        token,
        tenant_slug,
    )
    .await?;
    Ok(response.page_publish_schedule)
}

pub async fn schedule_page_publish(
    token: Option<String>,
    tenant_slug: Option<String>,
    id: String,
    publish_at: String,
) -> Result<crate::model::PagePublishSchedule, ApiError> {
    let input = build_reviewed_publish_command(token.clone(), tenant_slug.clone(), &id).await?;
    let response: SchedulePagePublishResponse = request(
        SCHEDULE_PAGE_PUBLISH_MUTATION,
        SchedulePagePublishVariables {
            id,
            input,
            publish_at,
        },
        token,
        tenant_slug,
    )
    .await?;
    Ok(response.schedule_page_publish)
}

pub async fn cancel_page_publish(
    token: Option<String>,
    tenant_slug: Option<String>,
    id: String,
) -> Result<crate::model::PagePublishSchedule, ApiError> {
    let response: CancelPagePublishResponse = request(
        CANCEL_PAGE_PUBLISH_MUTATION,
        PageVariables { id, locale: None },
        token,
        tenant_slug,
    )
    .await?;
    Ok(response.cancel_page_publish)
}

/// Builds the exact reviewed publish command from the current page state.
///
/// Immediate publish and scheduled publish share this construction, so a scheduled job
/// replays precisely the command the editor reviewed.
async fn build_reviewed_publish_command(
    token: Option<String>,
    tenant_slug: Option<String>,
    id: &str,
) -> Result<PublishPageInput, ApiError> {
    let page = fetch_page(token.clone(), tenant_slug.clone(), id.to_string())
        .await?
        .ok_or_else(|| GraphqlHttpError::Graphql("Page was not found".to_string()))?;
    let revisions = fetch_page_body_revisions(token.clone(), tenant_slug.clone(), &page).await?;
    let baseline =
        fetch_page_builder_scenario_baseline(token.clone(), tenant_slug.clone(), id.to_string())
            .await?
            .ok_or_else(|| {
                GraphqlHttpError::Graphql(
                    "Publish requires a promoted Page Builder runtime scenario baseline"
                        .to_string(),
                )
            })?;
    let selected_scenario_id = load_publish_scenario_selection(id, &baseline.baseline_hash)
        .map_err(|error| GraphqlHttpError::Graphql(error.to_string()))?;
    let scenario = resolve_publish_scenario(&baseline, selected_scenario_id.as_deref())
        .map_err(|error| GraphqlHttpError::Graphql(error.to_string()))?;
    let reviewed =
        PageBuilderReviewedPublishRuntime::new(scenario.id.clone(), scenario.context.clone())
            .map_err(|error| {
                GraphqlHttpError::Graphql(format!(
                    "Unable to prepare reviewed Page Builder runtime: {error}"
                ))
            })?;
    let expected_body_revisions = revisions
        .iter()
        .map(|(locale, revision)| PageBodyRevisionInput {
            locale: locale.clone(),
            revision: revision.clone(),
        })
        .collect::<Vec<_>>();
    let idempotency_key = publish_idempotency_key(&page, &revisions, &reviewed)?;
    Ok(PublishPageInput {
        expected_version: page.version,
        expected_body_revisions,
        idempotency_key,
        runtime: ReviewedPagePublishRuntimeInput {
            format: reviewed.format,
            scenario_id: reviewed.scenario_id,
            context: reviewed.context,
            review_hash: reviewed.review_hash,
        },
    })
}

pub async fn publish_page(
    token: Option<String>,
    tenant_slug: Option<String>,
    id: String,
) -> Result<PublishPageReceipt, ApiError> {
    let input = build_reviewed_publish_command(token.clone(), tenant_slug.clone(), &id).await?;
    let response: PublishPageResponse = request(
        PUBLISH_PAGE_MUTATION,
        PageWriteVariables { id, input },
        token,
        tenant_slug,
    )
    .await?;
    Ok(response.publish_page)
}

#[cfg(not(target_arch = "wasm32"))]
pub async fn rollback_page(
    token: Option<String>,
    tenant_slug: Option<String>,
    id: String,
) -> Result<RollbackPageReceipt, ApiError> {
    let page = fetch_page(token.clone(), tenant_slug.clone(), id.clone())
        .await?
        .ok_or_else(|| GraphqlHttpError::Graphql("Page was not found".to_string()))?;
    if page.status != "published" {
        return Err(GraphqlHttpError::Graphql(
            "Only a currently published page can be rolled back".to_string(),
        ));
    }
    let idempotency_key = rollback_idempotency_key(&page)?;
    let response: RollbackPageResponse = request(
        ROLLBACK_PAGE_MUTATION,
        PageWriteVariables {
            id,
            input: RollbackPageInput {
                expected_version: page.version,
                idempotency_key,
            },
        },
        token,
        tenant_slug,
    )
    .await?;
    Ok(response.rollback_page)
}

async fn fetch_page_body_revisions(
    token: Option<String>,
    tenant_slug: Option<String>,
    page: &PageDetail,
) -> Result<BTreeMap<String, String>, ApiError> {
    // A principal that is not shown the document has no revision tokens to review; say so
    // instead of reporting a page without bodies.
    if !page.document_readable {
        return Err(GraphqlHttpError::Graphql(
            crate::core::DOCUMENT_UNAVAILABLE_MESSAGE.to_string(),
        ));
    }
    let mut revisions = BTreeMap::new();
    if let Some(body) = page.body.as_ref() {
        revisions.insert(body.locale.clone(), body.updated_at.clone());
    }
    for locale in &page.available_locales {
        let localized = fetch_page_at_locale(
            token.clone(),
            tenant_slug.clone(),
            page.id.clone(),
            Some(locale.clone()),
        )
        .await?;
        if let Some(body) = localized.and_then(|page| page.body) {
            revisions.insert(body.locale, body.updated_at);
        }
    }
    if revisions.is_empty() {
        return Err(GraphqlHttpError::Graphql(
            "Publish requires at least one localized Page Builder body".to_string(),
        ));
    }
    Ok(revisions)
}

fn publish_idempotency_key(
    page: &PageDetail,
    revisions: &BTreeMap<String, String>,
    reviewed: &PageBuilderReviewedPublishRuntime,
) -> Result<String, ApiError> {
    let bytes = serde_json::to_vec(&(
        PUBLISH_IDEMPOTENCY_FORMAT,
        page.id.as_str(),
        page.version,
        revisions,
        reviewed.review_hash.as_str(),
    ))
    .map_err(|error| {
        GraphqlHttpError::Graphql(format!(
            "Unable to encode Page Builder publish identity: {error}"
        ))
    })?;
    Ok(format!(
        "pages-admin-v1:{}:{}:{}",
        page.id,
        page.version,
        ProjectHash::from_bytes(&bytes).hex()
    ))
}

#[cfg(not(target_arch = "wasm32"))]
fn rollback_idempotency_key(page: &PageDetail) -> Result<String, ApiError> {
    let bytes = serde_json::to_vec(&(ROLLBACK_IDEMPOTENCY_FORMAT, page.id.as_str(), page.version))
        .map_err(|error| {
            GraphqlHttpError::Graphql(format!("Unable to encode page rollback identity: {error}"))
        })?;
    Ok(format!(
        "pages-rollback-v1:{}:{}:{}",
        page.id,
        page.version,
        ProjectHash::from_bytes(&bytes).hex()
    ))
}

pub async fn unpublish_page(
    token: Option<String>,
    tenant_slug: Option<String>,
    id: String,
) -> Result<PageMutationResult, ApiError> {
    let response: UnpublishPageResponse = request(
        UNPUBLISH_PAGE_MUTATION,
        PageIdVariables { id },
        token,
        tenant_slug,
    )
    .await?;
    Ok(response.unpublish_page)
}

pub async fn delete_page(
    token: Option<String>,
    tenant_slug: Option<String>,
    id: String,
) -> Result<bool, ApiError> {
    let response: DeletePageResponse = request(
        DELETE_PAGE_MUTATION,
        PageIdVariables { id },
        token,
        tenant_slug,
    )
    .await?;
    Ok(response.delete_page)
}

pub async fn fetch_template_keys(
    token: Option<String>,
    tenant_slug: Option<String>,
    locale: String,
) -> Result<Vec<String>, ApiError> {
    let response: PageTemplateKeysResponse = request(
        PAGE_TEMPLATE_KEYS_QUERY,
        LocaleVariables { locale },
        token,
        tenant_slug,
    )
    .await?;
    Ok(response.page_template_keys)
}

pub(crate) async fn fetch_page_template_published_usage(
    token: Option<String>,
    tenant_slug: Option<String>,
    key: String,
    locale: String,
    after: Option<String>,
) -> Result<crate::model::LayoutUsagePage, ApiError> {
    #[derive(Serialize)]
    struct Variables {
        key: String,
        locale: String,
        after: Option<String>,
    }

    #[derive(Deserialize)]
    struct Response {
        #[serde(rename = "pageTemplatePublishedUsage")]
        page_template_published_usage: crate::model::LayoutUsagePage,
    }

    let response: Response = request(
        PAGE_TEMPLATE_PUBLISHED_USAGE_QUERY,
        Variables { key, locale, after },
        token,
        tenant_slug,
    )
    .await?;
    Ok(response.page_template_published_usage)
}

pub(crate) async fn fetch_layout_deletion_blockers(
    token: String,
    tenant_slug: Option<String>,
    key: String,
    preferred_locale: String,
    after: Option<String>,
) -> Result<crate::model::LayoutDeletionReport, ApiError> {
    #[derive(Deserialize)]
    struct Response {
        #[serde(rename = "pageTemplateDeletionBlockers")]
        report: crate::model::LayoutDeletionReport,
    }
    let query = "query PageTemplateDeletionBlockers($key: String!, $locale: String!, $after: UUID) { pageTemplateDeletionBlockers(key: $key, preferredLocale: $locale, after: $after) { preferredLocale nextAfter items { id status locale title } } }";
    let response: Response = request(
        query,
        serde_json::json!({"key": key, "locale": preferred_locale, "after": after}),
        Some(token),
        tenant_slug,
    )
    .await?;
    Ok(response.report)
}

pub async fn fetch_page_templates(
    token: Option<String>,
    tenant_slug: Option<String>,
    locale: String,
) -> Result<Vec<crate::model::PageTemplateSummary>, ApiError> {
    let response: PageTemplatesResponse = request(
        PAGE_TEMPLATES_QUERY,
        LocaleVariables { locale },
        token,
        tenant_slug,
    )
    .await?;
    Ok(response.page_templates)
}

#[cfg(feature = "ssr")]
pub async fn fetch_layout_draft_preview(
    token: String,
    tenant_slug: String,
    locale: String,
    header: Vec<String>,
    footer: Vec<String>,
) -> Result<String, GraphqlOperationError> {
    #[derive(Serialize)]
    struct Variables {
        locale: String,
        header: Vec<String>,
        footer: Vec<String>,
    }
    #[derive(Deserialize)]
    struct Response {
        #[serde(rename = "previewPageLayoutDraft")]
        preview_page_layout_draft: String,
    }
    let response: Response = execute_with_metadata(
        &graphql_url(),
        GraphqlRequest::new(
            PREVIEW_PAGE_LAYOUT_DRAFT_QUERY,
            Some(Variables {
                locale,
                header,
                footer,
            }),
        ),
        Some(token),
        Some(tenant_slug),
        None,
    )
    .await?;
    Ok(response.preview_page_layout_draft)
}

#[cfg(feature = "ssr")]
pub(crate) async fn fetch_saved_page_preview(
    token: Option<String>,
    tenant_slug: Option<String>,
    id: String,
    locale: String,
) -> Result<Option<SavedPagePreview>, GraphqlOperationError> {
    let response: SavedPagePreviewResponse = execute_with_metadata(
        &graphql_url(),
        GraphqlRequest::new(
            SAVED_PAGE_PREVIEW_QUERY,
            Some(PageVariables {
                id,
                locale: Some(locale),
            }),
        ),
        token,
        tenant_slug,
        None,
    )
    .await?;
    Ok(response.saved_page_preview)
}

#[cfg(feature = "ssr")]
pub(crate) async fn preview_assigned_page_layout(
    token: Option<String>,
    tenant_slug: Option<String>,
    id: String,
    locale: String,
    document: String,
) -> Result<Option<String>, ApiError> {
    let response: PreviewAssignedPageLayoutResponse = request(
        PREVIEW_ASSIGNED_PAGE_LAYOUT_QUERY,
        PreviewAssignedPageLayoutVariables {
            id,
            locale,
            document,
        },
        token,
        tenant_slug,
    )
    .await?;
    Ok(response.preview_assigned_page_layout)
}

#[cfg(feature = "ssr")]
pub(crate) async fn fetch_layout_symbol_options(
    token: Option<String>,
    tenant_slug: Option<String>,
    locale: String,
) -> Result<Vec<crate::model::LayoutSymbolOption>, ApiError> {
    #[derive(Deserialize)]
    #[serde(rename_all = "camelCase")]
    struct Response {
        site_symbols: Vec<crate::model::LayoutSymbolOption>,
    }
    const QUERY: &str = "query LayoutSymbolOptions($locale: String!) { siteSymbols(locale: $locale) { symbolId locale name } }";
    let response: Response = request(QUERY, LocaleVariables { locale }, token, tenant_slug).await?;
    Ok(response.site_symbols)
}

pub async fn fetch_site_symbols(
    token: Option<String>,
    tenant_slug: Option<String>,
    locale: String,
) -> Result<Vec<crate::model::SiteSymbolSummary>, ApiError> {
    let response: SiteSymbolsResponse = request(
        SITE_SYMBOLS_QUERY,
        LocaleVariables { locale },
        token,
        tenant_slug,
    )
    .await?;
    Ok(response.site_symbols)
}

pub(super) async fn save_page_template(
    token: Option<String>,
    tenant_slug: Option<String>,
    key: String,
    locale: String,
    header_symbol_ids: Vec<String>,
    footer_symbol_ids: Vec<String>,
    expected_revision: Option<String>,
) -> Result<crate::model::PageTemplateSummary, GraphqlOperationError> {
    let response: SavePageTemplateResponse = execute_with_metadata(
        &graphql_url(),
        GraphqlRequest::new(
            SAVE_PAGE_TEMPLATE_MUTATION,
            Some(SavePageTemplateVariables {
                key,
                locale,
                header_symbol_ids,
                footer_symbol_ids,
                expected_revision,
            }),
        ),
        token,
        tenant_slug,
        None,
    )
    .await?;
    Ok(response.save_page_template)
}

pub async fn delete_page_template(
    token: Option<String>,
    tenant_slug: Option<String>,
    key: String,
    locale: String,
    expected_revision: String,
) -> Result<(), GraphqlOperationError> {
    let response: DeletePageTemplateResponse = execute_with_metadata(
        &graphql_url(),
        GraphqlRequest::new(
            DELETE_PAGE_TEMPLATE_MUTATION,
            Some(DeletePageTemplateVariables {
                key,
                locale,
                expected_revision,
            }),
        ),
        token,
        tenant_slug,
        None,
    )
    .await?;
    if !response.delete_page_template {
        return Err(
            GraphqlHttpError::Graphql("Layout deletion was not acknowledged".into()).into(),
        );
    }
    Ok(())
}

pub async fn save_site_symbol(
    token: Option<String>,
    tenant_slug: Option<String>,
    symbol_id: String,
    locale: String,
    name: Option<String>,
    content_json: String,
    expected_revision: Option<String>,
) -> Result<crate::model::SiteSymbolSummary, GraphqlOperationError> {
    let response: SaveSiteSymbolResponse = execute_with_metadata(
        &graphql_url(),
        GraphqlRequest::new(
            SAVE_SITE_SYMBOL_MUTATION,
            Some(SaveSiteSymbolVariables {
                input: SaveSiteSymbolInputPayload {
                    symbol_id,
                    locale,
                    name,
                    content_json,
                    expected_revision,
                },
            }),
        ),
        token,
        tenant_slug,
        None,
    )
    .await?;
    Ok(response.save_site_symbol)
}

pub async fn delete_site_symbol(
    token: Option<String>,
    tenant_slug: Option<String>,
    symbol_id: String,
    locale: String,
    expected_revision: String,
) -> Result<bool, ApiError> {
    let response: DeleteSiteSymbolResponse = request(
        DELETE_SITE_SYMBOL_MUTATION,
        DeleteSiteSymbolVariables {
            symbol_id,
            locale,
            expected_revision,
        },
        token,
        tenant_slug,
    )
    .await?;
    Ok(response.delete_site_symbol)
}

#[derive(Debug, Serialize)]
struct SiteSymbolUsageVariables {
    #[serde(rename = "symbolId")]
    symbol_id: String,
    locale: String,
}

#[derive(Debug, Deserialize)]
struct SiteSymbolUsageResponse {
    #[serde(rename = "siteSymbolUsage")]
    site_symbol_usage: Vec<String>,
}

pub async fn fetch_site_symbol_usage(
    token: Option<String>,
    tenant_slug: Option<String>,
    symbol_id: String,
    locale: String,
) -> Result<Vec<String>, ApiError> {
    let response: SiteSymbolUsageResponse = request(
        SITE_SYMBOL_USAGE_QUERY,
        SiteSymbolUsageVariables { symbol_id, locale },
        token,
        tenant_slug,
    )
    .await?;
    Ok(response.site_symbol_usage)
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
struct SiteSymbolUsagePagesResponse {
    site_symbol_usage_pages: Vec<crate::model::SiteSymbolUsagePage>,
}

pub async fn fetch_site_symbol_usage_pages(
    token: Option<String>,
    tenant_slug: Option<String>,
    symbol_id: String,
    locale: String,
) -> Result<Vec<crate::model::SiteSymbolUsagePage>, ApiError> {
    let response: SiteSymbolUsagePagesResponse = request(
        SITE_SYMBOL_USAGE_PAGES_QUERY,
        SiteSymbolUsageVariables { symbol_id, locale },
        token,
        tenant_slug,
    )
    .await?;
    Ok(response.site_symbol_usage_pages)
}
