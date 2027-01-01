use std::collections::{BTreeSet, HashMap, HashSet};

use rustok_api::{Action, PortContext, Resource};
use rustok_core::{PermissionScope, SecurityContext};
use sea_orm::{ColumnTrait, DatabaseConnection, EntityTrait, QueryFilter};
use uuid::Uuid;

use crate::audience::SharedForumAudienceFactsPort;
use crate::entities::forum_reply;
use crate::error::{ForumError, ForumResult};
use crate::state_machine::ReplyStatus;

use super::category_audience_visibility::{
    ForumCategoryAudienceViewer, ForumCategoryAudienceVisibilityService,
};
use super::engagement_mode::ForumSettingsProviders;
use super::topic_audience_visibility::{
    ForumTopicAudienceViewer, ForumTopicAudienceVisibilityService,
};

pub const MAX_FORUM_SEARCH_RESULT_ELIGIBILITY_CANDIDATES: usize = 100;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum ForumSearchResultCandidateKind {
    Category,
    Topic,
    Reply,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct ForumSearchResultCandidate {
    pub document_id: Uuid,
    pub kind: ForumSearchResultCandidateKind,
}

/// Exact Forum owner for category/topic/reply Search result eligibility.
///
/// Candidates must satisfy the same resource Read permission as selected owner reads
/// before any content or audience lookup. Reply candidates are revalidated as currently approved and inherit the exact
/// storefront visibility decision of their parent topic. Missing, stale, closed,
/// route-channel-denied, category-denied, and richer-audience-denied candidates
/// are omitted without exposing which owner predicate rejected them.
pub struct ForumSearchResultEligibilityService {
    db: DatabaseConnection,
    visibility: ForumTopicAudienceVisibilityService,
    category_visibility: ForumCategoryAudienceVisibilityService,
}

impl ForumSearchResultEligibilityService {
    pub fn new(db: DatabaseConnection) -> Self {
        Self::with_optional_audience_facts(db, None)
    }

    pub fn with_audience_facts(
        db: DatabaseConnection,
        facts_port: SharedForumAudienceFactsPort,
    ) -> Self {
        Self::with_optional_audience_facts(db, Some(facts_port))
    }

    fn with_optional_audience_facts(
        db: DatabaseConnection,
        facts_port: Option<SharedForumAudienceFactsPort>,
    ) -> Self {
        Self {
            visibility: ForumTopicAudienceVisibilityService::new(db.clone(), facts_port.clone()),
            category_visibility: ForumCategoryAudienceVisibilityService::new(
                db.clone(),
                facts_port,
            ),
            db,
        }
    }

    pub fn with_taxonomy_port(
        mut self,
        port: std::sync::Arc<dyn crate::ForumTaxonomyPort>,
    ) -> Self {
        self.visibility = self.visibility.with_taxonomy_port(port.clone());
        self.category_visibility = self.category_visibility.with_taxonomy_port(port);
        self
    }

    pub fn with_settings_providers(mut self, settings: ForumSettingsProviders) -> Self {
        self.visibility = self.visibility.with_settings_providers(settings.clone());
        self.category_visibility = self.category_visibility.with_settings_providers(settings);
        self
    }

    pub async fn public_discovery_allowed(&self, tenant_id: Uuid) -> ForumResult<bool> {
        self.visibility
            .anonymous_reading_allowed(crate::services::storage_scope(tenant_id)?)
            .await
    }

    pub async fn filter_public_storefront_visible(
        &self,
        tenant_id: Uuid,
        channel_slug: Option<&str>,
        candidates: &[ForumSearchResultCandidate],
    ) -> ForumResult<Vec<ForumSearchResultCandidate>> {
        validate_candidates(tenant_id, candidates)?;
        if !self.public_discovery_allowed(tenant_id).await? {
            return Ok(Vec::new());
        }
        self.filter_visible(
            tenant_id,
            ForumTopicAudienceViewer::public(),
            ForumCategoryAudienceViewer::public(),
            channel_slug,
            candidates,
        )
        .await
    }

    pub async fn filter_authenticated_storefront_visible(
        &self,
        tenant_id: Uuid,
        security: SecurityContext,
        context: PortContext,
        candidates: &[ForumSearchResultCandidate],
    ) -> ForumResult<Vec<ForumSearchResultCandidate>> {
        validate_candidates(tenant_id, candidates)?;
        if Uuid::parse_str(&context.tenant_id).ok() != Some(tenant_id) {
            return Err(ForumError::Validation(
                "Forum Search result eligibility context tenant does not match the request"
                    .to_string(),
            ));
        }
        let channel_slug = context.channel.clone();
        let category_viewer =
            ForumCategoryAudienceViewer::authenticated(security.clone(), context.clone())?;
        let viewer = ForumTopicAudienceViewer::authenticated(security, context)?;
        self.filter_visible(
            tenant_id,
            viewer,
            category_viewer,
            channel_slug.as_deref(),
            candidates,
        )
        .await
    }

    async fn filter_visible(
        &self,
        tenant_id: Uuid,
        viewer: ForumTopicAudienceViewer,
        category_viewer: ForumCategoryAudienceViewer,
        channel_slug: Option<&str>,
        candidates: &[ForumSearchResultCandidate],
    ) -> ForumResult<Vec<ForumSearchResultCandidate>> {
        // Audience predicates alone do not grant the resource-level read authority.
        // Exclude denied kinds before querying their rows or external audience facts.
        let candidates = candidates
            .iter()
            .copied()
            .filter(|candidate| candidate_read_allowed(viewer.security(), candidate.kind))
            .collect::<Vec<_>>();
        if candidates.is_empty() {
            return Ok(Vec::new());
        }

        let reply_ids = candidates
            .iter()
            .filter_map(|candidate| match candidate.kind {
                ForumSearchResultCandidateKind::Reply => Some(candidate.document_id),
                ForumSearchResultCandidateKind::Topic
                | ForumSearchResultCandidateKind::Category => None,
            })
            .collect::<HashSet<_>>();
        let reply_topics = self
            .load_approved_reply_topics(tenant_id, &reply_ids)
            .await?;

        let mut topic_ids = candidates
            .iter()
            .filter_map(|candidate| match candidate.kind {
                ForumSearchResultCandidateKind::Topic => Some(candidate.document_id),
                ForumSearchResultCandidateKind::Reply => {
                    reply_topics.get(&candidate.document_id).copied()
                }
                ForumSearchResultCandidateKind::Category => None,
            })
            .collect::<HashSet<_>>()
            .into_iter()
            .collect::<Vec<_>>();
        topic_ids.sort_unstable();

        let mut visible_topics = HashSet::with_capacity(topic_ids.len());
        for topic_id in topic_ids {
            if self
                .visibility
                .is_topic_visible(
                    crate::services::storage_scope(tenant_id)?,
                    topic_id,
                    channel_slug,
                    &viewer,
                )
                .await?
            {
                visible_topics.insert(topic_id);
            }
        }

        // Search may still hold a category document materialized before a
        // settings/audience change. Recheck it alongside topic/reply rows before
        // counts and facets are derived from the eligible sequence.
        let mut visible_categories = HashSet::new();
        for category_id in candidates
            .iter()
            .filter_map(|candidate| match candidate.kind {
                ForumSearchResultCandidateKind::Category => Some(candidate.document_id),
                _ => None,
            })
            .collect::<BTreeSet<_>>()
        {
            if self
                .category_visibility
                .is_category_visible(
                    crate::services::storage_scope(tenant_id)?,
                    category_id,
                    &category_viewer,
                )
                .await?
            {
                visible_categories.insert(category_id);
            }
        }

        let mut allowed = Vec::new();
        let mut seen = HashSet::new();
        for candidate in &candidates {
            let is_allowed = match candidate.kind {
                ForumSearchResultCandidateKind::Category => {
                    visible_categories.contains(&candidate.document_id)
                }
                ForumSearchResultCandidateKind::Topic => {
                    visible_topics.contains(&candidate.document_id)
                }
                ForumSearchResultCandidateKind::Reply => reply_topics
                    .get(&candidate.document_id)
                    .is_some_and(|topic_id| visible_topics.contains(topic_id)),
            };
            if is_allowed && seen.insert(*candidate) {
                allowed.push(*candidate);
            }
        }
        Ok(allowed)
    }

    async fn load_approved_reply_topics(
        &self,
        tenant_id: Uuid,
        reply_ids: &HashSet<Uuid>,
    ) -> ForumResult<HashMap<Uuid, Uuid>> {
        if reply_ids.is_empty() {
            return Ok(HashMap::new());
        }
        let rows = forum_reply::Entity::find()
            .filter(forum_reply::Column::TenantId.eq(tenant_id))
            .filter(forum_reply::Column::Id.is_in(reply_ids.iter().copied()))
            .filter(forum_reply::Column::Status.eq(ReplyStatus::Approved))
            .all(&self.db)
            .await
            .map_err(ForumError::from)?;

        Ok(rows
            .into_iter()
            .map(|reply| (reply.id, reply.topic_id))
            .collect())
    }
}

fn candidate_read_allowed(
    security: &SecurityContext,
    kind: ForumSearchResultCandidateKind,
) -> bool {
    let resource = match kind {
        ForumSearchResultCandidateKind::Category => Resource::ForumCategories,
        ForumSearchResultCandidateKind::Topic => Resource::ForumTopics,
        ForumSearchResultCandidateKind::Reply => Resource::ForumReplies,
    };
    security.get_scope(resource, Action::Read) != PermissionScope::None
}

fn validate_candidates(
    tenant_id: Uuid,
    candidates: &[ForumSearchResultCandidate],
) -> ForumResult<()> {
    if tenant_id.is_nil() {
        return Err(ForumError::Validation(
            "Forum Search result eligibility requires a tenant".to_string(),
        ));
    }
    if candidates.len() > MAX_FORUM_SEARCH_RESULT_ELIGIBILITY_CANDIDATES {
        return Err(ForumError::Validation(format!(
            "Forum Search result eligibility accepts at most {MAX_FORUM_SEARCH_RESULT_ELIGIBILITY_CANDIDATES} candidates"
        )));
    }
    if candidates
        .iter()
        .any(|candidate| candidate.document_id.is_nil())
    {
        return Err(ForumError::Validation(
            "Forum Search result eligibility requires non-nil document identifiers".to_string(),
        ));
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use rustok_api::{Permission, PortActor};
    use sea_orm::Database;

    use super::*;

    #[test]
    fn search_read_permission_is_exact_for_each_candidate_kind() {
        let cases = [
            (
                ForumSearchResultCandidateKind::Category,
                Permission::FORUM_CATEGORIES_READ,
            ),
            (
                ForumSearchResultCandidateKind::Topic,
                Permission::FORUM_TOPICS_READ,
            ),
            (
                ForumSearchResultCandidateKind::Reply,
                Permission::FORUM_REPLIES_READ,
            ),
        ];
        for (kind, permission) in &cases {
            let security =
                SecurityContext::from_permission_snapshot(Some(Uuid::new_v4()), &[*permission]);
            for (candidate_kind, _) in &cases {
                assert_eq!(
                    candidate_read_allowed(&security, *candidate_kind),
                    kind == candidate_kind,
                    "candidate kind must not inherit another resource's read permission"
                );
            }
        }
        let public = SecurityContext::public_read();
        for (kind, _) in cases {
            assert!(candidate_read_allowed(&public, kind));
        }
    }

    #[tokio::test]
    async fn denied_search_kinds_are_excluded_before_database_access() {
        // No Forum schema or audience provider: a denied candidate must never
        // reach a table or require an external capability.
        let db = Database::connect("sqlite::memory:").await.unwrap();
        let service = ForumSearchResultEligibilityService::new(db);
        let tenant_id = Uuid::new_v4();
        let user_id = Uuid::new_v4();
        let security = SecurityContext::from_permission_snapshot(
            Some(user_id),
            &[Permission::FORUM_TOPICS_CREATE],
        );
        let context = PortContext::new(
            tenant_id.to_string(),
            PortActor::user(user_id.to_string()),
            "en",
            "forum-search-no-read-test",
        );
        let candidates = [
            ForumSearchResultCandidateKind::Category,
            ForumSearchResultCandidateKind::Topic,
            ForumSearchResultCandidateKind::Reply,
        ]
        .map(|kind| ForumSearchResultCandidate {
            document_id: Uuid::new_v4(),
            kind,
        });

        let allowed = service
            .filter_authenticated_storefront_visible(tenant_id, security, context, &candidates)
            .await
            .expect("denied candidates must not access the database");
        assert!(allowed.is_empty());
    }

    #[tokio::test]
    async fn mismatched_tenant_is_rejected_even_without_candidates() {
        let db = Database::connect("sqlite::memory:").await.unwrap();
        let service = ForumSearchResultEligibilityService::new(db);
        let user_id = Uuid::new_v4();
        let security = SecurityContext::from_permission_snapshot(Some(user_id), &[]);
        let context = PortContext::new(
            Uuid::new_v4().to_string(),
            PortActor::user(user_id.to_string()),
            "en",
            "forum-search-tenant-test",
        );

        assert!(matches!(
            service
                .filter_authenticated_storefront_visible(Uuid::new_v4(), security, context, &[])
                .await,
            Err(ForumError::Validation(_))
        ));
    }
}
