use rustok_api::{Action, PortActorKind, PortContext, Resource, StorageScope};
use rustok_core::{PermissionScope, SecurityActorKind, SecurityContext};
use sea_orm::{ConnectionTrait, DatabaseConnection, DatabaseTransaction};
use uuid::Uuid;

use crate::audience::{
    ForumAudienceConstraints, ForumAudienceEvaluator, ForumAudienceFacts,
    ForumAudienceFactsResolver, SharedForumAudienceFactsPort,
};
use crate::error::{ForumError, ForumResult};
use crate::services::engagement_mode::ForumSettingsProviders;
use crate::services::pending_visibility::can_read_non_public;
use crate::services::topic_audience::{
    ForumTopicAudiencePolicy, ForumTopicModel, find_topic, load_policy_for_topic_with_port,
};
use crate::services::topic_visibility::{ForumTopicVisibilityScope, ForumTopicVisibilityService};
use crate::state_machine::TopicStatus;

/// Exact viewer identity used while composing persisted category/topic audience layers.
#[derive(Clone, Debug)]
pub struct ForumTopicAudienceViewer {
    security: SecurityContext,
    port_context: Option<PortContext>,
}

impl ForumTopicAudienceViewer {
    /// The security context the viewer was built with. Pre-moderation checks read it.
    pub(crate) fn security(&self) -> &SecurityContext {
        &self.security
    }

    pub fn public() -> Self {
        Self {
            security: SecurityContext::public_read(),
            port_context: None,
        }
    }

    pub fn authenticated(
        security: SecurityContext,
        port_context: PortContext,
    ) -> ForumResult<Self> {
        if security.is_public_read() {
            return Err(ForumError::Validation(
                "Forum topic audience authenticated viewer cannot use public security".to_string(),
            ));
        }
        if security.actor_kind != SecurityActorKind::User {
            return Err(ForumError::Validation(
                "Forum topic audience authenticated viewer requires a user security actor"
                    .to_string(),
            ));
        }
        let user_id = security.user_id.ok_or_else(|| {
            ForumError::Validation(
                "Forum topic audience authenticated viewer requires a user identity".to_string(),
            )
        })?;
        if port_context.actor.kind != PortActorKind::User {
            return Err(ForumError::Validation(
                "Forum topic audience facts context requires a user actor".to_string(),
            ));
        }
        let context_user_id = Uuid::parse_str(&port_context.actor.id).map_err(|_| {
            ForumError::Validation(
                "Forum topic audience facts context actor is invalid".to_string(),
            )
        })?;
        if context_user_id != user_id {
            return Err(ForumError::Validation(
                "Forum topic audience facts context actor does not match the viewer".to_string(),
            ));
        }
        Ok(Self {
            security,
            port_context: Some(port_context),
        })
    }

    /// Internal write caller. Without a real transport context, only local
    /// audience facts can be evaluated; no external facts are invented.
    pub(crate) fn for_owner_command(
        security: SecurityContext,
        context: Option<PortContext>,
    ) -> ForumResult<Self> {
        if let Some(context) = context {
            return Self::authenticated(security, context);
        }
        Ok(Self {
            security,
            port_context: None,
        })
    }

    pub fn is_authenticated(&self) -> bool {
        !self.security.is_public_read()
    }
}

/// Persisted admission inputs for a selected read. Do not retain external facts
/// or treat this value as a reusable grant.
#[derive(PartialEq)]
pub(super) struct TopicReadAdmission {
    storage: StorageScope,
    topic_id: Uuid,
    category_id: Uuid,
    author_id: Option<Uuid>,
    status: TopicStatus,
    policy: ForumTopicAudiencePolicy,
}

impl TopicReadAdmission {
    pub(super) fn topic_id(&self) -> Uuid {
        self.topic_id
    }

    pub(super) fn matches_model(&self, topic: &ForumTopicModel) -> bool {
        self.storage.matches(topic.tenant_id)
            && topic.id == self.topic_id
            && topic.category_id == self.category_id
            && topic.author_id == self.author_id
            && topic.status == self.status
    }

    pub(super) fn matches_list_item(&self, topic: &crate::dto::TopicListItem) -> bool {
        !topic.is_deleted
            && topic.id == self.topic_id
            && topic.category_id == self.category_id
            && topic.author_id == self.author_id
            && topic.status == self.status.to_string()
    }

    pub(super) fn matches_read_model(&self, topic: &crate::dto::TopicReadModel) -> bool {
        topic.id == self.topic_id
            && topic.category_id == self.category_id
            && topic.author_id == self.author_id
            && topic.status == self.status.to_string()
    }

    pub(super) fn matches_response(&self, topic: &crate::dto::TopicResponse) -> bool {
        !topic.is_deleted
            && topic.id == self.topic_id
            && topic.category_id == self.category_id
            && topic.author_id == self.author_id
            && topic.status == self.status.to_string()
    }
}

/// Exact topic visibility composition through the current owner and every
/// normalized richer category/topic audience layer.
pub struct ForumTopicAudienceVisibilityService {
    db: DatabaseConnection,
    facts_resolver: ForumAudienceFactsResolver,
    settings: ForumSettingsProviders,
    taxonomy_port: std::sync::Arc<dyn crate::ForumTaxonomyPort>,
}

impl ForumTopicAudienceVisibilityService {
    pub fn new(db: DatabaseConnection, facts_port: Option<SharedForumAudienceFactsPort>) -> Self {
        Self {
            db,
            facts_resolver: ForumAudienceFactsResolver::new(facts_port),
            settings: ForumSettingsProviders::default(),
            taxonomy_port: std::sync::Arc::new(crate::NoopForumTaxonomyPort),
        }
    }

    pub fn with_taxonomy_port(
        mut self,
        port: std::sync::Arc<dyn crate::ForumTaxonomyPort>,
    ) -> Self {
        self.taxonomy_port = port;
        self
    }

    pub fn with_settings_providers(mut self, settings: ForumSettingsProviders) -> Self {
        self.settings = settings;
        self
    }

    pub fn without_facts_provider(db: DatabaseConnection) -> Self {
        Self::new(db, None)
    }

    pub async fn anonymous_reading_allowed(&self, storage: StorageScope) -> ForumResult<bool> {
        self.settings
            .anonymous_reading_allowed(storage.for_adapter())
            .await
    }

    /// Missing, foreign, closed, category-denied, route-channel-denied or
    /// richer-audience-denied topics all resolve to `false` without exposing
    /// which policy rejected the target.
    pub async fn is_topic_visible(
        &self,
        storage: StorageScope,
        topic_id: Uuid,
        channel_slug: Option<&str>,
        viewer: &ForumTopicAudienceViewer,
    ) -> ForumResult<bool> {
        self.validate_viewer_context(storage, viewer)?;
        if !viewer.is_authenticated()
            && !self
                .settings
                .anonymous_reading_allowed(storage.for_adapter())
                .await?
        {
            return Ok(false);
        }

        let scope = ForumTopicVisibilityScope::storefront_for_viewer(
            channel_slug,
            viewer.is_authenticated(),
        )?;
        if !ForumTopicVisibilityService::new(self.db.clone())
            .with_taxonomy_port(self.taxonomy_port.clone())
            .is_topic_visible(storage, topic_id, &scope)
            .await?
        {
            return Ok(false);
        }

        self.policy_allows(storage, topic_id, viewer).await
    }

    /// Exact owner-read visibility for a topic and resources owned by that topic.
    ///
    /// Unlike storefront visibility this intentionally does not require an open
    /// topic or a matching route channel. Pending and archived topics remain
    /// visible only to their author and moderators. Missing and denied topics
    /// both resolve to `false`.
    pub async fn is_topic_owner_visible(
        &self,
        storage: StorageScope,
        topic_id: Uuid,
        viewer: &ForumTopicAudienceViewer,
    ) -> ForumResult<bool> {
        self.validate_viewer_context(storage, viewer)?;
        if !ForumTopicVisibilityService::new(self.db.clone())
            .with_taxonomy_port(self.taxonomy_port.clone())
            .is_topic_category_visible_to_viewer(storage, topic_id, viewer.is_authenticated())
            .await?
        {
            return Ok(false);
        }
        if !self
            .non_public_topic_visible(storage, topic_id, viewer)
            .await?
        {
            return Ok(false);
        }

        self.policy_allows(storage, topic_id, viewer).await
    }

    /// Authors exercise Update:Own only while admitted to the current
    /// topic audience. Update:All is the separate operator boundary.
    /// Validate the supplied author transport identity before reading rows.
    pub(super) fn author_edit_viewer(
        &self,
        storage: StorageScope,
        security: &SecurityContext,
        resource: Resource,
        context: Option<PortContext>,
    ) -> ForumResult<Option<ForumTopicAudienceViewer>> {
        if security.get_scope(resource, Action::Update) != PermissionScope::Own {
            return Ok(None);
        }
        let viewer = ForumTopicAudienceViewer::for_owner_command(security.clone(), context)?;
        self.validate_viewer_context(storage, &viewer)?;
        Ok(Some(viewer))
    }

    /// Capture the exact persisted inputs used by the selected read, then
    /// evaluate richer audience facts once. The caller must revalidate these
    /// inputs after hydration before releasing any content.
    pub(super) async fn admit_exact_read(
        &self,
        storage: StorageScope,
        topic_id: Uuid,
        scope: Option<&ForumTopicVisibilityScope>,
        viewer: &ForumTopicAudienceViewer,
    ) -> ForumResult<Option<TopicReadAdmission>> {
        let Some(admission) = self
            .exact_read_snapshot(storage, topic_id, scope, viewer)
            .await?
        else {
            return Ok(None);
        };
        if !self
            .policy_allows_loaded(storage, &admission.policy, viewer)
            .await?
        {
            return Ok(None);
        }
        Ok(Some(admission))
    }

    /// Re-read local policy and identity without issuing a second external
    /// facts request. A changed input is a denial, not a grant for the new state.
    pub(super) async fn exact_read_still_current(
        &self,
        storage: StorageScope,
        admission: &TopicReadAdmission,
        scope: Option<&ForumTopicVisibilityScope>,
        viewer: &ForumTopicAudienceViewer,
    ) -> ForumResult<bool> {
        if admission.storage != storage {
            return Ok(false);
        }
        Ok(self
            .exact_read_snapshot(storage, admission.topic_id, scope, viewer)
            .await?
            .as_ref()
            == Some(admission))
    }

    async fn exact_read_snapshot(
        &self,
        storage: StorageScope,
        topic_id: Uuid,
        scope: Option<&ForumTopicVisibilityScope>,
        viewer: &ForumTopicAudienceViewer,
    ) -> ForumResult<Option<TopicReadAdmission>> {
        self.validate_viewer_context(storage, viewer)?;
        if scope.is_some()
            && !viewer.is_authenticated()
            && !self
                .settings
                .anonymous_reading_allowed(storage.for_adapter())
                .await?
        {
            return Ok(None);
        }
        // Read identity before the category/channel check so a later move cannot
        // pair a new category policy with the previous category's admission.
        let topic = match find_topic(&self.db, storage, topic_id).await {
            Ok(topic) => topic,
            Err(ForumError::TopicNotFound(_)) => return Ok(None),
            Err(error) => return Err(error),
        };
        if super::topic::TopicService::is_topic_deleted(&self.db, storage, topic_id).await?
            != Some(false)
        {
            return Ok(None);
        }
        let visibility = ForumTopicVisibilityService::new(self.db.clone())
            .with_taxonomy_port(self.taxonomy_port.clone());
        let visible = if let Some(scope) = scope {
            if topic.status != TopicStatus::Open {
                return Ok(None);
            }
            visibility
                .is_topic_visible(storage, topic_id, scope)
                .await?
        } else {
            if !matches!(topic.status, TopicStatus::Open | TopicStatus::Closed)
                && !can_read_non_public(viewer.security(), Resource::ForumTopics, topic.author_id)
            {
                return Ok(None);
            }
            visibility
                .is_topic_category_visible_to_viewer(storage, topic_id, viewer.is_authenticated())
                .await?
        };
        if !visible {
            return Ok(None);
        }
        let policy = load_policy_for_topic_with_port(
            self.taxonomy_port.as_ref(),
            &self.db,
            (&self.db).into(),
            storage,
            &topic,
        )
        .await?;
        Ok(Some(TopicReadAdmission {
            storage,
            topic_id,
            category_id: topic.category_id,
            author_id: topic.author_id,
            status: topic.status,
            policy,
        }))
    }

    /// Write-side owner audience evaluated through the caller's transaction.
    /// Category/tree and topic policy writers take the same category-tree
    /// advisory scope before changing their policies; callers MUST hold that
    /// scope until the write commits. Owner-supplied trust/membership facts
    /// are still an external capability, not a database snapshot.
    pub(crate) async fn is_topic_owner_visible_in_tx(
        &self,
        txn: &DatabaseTransaction,
        storage: StorageScope,
        topic_id: Uuid,
        viewer: &ForumTopicAudienceViewer,
    ) -> ForumResult<bool> {
        self.validate_viewer_context(storage, viewer)?;
        let topic = match find_topic(txn, storage, topic_id).await {
            Ok(topic) => topic,
            Err(ForumError::TopicNotFound(_)) => return Ok(false),
            Err(error) => return Err(error),
        };
        if !viewer.is_authenticated()
            && !super::category_visibility::is_category_public_to_anonymous_with_port(
                self.taxonomy_port.as_ref(),
                txn,
                txn.into(),
                storage,
                topic.category_id,
            )
            .await?
        {
            return Ok(false);
        }
        if !matches!(topic.status, TopicStatus::Open | TopicStatus::Closed)
            && !can_read_non_public(viewer.security(), Resource::ForumTopics, topic.author_id)
        {
            return Ok(false);
        }
        self.policy_allows_for_topic(txn, storage, &topic, viewer)
            .await
    }

    /// A non-public topic is visible only to its author and to moderators.
    async fn non_public_topic_visible(
        &self,
        storage: StorageScope,
        topic_id: Uuid,
        viewer: &ForumTopicAudienceViewer,
    ) -> ForumResult<bool> {
        let topic = match find_topic(&self.db, storage, topic_id).await {
            Ok(topic) => topic,
            Err(ForumError::TopicNotFound(_)) => return Ok(false),
            Err(error) => return Err(error),
        };
        Ok(
            matches!(topic.status, TopicStatus::Open | TopicStatus::Closed)
                || can_read_non_public(viewer.security(), Resource::ForumTopics, topic.author_id),
        )
    }

    async fn policy_allows(
        &self,
        storage: StorageScope,
        topic_id: Uuid,
        viewer: &ForumTopicAudienceViewer,
    ) -> ForumResult<bool> {
        let topic = match find_topic(&self.db, storage, topic_id).await {
            Ok(topic) => topic,
            Err(ForumError::TopicNotFound(_)) => return Ok(false),
            Err(error) => return Err(error),
        };
        self.policy_allows_for_topic(&self.db, storage, &topic, viewer)
            .await
    }

    async fn policy_allows_for_topic<C: ConnectionTrait + crate::AsForumTaxonomyConnection>(
        &self,
        connection: &C,
        storage: StorageScope,
        topic: &ForumTopicModel,
        viewer: &ForumTopicAudienceViewer,
    ) -> ForumResult<bool> {
        let policy = load_policy_for_topic_with_port(
            self.taxonomy_port.as_ref(),
            connection,
            connection.as_forum_taxonomy_connection(),
            storage,
            topic,
        )
        .await?;

        self.policy_allows_loaded(storage, &policy, viewer).await
    }

    async fn policy_allows_loaded(
        &self,
        storage: StorageScope,
        policy: &ForumTopicAudiencePolicy,
        viewer: &ForumTopicAudienceViewer,
    ) -> ForumResult<bool> {
        for layer in &policy.inherited_category_layers {
            if !self
                .constraints_allow(storage, &layer.constraints, viewer)
                .await?
            {
                return Ok(false);
            }
        }
        if let Some(constraints) = &policy.configured_constraints
            && !self.constraints_allow(storage, constraints, viewer).await?
        {
            return Ok(false);
        }
        Ok(true)
    }

    pub(super) fn validate_viewer_context(
        &self,
        storage: StorageScope,
        viewer: &ForumTopicAudienceViewer,
    ) -> ForumResult<()> {
        let Some(context) = viewer.port_context.as_ref() else {
            return Ok(());
        };
        let context_tenant_id = Uuid::parse_str(&context.tenant_id).map_err(|_| {
            ForumError::Validation(
                "Forum topic audience facts context tenant is invalid".to_string(),
            )
        })?;
        if !storage.matches(context_tenant_id) {
            return Err(ForumError::Validation(
                "Forum topic audience facts context tenant does not match the request".to_string(),
            ));
        }
        Ok(())
    }

    async fn constraints_allow(
        &self,
        storage: StorageScope,
        constraints: &ForumAudienceConstraints,
        viewer: &ForumTopicAudienceViewer,
    ) -> ForumResult<bool> {
        let tenant_id = storage.for_adapter();
        if viewer.security.is_public_read() {
            return Ok(ForumAudienceEvaluator::decide(
                tenant_id,
                constraints,
                &viewer.security,
                &ForumAudienceFacts::default(),
            )?
            .allowed);
        }

        let mut facts = match viewer.port_context.as_ref() {
            Some(context) => {
                self.facts_resolver
                    .resolve_for_constraints(
                        tenant_id,
                        context.clone(),
                        &viewer.security,
                        constraints,
                    )
                    .await?
            }
            None => {
                // A contextless owner command may satisfy explicit or role
                // selectors, but an absent trust/membership fact never grants.
                let local = viewer
                    .security
                    .user_id
                    .map(|user_id| ForumAudienceFacts {
                        tenant_id,
                        user_id,
                        ..ForumAudienceFacts::default()
                    })
                    .unwrap_or_default();
                return Ok(ForumAudienceEvaluator::decide(
                    tenant_id,
                    constraints,
                    &viewer.security,
                    &local,
                )?
                .allowed);
            }
        };

        // Local allow/deny/role resolution intentionally skips owner-port calls.
        // Bind an empty local result to the exact viewer so a nonmatching local
        // selector evaluates to NoMatch instead of looking like foreign facts.
        if facts == ForumAudienceFacts::default() {
            let Some(user_id) = viewer.security.user_id else {
                return Err(ForumError::Validation(
                    "Forum topic audience authenticated viewer lost its user identity".to_string(),
                ));
            };
            facts.tenant_id = tenant_id;
            facts.user_id = user_id;
        }

        Ok(
            ForumAudienceEvaluator::decide(tenant_id, constraints, &viewer.security, &facts)?
                .allowed,
        )
    }
}

#[cfg(test)]
#[path = "topic_audience_visibility_tests.rs"]
mod tests;
