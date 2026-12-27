use async_trait::async_trait;
use rustok_api::{PortError, PortErrorKind};
use rustok_forum::{
    ForumError, ForumEventService, ForumProjectionOwnerRevisionImpact as ForumOwnerRevisionImpact,
};
use rustok_search::{
    ForumProjectionOwnerRevisionImpact, ForumProjectionOwnerRevisionRecord,
    ForumProjectionOwnerRevisionRequest, ForumProjectionOwnerRevisionSourcePort,
    ForumProjectionOwnerTenantHead, ForumProjectionOwnerTenantPageRequest,
    SharedForumProjectionOwnerRevisionSourcePort,
};
use sea_orm::DatabaseConnection;
#[cfg(any(feature = "mod-social_graph", test))]
use sea_orm::DatabaseTransaction;

pub(crate) struct ServerForumProjectionOwnerRevisionSourcePort {
    db: DatabaseConnection,
}

impl ServerForumProjectionOwnerRevisionSourcePort {
    pub(crate) fn shared(db: DatabaseConnection) -> SharedForumProjectionOwnerRevisionSourcePort {
        std::sync::Arc::new(Self { db })
    }
}

#[async_trait]
impl ForumProjectionOwnerRevisionSourcePort for ServerForumProjectionOwnerRevisionSourcePort {
    async fn list_owner_revisions(
        &self,
        request: ForumProjectionOwnerRevisionRequest,
    ) -> Result<Vec<ForumProjectionOwnerRevisionRecord>, PortError> {
        let revisions = ForumEventService::new(self.db.clone())
            .list_projection_owner_revisions(
                rustok_api::StorageScope::try_from(request.tenant_id)?,
                request.after_owner_revision,
                request.limit,
            )
            .await
            .map_err(map_forum_error)?;

        Ok(revisions
            .into_iter()
            .map(|revision| ForumProjectionOwnerRevisionRecord {
                owner_revision: revision.owner_revision,
                event_id: revision.event_id,
                event_type: revision.event_type,
                impact: match revision.impact {
                    ForumOwnerRevisionImpact::FullRebuild => {
                        ForumProjectionOwnerRevisionImpact::FullRebuild
                    }
                },
            })
            .collect())
    }

    async fn list_owner_revision_tenants(
        &self,
        request: ForumProjectionOwnerTenantPageRequest,
    ) -> Result<Vec<ForumProjectionOwnerTenantHead>, PortError> {
        let heads = ForumEventService::new(self.db.clone())
            .list_projection_owner_revision_heads(
                request
                    .after_tenant_id
                    .map(rustok_api::StorageScope::try_from)
                    .transpose()?,
                request.limit,
            )
            .await
            .map_err(map_forum_error)?;

        Ok(heads
            .into_iter()
            .map(|head| ForumProjectionOwnerTenantHead {
                tenant_id: head.storage.for_adapter(),
                latest_owner_revision: head.latest_owner_revision,
            })
            .collect())
    }
}

/// Global journal preflight adapter. Forum Search currently retains its
/// canonical broker group on a pristine target only when the global neutral
/// receipt check permits reuse (no physical receipt history for that group).
/// No route binding, replay floor or runtime activation is established here.
#[cfg(any(feature = "mod-social_graph", test))]
pub(crate) struct ForumSearchOfflineRouteSettlement;

// Both same-route adoption and rebind use exactly the same owner ledger
// proof. Only their physical boundary contracts differ.
#[cfg(any(feature = "mod-social_graph", test))]
async fn verify_forum_search_owner_history_on(
    txn: &DatabaseTransaction,
) -> rustok_core::Result<()> {
    use rustok_core::Error;
    ForumEventService::lock_offline_projection_revision_source_on(txn)
        .await
        .map_err(|error| Error::Validation(error.stable_code().to_owned()))?;
    let expected =
        rustok_search::ForumSearchContractIngress::lock_offline_owner_settlement_on(txn).await?;
    let mut cursor = None;
    let mut checked = 0_i64;
    loop {
        let page = ForumEventService::offline_projection_heads_page_on(txn, cursor)
            .await
            .map_err(|error| Error::Validation(error.stable_code().to_owned()))?;
        if page.is_empty() {
            break;
        }
        for (storage, revision, event) in page {
            let tenant = storage.for_adapter();
            if cursor.is_some_and(|previous| tenant <= previous.for_adapter()) {
                return Err(Error::Validation(
                    "Forum offline tenant scan did not advance".into(),
                ));
            }
            rustok_search::ForumSearchContractIngress::verify_offline_owner_head_on(
                txn, tenant, revision, event,
            )
            .await?;
            cursor = Some(storage);
            checked = checked.checked_add(1).ok_or_else(|| {
                Error::Validation("Forum offline checkpoint count overflow".into())
            })?;
        }
    }
    if checked != expected {
        return Err(Error::Validation(
            "Forum Search contains checkpoints outside the owner ledger inventory".into(),
        ));
    }
    Ok(())
}

#[cfg(any(feature = "mod-social_graph", test))]
#[async_trait]
impl rustok_events_module::OfflineSubscriptionSettlement for ForumSearchOfflineRouteSettlement {
    fn subscription_topic(&self) -> &str {
        rustok_search::FORUM_SEARCH_CONTRACT_TOPIC
    }
    fn group(&self) -> &str {
        rustok_search::FORUM_SEARCH_CONTRACT_CONSUMER_GROUP
    }

    async fn verify_adoption_on(
        &self,
        txn: &DatabaseTransaction,
        boundary: &rustok_events_module::OfflineContractBoundary,
    ) -> rustok_core::Result<()> {
        if boundary.topic() != rustok_search::FORUM_SEARCH_CONTRACT_TOPIC
            || boundary.group_name() != rustok_search::FORUM_SEARCH_CONTRACT_CONSUMER_GROUP
        {
            return Err(rustok_core::Error::Validation(
                "Forum Search historical group scope mismatch".into(),
            ));
        }
        verify_forum_search_owner_history_on(txn).await
    }
}

#[cfg(any(feature = "mod-social_graph", test))]
#[async_trait]
impl rustok_events_module::OfflineOwnerRouteSettlement for ForumSearchOfflineRouteSettlement {
    fn topic(&self) -> &str {
        rustok_search::FORUM_SEARCH_CONTRACT_TOPIC
    }
    fn predecessor_group(&self) -> &str {
        rustok_search::FORUM_SEARCH_CONTRACT_CONSUMER_GROUP
    }
    fn successor_group(&self) -> &str {
        rustok_search::FORUM_SEARCH_CONTRACT_CONSUMER_GROUP
    }

    async fn verify_on(
        &self,
        txn: &DatabaseTransaction,
        predecessor: &rustok_events_module::OfflineContractBoundary,
        successor: &rustok_events_module::OfflineContractBoundary,
    ) -> rustok_core::Result<()> {
        use rustok_core::Error;
        if predecessor.topic() != self.topic()
            || successor.topic() != self.topic()
            || predecessor.group_name() != self.predecessor_group()
            || successor.group_name() != self.successor_group()
            || predecessor.route_fingerprint() == successor.route_fingerprint()
            || successor.offsets().is_empty()
            || successor.offsets().values().any(Option::is_some)
        {
            return Err(Error::Validation(
                "Forum Search offline group scope mismatch".into(),
            ));
        }
        verify_forum_search_owner_history_on(txn).await
    }

    async fn verify_released_on(
        &self,
        txn: &DatabaseTransaction,
        predecessor: &rustok_events_module::OfflineContractBoundary,
        released: &rustok_events_module::OfflineContractBoundary,
        current: &rustok_events_module::OfflineContractBoundary,
        _source: &serde_json::Value,
        _transition_operator: uuid::Uuid,
    ) -> rustok_core::Result<()> {
        if !released.same_incarnation(current) {
            return Err(rustok_core::Error::Validation(
                "Released owner incarnation changed".into(),
            ));
        }
        // The owner ledger spans both routes; check its current complete
        // state using the original sealed pristine boundary for scope.
        self.verify_on(txn, predecessor, released).await
    }

    async fn verify_closed_on(
        &self,
        txn: &DatabaseTransaction,
        predecessor: &rustok_events_module::OfflineContractBoundary,
        successor: &rustok_events_module::OfflineContractBoundary,
        _source: &serde_json::Value,
        _operator: uuid::Uuid,
    ) -> rustok_core::Result<()> {
        self.verify_on(txn, predecessor, successor).await
    }

    async fn release_closed_on(
        &self,
        txn: &DatabaseTransaction,
        predecessor: &rustok_events_module::OfflineContractBoundary,
        successor: &rustok_events_module::OfflineContractBoundary,
        source: &serde_json::Value,
        transition_operator: uuid::Uuid,
        _release_operator: uuid::Uuid,
    ) -> rustok_core::Result<()> {
        self.verify_closed_on(txn, predecessor, successor, source, transition_operator)
            .await
    }

    async fn commit_closed_on(
        &self,
        txn: &DatabaseTransaction,
        predecessor: &rustok_events_module::OfflineContractBoundary,
        successor: &rustok_events_module::OfflineContractBoundary,
        _source: &serde_json::Value,
        _operator: uuid::Uuid,
    ) -> rustok_core::Result<()> {
        // Forum owns the revision ledger and Search the projection
        // checkpoints, not a separate mutable physical namespace.
        // Retain the canonical group only after exact owner settlement.
        self.verify_on(txn, predecessor, successor).await
    }
}

fn map_forum_error(error: ForumError) -> PortError {
    let stable_code = error.stable_code().to_ascii_lowercase();
    let retryable = error.is_retryable();
    match error {
        ForumError::Validation(message) => PortError::validation(stable_code, message),
        ForumError::Database(_)
        | ForumError::CapabilityUnavailable { .. }
        | ForumError::CapabilityFailure { .. }
        | ForumError::Internal(_) => PortError::new(
            PortErrorKind::Unavailable,
            stable_code,
            "Forum projection owner revision source is temporarily unavailable",
            retryable,
        ),
        _ => PortError::invariant_violation(
            stable_code,
            "Forum projection owner revision source could not be resolved safely",
        ),
    }
}

#[cfg(all(test, feature = "mod-taxonomy"))]
#[path = "forum_search_owner_revision/tests.rs"]
mod tests;
