use std::{collections::HashMap, sync::Arc, time::Duration};

use rustok_api::{PortActorKind, PortContext, PortError, StorageScope};
use rustok_core::{SecurityActorKind, SecurityContext};
use rustok_media_ports::{
    MediaAssetReadPort, MediaAssetReferenceListPage, MediaAssetReferenceListRequest,
    MediaAssetReferenceLookupRequest, MediaAssetReferenceLookupResult,
};
use sea_orm::{ColumnTrait, DatabaseConnection, QueryFilter, QueryOrder, QuerySelect};
use uuid::Uuid;

use super::reconciliation_executor::ReconciliationExecutor;
use crate::{
    entities::forum_attachment_relation,
    error::{ForumError, ForumResult},
};

pub const DEFAULT_FORUM_ATTACHMENT_HOLD_RECONCILIATION_LIMIT: u64 = 100;
pub const MAX_FORUM_ATTACHMENT_HOLD_RECONCILIATION_LIMIT: u64 = 500;
const FORUM_MEDIA_OWNER_MODULE: &str = "forum";
const FORUM_ATTACHMENT_HOLD_RECONCILIATION_OPERATION: &str =
    "forum.attachment_hold_reconciliation_report";

const EXECUTOR: ReconciliationExecutor = ReconciliationExecutor {
    operation: FORUM_ATTACHMENT_HOLD_RECONCILIATION_OPERATION,
    entrypoint: "attachment_hold_reconciliation_report",
    error_type: "attachment_hold_reconciliation",
    default_limit: DEFAULT_FORUM_ATTACHMENT_HOLD_RECONCILIATION_LIMIT,
    max_limit: MAX_FORUM_ATTACHMENT_HOLD_RECONCILIATION_LIMIT,
};
const MAX_MEDIA_REPORT_DURATION: Duration = Duration::from_secs(5);

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ForumAttachmentHoldDriftKind {
    OrphanMediaHold,
    MissingMediaHold,
    MediaReferenceMismatch,
}

impl ForumAttachmentHoldDriftKind {
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::OrphanMediaHold => "orphan_media_hold",
            Self::MissingMediaHold => "missing_media_hold",
            Self::MediaReferenceMismatch => "media_reference_mismatch",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct ForumAttachmentHoldDrift {
    pub kind: ForumAttachmentHoldDriftKind,
    pub reference_id: Uuid,
    pub media_id: Uuid,
    pub relation_media_id: Option<Uuid>,
}

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct ForumAttachmentHoldReconciliationReport {
    pub requested_limit: Option<u64>,
    pub effective_limit: u64,
    pub inspected_media_holds: u64,
    pub has_more_media_holds: bool,
    pub media_cursor: Option<Uuid>,
    pub inspected_forum_relations: u64,
    pub has_more_forum_relations: bool,
    pub forum_cursor: Option<Uuid>,
    pub drifts: Vec<ForumAttachmentHoldDrift>,
}

impl ForumAttachmentHoldReconciliationReport {
    pub fn drift_count(&self) -> usize {
        self.drifts.len()
    }

    pub fn is_clean(&self) -> bool {
        self.drifts.is_empty()
    }
}

/// Read-only FORUM-33 reconciliation of Media holds owned by Forum.
///
/// Media remains authoritative for the hold rows. Forum obtains a bounded owner-scoped page from
/// the public Media read port and checks every returned reference against Forum-owned attachment
/// relation rows. An existing reference ID with another Media asset is reported as a mismatch;
/// a Media reference with no Forum relation is reported as an orphan hold.
///
/// The two owner databases cannot provide a distributed snapshot in remote deployments. The Media
/// page and Forum lookup are therefore separate owner snapshots, and the result is explicitly
/// diagnostic rather than a serializable repair fence. No path here releases or retains a Media
/// reference.
pub struct ForumAttachmentHoldReconciliationService {
    db: DatabaseConnection,
    media: Arc<dyn MediaAssetReadPort>,
}

impl ForumAttachmentHoldReconciliationService {
    pub fn new(db: DatabaseConnection, media: Arc<dyn MediaAssetReadPort>) -> Self {
        Self { db, media }
    }

    pub async fn report_page(
        &self,
        storage: StorageScope,
        security: &SecurityContext,
        media_context: PortContext,
        requested_limit: Option<u64>,
        media_reference_after: Option<Uuid>,
        forum_relation_after: Option<Uuid>,
    ) -> ForumResult<ForumAttachmentHoldReconciliationReport> {
        EXECUTOR
            .execute(security, || async {
                validate_media_context(&media_context, storage, security)?;
                self.report_inner(
                    storage,
                    media_context,
                    requested_limit,
                    media_reference_after,
                    forum_relation_after,
                )
                .await
            })
            .await
    }

    async fn report_inner(
        &self,
        storage: StorageScope,
        media_context: PortContext,
        requested_limit: Option<u64>,
        media_reference_after: Option<Uuid>,
        forum_relation_after: Option<Uuid>,
    ) -> ForumResult<ForumAttachmentHoldReconciliationReport> {
        validate_cursor(media_reference_after)?;
        validate_cursor(forum_relation_after)?;
        let effective_limit = EXECUTOR.effective_limit(requested_limit);
        let budget = Duration::from_millis(media_context.deadline_ms.unwrap_or(0))
            .min(MAX_MEDIA_REPORT_DURATION);
        let deadline = tokio::time::Instant::now() + budget;
        let media_page = tokio::time::timeout_at(
            deadline,
            self.media.list_asset_references(
                context_with_remaining(media_context.clone(), deadline)?,
                MediaAssetReferenceListRequest {
                    owner_module: FORUM_MEDIA_OWNER_MODULE.to_string(),
                    after_reference_id: media_reference_after,
                    limit: effective_limit,
                },
            ),
        )
        .await
        .map_err(|_| media_timeout())?
        .map_err(media_port_error)?;
        // Do not let a malformed/foreign page reach even a local SQL lookup.
        validate_media_page(&media_page, effective_limit, storage, media_reference_after)?;

        let transaction = EXECUTOR.begin_snapshot(&self.db).await?;
        let result = self
            .load_forum_relation_page_in_transaction(
                &transaction,
                storage,
                &media_page,
                forum_relation_after,
                effective_limit,
            )
            .await;
        let (relation_media_by_reference, mut forum_relations) =
            EXECUTOR.finish_snapshot(transaction, result).await?;

        // The extra row is ONLY a continuation witness, not another authorized lookup.
        let has_more_forum_relations = forum_relations.len() > effective_limit as usize;
        forum_relations.truncate(effective_limit as usize);
        let reverse_reference_ids = forum_relations
            .iter()
            .map(|row| row.reference_id)
            .collect::<Vec<_>>();
        let reverse_lookup = if reverse_reference_ids.is_empty() {
            MediaAssetReferenceLookupResult {
                references: Vec::new(),
            }
        } else {
            tokio::time::timeout_at(
                deadline,
                self.media.lookup_asset_references(
                    context_with_remaining(media_context, deadline)?,
                    MediaAssetReferenceLookupRequest {
                        owner_module: FORUM_MEDIA_OWNER_MODULE.to_string(),
                        reference_ids: reverse_reference_ids,
                    },
                ),
            )
            .await
            .map_err(|_| media_timeout())?
            .map_err(media_port_error)?
        };
        validate_media_lookup(&reverse_lookup, &forum_relations, storage)?;

        self.build_report(
            requested_limit,
            effective_limit,
            media_page,
            relation_media_by_reference,
            forum_relations,
            reverse_lookup,
            has_more_forum_relations,
            media_reference_after,
            forum_relation_after,
        )
    }

    async fn load_forum_relation_page_in_transaction(
        &self,
        transaction: &sea_orm::DatabaseTransaction,
        storage: StorageScope,
        media_page: &MediaAssetReferenceListPage,
        forum_relation_after: Option<Uuid>,
        effective_limit: u64,
    ) -> ForumResult<(HashMap<Uuid, Uuid>, Vec<forum_attachment_relation::Model>)> {
        let media_reference_ids = media_page
            .references
            .iter()
            .map(|reference| reference.reference_id)
            .collect::<Vec<_>>();
        let mut relation_media_by_reference = HashMap::with_capacity(media_reference_ids.len());
        if !media_reference_ids.is_empty() {
            let rows = storage
                .rows::<forum_attachment_relation::Entity>()
                .filter(forum_attachment_relation::Column::ReferenceId.is_in(media_reference_ids))
                .all(transaction)
                .await?;
            relation_media_by_reference
                .extend(rows.into_iter().map(|row| (row.reference_id, row.media_id)));
        }
        let mut query = storage
            .rows::<forum_attachment_relation::Entity>()
            .order_by_asc(forum_attachment_relation::Column::ReferenceId)
            .limit(effective_limit.saturating_add(1));
        if let Some(after_reference_id) = forum_relation_after {
            query =
                query.filter(forum_attachment_relation::Column::ReferenceId.gt(after_reference_id));
        }
        Ok((relation_media_by_reference, query.all(transaction).await?))
    }

    fn build_report(
        &self,
        requested_limit: Option<u64>,
        effective_limit: u64,
        media_page: MediaAssetReferenceListPage,
        relation_media_by_reference: HashMap<Uuid, Uuid>,
        forum_relations: Vec<forum_attachment_relation::Model>,
        reverse_lookup: MediaAssetReferenceLookupResult,
        has_more_forum_relations: bool,
        media_reference_after: Option<Uuid>,
        forum_relation_after: Option<Uuid>,
    ) -> ForumResult<ForumAttachmentHoldReconciliationReport> {
        let inspected_media_holds = media_page.references.len() as u64;
        let has_more_media_holds = media_page.has_more;
        let media_cursor = media_page.next_reference_id.or(media_reference_after);
        let forum_cursor = forum_relations
            .last()
            .map(|row| row.reference_id)
            .or(forum_relation_after);
        let inspected_forum_relations = forum_relations.len() as u64;

        let mut reverse_by_reference = HashMap::with_capacity(reverse_lookup.references.len());
        for reference in reverse_lookup.references {
            reverse_by_reference.insert(reference.reference_id, reference);
        }

        let mut seen_drifts = std::collections::HashSet::new();
        let mut drifts = Vec::new();

        for reference in &media_page.references {
            match relation_media_by_reference.get(&reference.reference_id) {
                None => {
                    seen_drifts.insert((
                        ForumAttachmentHoldDriftKind::OrphanMediaHold,
                        reference.reference_id,
                    ));
                    drifts.push(ForumAttachmentHoldDrift {
                        kind: ForumAttachmentHoldDriftKind::OrphanMediaHold,
                        reference_id: reference.reference_id,
                        media_id: reference.media_id,
                        relation_media_id: None,
                    });
                }
                Some(&relation_media_id) if relation_media_id != reference.media_id => {
                    seen_drifts.insert((
                        ForumAttachmentHoldDriftKind::MediaReferenceMismatch,
                        reference.reference_id,
                    ));
                    drifts.push(ForumAttachmentHoldDrift {
                        kind: ForumAttachmentHoldDriftKind::MediaReferenceMismatch,
                        reference_id: reference.reference_id,
                        media_id: reference.media_id,
                        relation_media_id: Some(relation_media_id),
                    });
                }
                Some(_) => {}
            }
        }

        for relation in &forum_relations {
            match reverse_by_reference.get(&relation.reference_id) {
                None if seen_drifts.insert((
                    ForumAttachmentHoldDriftKind::MissingMediaHold,
                    relation.reference_id,
                )) =>
                {
                    drifts.push(ForumAttachmentHoldDrift {
                        kind: ForumAttachmentHoldDriftKind::MissingMediaHold,
                        reference_id: relation.reference_id,
                        media_id: relation.media_id,
                        relation_media_id: None,
                    });
                }
                Some(reference)
                    if reference.media_id != relation.media_id
                        && seen_drifts.insert((
                            ForumAttachmentHoldDriftKind::MediaReferenceMismatch,
                            relation.reference_id,
                        )) =>
                {
                    drifts.push(ForumAttachmentHoldDrift {
                        kind: ForumAttachmentHoldDriftKind::MediaReferenceMismatch,
                        reference_id: relation.reference_id,
                        media_id: reference.media_id,
                        relation_media_id: Some(relation.media_id),
                    });
                }
                _ => {}
            }
        }

        Ok(ForumAttachmentHoldReconciliationReport {
            requested_limit,
            effective_limit,
            inspected_media_holds,
            has_more_media_holds,
            media_cursor,
            inspected_forum_relations,
            has_more_forum_relations,
            forum_cursor,
            drifts,
        })
    }
}

fn validate_media_lookup(
    lookup: &MediaAssetReferenceLookupResult,
    forum_relations: &[forum_attachment_relation::Model],
    storage: StorageScope,
) -> ForumResult<()> {
    if lookup.references.len() > forum_relations.len() {
        return Err(ForumError::capability_failure(
            "media.asset_reference_reconciliation",
            "MEDIA_REFERENCE_LOOKUP_TOO_MANY_RESULTS",
            "Media returned more attachment holds than Forum requested",
            false,
        ));
    }

    let expected = forum_relations
        .iter()
        .map(|row| row.reference_id)
        .collect::<std::collections::HashSet<_>>();
    let mut seen = std::collections::HashSet::with_capacity(lookup.references.len());

    for reference in &lookup.references {
        validate_media_reference(reference, storage)?;
        if !expected.contains(&reference.reference_id) {
            return Err(ForumError::capability_failure(
                "media.asset_reference_reconciliation",
                "MEDIA_REFERENCE_LOOKUP_UNREQUESTED_ID",
                "Media returned an attachment hold outside the requested Forum relation set",
                false,
            ));
        }
        if !seen.insert(reference.reference_id) {
            return Err(ForumError::capability_failure(
                "media.asset_reference_reconciliation",
                "MEDIA_REFERENCE_LOOKUP_DUPLICATE_ID",
                "Media returned a duplicate attachment hold reference ID",
                false,
            ));
        }
    }

    Ok(())
}

fn validate_media_page(
    page: &MediaAssetReferenceListPage,
    effective_limit: u64,
    storage: StorageScope,
    after: Option<Uuid>,
) -> ForumResult<()> {
    if page.references.len() > effective_limit as usize {
        return Err(ForumError::capability_failure(
            "media.asset_reference_reconciliation",
            "MEDIA_REFERENCE_PAGE_TOO_LARGE",
            "Media returned more attachment holds than the requested reconciliation bound",
            false,
        ));
    }
    if page.has_more
        && (page.next_reference_id.is_none() || page.references.len() != effective_limit as usize)
    {
        return Err(ForumError::capability_failure(
            "media.asset_reference_reconciliation",
            "MEDIA_REFERENCE_PAGE_CURSOR_MISSING",
            "Media indicated more attachment holds without returning a continuation cursor",
            false,
        ));
    }

    let mut previous = after;
    let mut seen = std::collections::HashSet::with_capacity(page.references.len());
    for reference in &page.references {
        validate_media_reference(reference, storage)?;
        if !seen.insert(reference.reference_id) {
            return Err(ForumError::capability_failure(
                "media.asset_reference_reconciliation",
                "MEDIA_REFERENCE_PAGE_DUPLICATE_ID",
                "Media returned a duplicate attachment hold reference ID",
                false,
            ));
        }
        if let Some(previous_id) = previous
            && reference.reference_id <= previous_id
        {
            return Err(ForumError::capability_failure(
                "media.asset_reference_reconciliation",
                "MEDIA_REFERENCE_PAGE_ORDER_INVALID",
                "Media attachment hold reference page is not strictly ordered",
                false,
            ));
        }
        previous = Some(reference.reference_id);
    }

    if page.next_reference_id
        != page
            .references
            .last()
            .map(|reference| reference.reference_id)
    {
        return Err(ForumError::capability_failure(
            "media.asset_reference_reconciliation",
            "MEDIA_REFERENCE_PAGE_CURSOR_INVALID",
            "Media attachment hold page cursor does not match the last returned reference",
            false,
        ));
    }

    Ok(())
}

fn validate_media_reference(
    reference: &rustok_media_ports::MediaAssetReference,
    storage: StorageScope,
) -> ForumResult<()> {
    // INVARIANT: fail-closed validation of cross-module media asset references ensures caller tenant matches forum tenant.
    if !storage.matches(reference.tenant_id) {
        return Err(ForumError::CapabilityFailure {
            capability: "media.asset_reference_reconciliation",
            source_code: "MEDIA_REFERENCE_TENANT_MISMATCH".to_string(),
            message: "Media returned an owner reference outside the trusted Forum tenant"
                .to_string(),
            retryable: false,
        });
    }
    if reference.owner_module != FORUM_MEDIA_OWNER_MODULE {
        return Err(ForumError::CapabilityFailure {
            capability: "media.asset_reference_reconciliation",
            source_code: "MEDIA_REFERENCE_OWNER_MISMATCH".to_string(),
            message: "Media returned a reference outside the Forum owner scope".to_string(),
            retryable: false,
        });
    }
    if reference.reference_id.is_nil() || reference.media_id.is_nil() {
        return Err(ForumError::CapabilityFailure {
            capability: "media.asset_reference_reconciliation",
            source_code: "MEDIA_REFERENCE_IDENTITY_INVALID".to_string(),
            message: "Media returned an invalid durable reference identity".to_string(),
            retryable: false,
        });
    }
    Ok(())
}

fn validate_cursor(cursor: Option<Uuid>) -> ForumResult<()> {
    if cursor.is_some_and(|value| value.is_nil()) {
        return Err(ForumError::Validation(
            "Forum attachment hold reconciliation cursor must be a non-nil UUID".to_string(),
        ));
    }
    Ok(())
}

fn validate_media_context(
    context: &PortContext,
    storage: StorageScope,
    security: &SecurityContext,
) -> ForumResult<()> {
    if StorageScope::from_port(context).ok() != Some(storage) {
        return Err(ForumError::Validation("Forum attachment hold reconciliation Media context storage does not match the admitted scope".into()));
    }
    // The operator report only admits the actual authenticated operator; do not substitute a service principal.
    if security.actor_kind != SecurityActorKind::User
        || context.actor.kind != PortActorKind::User
        || security.user_id.is_none()
        || security.user_id.is_some_and(|id| id.is_nil())
        || Uuid::parse_str(&context.actor.id).ok() != security.user_id
    {
        return Err(ForumError::Validation(
            "Forum attachment hold reconciliation Media context actor does not match the operator"
                .into(),
        ));
    }
    context.require_read_semantics().map_err(media_port_error)
}

fn context_with_remaining(
    context: PortContext,
    deadline: tokio::time::Instant,
) -> ForumResult<PortContext> {
    let remaining = deadline.saturating_duration_since(tokio::time::Instant::now());
    if remaining.as_millis() == 0 {
        return Err(media_timeout());
    }
    Ok(context.with_deadline(remaining))
}

fn media_timeout() -> ForumError {
    media_port_error(PortError::timeout(
        "forum.media.reconciliation_timeout",
        "Media reconciliation exceeded its deadline",
    ))
}

fn media_port_error(error: PortError) -> ForumError {
    ForumError::capability_failure(
        "forum.media.asset_reference_reconciliation",
        error.code,
        error.message,
        error.retryable,
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use rustok_api::{PortActor, PortContext};

    #[test]
    fn cursor_rejects_nil_uuid() {
        assert!(validate_cursor(Some(Uuid::nil())).is_err());
        assert!(validate_cursor(Some(Uuid::new_v4())).is_ok());
        assert!(validate_cursor(None).is_ok());
    }

    #[test]
    fn media_context_must_match_forum_tenant() {
        let tenant_id = Uuid::new_v4();
        let other = Uuid::new_v4();
        let context = PortContext::new(
            other.to_string(),
            PortActor::service("forum-reconciliation"),
            "en",
            "corr-1",
        );
        assert!(
            validate_media_context(
                &context,
                StorageScope::try_from(tenant_id).unwrap(),
                &SecurityContext::system()
            )
            .is_err()
        );
    }

    #[test]
    fn media_page_validation_rejects_unbounded_duplicate_or_invalid_cursor() {
        let tenant_id = Uuid::new_v4();
        let first = rustok_media_ports::MediaAssetReference {
            media_id: Uuid::new_v4(),
            tenant_id,
            owner_module: "forum".to_string(),
            reference_id: Uuid::from_u128(1),
        };
        let duplicate = rustok_media_ports::MediaAssetReference {
            reference_id: first.reference_id,
            ..first.clone()
        };
        let lower = rustok_media_ports::MediaAssetReference {
            media_id: Uuid::new_v4(),
            tenant_id,
            owner_module: "forum".to_string(),
            reference_id: Uuid::from_u128(0),
        };

        let too_large = MediaAssetReferenceListPage {
            references: vec![first.clone()],
            next_reference_id: Some(first.reference_id),
            has_more: false,
        };
        assert!(
            validate_media_page(
                &too_large,
                0,
                StorageScope::try_from(tenant_id).unwrap(),
                None
            )
            .is_err()
        );

        let duplicate_page = MediaAssetReferenceListPage {
            references: vec![first.clone(), duplicate],
            next_reference_id: Some(first.reference_id),
            has_more: false,
        };
        assert!(
            validate_media_page(
                &duplicate_page,
                2,
                StorageScope::try_from(tenant_id).unwrap(),
                None
            )
            .is_err()
        );

        let unordered = MediaAssetReferenceListPage {
            references: vec![first.clone(), lower.clone()],
            next_reference_id: Some(lower.reference_id),
            has_more: false,
        };
        assert!(
            validate_media_page(
                &unordered,
                2,
                StorageScope::try_from(tenant_id).unwrap(),
                None
            )
            .is_err()
        );

        let missing_cursor = MediaAssetReferenceListPage {
            references: vec![first],
            next_reference_id: None,
            has_more: true,
        };
        assert!(
            validate_media_page(
                &missing_cursor,
                1,
                StorageScope::try_from(tenant_id).unwrap(),
                None
            )
            .is_err()
        );
    }

    #[test]
    fn media_lookup_validation_rejects_unrequested_or_duplicate_results() {
        let tenant_id = Uuid::new_v4();
        let relation = forum_attachment_relation::Model {
            tenant_id,
            reference_id: Uuid::new_v4(),
            media_id: Uuid::new_v4(),
            target_kind: "topic".to_string(),
            target_id: Uuid::new_v4(),
            locale: "en".to_string(),
            usage: "attachment".to_string(),
            is_topic_cover: false,
            position: 0,
            caption: None,
            created_at: chrono::Utc::now().into(),
        };

        let unrequested = MediaAssetReferenceLookupResult {
            references: vec![rustok_media_ports::MediaAssetReference {
                media_id: Uuid::new_v4(),
                tenant_id,
                owner_module: "forum".to_string(),
                reference_id: Uuid::new_v4(),
            }],
        };
        assert!(
            validate_media_lookup(
                &unrequested,
                std::slice::from_ref(&relation),
                StorageScope::try_from(tenant_id).unwrap()
            )
            .is_err()
        );

        let duplicate = rustok_media_ports::MediaAssetReference {
            media_id: relation.media_id,
            tenant_id,
            owner_module: "forum".to_string(),
            reference_id: relation.reference_id,
        };
        let duplicate_result = MediaAssetReferenceLookupResult {
            references: vec![duplicate.clone(), duplicate],
        };
        assert!(
            validate_media_lookup(
                &duplicate_result,
                &[relation],
                StorageScope::try_from(tenant_id).unwrap()
            )
            .is_err()
        );
    }

    #[test]
    fn media_reference_boundary_rejects_foreign_tenant_and_owner() {
        let tenant_id = Uuid::new_v4();
        let foreign = rustok_media_ports::MediaAssetReference {
            media_id: Uuid::new_v4(),
            tenant_id: Uuid::new_v4(),
            owner_module: "forum".to_string(),
            reference_id: Uuid::new_v4(),
        };
        assert!(
            validate_media_reference(&foreign, StorageScope::try_from(tenant_id).unwrap()).is_err()
        );

        let wrong_owner = rustok_media_ports::MediaAssetReference {
            media_id: Uuid::new_v4(),
            tenant_id,
            owner_module: "blog".to_string(),
            reference_id: Uuid::new_v4(),
        };
        assert!(
            validate_media_reference(&wrong_owner, StorageScope::try_from(tenant_id).unwrap())
                .is_err()
        );
    }

    struct SelectedReader {
        storage: StorageScope,
        reference: rustok_media_ports::MediaAssetReference,
        requests: std::sync::Mutex<Vec<Vec<Uuid>>>,
        foreign: bool,
        stall: bool,
    }

    #[async_trait::async_trait]
    impl MediaAssetReadPort for SelectedReader {
        async fn get_asset(
            &self,
            _: PortContext,
            _: Uuid,
        ) -> Result<rustok_media_ports::MediaItem, PortError> {
            Err(PortError::unavailable(
                "test.unexpected",
                "not a reconciliation read",
            ))
        }
        async fn get_asset_reference_admission(
            &self,
            _: PortContext,
            _: Uuid,
        ) -> Result<rustok_media_ports::MediaAssetReferenceAdmission, PortError> {
            Err(PortError::unavailable(
                "test.unexpected",
                "not a reconciliation read",
            ))
        }
        async fn list_asset_references(
            &self,
            context: PortContext,
            request: MediaAssetReferenceListRequest,
        ) -> Result<MediaAssetReferenceListPage, PortError> {
            assert_eq!(StorageScope::from_port(&context).unwrap(), self.storage);
            assert_eq!(request.owner_module, "forum");
            assert_eq!(request.limit, 1);
            if self.stall {
                tokio::time::sleep(Duration::from_secs(2)).await;
            }
            let mut reference = self.reference.clone();
            if self.foreign {
                reference.tenant_id = Uuid::new_v4();
            }
            let references = if request.after_reference_id.is_none() {
                vec![reference]
            } else {
                vec![]
            };
            Ok(MediaAssetReferenceListPage {
                next_reference_id: references.last().map(|r| r.reference_id),
                references,
                has_more: false,
            })
        }
        async fn lookup_asset_references(
            &self,
            context: PortContext,
            request: MediaAssetReferenceLookupRequest,
        ) -> Result<MediaAssetReferenceLookupResult, PortError> {
            assert_eq!(StorageScope::from_port(&context).unwrap(), self.storage);
            assert_eq!(request.owner_module, "forum");
            self.requests
                .lock()
                .unwrap()
                .push(request.reference_ids.clone());
            assert_eq!(
                request.reference_ids.len(),
                1,
                "lookahead row must not reach selected provider"
            );
            Ok(MediaAssetReferenceLookupResult {
                references: if request.reference_ids.contains(&self.reference.reference_id) {
                    vec![self.reference.clone()]
                } else {
                    vec![]
                },
            })
        }
        async fn list_assets(
            &self,
            _: PortContext,
            _: u64,
            _: u64,
        ) -> Result<(Vec<rustok_media_ports::MediaItem>, u64), PortError> {
            Err(PortError::unavailable(
                "test.unexpected",
                "not a reconciliation read",
            ))
        }
        async fn get_image_descriptor(
            &self,
            _: PortContext,
            _: Uuid,
            _: Option<String>,
        ) -> Result<Option<rustok_media_ports::MediaImageDescriptor>, PortError> {
            Err(PortError::unavailable(
                "test.unexpected",
                "not a reconciliation read",
            ))
        }
        async fn get_translations(
            &self,
            _: PortContext,
            _: Uuid,
        ) -> Result<Vec<rustok_media_ports::MediaTranslationItem>, PortError> {
            Err(PortError::unavailable(
                "test.unexpected",
                "not a reconciliation read",
            ))
        }
    }

    fn operator(storage: StorageScope) -> (SecurityContext, PortContext) {
        let actor = Uuid::new_v4();
        let security = SecurityContext::from_permission_snapshot(
            Some(actor),
            &[
                rustok_api::Permission::FORUM_CATEGORIES_MANAGE,
                rustok_api::Permission::FORUM_TOPICS_MANAGE,
            ],
        );
        let context = storage
            .port_context(
                PortActor::user(actor.to_string()),
                "en",
                "reconciliation-test",
            )
            .with_deadline(Duration::from_secs(1));
        (security, context)
    }

    fn selected_reader(storage: StorageScope, foreign: bool, stall: bool) -> Arc<SelectedReader> {
        Arc::new(SelectedReader {
            storage,
            reference: rustok_media_ports::MediaAssetReference {
                reference_id: Uuid::from_u128(2),
                tenant_id: storage.for_adapter(),
                owner_module: "forum".into(),
                media_id: Uuid::new_v4(),
            },
            requests: std::sync::Mutex::new(vec![]),
            foreign,
            stall,
        })
    }

    #[tokio::test]
    async fn exact_selected_media_reports_bound_pages_without_lookahead_or_cursor_restart() {
        use sea_orm::{ConnectionTrait, EntityTrait};
        let db = sea_orm::Database::connect("sqlite::memory:").await.unwrap();
        db.execute_unprepared("CREATE TABLE forum_attachment_relations (reference_id BLOB PRIMARY KEY, tenant_id BLOB NOT NULL, target_kind TEXT NOT NULL, target_id BLOB NOT NULL, locale TEXT NOT NULL, position INTEGER NOT NULL, media_id BLOB NOT NULL, usage TEXT NOT NULL, is_topic_cover BOOLEAN NOT NULL, caption TEXT, created_at TEXT NOT NULL)").await.unwrap();
        let storage = StorageScope::try_from(Uuid::new_v4()).unwrap();
        let reader = selected_reader(storage, false, false);
        for (reference_id, scope) in [
            (1, Uuid::new_v4()),
            (2, storage.for_adapter()),
            (3, storage.for_adapter()),
            (4, storage.for_adapter()),
        ] {
            forum_attachment_relation::Entity::insert(
                forum_attachment_relation::ActiveModel::from(forum_attachment_relation::Model {
                    reference_id: Uuid::from_u128(reference_id),
                    tenant_id: scope,
                    target_kind: "topic".into(),
                    target_id: Uuid::new_v4(),
                    locale: "en".into(),
                    position: 0,
                    media_id: reader.reference.media_id,
                    usage: "attachment".into(),
                    is_topic_cover: false,
                    caption: None,
                    created_at: chrono::Utc::now().fixed_offset(),
                }),
            )
            .exec(&db)
            .await
            .unwrap();
        }
        let service = ForumAttachmentHoldReconciliationService::new(db, reader.clone());
        let (security, context) = operator(storage);
        let one = service
            .report_page(storage, &security, context.clone(), Some(1), None, None)
            .await
            .unwrap();
        assert!(one.is_clean() && one.has_more_forum_relations && !one.has_more_media_holds);
        assert_eq!(one.forum_cursor, Some(Uuid::from_u128(2)));
        let two = service
            .report_page(
                storage,
                &security,
                context.clone(),
                Some(1),
                one.media_cursor,
                one.forum_cursor,
            )
            .await
            .unwrap();
        assert_eq!(two.media_cursor, one.media_cursor);
        assert_eq!(two.forum_cursor, Some(Uuid::from_u128(3)));
        assert_eq!(two.drifts.len(), 1);
        assert_eq!(
            two.drifts[0].kind,
            ForumAttachmentHoldDriftKind::MissingMediaHold
        );
        let three = service
            .report_page(
                storage,
                &security,
                context.clone(),
                Some(1),
                two.media_cursor,
                two.forum_cursor,
            )
            .await
            .unwrap();
        assert!(!three.has_more_forum_relations);
        let done = service
            .report_page(
                storage,
                &security,
                context,
                Some(1),
                three.media_cursor,
                three.forum_cursor,
            )
            .await
            .unwrap();
        assert_eq!(done.forum_cursor, three.forum_cursor);
        assert_eq!(done.media_cursor, three.media_cursor);
        assert_eq!(
            *reader.requests.lock().unwrap(),
            vec![
                vec![Uuid::from_u128(2)],
                vec![Uuid::from_u128(3)],
                vec![Uuid::from_u128(4)]
            ]
        );
    }

    #[tokio::test]
    async fn foreign_or_stalled_media_and_substituted_operator_fail_before_local_reads() {
        let storage = StorageScope::try_from(Uuid::new_v4()).unwrap();
        // No relation table. A foreign page must return a capability failure, not a database error.
        let db = sea_orm::Database::connect("sqlite::memory:").await.unwrap();
        let reader = selected_reader(storage, true, false);
        let service = ForumAttachmentHoldReconciliationService::new(db.clone(), reader.clone());
        let (security, context) = operator(storage);
        assert!(
            matches!(service.report_page(storage, &security, context.clone(), Some(1), None, None).await,
            Err(ForumError::CapabilityFailure { source_code, .. }) if source_code == "MEDIA_REFERENCE_TENANT_MISMATCH")
        );
        let (_, wrong_actor_context) = operator(storage);
        assert!(matches!(
            service
                .report_page(storage, &security, wrong_actor_context, Some(1), None, None)
                .await,
            Err(ForumError::Validation(_))
        ));
        let stalled = selected_reader(storage, false, true);
        let service = ForumAttachmentHoldReconciliationService::new(db, stalled);
        assert!(
            matches!(service.report_page(storage, &security, context.with_deadline(Duration::from_millis(20)), Some(1), None, None).await,
            Err(ForumError::CapabilityFailure { source_code, .. }) if source_code == "forum.media.reconciliation_timeout")
        );
        assert!(reader.requests.lock().unwrap().is_empty());
    }

    #[test]
    fn drift_kind_wire_values_are_stable() {
        assert_eq!(
            ForumAttachmentHoldDriftKind::OrphanMediaHold.as_str(),
            "orphan_media_hold"
        );
        assert_eq!(
            ForumAttachmentHoldDriftKind::MissingMediaHold.as_str(),
            "missing_media_hold"
        );
        assert_eq!(
            ForumAttachmentHoldDriftKind::MediaReferenceMismatch.as_str(),
            "media_reference_mismatch"
        );
    }
}
