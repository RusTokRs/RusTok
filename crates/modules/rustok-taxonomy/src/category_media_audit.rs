//! Read-only, bounded reconciliation. Observations are never release authority.
use std::collections::{BTreeMap, BTreeSet};

use async_trait::async_trait;
use rustok_api::{Action, PortContext, PortError, Resource};
use rustok_core::{PermissionScope, SecurityContext};
use sea_orm::{ColumnTrait, Condition, EntityTrait, QueryFilter, QueryOrder, QuerySelect};
use uuid::Uuid;

use crate::{
    TaxonomyError, TaxonomyResult, TaxonomyService,
    category_media_assignments::category_delete_detachments,
    entities::taxonomy_category_presentation,
};

pub const MAX_CATEGORY_MEDIA_AUDIT_PAGE: u16 = 50;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct CategoryMediaHold {
    pub tenant_id: Uuid,
    pub assignment_id: Uuid,
    pub media_id: Uuid,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CategoryMediaHoldPage {
    pub holds: Vec<CategoryMediaHold>,
    pub next_after: Option<Uuid>,
    pub has_more: bool,
}

/// The deployment adapter must bind this read-only capability to the very
/// same Media authority as retention and committed-detachment delivery.
#[async_trait]
pub trait TaxonomyCategoryMediaAuditPort: Send + Sync {
    async fn lookup(
        &self,
        context: PortContext,
        ids: Vec<Uuid>,
    ) -> Result<Vec<CategoryMediaHold>, PortError>;
    async fn list(
        &self,
        context: PortContext,
        after: Option<Uuid>,
        limit: u16,
    ) -> Result<CategoryMediaHoldPage, PortError>;
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CategoryMediaAuditCursor {
    Categories(Option<Uuid>),
    Holds(Option<Uuid>),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CategoryMediaAuditIssueKind {
    LegacyUnprotected,
    MissingHold,
    MismatchedHold,
    DuplicateAssignment,
    OrphanCandidate,
    InvalidLocalSlot,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CategoryMediaAuditIssue {
    pub kind: CategoryMediaAuditIssueKind,
    pub category_id: Option<Uuid>,
    pub assignment_id: Option<Uuid>,
    pub media_id: Option<Uuid>,
    pub observed_media_id: Option<Uuid>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CategoryMediaAuditPage {
    pub issues: Vec<CategoryMediaAuditIssue>,
    pub examined: usize,
    /// None means this direction is exhausted. Start the other direction
    /// independently; neither scan represents a distributed snapshot.
    pub next: Option<CategoryMediaAuditCursor>,
}

type Row = taxonomy_category_presentation::Model;
use taxonomy_category_presentation::Column as C;

fn slots(row: &Row) -> [(Option<Uuid>, Option<Uuid>); 2] {
    [
        (row.image_assignment_id, row.image_media_id),
        (row.cover_assignment_id, row.cover_media_id),
    ]
}

fn issue(
    kind: CategoryMediaAuditIssueKind,
    category_id: Option<Uuid>,
    assignment_id: Option<Uuid>,
    media_id: Option<Uuid>,
    observed_media_id: Option<Uuid>,
) -> CategoryMediaAuditIssue {
    CategoryMediaAuditIssue {
        kind,
        category_id,
        assignment_id,
        media_id,
        observed_media_id,
    }
}

fn validate_hold(hold: &CategoryMediaHold, tenant: Uuid) -> TaxonomyResult<()> {
    if hold.tenant_id != tenant || hold.assignment_id.is_nil() || hold.media_id.is_nil() {
        return Err(TaxonomyError::invariant(
            "Invalid Category Media audit hold",
        ));
    }
    Ok(())
}

fn checked_lookup(
    tenant: Uuid,
    ids: &BTreeSet<Uuid>,
    holds: Vec<CategoryMediaHold>,
) -> TaxonomyResult<BTreeMap<Uuid, CategoryMediaHold>> {
    let mut result = BTreeMap::new();
    for hold in holds {
        validate_hold(&hold, tenant)?;
        if !ids.contains(&hold.assignment_id) || result.insert(hold.assignment_id, hold).is_some() {
            return Err(TaxonomyError::invariant(
                "Unexpected or duplicate Category Media lookup hold",
            ));
        }
    }
    Ok(result)
}

fn checked_page(
    tenant: Uuid,
    after: Option<Uuid>,
    limit: u16,
    page: &CategoryMediaHoldPage,
) -> TaxonomyResult<()> {
    if page.holds.len() > usize::from(limit)
        || (page.has_more && page.holds.len() != usize::from(limit))
        || page.next_after != page.holds.last().map(|hold| hold.assignment_id)
        || page
            .holds
            .windows(2)
            .any(|pair| pair[0].assignment_id >= pair[1].assignment_id)
    {
        return Err(TaxonomyError::invariant(
            "Invalid Category Media audit page",
        ));
    }
    for hold in &page.holds {
        validate_hold(hold, tenant)?;
        if after.is_some_and(|id| hold.assignment_id <= id) {
            return Err(TaxonomyError::invariant(
                "Category Media audit cursor did not advance",
            ));
        }
    }
    Ok(())
}

fn media_error(error: PortError) -> TaxonomyError {
    TaxonomyError::internal(format!("Category Media audit unavailable: {}", error.code))
}

impl TaxonomyService {
    /// Trusted host maintenance API; no mutation, repair, or release is
    /// authorized by a diagnostic observation. Quiescent scans are required
    /// for cutover evidence. The caller admits tenant/module policy.
    pub async fn audit_category_media_assignments(
        &self,
        tenant: Uuid,
        security: &SecurityContext,
        context: PortContext,
        cursor: CategoryMediaAuditCursor,
        limit: u16,
        media: &dyn TaxonomyCategoryMediaAuditPort,
    ) -> TaxonomyResult<CategoryMediaAuditPage> {
        if security.get_scope(Resource::Taxonomy, Action::Read) != PermissionScope::All
            || tenant.is_nil()
            || Uuid::parse_str(&context.tenant_id).ok() != Some(tenant)
        {
            return Err(TaxonomyError::forbidden(
                "Category Media audit requires tenant-wide read authority",
            ));
        }
        let after = match cursor {
            CategoryMediaAuditCursor::Categories(after)
            | CategoryMediaAuditCursor::Holds(after) => after,
        };
        if limit == 0
            || limit > MAX_CATEGORY_MEDIA_AUDIT_PAGE
            || after.is_some_and(|id| id.is_nil())
        {
            return Err(TaxonomyError::validation(
                "Invalid Category Media audit cursor or limit",
            ));
        }
        match cursor {
            CategoryMediaAuditCursor::Categories(after) => {
                let mut query = taxonomy_category_presentation::Entity::find()
                    .filter(C::TenantId.eq(tenant))
                    .filter(
                        Condition::any()
                            .add(C::ImageMediaId.is_not_null())
                            .add(C::CoverMediaId.is_not_null())
                            .add(C::ImageAssignmentId.is_not_null())
                            .add(C::CoverAssignmentId.is_not_null()),
                    )
                    .order_by_asc(C::TermId);
                if let Some(id) = after {
                    query = query.filter(C::TermId.gt(id));
                }
                let mut rows = query
                    .limit(u64::from(limit) + 1)
                    .all(self.database())
                    .await?;
                let more = rows.len() > usize::from(limit);
                rows.truncate(usize::from(limit));
                let mut ids = BTreeSet::new();
                for row in &rows {
                    for (assignment, asset) in slots(row) {
                        if let (Some(id), Some(asset)) = (assignment, asset)
                            && !id.is_nil()
                            && !asset.is_nil()
                        {
                            ids.insert(id);
                        }
                    }
                }
                let actual = if ids.is_empty() {
                    BTreeMap::new()
                } else {
                    checked_lookup(
                        tenant,
                        &ids,
                        media
                            .lookup(context, ids.iter().copied().collect())
                            .await
                            .map_err(media_error)?,
                    )?
                };
                let mut issues = Vec::new();
                let mut seen = BTreeSet::new();
                for row in &rows {
                    if category_delete_detachments(row).is_err() {
                        issues.push(issue(
                            CategoryMediaAuditIssueKind::InvalidLocalSlot,
                            Some(row.term_id),
                            None,
                            None,
                            None,
                        ));
                    }
                    for (assignment, asset) in slots(row) {
                        let (kind, observed) = match (assignment, asset) {
                            (None, None) => continue,
                            (None, Some(asset)) if !asset.is_nil() => {
                                (CategoryMediaAuditIssueKind::LegacyUnprotected, None)
                            }
                            (Some(id), Some(asset)) if !id.is_nil() && !asset.is_nil() => {
                                if !seen.insert(id) {
                                    issues.push(issue(
                                        CategoryMediaAuditIssueKind::DuplicateAssignment,
                                        Some(row.term_id),
                                        Some(id),
                                        Some(asset),
                                        None,
                                    ));
                                }
                                match actual.get(&id) {
                                    None => (CategoryMediaAuditIssueKind::MissingHold, None),
                                    Some(hold) if hold.media_id != asset => (
                                        CategoryMediaAuditIssueKind::MismatchedHold,
                                        Some(hold.media_id),
                                    ),
                                    _ => continue,
                                }
                            }
                            _ => (CategoryMediaAuditIssueKind::InvalidLocalSlot, None),
                        };
                        issues.push(issue(kind, Some(row.term_id), assignment, asset, observed));
                    }
                }
                Ok(CategoryMediaAuditPage {
                    examined: rows.len(),
                    issues,
                    next: if more {
                        rows.last()
                            .map(|row| CategoryMediaAuditCursor::Categories(Some(row.term_id)))
                    } else {
                        None
                    },
                })
            }
            CategoryMediaAuditCursor::Holds(after) => {
                let page = media
                    .list(context, after, limit)
                    .await
                    .map_err(media_error)?;
                checked_page(tenant, after, limit, &page)?;
                let ids: BTreeSet<_> = page.holds.iter().map(|hold| hold.assignment_id).collect();
                let rows = if ids.is_empty() {
                    Vec::new()
                } else {
                    // Cap the result even if corrupted local rows duplicate IDs.
                    let rows = taxonomy_category_presentation::Entity::find()
                        .filter(C::TenantId.eq(tenant))
                        .filter(
                            Condition::any()
                                .add(C::ImageAssignmentId.is_in(ids.iter().copied()))
                                .add(C::CoverAssignmentId.is_in(ids.iter().copied())),
                        )
                        .limit(u64::from(limit) * 2 + 1)
                        .all(self.database())
                        .await?;
                    if rows.len() > usize::from(limit) * 2 {
                        return Err(TaxonomyError::invariant(
                            "Category Media reverse lookup exceeds bounded cardinality",
                        ));
                    }
                    rows
                };
                let mut local: BTreeMap<Uuid, Vec<(Uuid, Option<Uuid>)>> = BTreeMap::new();
                for row in rows {
                    for (id, asset) in slots(&row) {
                        if let Some(id) = id
                            && ids.contains(&id)
                        {
                            local.entry(id).or_default().push((row.term_id, asset));
                        }
                    }
                }
                let mut issues = Vec::new();
                for hold in &page.holds {
                    match local.get(&hold.assignment_id).map(Vec::as_slice) {
                        None => issues.push(issue(
                            CategoryMediaAuditIssueKind::OrphanCandidate,
                            None,
                            Some(hold.assignment_id),
                            None,
                            Some(hold.media_id),
                        )),
                        Some([(category, asset)]) if *asset != Some(hold.media_id) => {
                            issues.push(issue(
                                CategoryMediaAuditIssueKind::MismatchedHold,
                                Some(*category),
                                Some(hold.assignment_id),
                                *asset,
                                Some(hold.media_id),
                            ))
                        }
                        Some(matches) if matches.len() != 1 => {
                            for (category, asset) in matches {
                                issues.push(issue(
                                    CategoryMediaAuditIssueKind::DuplicateAssignment,
                                    Some(*category),
                                    Some(hold.assignment_id),
                                    *asset,
                                    Some(hold.media_id),
                                ));
                            }
                        }
                        _ => {}
                    }
                }
                Ok(CategoryMediaAuditPage {
                    examined: page.holds.len(),
                    issues,
                    next: if page.has_more {
                        Some(CategoryMediaAuditCursor::Holds(page.next_after))
                    } else {
                        None
                    },
                })
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn lookup_rejects_foreign_duplicate_and_unrequested_holds() {
        let tenant = Uuid::new_v4();
        let hold = CategoryMediaHold {
            tenant_id: tenant,
            assignment_id: Uuid::new_v4(),
            media_id: Uuid::new_v4(),
        };
        let ids = BTreeSet::from([hold.assignment_id]);
        assert!(checked_lookup(tenant, &ids, vec![hold]).is_ok());
        assert!(checked_lookup(tenant, &ids, vec![hold, hold]).is_err());
        assert!(checked_lookup(Uuid::new_v4(), &ids, vec![hold]).is_err());
        assert!(checked_lookup(tenant, &BTreeSet::new(), vec![hold]).is_err());
        assert!(checked_lookup(tenant, &ids, vec![]).unwrap().is_empty());
    }

    #[test]
    fn page_rejects_nonadvancing_and_inconsistent_cursors() {
        let tenant = Uuid::new_v4();
        let hold = CategoryMediaHold {
            tenant_id: tenant,
            assignment_id: Uuid::new_v4(),
            media_id: Uuid::new_v4(),
        };
        let page = CategoryMediaHoldPage {
            holds: vec![hold],
            next_after: Some(hold.assignment_id),
            has_more: true,
        };
        assert!(checked_page(tenant, None, 1, &page).is_ok());
        assert!(checked_page(tenant, Some(hold.assignment_id), 1, &page).is_err());
        assert!(checked_page(tenant, None, 2, &page).is_err());
        assert!(
            checked_page(
                tenant,
                None,
                1,
                &CategoryMediaHoldPage {
                    next_after: None,
                    ..page
                }
            )
            .is_err()
        );
    }
}
