pub(crate) use graphql_adapter::{
    fetch_layout_deletion_blockers, preview_starter_recovery, recover_starter,
    save_starter_document, starter_editor_document,
};
mod asset_provider_adapter;
mod builder_rollout_adapter;
mod graphql_adapter;
pub(crate) use graphql_adapter::{
    fetch_homepage_channels, fetch_homepage_page_options, fetch_homepage_web_routing,
    fetch_homepage_workspace, save_homepage_assignment, save_homepage_web_routing,
};
#[cfg(target_arch = "wasm32")]
mod rollback_retry_adapter;
mod scenario_baseline_cas_adapter;
mod scenario_release_adapter;

pub use asset_provider_adapter::pages_media_asset_provider;
#[cfg(feature = "ssr")]
pub use graphql_adapter::fetch_layout_draft_preview;
#[cfg(feature = "ssr")]
pub(crate) use graphql_adapter::{fetch_saved_page_preview, preview_assigned_page_layout};

#[cfg(feature = "ssr")]
pub(crate) use graphql_adapter::{
    fetch_layout_assignment_options, preview_page_layout_assignment, save_page_layout_assignment,
};

use crate::model::{
    CreatePageDraft, PageBuilderScenarioReleaseStatus, PageDetail, PageList, PageMetadataPatch,
    PageMutationResult, PagePublicationResult, PagePublishSchedule,
};
use rustok_page_builder_ports::health::ProviderHealthSnapshot;
use rustok_page_builder_ports::rollout::BuilderCapabilityFlags;
use rustok_page_builder_ports::scenario::RuntimeScenarioReleaseBaseline;
use serde_json::Value;

pub type TransportError = graphql_adapter::ApiError;

pub async fn fetch_page_starters(
    token: Option<String>,
    tenant_slug: Option<String>,
) -> Result<Vec<crate::model::PageStarterSummary>, TransportError> {
    graphql_adapter::fetch_page_starters(token, tenant_slug).await
}

pub(crate) async fn copy_page_starter(
    token: Option<String>,
    tenant_slug: Option<String>,
    input: crate::model::PageStarterCopy,
) -> Result<crate::model::PageStarterSummary, TransportError> {
    graphql_adapter::copy_page_starter(token, tenant_slug, input).await
}

pub async fn update_starter_metadata(
    token: Option<String>,
    tenant_slug: Option<String>,
    input: crate::model::PageStarterMetadataUpdate,
) -> Result<String, TransportError> {
    graphql_adapter::update_starter_metadata(token, tenant_slug, input).await
}

pub async fn delete_starter(
    token: Option<String>,
    tenant_slug: Option<String>,
    key: String,
    expected_revision: String,
) -> Result<bool, TransportError> {
    graphql_adapter::delete_starter(token, tenant_slug, key, expected_revision).await
}

pub(crate) async fn replace_starter_from_page(
    token: Option<String>,
    tenant_slug: Option<String>,
    input: crate::model::PageStarterReplacement,
) -> Result<crate::model::SavedStarterSnapshot, TransportError> {
    graphql_adapter::replace_starter_from_page(token, tenant_slug, input).await
}

pub async fn save_starter_from_page(
    token: Option<String>,
    tenant_slug: Option<String>,
    page_id: String,
    locale: String,
    key: String,
    name: String,
    category: String,
) -> Result<crate::model::SavedStarterSnapshot, TransportError> {
    graphql_adapter::save_starter_from_page(
        token,
        tenant_slug,
        page_id,
        locale,
        key,
        name,
        category,
    )
    .await
}

pub(crate) async fn preview_page_starter(
    token: Option<String>,
    tenant_slug: Option<String>,
    key: String,
    expected_revision: Option<String>,
    locale: String,
    layout_key: String,
) -> Result<crate::model::StarterPreview, TransportError> {
    graphql_adapter::preview_page_starter(
        token,
        tenant_slug,
        key,
        expected_revision,
        locale,
        layout_key,
    )
    .await
}

pub async fn instantiate_page_starter(
    token: Option<String>,
    tenant_slug: Option<String>,
    key: String,
    expected_revision: Option<String>,
    locale: String,
) -> Result<Value, TransportError> {
    graphql_adapter::instantiate_page_starter(token, tenant_slug, key, expected_revision, locale)
        .await
}

pub async fn fetch_pages(
    token: Option<String>,
    tenant_slug: Option<String>,
    page: u32,
    has_unpublished_edits: bool,
) -> Result<PageList, TransportError> {
    graphql_adapter::fetch_pages(token, tenant_slug, page, has_unpublished_edits).await
}

pub async fn fetch_page(
    token: Option<String>,
    tenant_slug: Option<String>,
    id: String,
) -> Result<Option<PageDetail>, TransportError> {
    graphql_adapter::fetch_page(token, tenant_slug, id).await
}

pub(crate) async fn fetch_page_at_locale(
    token: Option<String>,
    tenant_slug: Option<String>,
    id: String,
    locale: String,
) -> Result<Option<PageDetail>, TransportError> {
    graphql_adapter::fetch_page_at_locale(token, tenant_slug, id, Some(locale)).await
}

pub(crate) async fn fetch_page_for_document(
    token: Option<String>,
    tenant_slug: Option<String>,
    id: String,
    locale: Option<&str>,
) -> Result<Option<PageDetail>, TransportError> {
    let Some(locale) = locale else {
        return fetch_page(token, tenant_slug, id).await;
    };
    let locale = rustok_ui_i18n::normalize_locale_tag(locale)
        .ok_or_else(|| TransportError::Graphql("Invalid page document locale".to_string()))?;
    let page = fetch_page_at_locale(token, tenant_slug, id, locale.clone()).await?;
    if let Some(page) = page.as_ref()
        && (crate::core::document_locale(page) != Some(locale.as_str())
            || page.body.as_ref().is_some_and(|body| body.locale != locale))
    {
        return Err(TransportError::Graphql(format!(
            "Page translation is not available in {locale}"
        )));
    }
    Ok(page)
}

pub async fn fetch_page_builder_rollout_snapshot(
    token: Option<String>,
    tenant_slug: Option<String>,
) -> Result<
    (
        String,
        BuilderCapabilityFlags,
        Option<ProviderHealthSnapshot>,
    ),
    TransportError,
> {
    builder_rollout_adapter::fetch(token, tenant_slug).await
}

pub async fn fetch_page_builder_scenario_baseline(
    token: Option<String>,
    tenant_slug: Option<String>,
    page_id: String,
) -> Result<Option<RuntimeScenarioReleaseBaseline>, TransportError> {
    graphql_adapter::fetch_page_builder_scenario_baseline(token, tenant_slug, page_id).await
}

pub async fn fetch_page_builder_scenario_release_status(
    token: Option<String>,
    tenant_slug: Option<String>,
    page_id: String,
) -> Result<PageBuilderScenarioReleaseStatus, TransportError> {
    scenario_release_adapter::fetch(token, tenant_slug, page_id).await
}

pub async fn save_page_builder_scenario_baseline(
    token: Option<String>,
    tenant_slug: Option<String>,
    page_id: String,
    baseline: RuntimeScenarioReleaseBaseline,
    expected_baseline_hash: Option<String>,
    promotion_note: Option<String>,
) -> Result<RuntimeScenarioReleaseBaseline, TransportError> {
    scenario_baseline_cas_adapter::save(
        token,
        tenant_slug,
        page_id,
        baseline,
        expected_baseline_hash,
        promotion_note,
    )
    .await
}

pub async fn delete_page_builder_scenario_baseline(
    token: Option<String>,
    tenant_slug: Option<String>,
    page_id: String,
    expected_baseline_hash: Option<String>,
) -> Result<bool, TransportError> {
    scenario_baseline_cas_adapter::delete(token, tenant_slug, page_id, expected_baseline_hash).await
}

pub async fn create_page(
    token: Option<String>,
    tenant_slug: Option<String>,
    draft: CreatePageDraft,
) -> Result<PageMutationResult, TransportError> {
    graphql_adapter::create_page(token, tenant_slug, draft).await
}

pub async fn patch_page_metadata(request: PageMetadataPatch) -> Result<PageDetail, TransportError> {
    graphql_adapter::patch_page_metadata(request).await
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
) -> Result<PageDetail, TransportError> {
    graphql_adapter::save_page_document_with_key(
        token,
        tenant_slug,
        id,
        expected_revision,
        locale,
        project_data,
        idempotency_key,
    )
    .await
}

/// A read-only reconciliation probe for uncertain document saves.
#[cfg(feature = "ssr")]
pub async fn fetch_page_document_save_receipt(
    token: Option<String>,
    tenant_slug: Option<String>,
    id: String,
    idempotency_key: String,
) -> Result<Option<PageDetail>, TransportError> {
    graphql_adapter::fetch_page_document_save_receipt(token, tenant_slug, id, idempotency_key).await
}

pub async fn fetch_page_body_revision_history(
    token: Option<String>,
    tenant_slug: Option<String>,
    id: String,
    locale: String,
) -> Result<Vec<crate::model::PageBodyRevision>, TransportError> {
    graphql_adapter::fetch_page_body_revision_history(token, tenant_slug, id, locale).await
}

pub async fn restore_page_body_revision(
    token: Option<String>,
    tenant_slug: Option<String>,
    id: String,
    expected_revision: String,
    revision_id: String,
) -> Result<PageDetail, TransportError> {
    graphql_adapter::restore_page_body_revision(
        token,
        tenant_slug,
        id,
        expected_revision,
        revision_id,
    )
    .await
}

pub async fn duplicate_page(
    token: Option<String>,
    tenant_slug: Option<String>,
    id: String,
) -> Result<PageMutationResult, TransportError> {
    graphql_adapter::duplicate_page(token, tenant_slug, id).await
}

pub async fn fetch_page_publish_schedule(
    token: Option<String>,
    tenant_slug: Option<String>,
    id: String,
) -> Result<Option<PagePublishSchedule>, TransportError> {
    graphql_adapter::fetch_page_publish_schedule(token, tenant_slug, id).await
}

pub async fn schedule_page_publish(
    token: Option<String>,
    tenant_slug: Option<String>,
    id: String,
    publish_at: String,
) -> Result<PagePublishSchedule, TransportError> {
    graphql_adapter::schedule_page_publish(token, tenant_slug, id, publish_at).await
}

pub async fn cancel_page_publish(
    token: Option<String>,
    tenant_slug: Option<String>,
    id: String,
) -> Result<PagePublishSchedule, TransportError> {
    graphql_adapter::cancel_page_publish(token, tenant_slug, id).await
}

pub async fn publish_page(
    token: Option<String>,
    tenant_slug: Option<String>,
    id: String,
) -> Result<PagePublicationResult, TransportError> {
    let expected_page_id = id.clone();
    let result = graphql_adapter::publish_page(token, tenant_slug, id)
        .await
        .map(PagePublicationResult::Published)?;
    validate_publication_result(&expected_page_id, result)
}

pub async fn rollback_page(
    token: Option<String>,
    tenant_slug: Option<String>,
    id: String,
) -> Result<PagePublicationResult, TransportError> {
    let expected_page_id = id.clone();
    #[cfg(target_arch = "wasm32")]
    let receipt = rollback_retry_adapter::rollback_page(token, tenant_slug, id).await?;
    #[cfg(not(target_arch = "wasm32"))]
    let receipt = graphql_adapter::rollback_page(token, tenant_slug, id).await?;
    validate_publication_result(
        &expected_page_id,
        PagePublicationResult::RolledBack(receipt),
    )
}

pub async fn unpublish_page(
    token: Option<String>,
    tenant_slug: Option<String>,
    id: String,
) -> Result<PagePublicationResult, TransportError> {
    let expected_page_id = id.clone();
    let result = graphql_adapter::unpublish_page(token, tenant_slug, id)
        .await
        .map(PagePublicationResult::Unpublished)?;
    validate_publication_result(&expected_page_id, result)
}

fn validate_publication_result(
    expected_page_id: &str,
    result: PagePublicationResult,
) -> Result<PagePublicationResult, TransportError> {
    if result.page_id() != expected_page_id {
        return Err(TransportError::Graphql(format!(
            "Pages publication returned page `{}` for `{expected_page_id}`",
            result.page_id()
        )));
    }
    if result.version() <= 0 {
        return Err(TransportError::Graphql(format!(
            "Pages publication returned invalid version {} for `{expected_page_id}`",
            result.version()
        )));
    }
    Ok(result)
}

pub async fn delete_page(
    token: Option<String>,
    tenant_slug: Option<String>,
    id: String,
) -> Result<bool, TransportError> {
    graphql_adapter::delete_page(token, tenant_slug, id).await
}

pub async fn fetch_template_keys(
    token: Option<String>,
    tenant_slug: Option<String>,
    locale: String,
) -> Result<Vec<String>, TransportError> {
    graphql_adapter::fetch_template_keys(token, tenant_slug, locale).await
}

pub(crate) use graphql_adapter::fetch_page_template_published_usage;

pub async fn fetch_page_templates(
    token: Option<String>,
    tenant_slug: Option<String>,
    locale: String,
) -> Result<Vec<crate::model::PageTemplateSummary>, TransportError> {
    graphql_adapter::fetch_page_templates(token, tenant_slug, locale).await
}

#[cfg(feature = "ssr")]
pub(crate) use graphql_adapter::fetch_layout_symbol_options;

pub async fn fetch_site_symbols(
    token: Option<String>,
    tenant_slug: Option<String>,
    locale: String,
) -> Result<Vec<crate::model::SiteSymbolSummary>, TransportError> {
    graphql_adapter::fetch_site_symbols(token, tenant_slug, locale).await
}

/// A definitive revision rejection versus a save without an acknowledgement.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum LayoutSaveFailure {
    RevisionConflict,
    Unconfirmed,
}

impl From<rustok_graphql::GraphqlOperationError> for LayoutSaveFailure {
    fn from(error: rustok_graphql::GraphqlOperationError) -> Self {
        match error
            .extensions
            .as_ref()
            .and_then(|ext| ext.code.as_deref())
        {
            Some("PAGE_LAYOUT_REVISION_CONFLICT") => Self::RevisionConflict,
            _ => Self::Unconfirmed,
        }
    }
}

pub(crate) async fn save_page_template(
    token: Option<String>,
    tenant_slug: Option<String>,
    key: String,
    locale: String,
    header_symbol_ids: Vec<String>,
    footer_symbol_ids: Vec<String>,
    expected_revision: Option<String>,
) -> Result<crate::model::PageTemplateSummary, LayoutSaveFailure> {
    graphql_adapter::save_page_template(
        token,
        tenant_slug,
        key,
        locale,
        header_symbol_ids,
        footer_symbol_ids,
        expected_revision,
    )
    .await
    .map_err(Into::into)
}

/// Result of an attempted catalog deletion, as acknowledged by Pages.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum LayoutDeleteFailure {
    InUse,
    RevisionConflict,
    Unconfirmed,
}

impl From<rustok_graphql::GraphqlOperationError> for LayoutDeleteFailure {
    fn from(error: rustok_graphql::GraphqlOperationError) -> Self {
        match error
            .extensions
            .as_ref()
            .and_then(|ext| ext.code.as_deref())
        {
            Some("PAGE_LAYOUT_IN_USE") => Self::InUse,
            Some("PAGE_LAYOUT_REVISION_CONFLICT") => Self::RevisionConflict,
            _ => Self::Unconfirmed,
        }
    }
}

pub(crate) async fn delete_page_template(
    token: Option<String>,
    tenant_slug: Option<String>,
    key: String,
    locale: String,
    expected_revision: String,
) -> Result<(), LayoutDeleteFailure> {
    graphql_adapter::delete_page_template(token, tenant_slug, key, locale, expected_revision)
        .await
        .map_err(Into::into)
}

pub async fn save_site_symbol(
    token: Option<String>,
    tenant_slug: Option<String>,
    symbol_id: String,
    locale: String,
    name: Option<String>,
    content_json: String,
    expected_revision: Option<String>,
) -> Result<crate::model::SiteSymbolSummary, rustok_graphql::GraphqlOperationError> {
    graphql_adapter::save_site_symbol(
        token,
        tenant_slug,
        symbol_id,
        locale,
        name,
        content_json,
        expected_revision,
    )
    .await
}

pub async fn delete_site_symbol(
    token: Option<String>,
    tenant_slug: Option<String>,
    symbol_id: String,
    locale: String,
    expected_revision: String,
) -> Result<bool, TransportError> {
    graphql_adapter::delete_site_symbol(token, tenant_slug, symbol_id, locale, expected_revision)
        .await
}

pub async fn fetch_site_symbol_usage(
    token: Option<String>,
    tenant_slug: Option<String>,
    symbol_id: String,
    locale: String,
) -> Result<Vec<String>, TransportError> {
    graphql_adapter::fetch_site_symbol_usage(token, tenant_slug, symbol_id, locale).await
}

pub async fn fetch_site_symbol_usage_pages(
    token: Option<String>,
    tenant_slug: Option<String>,
    symbol_id: String,
    locale: String,
) -> Result<Vec<crate::model::SiteSymbolUsagePage>, TransportError> {
    graphql_adapter::fetch_site_symbol_usage_pages(token, tenant_slug, symbol_id, locale).await
}

#[cfg(test)]
mod tests {
    use super::*;
    use rustok_graphql::{GraphqlErrorExtensions, GraphqlHttpError, GraphqlOperationError};

    #[test]
    fn layout_save_distinguishes_a_revision_rejection_from_an_unconfirmed_write() {
        let conflict = GraphqlOperationError {
            error: GraphqlHttpError::Graphql("owner message".into()),
            extensions: Some(GraphqlErrorExtensions {
                code: Some("PAGE_LAYOUT_REVISION_CONFLICT".into()),
                ..Default::default()
            }),
        };
        assert_eq!(
            LayoutSaveFailure::from(conflict),
            LayoutSaveFailure::RevisionConflict
        );
        assert_eq!(
            LayoutSaveFailure::from(GraphqlOperationError::from(GraphqlHttpError::Network)),
            LayoutSaveFailure::Unconfirmed
        );
    }

    #[test]
    fn layout_deletion_distinguishes_owner_rejections_from_an_uncertain_response() {
        for (code, expected) in [
            ("PAGE_LAYOUT_IN_USE", LayoutDeleteFailure::InUse),
            (
                "PAGE_LAYOUT_REVISION_CONFLICT",
                LayoutDeleteFailure::RevisionConflict,
            ),
            ("PAGES_OPERATION_FAILED", LayoutDeleteFailure::Unconfirmed),
        ] {
            let error = GraphqlOperationError {
                error: GraphqlHttpError::Graphql("owner message".into()),
                extensions: Some(GraphqlErrorExtensions {
                    code: Some(code.into()),
                    ..Default::default()
                }),
            };
            assert_eq!(LayoutDeleteFailure::from(error), expected);
        }
        let network = GraphqlOperationError::from(GraphqlHttpError::Network);
        assert_eq!(
            LayoutDeleteFailure::from(network),
            LayoutDeleteFailure::Unconfirmed
        );
    }
}
