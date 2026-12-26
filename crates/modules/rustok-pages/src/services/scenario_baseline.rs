use chrono::Utc;
use rustok_api::{Action, Resource};
use rustok_core::SecurityContext;
use rustok_page_builder_ports::document::PAGE_BUILDER_DOCUMENT_FORMAT;
use rustok_page_builder_ports::scenario::{
    PAGE_BUILDER_SCENARIO_REGRESSION_BLOCKED_ERROR_CODE, RuntimeScenarioReleaseBaseline,
    RuntimeScenarioReleaseEvaluation,
};
use sea_orm::{
    ActiveModelTrait, ActiveValue::Set, ColumnTrait, DatabaseConnection, DatabaseTransaction,
    EntityTrait, QueryFilter, QueryOrder, QuerySelect, TransactionTrait, sea_query::Expr,
};
use serde_json::Value;
use tracing::instrument;
use uuid::Uuid;

use super::scenario_release_binding::{
    SelectedScenarioRelease, evaluate_scenario_release, selected_scenario_release,
};
use crate::entities::{
    page, page_body, page_builder_scenario_baseline, page_builder_scenario_baseline_revision,
};
use crate::error::{PagesError, PagesResult};
use crate::services::rbac::enforce_owned_scope;

pub const PAGE_BUILDER_SCENARIO_BASELINE_CONFLICT_ERROR_CODE: &str = "SCENARIO_BASELINE_CONFLICT";
pub const PAGE_BUILDER_SCENARIO_BASELINE_PROMOTION_NOTE_REQUIRED_ERROR_CODE: &str =
    "SCENARIO_BASELINE_PROMOTION_NOTE_REQUIRED";

/// Operation vocabulary of the append-only baseline revision journal.
const BASELINE_OPERATION_CREATE: &str = "create";
const BASELINE_OPERATION_REPLACE: &str = "replace";
const BASELINE_OPERATION_DELETE: &str = "delete";
const MAX_BASELINE_HISTORY_LIMIT: u64 = 200;

/// One append-only record of what a baseline mutation did, as stored in
/// `page_builder_scenario_baseline_revisions`.
///
/// The revision table exists because the active row keeps only a single `previous_baseline_hash`:
/// after two promotions the earlier review trail is gone. The journal is written in the same
/// transaction as the mutation it describes, so a promotion and its record cannot diverge.
struct BaselineRevision<'a> {
    operation: &'static str,
    baseline_id: &'a str,
    baseline_hash: &'a str,
    source_project_hash: &'a str,
    previous_baseline_hash: Option<&'a str>,
    /// The stored baseline payload, or — for a delete — the row exactly as it was removed.
    baseline: Value,
    actor_id: Option<Uuid>,
    note: Option<&'a str>,
}

/// Append one revision record inside `txn`.
async fn record_baseline_revision_in_tx(
    txn: &DatabaseTransaction,
    tenant_id: Uuid,
    page_id: Uuid,
    revision: BaselineRevision<'_>,
    created_at: sea_orm::prelude::DateTimeWithTimeZone,
) -> PagesResult<()> {
    page_builder_scenario_baseline_revision::ActiveModel {
        id: Set(Uuid::new_v4()),
        tenant_id: Set(tenant_id),
        page_id: Set(page_id),
        operation: Set(revision.operation.to_string()),
        baseline_id: Set(revision.baseline_id.to_string()),
        baseline_hash: Set(revision.baseline_hash.to_string()),
        source_project_hash: Set(revision.source_project_hash.to_string()),
        previous_baseline_hash: Set(revision.previous_baseline_hash.map(ToString::to_string)),
        baseline: Set(revision.baseline),
        actor_id: Set(revision.actor_id),
        note: Set(revision.note.map(ToString::to_string)),
        created_at: Set(created_at),
    }
    .insert(txn)
    .await?;
    Ok(())
}

#[derive(Clone, Debug)]
pub struct PageBuilderScenarioBaselineRecord {
    pub baseline: RuntimeScenarioReleaseBaseline,
    pub previous_baseline_hash: Option<String>,
    pub promoted_by: Option<Uuid>,
    pub promotion_note: Option<String>,
    pub promoted_at: Option<sea_orm::prelude::DateTimeWithTimeZone>,
}

pub struct PageBuilderScenarioBaselineService {
    db: DatabaseConnection,
    evaluator: Option<SelectedScenarioRelease>,
}

pub struct SaveIfCurrentScenarioBaselineRequest {
    pub tenant_id: Uuid,
    pub security: SecurityContext,
    pub page_id: Uuid,
    pub baseline: RuntimeScenarioReleaseBaseline,
    pub expected_baseline_hash: Option<String>,
    pub promoted_by: Uuid,
    pub promotion_note: Option<String>,
}

struct SaveScenarioBaselineRequest {
    tenant_id: Uuid,
    security: SecurityContext,
    page_id: Uuid,
    baseline: RuntimeScenarioReleaseBaseline,
    expected_baseline_hash: Option<String>,
    enforce_expected_state: bool,
    promoted_by: Option<Uuid>,
    promotion_note: Option<String>,
}

impl PageBuilderScenarioBaselineService {
    pub fn new(db: DatabaseConnection) -> Self {
        Self {
            db,
            evaluator: None,
        }
    }

    /// Baseline storage is independent of computation; only actual evaluation needs the binding.
    pub fn with_scenario_release_host(
        mut self,
        host: Option<&rustok_api::HostRuntimeContext>,
    ) -> Self {
        self.evaluator = selected_scenario_release(host);
        self
    }

    pub async fn get(
        &self,
        tenant_id: Uuid,
        security: SecurityContext,
        page_id: Uuid,
    ) -> PagesResult<Option<RuntimeScenarioReleaseBaseline>> {
        Ok(self
            .get_record(tenant_id, security, page_id)
            .await?
            .map(|record| record.baseline))
    }

    pub async fn get_record(
        &self,
        tenant_id: Uuid,
        security: SecurityContext,
        page_id: Uuid,
    ) -> PagesResult<Option<PageBuilderScenarioBaselineRecord>> {
        let page = self.find_page(tenant_id, page_id).await?;
        enforce_owned_scope(&security, Resource::Pages, Action::Read, page.author_id)?;
        self.load_record_unchecked(tenant_id, page_id).await
    }

    pub async fn save(
        &self,
        tenant_id: Uuid,
        security: SecurityContext,
        page_id: Uuid,
        baseline: RuntimeScenarioReleaseBaseline,
    ) -> PagesResult<RuntimeScenarioReleaseBaseline> {
        self.save_internal(SaveScenarioBaselineRequest {
            tenant_id,
            security,
            page_id,
            baseline,
            expected_baseline_hash: None,
            enforce_expected_state: false,
            promoted_by: None,
            promotion_note: None,
        })
        .await
    }

    pub async fn save_if_current(
        &self,
        request: SaveIfCurrentScenarioBaselineRequest,
    ) -> PagesResult<RuntimeScenarioReleaseBaseline> {
        self.save_internal(SaveScenarioBaselineRequest {
            tenant_id: request.tenant_id,
            security: request.security,
            page_id: request.page_id,
            baseline: request.baseline,
            expected_baseline_hash: request.expected_baseline_hash,
            enforce_expected_state: true,
            promoted_by: Some(request.promoted_by),
            promotion_note: request.promotion_note,
        })
        .await
    }

    async fn save_internal(
        &self,
        request: SaveScenarioBaselineRequest,
    ) -> PagesResult<RuntimeScenarioReleaseBaseline> {
        let SaveScenarioBaselineRequest {
            tenant_id,
            security,
            page_id,
            baseline,
            expected_baseline_hash,
            enforce_expected_state,
            promoted_by,
            promotion_note,
        } = request;
        let page = self.find_page(tenant_id, page_id).await?;
        enforce_owned_scope(&security, Resource::Pages, Action::Update, page.author_id)?;
        let diagnostics = baseline.validate();
        if !diagnostics.is_empty() {
            return Err(PagesError::validation(format!(
                "Invalid Page Builder scenario release baseline: {}",
                diagnostics
                    .into_iter()
                    .take(4)
                    .map(|diagnostic| format!("{}: {}", diagnostic.code, diagnostic.message))
                    .collect::<Vec<_>>()
                    .join("; ")
            )));
        }

        let now: sea_orm::prelude::DateTimeWithTimeZone = Utc::now().into();
        let baseline_json = serde_json::to_value(&baseline).map_err(|error| {
            PagesError::validation(format!("Unable to encode scenario baseline: {error}"))
        })?;
        // The read, the mutation and the revision record share one transaction: a baseline change
        // without its journal row, or a journal row without the change, would both be audit lies.
        let txn = self.db.begin().await?;
        let existing = page_builder_scenario_baseline::Entity::find()
            .filter(page_builder_scenario_baseline::Column::TenantId.eq(tenant_id))
            .filter(page_builder_scenario_baseline::Column::PageId.eq(page_id))
            .one(&txn)
            .await?;
        let promotion_note = normalized_promotion_note(promotion_note.as_deref());
        if enforce_expected_state && existing.is_some() && promotion_note.is_none() {
            txn.rollback().await?;
            return Err(PagesError::validation(format!(
                "{PAGE_BUILDER_SCENARIO_BASELINE_PROMOTION_NOTE_REQUIRED_ERROR_CODE}: replacing an existing scenario baseline requires a review note"
            )));
        }

        match (existing, expected_baseline_hash.as_deref()) {
            (Some(existing), Some(expected_hash)) => {
                let previous_hash = existing.baseline_hash.clone();
                let result = page_builder_scenario_baseline::Entity::update_many()
                    .col_expr(
                        page_builder_scenario_baseline::Column::BaselineId,
                        Expr::value(baseline.baseline_id.clone()),
                    )
                    .col_expr(
                        page_builder_scenario_baseline::Column::BaselineHash,
                        Expr::value(baseline.baseline_hash.clone()),
                    )
                    .col_expr(
                        page_builder_scenario_baseline::Column::SourceProjectHash,
                        Expr::value(baseline.source_project_hash.clone()),
                    )
                    .col_expr(
                        page_builder_scenario_baseline::Column::Baseline,
                        Expr::value(baseline_json.clone()),
                    )
                    .col_expr(
                        page_builder_scenario_baseline::Column::PreviousBaselineHash,
                        Expr::value(previous_hash.clone()),
                    )
                    .col_expr(
                        page_builder_scenario_baseline::Column::PromotedBy,
                        Expr::value(promoted_by),
                    )
                    .col_expr(
                        page_builder_scenario_baseline::Column::PromotionNote,
                        Expr::value(promotion_note.clone()),
                    )
                    .col_expr(
                        page_builder_scenario_baseline::Column::PromotedAt,
                        Expr::value(now),
                    )
                    .col_expr(
                        page_builder_scenario_baseline::Column::UpdatedAt,
                        Expr::value(now),
                    )
                    .filter(page_builder_scenario_baseline::Column::TenantId.eq(tenant_id))
                    .filter(page_builder_scenario_baseline::Column::PageId.eq(page_id))
                    .filter(page_builder_scenario_baseline::Column::BaselineHash.eq(expected_hash))
                    .exec(&txn)
                    .await?;
                if result.rows_affected != 1 {
                    txn.rollback().await?;
                    return Err(baseline_conflict(page_id));
                }
                record_baseline_revision_in_tx(
                    &txn,
                    tenant_id,
                    page_id,
                    BaselineRevision {
                        operation: BASELINE_OPERATION_REPLACE,
                        baseline_id: &baseline.baseline_id,
                        baseline_hash: &baseline.baseline_hash,
                        source_project_hash: &baseline.source_project_hash,
                        previous_baseline_hash: Some(previous_hash.as_str()),
                        baseline: baseline_json,
                        actor_id: promoted_by,
                        note: promotion_note.as_deref(),
                    },
                    now,
                )
                .await?;
            }
            (Some(_), None) if enforce_expected_state => {
                txn.rollback().await?;
                return Err(baseline_conflict(page_id));
            }
            (Some(existing), None) => {
                let previous_hash = existing.baseline_hash.clone();
                let mut active: page_builder_scenario_baseline::ActiveModel = existing.into();
                active.baseline_id = Set(baseline.baseline_id.clone());
                active.baseline_hash = Set(baseline.baseline_hash.clone());
                active.source_project_hash = Set(baseline.source_project_hash.clone());
                active.baseline = Set(baseline_json.clone());
                active.previous_baseline_hash = Set(Some(previous_hash.clone()));
                active.promoted_by = Set(promoted_by);
                active.promotion_note = Set(promotion_note.clone());
                active.promoted_at = Set(Some(now));
                active.updated_at = Set(now);
                active.update(&txn).await?;
                record_baseline_revision_in_tx(
                    &txn,
                    tenant_id,
                    page_id,
                    BaselineRevision {
                        operation: BASELINE_OPERATION_REPLACE,
                        baseline_id: &baseline.baseline_id,
                        baseline_hash: &baseline.baseline_hash,
                        source_project_hash: &baseline.source_project_hash,
                        previous_baseline_hash: Some(previous_hash.as_str()),
                        baseline: baseline_json,
                        actor_id: promoted_by,
                        note: promotion_note.as_deref(),
                    },
                    now,
                )
                .await?;
            }
            (None, Some(_)) => {
                txn.rollback().await?;
                return Err(baseline_conflict(page_id));
            }
            (None, None) => {
                let insert = page_builder_scenario_baseline::ActiveModel {
                    id: Set(Uuid::new_v4()),
                    tenant_id: Set(tenant_id),
                    page_id: Set(page_id),
                    baseline_id: Set(baseline.baseline_id.clone()),
                    baseline_hash: Set(baseline.baseline_hash.clone()),
                    source_project_hash: Set(baseline.source_project_hash.clone()),
                    baseline: Set(baseline_json.clone()),
                    previous_baseline_hash: Set(None),
                    promoted_by: Set(promoted_by),
                    promotion_note: Set(promotion_note.clone()),
                    promoted_at: Set(Some(now)),
                    created_at: Set(now),
                    updated_at: Set(now),
                }
                .insert(&txn)
                .await;
                if let Err(error) = insert {
                    txn.rollback().await?;
                    if enforce_expected_state {
                        return Err(baseline_conflict(page_id));
                    }
                    return Err(error.into());
                }
                record_baseline_revision_in_tx(
                    &txn,
                    tenant_id,
                    page_id,
                    BaselineRevision {
                        operation: BASELINE_OPERATION_CREATE,
                        baseline_id: &baseline.baseline_id,
                        baseline_hash: &baseline.baseline_hash,
                        source_project_hash: &baseline.source_project_hash,
                        previous_baseline_hash: None,
                        baseline: baseline_json,
                        actor_id: promoted_by,
                        note: promotion_note.as_deref(),
                    },
                    now,
                )
                .await?;
            }
        }
        txn.commit().await?;
        Ok(baseline)
    }

    #[instrument(skip(self, security))]
    pub async fn delete(
        &self,
        tenant_id: Uuid,
        security: SecurityContext,
        page_id: Uuid,
    ) -> PagesResult<bool> {
        self.delete_internal(tenant_id, security, page_id, None, false)
            .await
    }

    #[instrument(skip(self, security))]
    pub async fn delete_if_current(
        &self,
        tenant_id: Uuid,
        security: SecurityContext,
        page_id: Uuid,
        expected_baseline_hash: Option<&str>,
    ) -> PagesResult<bool> {
        self.delete_internal(tenant_id, security, page_id, expected_baseline_hash, true)
            .await
    }

    /// The append-only revision trail for a page, newest first.
    ///
    /// Rows are stamped from the mutation's own clock, so two revisions recorded inside the same
    /// microsecond are not strictly ordered relative to each other.
    pub async fn history(
        &self,
        tenant_id: Uuid,
        security: SecurityContext,
        page_id: Uuid,
        limit: Option<u64>,
    ) -> PagesResult<Vec<page_builder_scenario_baseline_revision::Model>> {
        let page = self.find_page(tenant_id, page_id).await?;
        enforce_owned_scope(&security, Resource::Pages, Action::Read, page.author_id)?;
        let mut query = page_builder_scenario_baseline_revision::Entity::find()
            .filter(page_builder_scenario_baseline_revision::Column::TenantId.eq(tenant_id))
            .filter(page_builder_scenario_baseline_revision::Column::PageId.eq(page_id))
            .order_by_desc(page_builder_scenario_baseline_revision::Column::CreatedAt)
            .order_by_desc(page_builder_scenario_baseline_revision::Column::Id);
        let limit = limit
            .unwrap_or(MAX_BASELINE_HISTORY_LIMIT)
            .min(MAX_BASELINE_HISTORY_LIMIT);
        query = query.limit(limit);
        Ok(query.all(&self.db).await?)
    }

    async fn delete_internal(
        &self,
        tenant_id: Uuid,
        security: SecurityContext,
        page_id: Uuid,
        expected_baseline_hash: Option<&str>,
        enforce_expected_state: bool,
    ) -> PagesResult<bool> {
        let page = self.find_page(tenant_id, page_id).await?;
        enforce_owned_scope(&security, Resource::Pages, Action::Update, page.author_id)?;

        let now: sea_orm::prelude::DateTimeWithTimeZone = Utc::now().into();
        let txn = self.db.begin().await?;
        // Read before deleting: the revision record is the only copy of what was removed, and it
        // carries the row's own payload so a cleared baseline stays reconstructible.
        let existing = page_builder_scenario_baseline::Entity::find()
            .filter(page_builder_scenario_baseline::Column::TenantId.eq(tenant_id))
            .filter(page_builder_scenario_baseline::Column::PageId.eq(page_id))
            .one(&txn)
            .await?;

        if enforce_expected_state && expected_baseline_hash.is_none() {
            txn.rollback().await?;
            return if existing.is_some() {
                Err(baseline_conflict(page_id))
            } else {
                Ok(false)
            };
        }

        let mut delete = page_builder_scenario_baseline::Entity::delete_many()
            .filter(page_builder_scenario_baseline::Column::TenantId.eq(tenant_id))
            .filter(page_builder_scenario_baseline::Column::PageId.eq(page_id));
        if let Some(expected_hash) = expected_baseline_hash {
            delete = delete
                .filter(page_builder_scenario_baseline::Column::BaselineHash.eq(expected_hash));
        }
        let result = delete.exec(&txn).await?;
        if enforce_expected_state && result.rows_affected != 1 {
            txn.rollback().await?;
            return Err(baseline_conflict(page_id));
        }
        if result.rows_affected == 1
            && let Some(existing) = existing
        {
            record_baseline_revision_in_tx(
                &txn,
                tenant_id,
                page_id,
                BaselineRevision {
                    operation: BASELINE_OPERATION_DELETE,
                    baseline_id: &existing.baseline_id,
                    baseline_hash: &existing.baseline_hash,
                    source_project_hash: &existing.source_project_hash,
                    previous_baseline_hash: existing.previous_baseline_hash.as_deref(),
                    baseline: existing.baseline,
                    actor_id: security.user_id,
                    note: None,
                },
                now,
            )
            .await?;
        }
        txn.commit().await?;
        Ok(result.rows_affected > 0)
    }

    pub async fn evaluate_publish(
        &self,
        tenant_id: Uuid,
        page_id: Uuid,
    ) -> PagesResult<Option<RuntimeScenarioReleaseEvaluation>> {
        let Some(record) = self.load_record_unchecked(tenant_id, page_id).await? else {
            return Ok(None);
        };
        let body = page_body::Entity::find()
            .filter(page_body::Column::TenantId.eq(tenant_id))
            .filter(page_body::Column::PageId.eq(page_id))
            .filter(page_body::Column::Format.eq(PAGE_BUILDER_DOCUMENT_FORMAT))
            .order_by_desc(page_body::Column::UpdatedAt)
            .one(&self.db)
            .await?
            .ok_or_else(|| {
                PagesError::validation(
                    "Page Builder scenario baseline exists but no grapesjs body is available",
                )
            })?;
        let project_data = serde_json::from_str(&body.content).map_err(|error| {
            PagesError::validation(format!(
                "Stored Page Builder project is not valid JSON: {error}"
            ))
        })?;
        self.evaluate_candidate_with_baseline(project_data, record.baseline)
            .map(Some)
    }

    pub async fn evaluate_candidate(
        &self,
        tenant_id: Uuid,
        page_id: Uuid,
        project_data: Value,
    ) -> PagesResult<Option<RuntimeScenarioReleaseEvaluation>> {
        let Some(record) = self.load_record_unchecked(tenant_id, page_id).await? else {
            return Ok(None);
        };
        self.evaluate_candidate_with_baseline(project_data, record.baseline)
            .map(Some)
    }

    pub async fn ensure_publish_allowed(&self, tenant_id: Uuid, page_id: Uuid) -> PagesResult<()> {
        let Some(record) = self.load_record_unchecked(tenant_id, page_id).await? else {
            return Ok(());
        };
        let bodies = page_body::Entity::find()
            .filter(page_body::Column::TenantId.eq(tenant_id))
            .filter(page_body::Column::PageId.eq(page_id))
            .filter(page_body::Column::Format.eq(PAGE_BUILDER_DOCUMENT_FORMAT))
            .all(&self.db)
            .await?;
        if bodies.is_empty() {
            return Err(PagesError::validation(
                "Page Builder scenario baseline exists but no grapesjs body is available",
            ));
        }
        for body in bodies {
            let project_data = serde_json::from_str(&body.content).map_err(|error| {
                PagesError::validation(format!(
                    "Stored Page Builder project for locale `{}` is not valid JSON: {error}",
                    body.locale
                ))
            })?;
            let evaluation =
                self.evaluate_candidate_with_baseline(project_data, record.baseline.clone())?;
            ensure_evaluation_allowed(evaluation)?;
        }
        Ok(())
    }

    pub async fn ensure_candidate_allowed(
        &self,
        tenant_id: Uuid,
        page_id: Uuid,
        project_data: Value,
    ) -> PagesResult<()> {
        match self
            .evaluate_candidate(tenant_id, page_id, project_data)
            .await?
        {
            Some(evaluation) => ensure_evaluation_allowed(evaluation),
            None => Ok(()),
        }
    }

    pub async fn ensure_candidates_allowed(
        &self,
        tenant_id: Uuid,
        page_id: Uuid,
        project_data: Vec<Value>,
    ) -> PagesResult<()> {
        let Some(record) = self.load_record_unchecked(tenant_id, page_id).await? else {
            return Ok(());
        };
        for candidate in project_data {
            let evaluation =
                self.evaluate_candidate_with_baseline(candidate, record.baseline.clone())?;
            ensure_evaluation_allowed(evaluation)?;
        }
        Ok(())
    }

    pub async fn ensure_published_candidate_allowed(
        &self,
        tenant_id: Uuid,
        page_id: Uuid,
        project_data: Value,
    ) -> PagesResult<()> {
        let page = self.find_page(tenant_id, page_id).await?;
        if page.status != "published" {
            return Ok(());
        }
        match self
            .evaluate_candidate(tenant_id, page_id, project_data)
            .await?
        {
            Some(evaluation) => ensure_evaluation_allowed(evaluation),
            None => Ok(()),
        }
    }

    fn evaluate_candidate_with_baseline(
        &self,
        project_data: Value,
        baseline: RuntimeScenarioReleaseBaseline,
    ) -> PagesResult<RuntimeScenarioReleaseEvaluation> {
        evaluate_scenario_release(self.evaluator.as_deref(), project_data, baseline)
    }

    async fn load_record_unchecked(
        &self,
        tenant_id: Uuid,
        page_id: Uuid,
    ) -> PagesResult<Option<PageBuilderScenarioBaselineRecord>> {
        let Some(mut model) = page_builder_scenario_baseline::Entity::find()
            .filter(page_builder_scenario_baseline::Column::TenantId.eq(tenant_id))
            .filter(page_builder_scenario_baseline::Column::PageId.eq(page_id))
            .one(&self.db)
            .await?
        else {
            return Ok(None);
        };
        let mut baseline: RuntimeScenarioReleaseBaseline =
            serde_json::from_value(model.baseline.clone()).map_err(|error| {
                PagesError::validation(format!(
                    "Stored Page Builder scenario baseline is invalid: {error}"
                ))
            })?;
        if baseline.has_legacy_hash() {
            (model, baseline) = self.upgrade_legacy_baseline_hashes(model, baseline).await?;
        }
        let diagnostics = baseline.validate();
        if !diagnostics.is_empty()
            || baseline.baseline_hash != model.baseline_hash
            || baseline.source_project_hash != model.source_project_hash
            || baseline.baseline_id != model.baseline_id
        {
            return Err(PagesError::validation(
                "Stored Page Builder scenario baseline failed integrity validation",
            ));
        }
        Ok(Some(PageBuilderScenarioBaselineRecord {
            baseline,
            previous_baseline_hash: model.previous_baseline_hash,
            promoted_by: model.promoted_by,
            promotion_note: model.promotion_note,
            promoted_at: model.promoted_at,
        }))
    }

    /// Rewrite a stored baseline's retired FNV-1a 64 hash as a sha256 digest, in place.
    ///
    /// Fly accepted `ProjectHash` (FNV-1a 64) fingerprints for release baselines until
    /// 2026-10-08. It still recognises that form so existing rows keep loading, but a 64-bit
    /// non-cryptographic value must not stay the recorded digest of an approved artefact, so the
    /// row is upgraded the first time it is read and never needs a manual re-capture. The
    /// contents are not touched — only `baseline_hash` is re-derived from them — and the caller
    /// only reaches here for a baseline that already matched the recorded fingerprint, so this
    /// preserves a verification result rather than manufacturing one.
    ///
    /// The update is a compare-and-swap on the stored hash: if another writer replaced the row in
    /// the meantime, that writer's row is what gets returned, not this one.
    async fn upgrade_legacy_baseline_hashes(
        &self,
        mut model: page_builder_scenario_baseline::Model,
        mut baseline: RuntimeScenarioReleaseBaseline,
    ) -> PagesResult<(
        page_builder_scenario_baseline::Model,
        RuntimeScenarioReleaseBaseline,
    )> {
        // The caller only reaches this helper for a recorded legacy hash, so it always rewrites.
        let _upgraded_legacy_hash = baseline.upgrade_legacy_hash();
        let upgraded = serde_json::to_value(&baseline).map_err(|error| {
            PagesError::validation(format!(
                "Unable to encode upgraded Page Builder scenario baseline: {error}"
            ))
        })?;
        let now: sea_orm::prelude::DateTimeWithTimeZone = Utc::now().into();
        let result = page_builder_scenario_baseline::Entity::update_many()
            .col_expr(
                page_builder_scenario_baseline::Column::BaselineHash,
                Expr::value(baseline.baseline_hash.clone()),
            )
            .col_expr(
                page_builder_scenario_baseline::Column::Baseline,
                Expr::value(upgraded.clone()),
            )
            .col_expr(
                page_builder_scenario_baseline::Column::UpdatedAt,
                Expr::value(now),
            )
            .filter(page_builder_scenario_baseline::Column::TenantId.eq(model.tenant_id))
            .filter(page_builder_scenario_baseline::Column::PageId.eq(model.page_id))
            .filter(
                page_builder_scenario_baseline::Column::BaselineHash
                    .eq(model.baseline_hash.clone()),
            )
            .exec(&self.db)
            .await?;
        if result.rows_affected == 1 {
            model.baseline_hash = baseline.baseline_hash.clone();
            model.baseline = upgraded;
            model.updated_at = now;
            return Ok((model, baseline));
        }
        let fresh = page_builder_scenario_baseline::Entity::find()
            .filter(page_builder_scenario_baseline::Column::TenantId.eq(model.tenant_id))
            .filter(page_builder_scenario_baseline::Column::PageId.eq(model.page_id))
            .one(&self.db)
            .await?
            .ok_or_else(|| {
                PagesError::validation(
                    "Page Builder scenario baseline disappeared while its hashes were upgraded",
                )
            })?;
        let fresh_baseline: RuntimeScenarioReleaseBaseline =
            serde_json::from_value(fresh.baseline.clone()).map_err(|error| {
                PagesError::validation(format!(
                    "Stored Page Builder scenario baseline is invalid: {error}"
                ))
            })?;
        Ok((fresh, fresh_baseline))
    }

    async fn find_page(&self, tenant_id: Uuid, page_id: Uuid) -> PagesResult<page::Model> {
        page::Entity::find()
            .filter(page::Column::Id.eq(page_id))
            .filter(page::Column::TenantId.eq(tenant_id))
            .one(&self.db)
            .await?
            .ok_or_else(|| PagesError::page_not_found(page_id))
    }
}

fn normalized_promotion_note(note: Option<&str>) -> Option<String> {
    note.map(str::trim)
        .filter(|note| !note.is_empty())
        .map(ToString::to_string)
}

fn baseline_conflict(page_id: Uuid) -> PagesError {
    PagesError::validation(format!(
        "{PAGE_BUILDER_SCENARIO_BASELINE_CONFLICT_ERROR_CODE}: scenario baseline for page `{page_id}` changed since it was loaded"
    ))
}

fn ensure_evaluation_allowed(evaluation: RuntimeScenarioReleaseEvaluation) -> PagesResult<()> {
    if evaluation.allowed {
        return Ok(());
    }
    let details = evaluation
        .blocking_diagnostics()
        .take(4)
        .map(|diagnostic| format!("{}: {}", diagnostic.code, diagnostic.message))
        .collect::<Vec<_>>()
        .join("; ");
    Err(PagesError::validation(format!(
        "{PAGE_BUILDER_SCENARIO_REGRESSION_BLOCKED_ERROR_CODE}: {}",
        if details.is_empty() {
            format!("release status {:?} is not allowed", evaluation.status)
        } else {
            details
        }
    )))
}
