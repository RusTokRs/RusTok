//! Owner-only preparation of Category Media assignment generations.
//! Confirmation is separated from the transaction-bound writer.
use rustok_api::{PortActorKind, PortContext, PortErrorKind};
use rustok_events::TaxonomyCategoryMediaDetachedEvent;
use uuid::Uuid;

use crate::{
    SetTaxonomyCategoryPresentationInput, TaxonomyCategoryMediaRetentionPort, TaxonomyError, TaxonomyResult,
    TaxonomyScopeType, TaxonomyTermKind, entities::{taxonomy_category_presentation, taxonomy_term},
};

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
struct Slot {
    media_id: Option<Uuid>,
    assignment_id: Option<Uuid>,
}

impl Slot {
    fn validate(self) -> TaxonomyResult<()> {
        if self.assignment_id.is_some_and(|id| id.is_nil())
            || (self.assignment_id.is_some()
                && self.media_id.is_none_or(|id| id.is_nil()))
        {
            return Err(TaxonomyError::invariant("Invalid Category Media assignment"));
        }
        Ok(())
    }

    fn desired(self, media_id: Option<Uuid>) -> TaxonomyResult<Self> {
        self.validate()?;
        if media_id.is_some_and(|id| id.is_nil()) {
            return Err(TaxonomyError::validation("Category Media reference identity cannot be nil"));
        }
        if media_id == self.media_id {
            // Unchanged legacy slots require the explicit backfill, not an
            // opportunistic retain from an ordinary presentation command.
            if media_id.is_some() && self.assignment_id.is_none() {
                return Err(TaxonomyError::conflict("Category Media assignment requires backfill"));
            }
            return Ok(self);
        }
        Ok(Self { media_id, assignment_id: media_id.map(|_| Uuid::new_v4()) })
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

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
struct Snapshot {
    revision: i64,
    image: Slot,
    cover: Slot,
}

impl Snapshot {
    fn from_row(row: Option<&taxonomy_category_presentation::Model>) -> TaxonomyResult<Self> {
        let Some(row) = row else { return Ok(Self::default()); };
        let value = Self {
            revision: row.revision,
            image: Slot { media_id: row.image_media_id, assignment_id: row.image_assignment_id },
            cover: Slot { media_id: row.cover_media_id, assignment_id: row.cover_assignment_id },
        };
        value.image.validate()?;
        value.cover.validate()?;
        if value.revision <= 0 || (value.image.assignment_id.is_some()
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
                    return Err(TaxonomyError::validation("Legacy Category Media identity is nil"));
                }
                return Ok(Slot { media_id: Some(media_id), assignment_id: Some(Uuid::new_v4()) });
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
            if new != old && new.assignment_id.is_some()
                && (new.assignment_id == self.image.assignment_id
                    || new.assignment_id == self.cover.assignment_id)
            {
                return Err(TaxonomyError::conflict("Category Media assignment identity collision"));
            }
        }
        if next.image.assignment_id.is_some() && next.image.assignment_id == next.cover.assignment_id {
            return Err(TaxonomyError::conflict("Category Media assignment identity collision"));
        }
        Ok(next)
    }

    fn detachments(self, next: Self) -> impl Iterator<Item = TaxonomyCategoryMediaDetachedEvent> {
        [self.image.detached(next.image), self.cover.detached(next.cover)].into_iter().flatten()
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
}

impl PreparedCategoryMediaAssignments {
    pub(crate) async fn prepare(
        owner: &taxonomy_term::Model,
        row: Option<&taxonomy_category_presentation::Model>,
        input: SetTaxonomyCategoryPresentationInput,
        context: PortContext,
        retention: &dyn TaxonomyCategoryMediaRetentionPort,
    ) -> TaxonomyResult<Self> {
        Self::prepare_inner(owner, row, input, context, retention, false).await
    }

    pub(crate) async fn prepare_backfill(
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
        Self::prepare_inner(owner, Some(row), input, context, retention, true).await
    }

    async fn prepare_inner(
        owner: &taxonomy_term::Model,
        row: Option<&taxonomy_category_presentation::Model>,
        input: SetTaxonomyCategoryPresentationInput,
        context: PortContext,
        retention: &dyn TaxonomyCategoryMediaRetentionPort,
        backfill: bool,
    ) -> TaxonomyResult<Self> {
        let tenant_id = owner.tenant_id;
        let term_id = owner.id;
        if owner.kind != TaxonomyTermKind::Category || tenant_id.is_nil() || term_id.is_nil()
            || Uuid::parse_str(&context.tenant_id).ok() != Some(tenant_id)
        {
            return Err(TaxonomyError::forbidden("Category Media tenant or owner identity mismatch"));
        }
        let before = Snapshot::from_row(row)?;
        if row.is_some_and(|row| row.tenant_id != tenant_id || row.term_id != term_id) {
            return Err(TaxonomyError::invariant("Category Media snapshot owner mismatch"));
        }
        if input.expected_revision != Some(before.revision) {
            return Err(TaxonomyError::conflict("Category presentation revision changed"));
        }
        let actor_id = match &context.actor.kind {
            PortActorKind::User => Some(
                Uuid::parse_str(&context.actor.id)
                    .ok()
                    .filter(|id| !id.is_nil())
                    .ok_or_else(|| TaxonomyError::forbidden("Invalid Category Media actor identity"))?,
            ),
            _ => None,
        };
        let after = if backfill {
            before.backfill()?
        } else {
            before.desired(input.image_media_id.map(Into::into), input.cover_media_id.map(Into::into))?
        };
        if before != after && before.revision.checked_add(1).is_none() {
            return Err(TaxonomyError::conflict("Category presentation revision is exhausted"));
        }
        // All candidate identities are allocated before external calls. Each
        // changed nonempty slot is independently retained even for one asset.
        for (old, new) in [(before.image, after.image), (before.cover, after.cover)] {
            if old != new && let (Some(media_id), Some(assignment_id)) = (new.media_id, new.assignment_id) {
                retention.retain_confirmed(context.clone(), media_id.into(), assignment_id)
                     .await.map_err(|error| {
                        if backfill && error.kind == PortErrorKind::NotFound {
                            TaxonomyError::validation("Legacy Category Media asset was not found")
                        } else {
                            TaxonomyError::internal(format!("Category Media retain failed: {}", error.code))
                        }
                    })?;
            }
        }
        // On any error, including an ambiguous Media response, no compensation
        // release is attempted. A future quiescent reconciliation owns that work.
        Ok(Self {
            tenant_id, term_id, scope_type: owner.scope_type,
            scope_value: owner.scope_value.clone(), canonical_key: owner.canonical_key.clone(),
            before, after, input, actor_id, backfill,
        })
    }

    pub(crate) fn verify_current(
        &self,
        owner: &taxonomy_term::Model,
        row: Option<&taxonomy_category_presentation::Model>,
    ) -> TaxonomyResult<()> {
        let tenant_id = owner.tenant_id;
        let term_id = owner.id;
        if owner.kind != TaxonomyTermKind::Category
            || self.scope_type != owner.scope_type || self.scope_value != owner.scope_value
            || self.canonical_key != owner.canonical_key
            || self.tenant_id != tenant_id || self.term_id != term_id
            || row.is_some_and(|row| row.tenant_id != tenant_id || row.term_id != term_id)
            || self.before != Snapshot::from_row(row)?
            || (self.backfill && row.is_none_or(|row| {
                row.icon_key != self.input.icon_key || row.color != self.input.color
            }))
        {
            return Err(TaxonomyError::conflict("Category Media assignment snapshot changed"));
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
        after.image = Slot { media_id: image_media_id, assignment_id: None };
    }
    if before.cover.media_id != cover_media_id {
        after.cover = Slot { media_id: cover_media_id, assignment_id: None };
    }
    if before.detachments(after).next().is_some() {
        return Err(TaxonomyError::conflict("Category Media assignment requires coordinated detachment"));
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::TaxonomyCategoryMediaId;

    fn input(revision: i64, image: Option<Uuid>, cover: Option<Uuid>) -> SetTaxonomyCategoryPresentationInput {
        SetTaxonomyCategoryPresentationInput {
            icon_key: None, color: None,
            image_media_id: image.map(Into::into), cover_media_id: cover.map(Into::into),
            expected_revision: Some(revision),
        }
    }

    #[test]
    fn same_asset_two_slots_and_aba_have_distinct_generations() {
        let asset = Uuid::new_v4();
        let first = Snapshot::default().desired(Some(asset), Some(asset)).unwrap();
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
            revision: 1, image: Slot { media_id: Some(media), assignment_id: None },
            cover: Slot::default(),
        };
        assert!(matches!(before.desired(Some(media), None), Err(TaxonomyError::Conflict(_))));
        let after = before.desired(None, None).unwrap();
        assert_eq!(before.detachments(after).count(), 0);
        assert!(before.desired(Some(Uuid::nil()), None).is_err());
    }

    fn owner(tenant_id: Uuid, id: Uuid) -> taxonomy_term::Model {
        let now = chrono::Utc::now().fixed_offset();
        taxonomy_term::Model {
            id, tenant_id, kind: TaxonomyTermKind::Category,
            scope_type: TaxonomyScopeType::Global, scope_value: String::new(),
            canonical_key: "category".into(), revision: 1,
            created_at: now, updated_at: now,
        }
    }

    struct RecordingRetention {
        calls: std::sync::Mutex<Vec<(Uuid, Uuid)>>,
        fail_on: Option<usize>,
    }

    #[async_trait::async_trait]
    impl TaxonomyCategoryMediaRetentionPort for RecordingRetention {
        async fn retain_confirmed(
            &self, _context: PortContext, media_id: TaxonomyCategoryMediaId, assignment_id: Uuid,
        ) -> Result<(), rustok_api::PortError> {
            let mut calls = self.calls.lock().unwrap();
            calls.push((media_id.into_uuid(), assignment_id));
            if self.fail_on == Some(calls.len()) {
                return Err(rustok_api::PortError::unavailable("media.unavailable", "Unavailable"));
            }
            Ok(())
        }
    }

    #[tokio::test]
    async fn preparation_confirms_each_slot_and_rejects_partial_failure() {
        let owner = owner(Uuid::new_v4(), Uuid::new_v4());
        let asset = Uuid::new_v4();
        let context = PortContext::new(owner.tenant_id.to_string(), rustok_api::PortActor::service("test"), "en", "prepare")
            .with_deadline(std::time::Duration::from_secs(1));
        let retention = RecordingRetention { calls: Default::default(), fail_on: None };
        let prepared = PreparedCategoryMediaAssignments::prepare(
            &owner, None, input(0, Some(asset), Some(asset)), context.clone(), &retention,
        ).await.unwrap();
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
        let failing = RecordingRetention { calls: Default::default(), fail_on: Some(2) };
        assert!(PreparedCategoryMediaAssignments::prepare(
            &owner, None, input(0, Some(asset), Some(asset)), context.clone(), &failing,
        ).await.is_err());
        assert_eq!(failing.calls.lock().unwrap().len(), 2);
        let stale = RecordingRetention { calls: Default::default(), fail_on: None };
        assert!(PreparedCategoryMediaAssignments::prepare(
            &owner, None, input(1, Some(asset), None), context, &stale,
        ).await.is_err());
        assert!(stale.calls.lock().unwrap().is_empty());
    }

    #[test]
    fn exact_snapshot_rejects_changed_generation_at_same_revision() {
        let tenant_id = Uuid::new_v4();
        let term_id = Uuid::new_v4();
        let media_id = Uuid::new_v4();
        let now = chrono::Utc::now().fixed_offset();
        let mut row = taxonomy_category_presentation::Model {
            tenant_id, term_id, icon_key: None, color: None,
            image_media_id: Some(media_id), cover_media_id: None,
            image_assignment_id: Some(Uuid::new_v4()), cover_assignment_id: None,
            revision: 5, created_at: now, updated_at: now,
        };
        let before = Snapshot::from_row(Some(&row)).unwrap();
        let owner = owner(tenant_id, term_id);
        let prepared = PreparedCategoryMediaAssignments {
            tenant_id, term_id, scope_type: owner.scope_type,
            scope_value: owner.scope_value.clone(), canonical_key: owner.canonical_key.clone(),
            before, after: before.desired(None, None).unwrap(),
            input: input(5, None, None), actor_id: None, backfill: false,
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
