use async_trait::async_trait;
use chrono::Utc;
use rustok_api::{Action, PortContext, PortError, Resource};
use rustok_core::{
    PermissionScope, SecurityContext,
    events::{ReliabilityLevel, TransactionalEventBus},
};
use rustok_events::{ContractEventEnvelope, TaxonomyCategoryMediaDetachedEvent};
use sea_orm::{
    ActiveModelTrait, ColumnTrait, Condition, ConnectionTrait, DatabaseTransaction, EntityTrait,
    QueryFilter, QueryOrder, QuerySelect, Set, TransactionTrait,
    sea_query::{Expr, LockType},
};
use uuid::Uuid;

use crate::category_media_assignments::{
    PreparedCategoryMediaAssignments, category_delete_detachments, ensure_legacy_change_allowed,
};
use crate::dto::{
    SetTaxonomyCategoryPresentationInput, SetTaxonomyModuleCategoryImageInput,
    SetTaxonomyModuleCategoryVisualsInput, TaxonomyCategoryMediaId, TaxonomyCategoryPresentation,
    TaxonomyModuleCategoryImageTarget, TaxonomyScopeType, TaxonomyTermKind,
};
use crate::entities::{taxonomy_category_presentation, taxonomy_term};
use crate::error::{TaxonomyError, TaxonomyResult};
use crate::services::TaxonomyService;

pub const TAXONOMY_CATEGORY_ICON_KEY_MAX_BYTES: usize = 64;
pub const MAX_CATEGORY_MEDIA_BACKFILL_PAGE: u16 = 100;

/// Progress is bounded to one tenant and one ordered page. A failed candidate
/// is not consumed by the cursor; retry from the returned last successful ID.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CategoryMediaBackfillPage {
    pub completed: Vec<Uuid>,
    pub next_after: Option<Uuid>,
    pub has_more: bool,
    pub failed: Option<CategoryMediaBackfillFailure>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CategoryMediaBackfillFailure {
    pub category_id: Uuid,
    pub kind: CategoryMediaBackfillFailureKind,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CategoryMediaBackfillFailureKind {
    StaleOrMissingCategory,
    InvalidLegacyReference,
    Unavailable,
}

/// Owner-neutral validation boundary for Media-owned Category image references.
///
/// Runtime composition must implement this by delegating to Media's public-image
/// owner contract. The implementation must reject an asset that belongs to a
/// different tenant or is not an active, ready public image. Taxonomy stores
/// only the returned Media identity; it never persists storage paths or delivery
/// URLs.
#[async_trait]
pub trait TaxonomyCategoryMediaReferenceValidator: Send + Sync {
    async fn validate_public_image_reference(
        &self,
        tenant_id: Uuid,
        media_id: TaxonomyCategoryMediaId,
    ) -> TaxonomyResult<()>;
}

/// Retain and confirm a new, owner-allocated Category slot assignment through
/// the selected Media authority. The caller owns authorization, a fresh UUID
/// per assignment, and local CAS. A successful call is not a committed slot.
/// No release operation is exposed before committed-detachment delivery exists.
#[async_trait]
pub trait TaxonomyCategoryMediaRetentionPort: Send + Sync {
    async fn retain_confirmed(
        &self,
        context: PortContext,
        media_id: TaxonomyCategoryMediaId,
        assignment_id: Uuid,
    ) -> Result<(), PortError>;
}

/// Bound Taxonomy authorization and Media validation. Only the owner can
/// create this value; the embedding adapter consumes it under its own row lock.
pub struct PreparedModuleCategoryImage<'a> {
    tenant_id: Uuid,
    target: TaxonomyModuleCategoryImageTarget<'a>,
    input: SetTaxonomyModuleCategoryImageInput,
}

impl TaxonomyService {
    /// Read the canonical presentation owned by a shared Category.
    ///
    /// A Category without a persisted presentation has an empty canonical
    /// presentation at revision `0`.
    pub async fn get_category_presentation(
        &self,
        tenant_id: Uuid,
        security: SecurityContext,
        term_id: Uuid,
    ) -> TaxonomyResult<TaxonomyCategoryPresentation> {
        enforce_taxonomy_scope(&security, Action::Read)?;
        load_category(self.database(), tenant_id, term_id).await?;
        let row = taxonomy_category_presentation::Entity::find_by_id((tenant_id, term_id))
            .one(self.database())
            .await?;

        Ok(row
            .map(presentation_from_model)
            .unwrap_or_else(|| empty_presentation(term_id)))
    }

    /// Replace the canonical presentation for a shared Category.
    ///
    /// Presentation revision is deliberately independent from the Taxonomy term
    /// revision used by Translation CAS. Icon/color/media changes therefore do
    /// not invalidate a text translation proposal. Existing rows are updated
    /// with a storage-level revision compare-and-swap to prevent lost updates.
    pub async fn set_category_presentation(
        &self,
        tenant_id: Uuid,
        security: SecurityContext,
        term_id: Uuid,
        input: SetTaxonomyCategoryPresentationInput,
        media_validator: Option<&dyn TaxonomyCategoryMediaReferenceValidator>,
    ) -> TaxonomyResult<TaxonomyCategoryPresentation> {
        enforce_taxonomy_scope(&security, Action::Update)?;
        if input.expected_revision.is_some_and(|revision| revision < 0) {
            return Err(TaxonomyError::validation(
                "Category presentation expected revision cannot be negative",
            ));
        }

        let icon_key = input
            .icon_key
            .as_deref()
            .map(normalize_taxonomy_category_icon_key)
            .transpose()?
            .flatten();
        let color = input
            .color
            .as_deref()
            .map(normalize_taxonomy_category_color)
            .transpose()?
            .flatten();

        // Validate owner identity before calling an external capability. The
        // Category check is repeated inside the transaction before persistence
        // so a concurrent delete cannot turn the preflight into write authority.
        load_category(self.database(), tenant_id, term_id).await?;
        validate_media_references(
            media_validator,
            tenant_id,
            input.image_media_id,
            input.cover_media_id,
        )
        .await?;

        let txn = self.database().begin().await?;
        lock_category_for_presentation(&txn, tenant_id, term_id).await?;
        let existing = category_presentation_row(&txn, tenant_id, term_id).await?;
        let input = SetTaxonomyCategoryPresentationInput {
            icon_key,
            color,
            ..input
        };
        let result =
            persist_category_presentation(&txn, tenant_id, term_id, existing, input, None).await?;
        txn.commit().await?;
        Ok(result)
    }

    /// Staged command entry point for a trusted host selecting the retained
    /// Global Category writer. No legacy fallback on missing durable Events.
    /// The host must admit the exact Media pair and complete cutover first.
    pub async fn set_retained_category_presentation(
        &self,
        tenant_id: Uuid,
        security: &SecurityContext,
        term_id: Uuid,
        input: SetTaxonomyCategoryPresentationInput,
        context: PortContext,
        media_validator: Option<&dyn TaxonomyCategoryMediaReferenceValidator>,
        retention: &dyn TaxonomyCategoryMediaRetentionPort,
    ) -> TaxonomyResult<TaxonomyCategoryPresentation> {
        let events = self.event_bus().ok_or_else(|| {
            TaxonomyError::internal("Retained Category presentation requires selected Events")
        })?;
        require_durable_category_media_events(events)?;
        let prepared = self
            .prepare_retained_category_media_assignments(
                tenant_id,
                security,
                term_id,
                &input,
                context,
                media_validator,
                retention,
            )
            .await?;
        let txn = self.database().begin().await?;
        let saved = apply_prepared_category_media_assignments_in_tx(
            &txn, tenant_id, term_id, prepared, events,
        )
        .await?;
        txn.commit().await?;
        Ok(saved)
    }

    /// Staged preparation of both slots; only pending retain evidence is written.
    /// No presentation mutation or event publication.
    /// The caller must supply the deployment-selected, authorized Media pair.
    /// Existing transport commands do not call this until coordinated cutover.
    pub async fn prepare_retained_category_media_assignments(
        &self,
        tenant_id: Uuid,
        security: &SecurityContext,
        term_id: Uuid,
        input: &SetTaxonomyCategoryPresentationInput,
        context: PortContext,
        media_validator: Option<&dyn TaxonomyCategoryMediaReferenceValidator>,
        retention: &dyn TaxonomyCategoryMediaRetentionPort,
    ) -> TaxonomyResult<PreparedCategoryMediaAssignments> {
        enforce_module_category_presentation_scope(security, Action::Update)?;
        require_retention_context(tenant_id, &context)?;
        let revision = input
            .expected_revision
            .filter(|revision| *revision >= 0)
            .ok_or_else(|| {
                TaxonomyError::validation(
                    "Retained Category Media requires an explicit nonnegative revision",
                )
            })?;
        // Reject invalid presentation input before acquiring any hold.
        let input = SetTaxonomyCategoryPresentationInput {
            icon_key: input
                .icon_key
                .as_deref()
                .map(normalize_taxonomy_category_icon_key)
                .transpose()?
                .flatten(),
            color: input
                .color
                .as_deref()
                .map(normalize_taxonomy_category_color)
                .transpose()?
                .flatten(),
            ..(*input).clone()
        };
        let owner = load_category(self.database(), tenant_id, term_id).await?;
        if owner.scope_type != TaxonomyScopeType::Global {
            return Err(TaxonomyError::forbidden(
                "Module-owned Categories require the scoped owner preparation",
            ));
        }
        let row = category_presentation_row(self.database(), tenant_id, term_id).await?;
        require_preparation_revision(row.as_ref(), revision)?;
        validate_changed_media_references(
            media_validator,
            tenant_id,
            row.as_ref(),
            input.image_media_id,
            input.cover_media_id,
        )
        .await?;
        PreparedCategoryMediaAssignments::prepare_durable(
            self.database(),
            &owner,
            row.as_ref(),
            input,
            context,
            retention,
        )
        .await
    }

    /// Staged Product/module thumbnail preparation preserves the exact cover
    /// snapshot. The embedding owner must still recheck membership in its tx.
    pub async fn prepare_retained_module_category_media_assignments(
        &self,
        tenant_id: Uuid,
        security: &SecurityContext,
        target: TaxonomyModuleCategoryImageTarget<'_>,
        input: &SetTaxonomyModuleCategoryImageInput,
        context: PortContext,
        media_validator: Option<&dyn TaxonomyCategoryMediaReferenceValidator>,
        retention: &dyn TaxonomyCategoryMediaRetentionPort,
    ) -> TaxonomyResult<PreparedCategoryMediaAssignments> {
        enforce_module_category_presentation_scope(security, Action::Update)?;
        require_retention_context(tenant_id, &context)?;
        let owner =
            load_module_category_for_image(self.database(), tenant_id, target, None).await?;
        let row = category_presentation_row(self.database(), tenant_id, target.term_id).await?;
        require_preparation_revision(row.as_ref(), input.expected_revision)?;
        let cover = row
            .as_ref()
            .and_then(|row| row.cover_media_id.map(Into::into));
        validate_changed_media_references(
            media_validator,
            tenant_id,
            row.as_ref(),
            input.image_media_id,
            cover,
        )
        .await?;
        PreparedCategoryMediaAssignments::prepare_durable(
            self.database(),
            &owner,
            row.as_ref(),
            SetTaxonomyCategoryPresentationInput {
                icon_key: row.as_ref().and_then(|row| row.icon_key.clone()),
                color: row.as_ref().and_then(|row| row.color.clone()),
                image_media_id: input.image_media_id,
                cover_media_id: cover,
                expected_revision: Some(input.expected_revision),
            },
            context,
            retention,
        )
        .await
    }

    /// Staged maintenance-window backfill. The trusted host must quiesce old
    /// Category writers and destructive Media activity before invoking it and
    /// supply the same admitted Media/Events authority used at cutover.
    /// No public transport or automatic worker invokes this method.
    pub async fn backfill_category_media_assignments(
        &self,
        tenant_id: Uuid,
        security: &SecurityContext,
        context: PortContext,
        after: Option<Uuid>,
        limit: u16,
        retention: &dyn TaxonomyCategoryMediaRetentionPort,
        events: &TransactionalEventBus,
    ) -> TaxonomyResult<CategoryMediaBackfillPage> {
        enforce_module_category_presentation_scope(security, Action::Update)?;
        require_retention_context(tenant_id, &context)?;
        require_durable_category_media_events(events)?;
        if limit == 0
            || limit > MAX_CATEGORY_MEDIA_BACKFILL_PAGE
            || after.is_some_and(|id| id.is_nil())
        {
            return Err(TaxonomyError::validation(
                "Invalid Category Media backfill page",
            ));
        }
        use taxonomy_category_presentation::Column as C;
        let mut query = taxonomy_category_presentation::Entity::find()
            .filter(C::TenantId.eq(tenant_id))
            .filter(
                Condition::any()
                    .add(
                        Condition::all()
                            .add(C::ImageMediaId.is_not_null())
                            .add(C::ImageAssignmentId.is_null()),
                    )
                    .add(
                        Condition::all()
                            .add(C::CoverMediaId.is_not_null())
                            .add(C::CoverAssignmentId.is_null()),
                    ),
            )
            .order_by_asc(C::TermId);
        if let Some(after) = after {
            query = query.filter(C::TermId.gt(after));
        }
        let mut rows = query
            .limit(u64::from(limit) + 1)
            .all(self.database())
            .await?;
        let has_more = rows.len() > usize::from(limit);
        rows.truncate(usize::from(limit));
        let mut result = CategoryMediaBackfillPage {
            completed: Vec::with_capacity(rows.len()),
            next_after: after,
            has_more,
            failed: None,
        };
        for row in rows {
            let category_id = row.term_id;
            let attempt = async {
                let owner = load_category(self.database(), tenant_id, category_id).await?;
                // Re-read immediately before external I/O. The writer then
                // repeats this exact snapshot check under the owner lock.
                if category_presentation_row(self.database(), tenant_id, category_id)
                    .await?
                    .as_ref()
                    != Some(&row)
                {
                    return Err(TaxonomyError::conflict(
                        "Category Media backfill snapshot changed",
                    ));
                }
                let prepared = PreparedCategoryMediaAssignments::prepare_backfill(
                    self.database(),
                    &owner,
                    &row,
                    context.clone(),
                    retention,
                )
                .await?;
                let txn = self.database().begin().await?;
                apply_prepared_category_media_assignments_in_tx(
                    &txn,
                    tenant_id,
                    category_id,
                    prepared,
                    events,
                )
                .await?;
                txn.commit().await?;
                Ok::<(), TaxonomyError>(())
            }
            .await;
            match attempt {
                Ok(()) => {
                    result.completed.push(category_id);
                    result.next_after = Some(category_id);
                }
                Err(error) => {
                    let kind = match error {
                        TaxonomyError::Conflict(_) | TaxonomyError::TermNotFound(_) => {
                            CategoryMediaBackfillFailureKind::StaleOrMissingCategory
                        }
                        TaxonomyError::Validation(_) => {
                            CategoryMediaBackfillFailureKind::InvalidLegacyReference
                        }
                        _ => CategoryMediaBackfillFailureKind::Unavailable,
                    };
                    result.failed = Some(CategoryMediaBackfillFailure { category_id, kind });
                    result.has_more = true;
                    break;
                }
            }
        }
        Ok(result)
    }

    /// Read the image editor's snapshot for the exact module-owned category.
    pub async fn get_module_category_image_presentation(
        &self,
        tenant_id: Uuid,
        security: &SecurityContext,
        target: TaxonomyModuleCategoryImageTarget<'_>,
    ) -> TaxonomyResult<TaxonomyCategoryPresentation> {
        enforce_module_category_presentation_scope(security, Action::Read)?;
        let txn = self.database().begin().await?;
        load_module_category_for_image(&txn, tenant_id, target, Some(LockType::Share)).await?;
        let existing = category_presentation_row(&txn, tenant_id, target.term_id).await?;
        let presentation = existing
            .map(presentation_from_model)
            .unwrap_or_else(|| empty_presentation(target.term_id));
        txn.commit().await?;
        Ok(presentation)
    }

    /// Two-slot CAS for an exact module-owned category. Validate only changes,
    /// preserve the canonical icon and color, and never use an unscoped term
    /// update. Retained mode uses the selected durable Events/Media pair.
    pub async fn set_module_category_visuals(
        &self,
        tenant_id: Uuid,
        security: &SecurityContext,
        target: TaxonomyModuleCategoryImageTarget<'_>,
        input: SetTaxonomyModuleCategoryVisualsInput,
        media_validator: Option<&dyn TaxonomyCategoryMediaReferenceValidator>,
        retained: Option<(
            PortContext,
            &dyn TaxonomyCategoryMediaRetentionPort,
            &TransactionalEventBus,
        )>,
    ) -> TaxonomyResult<TaxonomyCategoryPresentation> {
        enforce_module_category_presentation_scope(security, Action::Update)?;
        if let Some((context, _, events)) = retained.as_ref() {
            require_retention_context(tenant_id, context)?;
            require_durable_category_media_events(events)?;
        }
        let owner =
            load_module_category_for_image(self.database(), tenant_id, target, None).await?;
        let row = category_presentation_row(self.database(), tenant_id, target.term_id).await?;
        require_preparation_revision(row.as_ref(), input.expected_revision)?;
        validate_changed_media_references(
            media_validator,
            tenant_id,
            row.as_ref(),
            input.image_media_id,
            input.cover_media_id,
        )
        .await?;

        let composed = SetTaxonomyCategoryPresentationInput {
            icon_key: row.as_ref().and_then(|row| row.icon_key.clone()),
            color: row.as_ref().and_then(|row| row.color.clone()),
            image_media_id: input.image_media_id,
            cover_media_id: input.cover_media_id,
            expected_revision: Some(input.expected_revision),
        };
        if let Some((context, retention, events)) = retained {
            let prepared = PreparedCategoryMediaAssignments::prepare_durable(
                self.database(),
                &owner,
                row.as_ref(),
                composed,
                context,
                retention,
            )
            .await?;
            let txn = self.database().begin().await?;
            load_module_category_for_image(&txn, tenant_id, target, Some(LockType::Update)).await?;
            let saved = apply_prepared_category_media_assignments_in_tx(
                &txn,
                tenant_id,
                target.term_id,
                prepared,
                events,
            )
            .await?;
            txn.commit().await?;
            return Ok(saved);
        }

        let txn = self.database().begin().await?;
        let locked =
            load_module_category_for_image(&txn, tenant_id, target, Some(LockType::Update)).await?;
        if locked.created_at != owner.created_at {
            return Err(TaxonomyError::conflict("Category identity changed"));
        }
        let existing = category_presentation_row(&txn, tenant_id, target.term_id).await?;
        require_preparation_revision(existing.as_ref(), input.expected_revision)?;
        let saved = persist_category_presentation(
            &txn,
            tenant_id,
            target.term_id,
            existing,
            composed,
            None,
        )
        .await?;
        txn.commit().await?;
        Ok(saved)
    }

    /// Image-only CAS for a verified module-owned category. This must not
    /// rewrite icon/color/cover from a client snapshot or revalidate an
    /// unchanged cover when an operator clears an unavailable thumbnail.
    pub async fn set_module_category_image(
        &self,
        tenant_id: Uuid,
        security: &SecurityContext,
        target: TaxonomyModuleCategoryImageTarget<'_>,
        input: SetTaxonomyModuleCategoryImageInput,
        media_validator: Option<&dyn TaxonomyCategoryMediaReferenceValidator>,
    ) -> TaxonomyResult<TaxonomyCategoryPresentation> {
        let prepared = self
            .prepare_module_category_image(tenant_id, security, target, input, media_validator)
            .await?;
        let txn = self.database().begin().await?;
        let result = apply_prepared_module_category_image_in_tx(&txn, prepared).await?;
        txn.commit().await?;
        Ok(result)
    }

    /// Validate before the calling adapter opens its write transaction.
    pub async fn prepare_module_category_image<'a>(
        &self,
        tenant_id: Uuid,
        security: &SecurityContext,
        target: TaxonomyModuleCategoryImageTarget<'a>,
        input: SetTaxonomyModuleCategoryImageInput,
        media_validator: Option<&dyn TaxonomyCategoryMediaReferenceValidator>,
    ) -> TaxonomyResult<PreparedModuleCategoryImage<'a>> {
        enforce_module_category_presentation_scope(security, Action::Update)?;
        if input.expected_revision < 0 {
            return Err(TaxonomyError::validation(
                "Category presentation expected revision cannot be negative",
            ));
        }

        // Before asking Media, reject a target outside this owner or tenant.
        load_module_category_for_image(self.database(), tenant_id, target, None).await?;
        validate_media_references(media_validator, tenant_id, input.image_media_id, None).await?;

        Ok(PreparedModuleCategoryImage {
            tenant_id,
            target,
            input,
        })
    }
}

/// Recheck and update the exact Taxonomy owner in the embedding transaction.
pub async fn apply_prepared_module_category_image_in_tx(
    txn: &DatabaseTransaction,
    prepared: PreparedModuleCategoryImage<'_>,
) -> TaxonomyResult<TaxonomyCategoryPresentation> {
    let PreparedModuleCategoryImage {
        tenant_id,
        target,
        input,
    } = prepared;
    load_module_category_for_image(txn, tenant_id, target, Some(LockType::Update)).await?;
    let existing = category_presentation_row(txn, tenant_id, target.term_id).await?;
    let composed = SetTaxonomyCategoryPresentationInput {
        icon_key: existing.as_ref().and_then(|row| row.icon_key.clone()),
        color: existing.as_ref().and_then(|row| row.color.clone()),
        cover_media_id: existing
            .as_ref()
            .and_then(|row| row.cover_media_id.map(Into::into)),
        image_media_id: input.image_media_id,
        expected_revision: Some(input.expected_revision),
    };
    persist_category_presentation(txn, tenant_id, target.term_id, existing, composed, None).await
}

/// Recheck the prepared snapshot under the canonical Category row lock.
/// This is deliberately a read/lock step: no event or protected slot is written.
pub async fn verify_prepared_category_media_assignments_in_tx(
    txn: &DatabaseTransaction,
    tenant_id: Uuid,
    term_id: Uuid,
    prepared: &PreparedCategoryMediaAssignments,
) -> TaxonomyResult<()> {
    lock_category_for_presentation(txn, tenant_id, term_id).await?;
    let owner = load_category(txn, tenant_id, term_id).await?;
    let current = category_presentation_row(txn, tenant_id, term_id).await?;
    prepared.verify_current(&owner, current.as_ref())
}

/// Staged retained writer. The embedding owner must recheck module membership
/// in the enclosing transaction before calling this API. No live command uses
/// it until coordinated cutover. The installed SQL fence still refuses
/// protected detachment. All SQL and Events work below is in one savepoint,
/// so an error cannot leave a partially applied presentation in the caller's
/// transaction. No Media I/O or compensating release occurs here.
pub async fn apply_prepared_category_media_assignments_in_tx(
    txn: &DatabaseTransaction,
    tenant_id: Uuid,
    term_id: Uuid,
    prepared: PreparedCategoryMediaAssignments,
    events: &TransactionalEventBus,
) -> TaxonomyResult<TaxonomyCategoryPresentation> {
    require_durable_category_media_events(events)?;
    let work = txn.begin().await?;
    let result = async {
        lock_category_for_presentation(&work, tenant_id, term_id).await?;
        let owner = load_category(&work, tenant_id, term_id).await?;
        let existing = category_presentation_row(&work, tenant_id, term_id).await?;
        prepared.verify_current(&owner, existing.as_ref())?;
        prepared.complete_journal_in_tx(&work).await?;
        let write = prepared.into_write();
        let assignments = (write.image_assignment_id, write.cover_assignment_id);
        let saved = persist_category_presentation(
            &work,
            tenant_id,
            term_id,
            existing,
            write.input,
            Some(assignments),
        )
        .await?;
        let current = category_presentation_row(&work, tenant_id, term_id).await?;
        let current_assignments = current.as_ref().map_or((None, None), |row| {
            (row.image_assignment_id, row.cover_assignment_id)
        });
        if current_assignments != assignments
            || current
                .map(presentation_from_model)
                .unwrap_or_else(|| empty_presentation(term_id))
                != saved
        {
            return Err(TaxonomyError::invariant(
                "Category Media presentation readback mismatch",
            ));
        }
        publish_category_media_detachments_in_tx(
            &work,
            events,
            tenant_id,
            write.actor_id,
            write.detachments,
        )
        .await?;
        Ok(saved)
    }
    .await;
    match result {
        Ok(saved) => {
            work.commit().await?;
            Ok(saved)
        }
        Err(error) => {
            work.rollback().await?;
            Err(error)
        }
    }
}

fn require_retention_context(tenant_id: Uuid, context: &PortContext) -> TaxonomyResult<()> {
    if tenant_id.is_nil() || Uuid::parse_str(&context.tenant_id).ok() != Some(tenant_id) {
        return Err(TaxonomyError::forbidden(
            "Category Media tenant identity mismatch",
        ));
    }
    Ok(())
}

fn require_preparation_revision(
    row: Option<&taxonomy_category_presentation::Model>,
    expected: i64,
) -> TaxonomyResult<()> {
    if expected < 0 {
        return Err(TaxonomyError::validation(
            "Category presentation expected revision cannot be negative",
        ));
    }
    if row.map_or(0, |row| row.revision) != expected {
        return Err(TaxonomyError::conflict(
            "Category presentation revision changed",
        ));
    }
    Ok(())
}

async fn validate_changed_media_references(
    validator: Option<&dyn TaxonomyCategoryMediaReferenceValidator>,
    tenant_id: Uuid,
    row: Option<&taxonomy_category_presentation::Model>,
    image: Option<TaxonomyCategoryMediaId>,
    cover: Option<TaxonomyCategoryMediaId>,
) -> TaxonomyResult<()> {
    let image = image.filter(|id| row.and_then(|row| row.image_media_id) != Some(id.into_uuid()));
    let cover = cover.filter(|id| row.and_then(|row| row.cover_media_id) != Some(id.into_uuid()));
    validate_media_references(validator, tenant_id, image, cover).await
}

pub(crate) async fn category_presentation_row<C: ConnectionTrait>(
    db: &C,
    tenant_id: Uuid,
    term_id: Uuid,
) -> TaxonomyResult<Option<taxonomy_category_presentation::Model>> {
    Ok(
        taxonomy_category_presentation::Entity::find_by_id((tenant_id, term_id))
            .one(db)
            .await?,
    )
}

async fn persist_category_presentation(
    txn: &DatabaseTransaction,
    tenant_id: Uuid,
    term_id: Uuid,
    existing: Option<taxonomy_category_presentation::Model>,
    input: SetTaxonomyCategoryPresentationInput,
    retained_assignments: Option<(Option<Uuid>, Option<Uuid>)>,
) -> TaxonomyResult<TaxonomyCategoryPresentation> {
    let SetTaxonomyCategoryPresentationInput {
        icon_key,
        color,
        image_media_id,
        cover_media_id,
        expected_revision,
    } = input;
    match existing {
        None => {
            if let Some(expected_revision) = expected_revision
                && expected_revision != 0
            {
                return Err(TaxonomyError::conflict(format!(
                    "Category presentation revision changed: expected {expected_revision}, current 0",
                )));
            }

            if icon_key.is_none()
                && color.is_none()
                && image_media_id.is_none()
                && cover_media_id.is_none()
            {
                return Ok(empty_presentation(term_id));
            }

            let now = Utc::now().fixed_offset();
            taxonomy_category_presentation::ActiveModel {
                tenant_id: Set(tenant_id),
                term_id: Set(term_id),
                icon_key: Set(icon_key.clone()),
                color: Set(color.clone()),
                image_media_id: Set(image_media_id.map(TaxonomyCategoryMediaId::into_uuid)),
                cover_media_id: Set(cover_media_id.map(TaxonomyCategoryMediaId::into_uuid)),
                image_assignment_id: Set(retained_assignments.and_then(|ids| ids.0)),
                cover_assignment_id: Set(retained_assignments.and_then(|ids| ids.1)),
                revision: Set(1),
                created_at: Set(now),
                updated_at: Set(now),
            }
            .insert(txn)
            .await?;

            Ok(TaxonomyCategoryPresentation {
                term_id,
                icon_key,
                color,
                image_media_id,
                cover_media_id,
                revision: 1,
            })
        }
        Some(existing) => {
            if let Some(expected_revision) = expected_revision
                && expected_revision != existing.revision
            {
                return Err(TaxonomyError::conflict(format!(
                    "Category presentation revision changed: expected {expected_revision}, current {}",
                    existing.revision,
                )));
            }

            let image_uuid = image_media_id.map(TaxonomyCategoryMediaId::into_uuid);
            let cover_uuid = cover_media_id.map(TaxonomyCategoryMediaId::into_uuid);
            let assignments = match retained_assignments {
                Some(ids) => ids,
                None => {
                    ensure_legacy_change_allowed(&existing, image_uuid, cover_uuid)?;
                    (existing.image_assignment_id, existing.cover_assignment_id)
                }
            };
            if existing.icon_key == icon_key
                && existing.color == color
                && existing.image_media_id == image_uuid
                && existing.cover_media_id == cover_uuid
                && existing.image_assignment_id == assignments.0
                && existing.cover_assignment_id == assignments.1
            {
                return Ok(presentation_from_model(existing));
            }

            let next_revision = existing.revision.checked_add(1).ok_or_else(|| {
                TaxonomyError::conflict("Category presentation revision is exhausted")
            })?;
            let now = Utc::now().fixed_offset();
            let updated = taxonomy_category_presentation::Entity::update_many()
                .col_expr(
                    taxonomy_category_presentation::Column::IconKey,
                    Expr::value(icon_key.clone()),
                )
                .col_expr(
                    taxonomy_category_presentation::Column::Color,
                    Expr::value(color.clone()),
                )
                .col_expr(
                    taxonomy_category_presentation::Column::ImageMediaId,
                    Expr::value(image_uuid),
                )
                .col_expr(
                    taxonomy_category_presentation::Column::CoverMediaId,
                    Expr::value(cover_uuid),
                )
                .col_expr(
                    taxonomy_category_presentation::Column::ImageAssignmentId,
                    Expr::value(assignments.0),
                )
                .col_expr(
                    taxonomy_category_presentation::Column::CoverAssignmentId,
                    Expr::value(assignments.1),
                )
                .col_expr(
                    taxonomy_category_presentation::Column::Revision,
                    Expr::value(next_revision),
                )
                .col_expr(
                    taxonomy_category_presentation::Column::UpdatedAt,
                    Expr::value(now),
                )
                .filter(taxonomy_category_presentation::Column::TenantId.eq(tenant_id))
                .filter(taxonomy_category_presentation::Column::TermId.eq(term_id))
                .filter(taxonomy_category_presentation::Column::Revision.eq(existing.revision))
                .exec(txn)
                .await?;
            if updated.rows_affected != 1 {
                return Err(TaxonomyError::conflict(
                    "Category presentation changed before the update could commit",
                ));
            }

            Ok(TaxonomyCategoryPresentation {
                term_id,
                icon_key,
                color,
                image_media_id,
                cover_media_id,
                revision: next_revision,
            })
        }
    }
}

fn require_durable_category_media_events(events: &TransactionalEventBus) -> TaxonomyResult<()> {
    if !matches!(
        events.reliability_level(),
        Some(ReliabilityLevel::Outbox | ReliabilityLevel::Streaming)
    ) {
        return Err(TaxonomyError::internal(
            "Category Media writer requires durable Events",
        ));
    }
    Ok(())
}

async fn publish_category_media_detachments_in_tx(
    txn: &DatabaseTransaction,
    events: &TransactionalEventBus,
    tenant_id: Uuid,
    actor_id: Option<Uuid>,
    facts: Vec<TaxonomyCategoryMediaDetachedEvent>,
) -> TaxonomyResult<()> {
    require_durable_category_media_events(events)?;
    for fact in facts {
        let id = fact.assignment_id;
        let envelope = ContractEventEnvelope::new_with_envelope_id(id, tenant_id, actor_id, fact)
            .map_err(|error| {
            TaxonomyError::internal(format!("Category Media event encoding failed: {error}"))
        })?;
        let recorded_id = events
            .publish_contract_once_in_tx(txn, envelope)
            .await
            .map_err(|error| {
                TaxonomyError::internal(format!(
                    "Category Media detachment publication failed: {error:?}"
                ))
            })?;
        if recorded_id != id {
            return Err(TaxonomyError::invariant(
                "Category Media detachment event identity mismatch",
            ));
        }
    }
    Ok(())
}

/// Evidence is captured only under the canonical Category row lock. This
/// owner-private value cannot be used to publish until the row is gone.
pub(crate) struct CategoryMediaDeletion<'a> {
    tenant_id: Uuid,
    term_id: Uuid,
    actor_id: Option<Uuid>,
    facts: Vec<TaxonomyCategoryMediaDetachedEvent>,
    events: Option<&'a TransactionalEventBus>,
}

impl<'a> CategoryMediaDeletion<'a> {
    pub(crate) async fn capture_in_tx(
        txn: &DatabaseTransaction,
        tenant_id: Uuid,
        term_id: Uuid,
        actor_id: Option<Uuid>,
        events: Option<&'a TransactionalEventBus>,
    ) -> TaxonomyResult<Self> {
        let facts = match category_presentation_row(txn, tenant_id, term_id).await? {
            Some(row) => category_delete_detachments(&row)?,
            None => Vec::new(),
        };
        if !facts.is_empty() {
            let bus = events.ok_or_else(|| {
                TaxonomyError::conflict("Category Media assignment requires coordinated detachment")
            })?;
            require_durable_category_media_events(bus)?;
        }
        Ok(Self {
            tenant_id,
            term_id,
            actor_id,
            facts,
            events,
        })
    }

    /// Called only after the exact owner delete succeeds. The enclosing
    /// transaction must roll back on any error, including an Events failure.
    pub(crate) async fn finish_in_tx(self, txn: &DatabaseTransaction) -> TaxonomyResult<()> {
        if taxonomy_term::Entity::find_by_id(self.term_id)
            .filter(taxonomy_term::Column::TenantId.eq(self.tenant_id))
            .one(txn)
            .await?
            .is_some()
            || category_presentation_row(txn, self.tenant_id, self.term_id)
                .await?
                .is_some()
        {
            return Err(TaxonomyError::invariant(
                "Category Media deletion readback mismatch",
            ));
        }
        if self.facts.is_empty() {
            return Ok(());
        }
        let events = self.events.ok_or_else(|| {
            TaxonomyError::invariant("Category Media deletion lost its Events authority")
        })?;
        publish_category_media_detachments_in_tx(
            txn,
            events,
            self.tenant_id,
            self.actor_id,
            self.facts,
        )
        .await
    }
}

async fn validate_media_references(
    validator: Option<&dyn TaxonomyCategoryMediaReferenceValidator>,
    tenant_id: Uuid,
    image_media_id: Option<TaxonomyCategoryMediaId>,
    cover_media_id: Option<TaxonomyCategoryMediaId>,
) -> TaxonomyResult<()> {
    // A permissive or incorrectly configured external validator cannot turn
    // a nil UUID into a valid canonical presentation reference.
    if image_media_id.is_some_and(|id| id.into_uuid().is_nil())
        || cover_media_id.is_some_and(|id| id.into_uuid().is_nil())
    {
        return Err(TaxonomyError::validation(
            "Category Media reference identity cannot be nil",
        ));
    }
    if image_media_id.is_none() && cover_media_id.is_none() {
        return Ok(());
    }

    let validator = validator.ok_or_else(|| {
        TaxonomyError::validation(
            "Category Media references require the Media public-image validation capability",
        )
    })?;

    if let Some(media_id) = image_media_id {
        validator
            .validate_public_image_reference(tenant_id, media_id)
            .await?;
    }
    if let Some(media_id) = cover_media_id
        && Some(media_id) != image_media_id
    {
        validator
            .validate_public_image_reference(tenant_id, media_id)
            .await?;
    }
    Ok(())
}

pub(crate) async fn load_category<C>(
    db: &C,
    tenant_id: Uuid,
    term_id: Uuid,
) -> TaxonomyResult<taxonomy_term::Model>
where
    C: ConnectionTrait,
{
    let term = taxonomy_term::Entity::find_by_id(term_id)
        .filter(taxonomy_term::Column::TenantId.eq(tenant_id))
        .one(db)
        .await?
        .ok_or(TaxonomyError::TermNotFound(term_id))?;
    if term.kind != TaxonomyTermKind::Category {
        return Err(TaxonomyError::validation(format!(
            "Taxonomy term {term_id} is not a Category",
        )));
    }
    Ok(term)
}

pub(crate) async fn lock_category_for_presentation(
    txn: &DatabaseTransaction,
    tenant_id: Uuid,
    term_id: Uuid,
) -> TaxonomyResult<()> {
    taxonomy_term::Entity::find_by_id(term_id)
        .filter(taxonomy_term::Column::TenantId.eq(tenant_id))
        .filter(taxonomy_term::Column::Kind.eq(TaxonomyTermKind::Category))
        .lock_exclusive()
        .one(txn)
        .await?
        .ok_or(TaxonomyError::TermNotFound(term_id))?;
    Ok(())
}

async fn load_module_category_for_image<C: ConnectionTrait>(
    db: &C,
    tenant_id: Uuid,
    target: TaxonomyModuleCategoryImageTarget<'_>,
    lock: Option<LockType>,
) -> TaxonomyResult<taxonomy_term::Model> {
    let query = taxonomy_term::Entity::find_by_id(target.term_id)
        .filter(taxonomy_term::Column::TenantId.eq(tenant_id))
        .filter(taxonomy_term::Column::Kind.eq(TaxonomyTermKind::Category))
        .filter(taxonomy_term::Column::ScopeType.eq(TaxonomyScopeType::Module))
        .filter(taxonomy_term::Column::ScopeValue.eq(target.module_slug))
        .filter(taxonomy_term::Column::CanonicalKey.eq(target.canonical_key));
    let query = if let Some(lock) = lock {
        query.lock(lock)
    } else {
        query
    };
    query
        .one(db)
        .await?
        .ok_or(TaxonomyError::TermNotFound(target.term_id))
}

fn enforce_module_category_presentation_scope(
    security: &SecurityContext,
    action: Action,
) -> TaxonomyResult<()> {
    // Taxonomy has no per-user ownership fact for module categories. An Own
    // grant alone therefore cannot authorize access to an arbitrary category.
    if security.get_scope(Resource::Taxonomy, action) != PermissionScope::All {
        return Err(TaxonomyError::forbidden("Permission denied"));
    }
    Ok(())
}

fn presentation_from_model(
    row: taxonomy_category_presentation::Model,
) -> TaxonomyCategoryPresentation {
    TaxonomyCategoryPresentation {
        term_id: row.term_id,
        icon_key: row.icon_key,
        color: row.color,
        image_media_id: row.image_media_id.map(TaxonomyCategoryMediaId::new),
        cover_media_id: row.cover_media_id.map(TaxonomyCategoryMediaId::new),
        revision: row.revision,
    }
}

fn empty_presentation(term_id: Uuid) -> TaxonomyCategoryPresentation {
    TaxonomyCategoryPresentation {
        term_id,
        icon_key: None,
        color: None,
        image_media_id: None,
        cover_media_id: None,
        revision: 0,
    }
}

fn enforce_taxonomy_scope(security: &SecurityContext, action: Action) -> TaxonomyResult<()> {
    if matches!(
        security.get_scope(Resource::Taxonomy, action),
        PermissionScope::None
    ) {
        return Err(TaxonomyError::forbidden("Permission denied"));
    }
    Ok(())
}

/// Normalize a semantic design-system icon key.
///
/// CSS classes, markup, URLs and file paths are deliberately not accepted.
pub fn normalize_taxonomy_category_icon_key(value: &str) -> TaxonomyResult<Option<String>> {
    let normalized = value.trim().to_ascii_lowercase();
    if normalized.is_empty() {
        return Ok(None);
    }
    if normalized.len() > TAXONOMY_CATEGORY_ICON_KEY_MAX_BYTES {
        return Err(TaxonomyError::validation(format!(
            "Category icon key cannot exceed {TAXONOMY_CATEGORY_ICON_KEY_MAX_BYTES} bytes",
        )));
    }

    let mut previous_was_separator = true;
    for character in normalized.chars() {
        if character.is_ascii_lowercase() || character.is_ascii_digit() {
            previous_was_separator = false;
        } else if character == '-' && !previous_was_separator {
            previous_was_separator = true;
        } else {
            return Err(TaxonomyError::validation(
                "Category icon key must be a kebab-case design token",
            ));
        }
    }
    if previous_was_separator {
        return Err(TaxonomyError::validation(
            "Category icon key must be a kebab-case design token",
        ));
    }

    Ok(Some(normalized))
}

/// Normalize canonical Category color to lower-case `#rrggbb` or `#rrggbbaa`.
pub fn normalize_taxonomy_category_color(value: &str) -> TaxonomyResult<Option<String>> {
    let trimmed = value.trim();
    if trimmed.is_empty() {
        return Ok(None);
    }
    let digits = trimmed.strip_prefix('#').ok_or_else(|| {
        TaxonomyError::validation("Category color must use #RGB, #RGBA, #RRGGBB, or #RRGGBBAA")
    })?;
    if !matches!(digits.len(), 3 | 4 | 6 | 8)
        || !digits
            .chars()
            .all(|character| character.is_ascii_hexdigit())
    {
        return Err(TaxonomyError::validation(
            "Category color must use #RGB, #RGBA, #RRGGBB, or #RRGGBBAA",
        ));
    }

    let lowercase = digits.to_ascii_lowercase();
    let expanded = if matches!(lowercase.len(), 3 | 4) {
        lowercase
            .chars()
            .flat_map(|character| [character, character])
            .collect::<String>()
    } else {
        lowercase
    };
    Ok(Some(format!("#{expanded}")))
}

#[cfg(test)]
mod tests {
    use super::{normalize_taxonomy_category_color, normalize_taxonomy_category_icon_key};

    #[test]
    fn icon_key_is_bounded_semantic_kebab_case() {
        assert_eq!(
            normalize_taxonomy_category_icon_key("  Message-Square  ")
                .expect("valid token")
                .as_deref(),
            Some("message-square")
        );
        for value in ["message_square", "icon class", "<svg>", "../icon", "a--b"] {
            assert!(normalize_taxonomy_category_icon_key(value).is_err());
        }
    }

    #[test]
    fn color_is_canonical_lowercase_expanded_hex() {
        assert_eq!(
            normalize_taxonomy_category_color(" #F0A ")
                .expect("valid color")
                .as_deref(),
            Some("#ff00aa")
        );
        assert_eq!(
            normalize_taxonomy_category_color("#A1B2C3D4")
                .expect("valid color")
                .as_deref(),
            Some("#a1b2c3d4")
        );
        for value in [
            "red",
            "rgb(1 2 3)",
            "#ggg",
            "#fff;background:url(https://attacker.invalid/x)",
            "#fff;--owned:1",
        ] {
            assert!(normalize_taxonomy_category_color(value).is_err());
        }
    }
}
