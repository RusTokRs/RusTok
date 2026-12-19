//! Owner-only preparation of Category Media assignment generations.
//! Confirmation is separated from the transaction-bound writer.
use rustok_api::{PortActorKind, PortContext, PortErrorKind};
use rustok_events::TaxonomyCategoryMediaDetachedEvent;
use sea_orm::{
    ConnectionTrait, DatabaseConnection, DatabaseTransaction, DbBackend, Statement,
    TransactionTrait,
};
use uuid::Uuid;

use crate::{
    SetTaxonomyCategoryPresentationInput, TaxonomyCategoryMediaRetentionPort, TaxonomyError,
    TaxonomyResult, TaxonomyScopeType, TaxonomyTermKind,
    entities::{taxonomy_category_presentation, taxonomy_term},
};

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, serde::Serialize)]
struct Slot {
    media_id: Option<Uuid>,
    assignment_id: Option<Uuid>,
}

impl Slot {
    fn validate(self) -> TaxonomyResult<()> {
        if self.assignment_id.is_some_and(|id| id.is_nil())
            || (self.assignment_id.is_some() && self.media_id.is_none_or(|id| id.is_nil()))
        {
            return Err(TaxonomyError::invariant(
                "Invalid Category Media assignment",
            ));
        }
        Ok(())
    }

    fn desired(self, media_id: Option<Uuid>) -> TaxonomyResult<Self> {
        self.validate()?;
        if media_id.is_some_and(|id| id.is_nil()) {
            return Err(TaxonomyError::validation(
                "Category Media reference identity cannot be nil",
            ));
        }
        if media_id == self.media_id {
            // Unchanged legacy slots require the explicit backfill, not an
            // opportunistic retain from an ordinary presentation command.
            if media_id.is_some() && self.assignment_id.is_none() {
                return Err(TaxonomyError::conflict(
                    "Category Media assignment requires backfill",
                ));
            }
            return Ok(self);
        }
        Ok(Self {
            media_id,
            assignment_id: media_id.map(|_| Uuid::new_v4()),
        })
    }

    fn detached(self, next: Self) -> Option<TaxonomyCategoryMediaDetachedEvent> {
        if self == next {
            return None;
        }
        Some(TaxonomyCategoryMediaDetachedEvent {
            assignment_id: self.assignment_id?,
            media_id: self.media_id?,
        })
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, serde::Serialize)]
struct Snapshot {
    revision: i64,
    image: Slot,
    cover: Slot,
}

impl Snapshot {
    fn from_row(row: Option<&taxonomy_category_presentation::Model>) -> TaxonomyResult<Self> {
        let Some(row) = row else {
            return Ok(Self::default());
        };
        let value = Self {
            revision: row.revision,
            image: Slot {
                media_id: row.image_media_id,
                assignment_id: row.image_assignment_id,
            },
            cover: Slot {
                media_id: row.cover_media_id,
                assignment_id: row.cover_assignment_id,
            },
        };
        value.image.validate()?;
        value.cover.validate()?;
        if value.revision <= 0
            || (value.image.assignment_id.is_some()
                && value.image.assignment_id == value.cover.assignment_id)
        {
            return Err(TaxonomyError::invariant("Invalid Category Media snapshot"));
        }
        Ok(value)
    }

    fn desired(self, image: Option<Uuid>, cover: Option<Uuid>) -> TaxonomyResult<Self> {
        self.check_generations(Self {
            revision: self.revision,
            image: self.image.desired(image)?,
            cover: self.cover.desired(cover)?,
        })
    }

    fn backfill(self) -> TaxonomyResult<Self> {
        fn protect(slot: Slot) -> TaxonomyResult<Slot> {
            if let Some(media_id) = slot.media_id
                && slot.assignment_id.is_none()
            {
                if media_id.is_nil() {
                    return Err(TaxonomyError::validation(
                        "Legacy Category Media identity is nil",
                    ));
                }
                return Ok(Slot {
                    media_id: Some(media_id),
                    assignment_id: Some(Uuid::new_v4()),
                });
            }
            Ok(slot)
        }
        self.check_generations(Self {
            revision: self.revision,
            image: protect(self.image)?,
            cover: protect(self.cover)?,
        })
    }

    fn check_generations(self, next: Self) -> TaxonomyResult<Self> {
        // UUID collisions must not turn a new generation into an old one.
        for (old, new) in [(self.image, next.image), (self.cover, next.cover)] {
            if new != old
                && new.assignment_id.is_some()
                && (new.assignment_id == self.image.assignment_id
                    || new.assignment_id == self.cover.assignment_id)
            {
                return Err(TaxonomyError::conflict(
                    "Category Media assignment identity collision",
                ));
            }
        }
        if next.image.assignment_id.is_some()
            && next.image.assignment_id == next.cover.assignment_id
        {
            return Err(TaxonomyError::conflict(
                "Category Media assignment identity collision",
            ));
        }
        Ok(next)
    }

    fn detachments(self, next: Self) -> impl Iterator<Item = TaxonomyCategoryMediaDetachedEvent> {
        [
            self.image.detached(next.image),
            self.cover.detached(next.cover),
        ]
        .into_iter()
        .flatten()
    }
}

/// An opaque, non-cloneable preparation. IDs are allocated only by Taxonomy;
/// this value records confirmation, not a committed assignment or authority to
/// release an old hold. It is never part of a transport DTO.
pub struct PreparedCategoryMediaAssignments {
    tenant_id: Uuid,
    term_id: Uuid,
    scope_type: TaxonomyScopeType,
    scope_value: String,
    canonical_key: String,
    before: Snapshot,
    after: Snapshot,
    input: SetTaxonomyCategoryPresentationInput,
    actor_id: Option<Uuid>,
    backfill: bool,
    journal_intent: Option<String>,
    owner_created_at: chrono::DateTime<chrono::FixedOffset>,
}

impl PreparedCategoryMediaAssignments {
    #[cfg(test)]
    pub(crate) async fn prepare(
        owner: &taxonomy_term::Model,
        row: Option<&taxonomy_category_presentation::Model>,
        input: SetTaxonomyCategoryPresentationInput,
        context: PortContext,
        retention: &dyn TaxonomyCategoryMediaRetentionPort,
    ) -> TaxonomyResult<Self> {
        let planned = Self::plan(owner, row, input, &context, false)?;
        planned.confirm(context, retention).await
    }

    pub(crate) async fn prepare_durable(
        db: &DatabaseConnection,
        owner: &taxonomy_term::Model,
        row: Option<&taxonomy_category_presentation::Model>,
        input: SetTaxonomyCategoryPresentationInput,
        context: PortContext,
        retention: &dyn TaxonomyCategoryMediaRetentionPort,
    ) -> TaxonomyResult<Self> {
        let planned = Self::plan(owner, row, input, &context, false)?;
        planned
            .reserve(db, &context)
            .await?
            .confirm(context, retention)
            .await
    }

    pub(crate) async fn prepare_backfill(
        db: &DatabaseConnection,
        owner: &taxonomy_term::Model,
        row: &taxonomy_category_presentation::Model,
        context: PortContext,
        retention: &dyn TaxonomyCategoryMediaRetentionPort,
    ) -> TaxonomyResult<Self> {
        let input = SetTaxonomyCategoryPresentationInput {
            icon_key: row.icon_key.clone(),
            color: row.color.clone(),
            image_media_id: row.image_media_id.map(Into::into),
            cover_media_id: row.cover_media_id.map(Into::into),
            expected_revision: Some(row.revision),
        };
        let planned = Self::plan(owner, Some(row), input, &context, true)?;
        planned
            .reserve(db, &context)
            .await?
            .confirm(context, retention)
            .await
    }

    fn plan(
        owner: &taxonomy_term::Model,
        row: Option<&taxonomy_category_presentation::Model>,
        input: SetTaxonomyCategoryPresentationInput,
        context: &PortContext,
        backfill: bool,
    ) -> TaxonomyResult<Self> {
        let tenant_id = owner.tenant_id;
        let term_id = owner.id;
        if owner.kind != TaxonomyTermKind::Category
            || tenant_id.is_nil()
            || term_id.is_nil()
            || Uuid::parse_str(&context.tenant_id).ok() != Some(tenant_id)
        {
            return Err(TaxonomyError::forbidden(
                "Category Media tenant or owner identity mismatch",
            ));
        }
        let before = Snapshot::from_row(row)?;
        if row.is_some_and(|row| row.tenant_id != tenant_id || row.term_id != term_id) {
            return Err(TaxonomyError::invariant(
                "Category Media snapshot owner mismatch",
            ));
        }
        if input.expected_revision != Some(before.revision) {
            return Err(TaxonomyError::conflict(
                "Category presentation revision changed",
            ));
        }
        let actor_id = match &context.actor.kind {
            PortActorKind::User => Some(
                Uuid::parse_str(&context.actor.id)
                    .ok()
                    .filter(|id| !id.is_nil())
                    .ok_or_else(|| {
                        TaxonomyError::forbidden("Invalid Category Media actor identity")
                    })?,
            ),
            _ => None,
        };
        let after = if backfill {
            before.backfill()?
        } else {
            before.desired(
                input.image_media_id.map(Into::into),
                input.cover_media_id.map(Into::into),
            )?
        };
        if before != after && before.revision.checked_add(1).is_none() {
            return Err(TaxonomyError::conflict(
                "Category presentation revision is exhausted",
            ));
        }
        Ok(Self {
            tenant_id,
            term_id,
            scope_type: owner.scope_type,
            scope_value: owner.scope_value.clone(),
            canonical_key: owner.canonical_key.clone(),
            before,
            after,
            input,
            actor_id,
            backfill,
            journal_intent: None,
            owner_created_at: owner.created_at,
        })
    }

    fn candidates(&self) -> [(i32, Slot, Slot); 2] {
        [
            (0, self.before.image, self.after.image),
            (1, self.before.cover, self.after.cover),
        ]
    }

    /// Store exact candidate identities before the first Media call. The
    /// canonical Category lock serializes journal discovery and reservation.
    /// A different authorized intent has its own candidates; it never adopts
    /// a hold from an ambiguous attempt. No database lock crosses Media I/O.
    async fn reserve(
        mut self,
        db: &DatabaseConnection,
        context: &PortContext,
    ) -> TaxonomyResult<Self> {
        let candidates: Vec<_> = self
            .candidates()
            .into_iter()
            .filter(|(_, old, new)| old != new && new.assignment_id.is_some())
            .collect();
        if candidates.is_empty() {
            return Ok(self);
        }
        if context.actor.id.is_empty() || context.actor.id.len() > 256 {
            return Err(TaxonomyError::validation(
                "Invalid Category Media retain actor identity",
            ));
        }
        // Only stable authorization/intent facts, never trace, bearer tokens,
        // deadlines or claims. Each retry is independently authorized.
        let intent = serde_json::json!({
            "actor": &context.actor,
            "scope_type": self.scope_type,
            "scope_value": &self.scope_value,
            "canonical_key": &self.canonical_key,
            "owner_created_at": self.owner_created_at,
            "before": self.before,
            "input": &self.input,
            "backfill": self.backfill,
        })
        .to_string();
        let txn = db.begin().await?;
        let backend = txn.get_database_backend();
        if backend == DbBackend::Sqlite {
            // SQLite has no SELECT FOR UPDATE. Reserve the writer before
            // reading the owner or journal to avoid check-then-insert races.
            txn.execute_unprepared(
                "UPDATE taxonomy_category_media_retain_attempts SET committed=committed WHERE 1=0",
            )
            .await?;
        }
        crate::category_presentation::lock_category_for_presentation(
            &txn,
            self.tenant_id,
            self.term_id,
        )
        .await?;
        let owner =
            crate::category_presentation::load_category(&txn, self.tenant_id, self.term_id).await?;
        let row = crate::category_presentation::category_presentation_row(
            &txn,
            self.tenant_id,
            self.term_id,
        )
        .await?;
        self.verify_current(&owner, row.as_ref())?;
        let records = txn.query_all_raw(Statement::from_sql_and_values(backend,
            "SELECT assignment_id, slot, media_id, committed FROM taxonomy_category_media_retain_attempts
             WHERE tenant_id=$1 AND term_id=$2 AND presentation_revision=$3 AND intent=$4 AND retired_by IS NULL ORDER BY slot LIMIT 3",
            vec![self.tenant_id.into(), self.term_id.into(), self.before.revision.into(), intent.clone().into()],
        )).await?;
        if records.is_empty() {
            for (slot, _, new) in &candidates {
                let id = new
                    .assignment_id
                    .ok_or_else(|| TaxonomyError::invariant("Missing retain candidate identity"))?;
                let asset = new
                    .media_id
                    .ok_or_else(|| TaxonomyError::invariant("Missing retain candidate asset"))?;
                // Never send a previously committed generation to Media even
                // if a fresh UUID happened to collide with existing history.
                ensure_unused_generation(&txn, id).await?;
                txn.execute_raw(Statement::from_sql_and_values(
                    backend,
                    "INSERT INTO taxonomy_category_media_retain_attempts
                     (assignment_id,tenant_id,term_id,presentation_revision,slot,media_id,intent)
                     VALUES ($1,$2,$3,$4,$5,$6,$7)",
                    vec![
                        id.into(),
                        self.tenant_id.into(),
                        self.term_id.into(),
                        self.before.revision.into(),
                        (*slot).into(),
                        asset.into(),
                        intent.clone().into(),
                    ],
                ))
                .await?;
            }
        } else {
            if records.len() != candidates.len() {
                return Err(TaxonomyError::invariant(
                    "Incomplete Category Media retain journal",
                ));
            }
            for (record, (slot, _, new)) in records.iter().zip(candidates.iter()) {
                let id: Uuid = record.try_get("", "assignment_id")?;
                let asset: Uuid = record.try_get("", "media_id")?;
                if id.is_nil()
                    || record.try_get::<i32>("", "slot")? != *slot
                    || Some(asset) != new.media_id
                    || record.try_get::<bool>("", "committed")?
                {
                    return Err(TaxonomyError::conflict(
                        "Category Media retain attempt cannot be resumed",
                    ));
                }
                ensure_unused_generation(&txn, id).await?;
                match *slot {
                    0 => self.after.image.assignment_id = Some(id),
                    1 => self.after.cover.assignment_id = Some(id),
                    _ => {
                        return Err(TaxonomyError::invariant(
                            "Invalid Category Media retain slot",
                        ));
                    }
                }
            }
            self.before.check_generations(self.after)?;
        }
        txn.commit().await?;
        self.journal_intent = Some(intent);
        Ok(self)
    }

    async fn confirm(
        self,
        context: PortContext,
        retention: &dyn TaxonomyCategoryMediaRetentionPort,
    ) -> TaxonomyResult<Self> {
        for (_, old, new) in self.candidates() {
            if old != new
                && let (Some(media_id), Some(assignment_id)) = (new.media_id, new.assignment_id)
            {
                retention
                    .retain_confirmed(context.clone(), media_id.into(), assignment_id)
                    .await
                    .map_err(|error| {
                        if self.backfill && error.kind == PortErrorKind::NotFound {
                            TaxonomyError::validation("Legacy Category Media asset was not found")
                        } else {
                            TaxonomyError::internal(format!(
                                "Category Media retain failed: {}",
                                error.code
                            ))
                        }
                    })?;
            }
        }
        // Never release on error. A pending candidate may already have a live hold.
        Ok(self)
    }

    /// Complete the exact pending rows inside the presentation/events savepoint.
    /// A failed outer commit also rolls back these completion marks.
    pub(crate) async fn complete_journal_in_tx(
        &self,
        txn: &DatabaseTransaction,
    ) -> TaxonomyResult<()> {
        for (slot, old, new) in self.candidates() {
            if old == new || new.assignment_id.is_none() {
                continue;
            }
            let intent = self.journal_intent.as_ref().ok_or_else(|| {
                TaxonomyError::invariant("Category Media retain candidate has no durable journal")
            })?;
            let result = txn.execute_raw(Statement::from_sql_and_values(txn.get_database_backend(),
                "UPDATE taxonomy_category_media_retain_attempts SET committed=TRUE
                 WHERE assignment_id=$1 AND tenant_id=$2 AND term_id=$3 AND presentation_revision=$4
                   AND slot=$5 AND media_id=$6 AND intent=$7 AND committed=FALSE AND retired_by IS NULL",
                vec![new.assignment_id.into(),self.tenant_id.into(),self.term_id.into(),
                     self.before.revision.into(),slot.into(),new.media_id.into(),intent.clone().into()],
            )).await?;
            if result.rows_affected() != 1 {
                return Err(TaxonomyError::conflict(
                    "Category Media retain journal is no longer pending",
                ));
            }
        }
        Ok(())
    }

    pub(crate) fn verify_current(
        &self,
        owner: &taxonomy_term::Model,
        row: Option<&taxonomy_category_presentation::Model>,
    ) -> TaxonomyResult<()> {
        let tenant_id = owner.tenant_id;
        let term_id = owner.id;
        if owner.kind != TaxonomyTermKind::Category
            || self.scope_type != owner.scope_type
            || self.scope_value != owner.scope_value
            || self.canonical_key != owner.canonical_key
            || self.owner_created_at != owner.created_at
            || self.tenant_id != tenant_id
            || self.term_id != term_id
            || row.is_some_and(|row| row.tenant_id != tenant_id || row.term_id != term_id)
            || self.before != Snapshot::from_row(row)?
            || (self.backfill
                && row.is_none_or(|row| {
                    row.icon_key != self.input.icon_key || row.color != self.input.color
                }))
        {
            return Err(TaxonomyError::conflict(
                "Category Media assignment snapshot changed",
            ));
        }
        Ok(())
    }

    /// Consume the exact admitted input and assignment generations. The
    /// caller must verify the locked owner snapshot before using this value.
    pub(crate) fn into_write(self) -> PreparedCategoryMediaWrite {
        let detachments = self.before.detachments(self.after).collect();
        PreparedCategoryMediaWrite {
            input: self.input,
            image_assignment_id: self.after.image.assignment_id,
            cover_assignment_id: self.after.cover.assignment_id,
            actor_id: self.actor_id,
            detachments,
        }
    }

    /// Owner-internal diagnostics only. No ID is accepted from clients and no
    /// event may be published from this pre-commit preparation.
    pub fn changed_slots(&self) -> usize {
        usize::from(self.before.image != self.after.image)
            + usize::from(self.before.cover != self.after.cover)
    }

    pub fn detached_slots(&self) -> usize {
        self.before.detachments(self.after).count()
    }
}

pub(crate) struct PreparedCategoryMediaWrite {
    pub(crate) input: SetTaxonomyCategoryPresentationInput,
    pub(crate) image_assignment_id: Option<Uuid>,
    pub(crate) cover_assignment_id: Option<Uuid>,
    pub(crate) actor_id: Option<Uuid>,
    pub(crate) detachments: Vec<TaxonomyCategoryMediaDetachedEvent>,
}

async fn ensure_unused_generation(txn: &DatabaseTransaction, id: Uuid) -> TaxonomyResult<()> {
    let backend = txn.get_database_backend();
    let key = match backend {
        DbBackend::Postgres => id.into(),
        DbBackend::Sqlite => id.simple().to_string().into(),
        _ => {
            return Err(TaxonomyError::internal(
                "Category Media retain journal backend unsupported",
            ));
        }
    };
    if txn
        .query_one_raw(Statement::from_sql_and_values(
            backend,
            "SELECT 1 FROM taxonomy_category_media_assignment_ids WHERE assignment_id=$1",
            vec![key],
        ))
        .await?
        .is_some()
    {
        return Err(TaxonomyError::conflict(
            "Category Media generation already committed",
        ));
    }
    Ok(())
}

/// A local journal observation, never authority to release a Media hold.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CategoryMediaRetainState {
    PendingCurrent,
    PendingStale,
    Committed,
    Retired,
    Released,
    InvalidEvidence,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CategoryMediaRetainAttempt {
    pub assignment_id: Uuid,
    pub category_id: Uuid,
    pub media_id: Uuid,
    pub presentation_revision: i64,
    /// 0 is thumbnail, 1 is cover.
    pub slot: i32,
    pub state: CategoryMediaRetainState,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CategoryMediaRetainPage {
    pub attempts: Vec<CategoryMediaRetainAttempt>,
    pub next_after: Option<Uuid>,
}

/// Owner-minted proof that a candidate was retired before it ever committed.
/// Only the Taxonomy service constructs this value; a hold scan cannot mint it.
pub struct RetiredCategoryMediaAssignment {
    tenant_id: Uuid,
    assignment_id: Uuid,
    media_id: Uuid,
}

impl RetiredCategoryMediaAssignment {
    pub fn tenant_id(&self) -> Uuid {
        self.tenant_id
    }
    pub fn assignment_id(&self) -> Uuid {
        self.assignment_id
    }
    pub fn media_id(&self) -> Uuid {
        self.media_id
    }
}

/// Only a deployment-admitted Media authority with permanent generation
/// retirement may implement this contract. Success means exact retirement
/// and confirmed absence, not merely a historical release receipt.
#[async_trait::async_trait]
pub trait TaxonomyCategoryMediaCleanupPort: Send + Sync {
    async fn release_retired_confirmed(
        &self,
        proof: &RetiredCategoryMediaAssignment,
    ) -> Result<(), rustok_api::PortError>;
}

async fn retired_assignment_proof(
    txn: &DatabaseTransaction,
    tenant: Uuid,
    assignment: Uuid,
) -> TaxonomyResult<(RetiredCategoryMediaAssignment, bool)> {
    let backend = txn.get_database_backend();
    let row = txn
        .query_one_raw(Statement::from_sql_and_values(
            backend,
            "SELECT media_id, committed, retired_by, released_by
         FROM taxonomy_category_media_retain_attempts WHERE tenant_id=$1 AND assignment_id=$2",
            vec![tenant.into(), assignment.into()],
        ))
        .await?
        .ok_or_else(|| TaxonomyError::conflict("Category Media retain attempt not found"))?;
    let media_id: Uuid = row.try_get("", "media_id")?;
    let retired: Option<String> = row.try_get("", "retired_by")?;
    let released: Option<String> = row.try_get("", "released_by")?;
    if media_id.is_nil()
        || row.try_get::<bool>("", "committed")?
        || retired.as_ref().is_none_or(|actor| actor.is_empty())
        || released.as_ref().is_some_and(|actor| actor.is_empty())
    {
        return Err(TaxonomyError::conflict(
            "Category Media generation is not retired",
        ));
    }
    // The append-only registry spans both slots and all owner categories,
    // including deleted ones. Absence alone would not authorize release;
    // the durable retired attempt also fences every canonical commit path.
    ensure_unused_generation(txn, assignment).await?;
    if txn
        .query_one_raw(Statement::from_sql_and_values(
            backend,
            "SELECT 1 FROM taxonomy_category_presentations
         WHERE tenant_id=$1 AND (image_assignment_id=$2 OR cover_assignment_id=$2) LIMIT 1",
            vec![tenant.into(), assignment.into()],
        ))
        .await?
        .is_some()
    {
        return Err(TaxonomyError::conflict(
            "Category Media generation is still assigned",
        ));
    }
    Ok((
        RetiredCategoryMediaAssignment {
            tenant_id: tenant,
            assignment_id: assignment,
            media_id,
        },
        released.is_some(),
    ))
}

fn observe_attempt(
    attempt: &CategoryMediaRetainAttempt,
    committed: bool,
    retired: bool,
    intent: &str,
    owner: Option<&taxonomy_term::Model>,
    row: Option<&taxonomy_category_presentation::Model>,
) -> CategoryMediaRetainState {
    use CategoryMediaRetainState::*;
    if attempt.assignment_id.is_nil()
        || attempt.category_id.is_nil()
        || attempt.media_id.is_nil()
        || attempt.presentation_revision < 0
        || !matches!(attempt.slot, 0 | 1)
    {
        return InvalidEvidence;
    }
    let Ok(intent) = serde_json::from_str::<serde_json::Value>(intent) else {
        return InvalidEvidence;
    };
    let Some(before) = intent.get("before") else {
        return InvalidEvidence;
    };
    if before.get("revision").and_then(serde_json::Value::as_i64)
        != Some(attempt.presentation_revision)
        || intent.get("actor").is_none()
        || intent
            .get("backfill")
            .and_then(serde_json::Value::as_bool)
            .is_none()
        || intent.get("input").is_none()
        || intent.get("scope_type").is_none()
        || intent
            .get("scope_value")
            .and_then(serde_json::Value::as_str)
            .is_none()
        || intent
            .get("canonical_key")
            .and_then(serde_json::Value::as_str)
            .is_none()
        || intent
            .get("owner_created_at")
            .and_then(serde_json::Value::as_str)
            .is_none()
    {
        return InvalidEvidence;
    }
    // A committed mark is historical evidence even after the category or
    // assignment disappears. It says nothing about the current Media hold.
    if committed && retired {
        return InvalidEvidence;
    }
    if retired {
        return Retired;
    }
    if committed {
        return Committed;
    }
    let Some(owner) = owner else {
        return PendingStale;
    };
    if owner.kind != TaxonomyTermKind::Category
        || intent.get("scope_type") != Some(&serde_json::json!(owner.scope_type))
        || intent.get("scope_value") != Some(&serde_json::json!(&owner.scope_value))
        || intent.get("canonical_key") != Some(&serde_json::json!(&owner.canonical_key))
        || intent.get("owner_created_at") != Some(&serde_json::json!(owner.created_at))
    {
        return PendingStale;
    }
    let Ok(current) = Snapshot::from_row(row) else {
        return InvalidEvidence;
    };
    let Ok(current_json) = serde_json::to_value(current) else {
        return InvalidEvidence;
    };
    if *before != current_json {
        return PendingStale;
    }
    PendingCurrent
}

/// Retirement of an absent Category must not race an insertion or another
/// recovery. Existing Categories use the ordinary owner lock; only the
/// missing-owner path takes a nonwaiting relation fence on PostgreSQL.
async fn lock_retain_retirement_owner(
    txn: &DatabaseTransaction,
    tenant: Uuid,
    term: Uuid,
) -> TaxonomyResult<()> {
    match crate::category_presentation::lock_category_for_presentation(txn, tenant, term).await {
        Ok(()) => return Ok(()),
        Err(TaxonomyError::TermNotFound(id)) if id == term => {}
        Err(error) => return Err(error),
    }
    let backend = txn.get_database_backend();
    match backend {
        DbBackend::Postgres => {
            // Refuse stale snapshots and filtered owner evidence. The lock
            // conflicts with term writers and other missing-owner recoveries.
            txn.execute_unprepared("LOCK TABLE taxonomy_terms IN SHARE ROW EXCLUSIVE MODE NOWAIT")
                .await?;
            let admission = txn.query_one_raw(Statement::from_string(backend,
                "SELECT current_setting('transaction_isolation') = 'read committed'
                    AND NOT row_security_active('taxonomy_terms'::regclass)
                    AND NOT row_security_active('taxonomy_category_media_retain_attempts'::regclass)
                    AND NOT row_security_active('taxonomy_category_media_assignment_ids'::regclass)
                    AND NOT row_security_active('taxonomy_category_presentations'::regclass) AS admitted".to_owned(),
            )).await?.ok_or_else(|| TaxonomyError::invariant("Missing Category recovery admission"))?;
            if !admission.try_get::<bool>("", "admitted")? {
                return Err(TaxonomyError::conflict(
                    "Missing Category recovery requires complete read-committed owner visibility",
                ));
            }
        }
        // The caller has already reserved the SQLite writer before any read.
        DbBackend::Sqlite => {}
        _ => {
            return Err(TaxonomyError::internal(
                "Category Media retain retirement backend unsupported",
            ));
        }
    }
    // Check by global term identity, not just the requested tenant/kind.
    // A replacement, foreign owner, or non-Category row is not absence.
    if txn
        .query_one_raw(Statement::from_sql_and_values(
            backend,
            "SELECT 1 FROM taxonomy_terms WHERE id=$1",
            vec![term.into()],
        ))
        .await?
        .is_some()
    {
        return Err(TaxonomyError::conflict(
            "Missing Category recovery owner changed",
        ));
    }
    Ok(())
}

impl crate::TaxonomyService {
    /// Release an exact never-committed retired generation. A local retirement
    /// is monotonic, so no SQL lock is held across Media I/O. A crash before
    /// recording success replays the same fenced Media operation.
    pub async fn cleanup_retired_category_media_assignment(
        &self,
        tenant: Uuid,
        security: &rustok_core::SecurityContext,
        context: &PortContext,
        assignment: Uuid,
        media: &dyn TaxonomyCategoryMediaCleanupPort,
    ) -> TaxonomyResult<()> {
        use rustok_api::{Action, Resource};
        use rustok_core::PermissionScope;
        if security.get_scope(Resource::Taxonomy, Action::Update) != PermissionScope::All
            || tenant.is_nil()
            || Uuid::parse_str(&context.tenant_id).ok() != Some(tenant)
        {
            return Err(TaxonomyError::forbidden(
                "Category Media cleanup requires tenant-wide update authority",
            ));
        }
        if assignment.is_nil()
            || context.actor.id.is_empty()
            || context.actor.id.len() > 256
            || (matches!(&context.actor.kind, PortActorKind::User)
                && Uuid::parse_str(&context.actor.id)
                    .ok()
                    .is_none_or(|id| id.is_nil()))
        {
            return Err(TaxonomyError::validation(
                "Invalid Category Media cleanup identity",
            ));
        }
        let operator = serde_json::to_string(&context.actor)
            .map_err(|_| TaxonomyError::invariant("Invalid Category Media cleanup actor"))?;
        let txn = self.database().begin().await?;
        let (proof, already_released) = retired_assignment_proof(&txn, tenant, assignment).await?;
        txn.commit().await?;
        if already_released {
            // Historical evidence only; the deployment must not switch or
            // restore Media authority without a separate reconciliation.
            return Ok(());
        }
        media
            .release_retired_confirmed(&proof)
            .await
            .map_err(|error| {
                TaxonomyError::internal(format!("Category Media cleanup failed: {}", error.code))
            })?;

        let txn = self.database().begin().await?;
        if txn.get_database_backend() == DbBackend::Sqlite {
            txn.execute_unprepared(
                "UPDATE taxonomy_category_media_retain_attempts SET committed=committed WHERE 1=0",
            )
            .await?;
        }
        let (current, released) = retired_assignment_proof(&txn, tenant, assignment).await?;
        if current.media_id != proof.media_id {
            return Err(TaxonomyError::conflict(
                "Category Media cleanup identity changed",
            ));
        }
        if !released {
            let updated = txn
                .execute_raw(Statement::from_sql_and_values(
                    txn.get_database_backend(),
                    "UPDATE taxonomy_category_media_retain_attempts SET released_by=$1
                 WHERE tenant_id=$2 AND assignment_id=$3 AND media_id=$4 AND committed=FALSE
                   AND retired_by IS NOT NULL AND released_by IS NULL",
                    vec![
                        operator.into(),
                        tenant.into(),
                        assignment.into(),
                        proof.media_id.into(),
                    ],
                ))
                .await?;
            if updated.rows_affected() != 1 {
                // Another exact cleanup may have confirmed first.
                let (current, released) =
                    retired_assignment_proof(&txn, tenant, assignment).await?;
                if current.media_id != proof.media_id || !released {
                    return Err(TaxonomyError::conflict(
                        "Category Media cleanup state changed",
                    ));
                }
            }
        }
        txn.commit().await?;
        Ok(())
    }

    /// Explicitly retire a pending intent's entire candidate group, preserving
    /// all hold evidence. The caller admits tenant/module policy and supplies
    /// trusted current operator context. This does NOT release or prove absence
    /// of a hold, nor does it automatically retry the original command.
    ///
    /// A replay of the same retired assignment is harmless and cannot retire
    /// a successor. Missing Categories use a fenced absence check rather than
    /// treating a failed owner lookup as permission to release anything.
    pub async fn retire_category_media_retain_attempt(
        &self,
        tenant: Uuid,
        security: &rustok_core::SecurityContext,
        context: &PortContext,
        assignment_id: Uuid,
    ) -> TaxonomyResult<()> {
        use rustok_api::{Action, Resource};
        use rustok_core::PermissionScope;

        if security.get_scope(Resource::Taxonomy, Action::Update) != PermissionScope::All
            || tenant.is_nil()
            || Uuid::parse_str(&context.tenant_id).ok() != Some(tenant)
        {
            return Err(TaxonomyError::forbidden(
                "Category Media retain retirement requires tenant-wide update authority",
            ));
        }
        if assignment_id.is_nil()
            || context.actor.id.is_empty()
            || context.actor.id.len() > 256
            || (matches!(&context.actor.kind, PortActorKind::User)
                && Uuid::parse_str(&context.actor.id)
                    .ok()
                    .is_none_or(|id| id.is_nil()))
        {
            return Err(TaxonomyError::validation(
                "Invalid Category Media retain retirement identity",
            ));
        }
        let operator = serde_json::to_string(&context.actor)
            .map_err(|_| TaxonomyError::invariant("Invalid Category Media retirement actor"))?;
        let txn = self.database().begin().await?;
        let backend = txn.get_database_backend();
        if backend == DbBackend::Sqlite {
            txn.execute_unprepared(
                "UPDATE taxonomy_category_media_retain_attempts SET committed=committed WHERE 1=0",
            )
            .await?;
        }
        let target_sql = "SELECT term_id, presentation_revision, intent, committed, retired_by
            FROM taxonomy_category_media_retain_attempts WHERE tenant_id=$1 AND assignment_id=$2";
        let target_values = vec![tenant.into(), assignment_id.into()];
        let target = txn
            .query_one_raw(Statement::from_sql_and_values(
                backend,
                target_sql,
                target_values.clone(),
            ))
            .await?
            .ok_or_else(|| TaxonomyError::conflict("Category Media retain attempt not found"))?;
        let term_id: Uuid = target.try_get("", "term_id")?;
        if term_id.is_nil() {
            return Err(TaxonomyError::invariant(
                "Invalid Category Media retain owner identity",
            ));
        }
        // All reservations and publication take the same owner lock. For a
        // deleted owner, fence recreation and competing missing-owner recovery.
        // Reload the selected generation after admission.
        lock_retain_retirement_owner(&txn, tenant, term_id).await?;
        let target = txn
            .query_one_raw(Statement::from_sql_and_values(
                backend,
                target_sql,
                target_values,
            ))
            .await?
            .ok_or_else(|| TaxonomyError::conflict("Category Media retain attempt not found"))?;
        if target.try_get::<Uuid>("", "term_id")? != term_id
            || target.try_get::<bool>("", "committed")?
        {
            return Err(TaxonomyError::conflict(
                "Category Media retain attempt already committed or changed",
            ));
        }
        if target
            .try_get::<Option<String>>("", "retired_by")?
            .is_some()
        {
            txn.commit().await?;
            return Ok(());
        }
        let revision: i64 = target.try_get("", "presentation_revision")?;
        let intent: String = target.try_get("", "intent")?;
        let group = txn
            .query_all_raw(Statement::from_sql_and_values(
                backend,
                "SELECT assignment_id, slot, committed FROM taxonomy_category_media_retain_attempts
             WHERE tenant_id=$1 AND term_id=$2 AND presentation_revision=$3 AND intent=$4
               AND retired_by IS NULL ORDER BY slot LIMIT 3",
                vec![
                    tenant.into(),
                    term_id.into(),
                    revision.into(),
                    intent.clone().into(),
                ],
            ))
            .await?;
        let mut ids = Vec::with_capacity(group.len());
        let mut slots = std::collections::BTreeSet::new();
        for row in group {
            let id: Uuid = row.try_get("", "assignment_id")?;
            let slot: i32 = row.try_get("", "slot")?;
            if id.is_nil()
                || !matches!(slot, 0 | 1)
                || !slots.insert(slot)
                || row.try_get::<bool>("", "committed")?
            {
                return Err(TaxonomyError::conflict(
                    "Invalid or committed Category Media retain group",
                ));
            }
            ensure_unused_generation(&txn, id).await?;
            if txn
                .query_one_raw(Statement::from_sql_and_values(
                    backend,
                    "SELECT 1 FROM taxonomy_category_presentations
                 WHERE tenant_id=$1 AND (image_assignment_id=$2 OR cover_assignment_id=$2) LIMIT 1",
                    vec![tenant.into(), id.into()],
                ))
                .await?
                .is_some()
            {
                return Err(TaxonomyError::conflict(
                    "Category Media retain group is still assigned",
                ));
            }
            ids.push(id);
        }
        if !ids.contains(&assignment_id) {
            return Err(TaxonomyError::conflict(
                "Category Media retain group changed",
            ));
        }
        for id in ids {
            let result = txn
                .execute_raw(Statement::from_sql_and_values(
                    backend,
                    "UPDATE taxonomy_category_media_retain_attempts SET retired_by=$1
                 WHERE tenant_id=$2 AND assignment_id=$3 AND term_id=$4 AND presentation_revision=$5
                   AND intent=$6 AND committed=FALSE AND retired_by IS NULL",
                    vec![
                        operator.clone().into(),
                        tenant.into(),
                        id.into(),
                        term_id.into(),
                        revision.into(),
                        intent.clone().into(),
                    ],
                ))
                .await?;
            if result.rows_affected() != 1 {
                return Err(TaxonomyError::conflict(
                    "Category Media retain group changed",
                ));
            }
        }
        txn.commit().await?;
        Ok(())
    }

    /// Bounded local inventory for an admitted tenant-wide operator. No intent,
    /// actor or request payload is returned. A page is observational, not a
    /// transaction fence; concurrent writers can change its classification.
    pub async fn list_category_media_retain_attempts(
        &self,
        tenant: Uuid,
        security: &rustok_core::SecurityContext,
        context: &PortContext,
        after: Option<Uuid>,
        limit: u16,
    ) -> TaxonomyResult<CategoryMediaRetainPage> {
        use rustok_api::{Action, Resource};
        use rustok_core::PermissionScope;
        use sea_orm::{ColumnTrait, EntityTrait, QueryFilter};
        use std::collections::{BTreeMap, BTreeSet};

        if security.get_scope(Resource::Taxonomy, Action::Read) != PermissionScope::All
            || tenant.is_nil()
            || Uuid::parse_str(&context.tenant_id).ok() != Some(tenant)
        {
            return Err(TaxonomyError::forbidden(
                "Category Media retain inventory requires tenant-wide read authority",
            ));
        }
        if limit == 0 || limit > crate::MAX_CATEGORY_MEDIA_AUDIT_PAGE {
            return Err(TaxonomyError::validation(
                "Invalid Category Media retain inventory limit",
            ));
        }
        let db = self.database();
        let backend = db.get_database_backend();
        let (sql, values) = match after {
            Some(id) => (
                "SELECT assignment_id, term_id, media_id, presentation_revision, slot, intent, committed, retired_by, released_by
                 FROM taxonomy_category_media_retain_attempts WHERE tenant_id=$1 AND assignment_id>$2
                 ORDER BY assignment_id LIMIT $3",
                vec![tenant.into(), id.into(), (i64::from(limit) + 1).into()],
            ),
            None => (
                "SELECT assignment_id, term_id, media_id, presentation_revision, slot, intent, committed, retired_by, released_by
                 FROM taxonomy_category_media_retain_attempts WHERE tenant_id=$1
                 ORDER BY assignment_id LIMIT $2",
                vec![tenant.into(), (i64::from(limit) + 1).into()],
            ),
        };
        let mut records = db
            .query_all_raw(Statement::from_sql_and_values(backend, sql, values))
            .await?;
        let more = records.len() > usize::from(limit);
        records.truncate(usize::from(limit));
        let ids = records
            .iter()
            .map(|r| r.try_get::<Uuid>("", "term_id"))
            .collect::<Result<BTreeSet<_>, _>>()?;
        if ids.is_empty() {
            return Ok(CategoryMediaRetainPage {
                attempts: Vec::new(),
                next_after: None,
            });
        }
        let owners: BTreeMap<_, _> = taxonomy_term::Entity::find()
            .filter(taxonomy_term::Column::TenantId.eq(tenant))
            .filter(taxonomy_term::Column::Id.is_in(ids.iter().copied()))
            .all(db)
            .await?
            .into_iter()
            .map(|owner| (owner.id, owner))
            .collect();
        let presentations: BTreeMap<_, _> = taxonomy_category_presentation::Entity::find()
            .filter(taxonomy_category_presentation::Column::TenantId.eq(tenant))
            .filter(taxonomy_category_presentation::Column::TermId.is_in(ids.iter().copied()))
            .all(db)
            .await?
            .into_iter()
            .map(|row| (row.term_id, row))
            .collect();
        let mut attempts = Vec::with_capacity(records.len());
        for record in records {
            let mut attempt = CategoryMediaRetainAttempt {
                assignment_id: record.try_get("", "assignment_id")?,
                category_id: record.try_get("", "term_id")?,
                media_id: record.try_get("", "media_id")?,
                presentation_revision: record.try_get("", "presentation_revision")?,
                slot: record.try_get("", "slot")?,
                state: CategoryMediaRetainState::InvalidEvidence,
            };
            let intent: String = record.try_get("", "intent")?;
            attempt.state = observe_attempt(
                &attempt,
                record.try_get("", "committed")?,
                record
                    .try_get::<Option<String>>("", "retired_by")?
                    .is_some(),
                &intent,
                owners.get(&attempt.category_id),
                presentations.get(&attempt.category_id),
            );
            if record
                .try_get::<Option<String>>("", "released_by")?
                .is_some()
            {
                attempt.state = if attempt.state == CategoryMediaRetainState::Retired {
                    CategoryMediaRetainState::Released
                } else {
                    CategoryMediaRetainState::InvalidEvidence
                };
            }
            attempts.push(attempt);
        }
        let next_after = if more {
            attempts.last().map(|a| a.assignment_id)
        } else {
            None
        };
        Ok(CategoryMediaRetainPage {
            attempts,
            next_after,
        })
    }
}

/// Capture only real protected generations. Legacy assets have no hold
/// identity and cannot produce a release fact.
pub(crate) fn category_delete_detachments(
    row: &taxonomy_category_presentation::Model,
) -> TaxonomyResult<Vec<TaxonomyCategoryMediaDetachedEvent>> {
    let before = Snapshot::from_row(Some(row))?;
    Ok(before.detachments(Snapshot::default()).collect())
}

/// Existing callers remain fenced until the coordinated writer is active.
pub(crate) fn ensure_legacy_change_allowed(
    row: &taxonomy_category_presentation::Model,
    image_media_id: Option<Uuid>,
    cover_media_id: Option<Uuid>,
) -> TaxonomyResult<()> {
    let before = Snapshot::from_row(Some(row))?;
    let mut after = before;
    if before.image.media_id != image_media_id {
        after.image = Slot {
            media_id: image_media_id,
            assignment_id: None,
        };
    }
    if before.cover.media_id != cover_media_id {
        after.cover = Slot {
            media_id: cover_media_id,
            assignment_id: None,
        };
    }
    if before.detachments(after).next().is_some() {
        return Err(TaxonomyError::conflict(
            "Category Media assignment requires coordinated detachment",
        ));
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::TaxonomyCategoryMediaId;

    fn input(
        revision: i64,
        image: Option<Uuid>,
        cover: Option<Uuid>,
    ) -> SetTaxonomyCategoryPresentationInput {
        SetTaxonomyCategoryPresentationInput {
            icon_key: None,
            color: None,
            image_media_id: image.map(Into::into),
            cover_media_id: cover.map(Into::into),
            expected_revision: Some(revision),
        }
    }

    #[test]
    fn retain_inventory_distinguishes_current_stale_and_historical_attempts() {
        use CategoryMediaRetainState::*;
        let mut owner = owner(Uuid::new_v4(), Uuid::new_v4());
        let asset = Uuid::new_v4();
        let attempt = CategoryMediaRetainAttempt {
            assignment_id: Uuid::new_v4(),
            category_id: owner.id,
            media_id: asset,
            presentation_revision: 0,
            slot: 0,
            state: InvalidEvidence,
        };
        let intent = serde_json::json!({
            "actor": rustok_api::PortActor::service("test"),
            "scope_type": owner.scope_type,
            "scope_value": &owner.scope_value,
            "canonical_key": &owner.canonical_key,
            "owner_created_at": owner.created_at,
            "before": Snapshot::default(),
            "input": input(0, Some(asset), None),
            "backfill": false,
        })
        .to_string();
        assert_eq!(
            observe_attempt(&attempt, false, false, &intent, Some(&owner), None),
            PendingCurrent
        );
        assert_eq!(
            observe_attempt(&attempt, false, false, &intent, None, None),
            PendingStale
        );
        assert_eq!(
            observe_attempt(&attempt, true, false, &intent, None, None),
            Committed
        );
        assert_eq!(
            observe_attempt(&attempt, false, true, &intent, None, None),
            Retired
        );
        assert_eq!(
            observe_attempt(&attempt, true, true, &intent, None, None),
            InvalidEvidence
        );
        owner.canonical_key = "other".into();
        assert_eq!(
            observe_attempt(&attempt, false, false, &intent, Some(&owner), None),
            PendingStale
        );
        assert_eq!(
            observe_attempt(&attempt, false, false, "{}", Some(&owner), None),
            InvalidEvidence
        );
    }

    #[test]
    fn same_asset_two_slots_and_aba_have_distinct_generations() {
        let asset = Uuid::new_v4();
        let first = Snapshot::default()
            .desired(Some(asset), Some(asset))
            .unwrap();
        assert_ne!(first.image.assignment_id, first.cover.assignment_id);
        assert_eq!(first.desired(Some(asset), Some(asset)).unwrap(), first);
        let replacement = first.desired(Some(Uuid::new_v4()), Some(asset)).unwrap();
        let removed: Vec<_> = first.detachments(replacement).collect();
        assert_eq!(removed.len(), 1);
        assert_eq!(Some(removed[0].assignment_id), first.image.assignment_id);
        assert_eq!(removed[0].media_id, asset);
        let restored = replacement.desired(Some(asset), Some(asset)).unwrap();
        assert_ne!(restored.image.assignment_id, first.image.assignment_id);
        assert_eq!(restored.cover, first.cover);
        let cleared = restored.desired(None, None).unwrap();
        assert_eq!(restored.detachments(cleared).count(), 2);
        assert_eq!(cleared.image, Slot::default());
        assert_eq!(cleared.cover, Slot::default());
    }

    #[test]
    fn legacy_unchanged_requires_backfill_but_clear_has_no_detachment() {
        let media = Uuid::new_v4();
        let before = Snapshot {
            revision: 1,
            image: Slot {
                media_id: Some(media),
                assignment_id: None,
            },
            cover: Slot::default(),
        };
        assert!(matches!(
            before.desired(Some(media), None),
            Err(TaxonomyError::Conflict(_))
        ));
        let after = before.desired(None, None).unwrap();
        assert_eq!(before.detachments(after).count(), 0);
        assert!(before.desired(Some(Uuid::nil()), None).is_err());
    }

    fn owner(tenant_id: Uuid, id: Uuid) -> taxonomy_term::Model {
        let now = chrono::Utc::now().fixed_offset();
        taxonomy_term::Model {
            id,
            tenant_id,
            kind: TaxonomyTermKind::Category,
            scope_type: TaxonomyScopeType::Global,
            scope_value: String::new(),
            canonical_key: "category".into(),
            revision: 1,
            created_at: now,
            updated_at: now,
        }
    }

    struct RecordingRetention {
        calls: std::sync::Mutex<Vec<(Uuid, Uuid)>>,
        fail_on: Option<usize>,
    }

    #[async_trait::async_trait]
    impl TaxonomyCategoryMediaRetentionPort for RecordingRetention {
        async fn retain_confirmed(
            &self,
            _context: PortContext,
            media_id: TaxonomyCategoryMediaId,
            assignment_id: Uuid,
        ) -> Result<(), rustok_api::PortError> {
            let mut calls = self.calls.lock().unwrap();
            calls.push((media_id.into_uuid(), assignment_id));
            if self.fail_on == Some(calls.len()) {
                return Err(rustok_api::PortError::unavailable(
                    "media.unavailable",
                    "Unavailable",
                ));
            }
            Ok(())
        }
    }

    #[tokio::test]
    async fn preparation_confirms_each_slot_and_rejects_partial_failure() {
        let owner = owner(Uuid::new_v4(), Uuid::new_v4());
        let asset = Uuid::new_v4();
        let context = PortContext::new(
            owner.tenant_id.to_string(),
            rustok_api::PortActor::service("test"),
            "en",
            "prepare",
        )
        .with_deadline(std::time::Duration::from_secs(1));
        let retention = RecordingRetention {
            calls: Default::default(),
            fail_on: None,
        };
        let prepared = PreparedCategoryMediaAssignments::prepare(
            &owner,
            None,
            input(0, Some(asset), Some(asset)),
            context.clone(),
            &retention,
        )
        .await
        .unwrap();
        assert_eq!(prepared.changed_slots(), 2);
        assert_eq!(prepared.detached_slots(), 0);
        let calls = retention.calls.lock().unwrap().clone();
        assert_eq!(calls.len(), 2);
        assert_eq!(calls[0].0, asset);
        assert_eq!(calls[1].0, asset);
        assert_ne!(calls[0].1, calls[1].1);
        let write = prepared.into_write();
        assert_eq!(write.input, input(0, Some(asset), Some(asset)));
        assert_eq!(write.image_assignment_id, Some(calls[0].1));
        assert_eq!(write.cover_assignment_id, Some(calls[1].1));
        assert!(write.detachments.is_empty());
        let failing = RecordingRetention {
            calls: Default::default(),
            fail_on: Some(2),
        };
        assert!(
            PreparedCategoryMediaAssignments::prepare(
                &owner,
                None,
                input(0, Some(asset), Some(asset)),
                context.clone(),
                &failing,
            )
            .await
            .is_err()
        );
        assert_eq!(failing.calls.lock().unwrap().len(), 2);
        let stale = RecordingRetention {
            calls: Default::default(),
            fail_on: None,
        };
        assert!(
            PreparedCategoryMediaAssignments::prepare(
                &owner,
                None,
                input(1, Some(asset), None),
                context,
                &stale,
            )
            .await
            .is_err()
        );
        assert!(stale.calls.lock().unwrap().is_empty());
    }

    #[test]
    fn exact_snapshot_rejects_changed_generation_at_same_revision() {
        let tenant_id = Uuid::new_v4();
        let term_id = Uuid::new_v4();
        let media_id = Uuid::new_v4();
        let now = chrono::Utc::now().fixed_offset();
        let mut row = taxonomy_category_presentation::Model {
            tenant_id,
            term_id,
            icon_key: None,
            color: None,
            image_media_id: Some(media_id),
            cover_media_id: None,
            image_assignment_id: Some(Uuid::new_v4()),
            cover_assignment_id: None,
            revision: 5,
            created_at: now,
            updated_at: now,
        };
        let before = Snapshot::from_row(Some(&row)).unwrap();
        let owner = owner(tenant_id, term_id);
        let prepared = PreparedCategoryMediaAssignments {
            tenant_id,
            term_id,
            scope_type: owner.scope_type,
            scope_value: owner.scope_value.clone(),
            canonical_key: owner.canonical_key.clone(),
            before,
            after: before.desired(None, None).unwrap(),
            input: input(5, None, None),
            actor_id: None,
            backfill: false,
            journal_intent: None,
            owner_created_at: owner.created_at,
        };
        assert!(prepared.verify_current(&owner, Some(&row)).is_ok());
        let mut changed_owner = owner.clone();
        changed_owner.tenant_id = Uuid::new_v4();
        assert!(prepared.verify_current(&changed_owner, Some(&row)).is_err());
        changed_owner = owner.clone();
        changed_owner.canonical_key = "other".into();
        assert!(prepared.verify_current(&changed_owner, Some(&row)).is_err());
        row.image_assignment_id = Some(Uuid::new_v4());
        assert!(prepared.verify_current(&owner, Some(&row)).is_err());
    }
}
