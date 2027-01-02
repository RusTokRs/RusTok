use std::sync::Arc;

use async_trait::async_trait;
use rustok_api::{
    Action, HostRuntimeContext, PortActorKind, PortContext, PortError, PortErrorKind, Resource,
    SharedStaticModuleSettingsReader, StorageScope,
};
use rustok_core::SecurityContext;
use rustok_reactions_embedded::ReactionSubjectProviderFactory;
use rustok_reactions_ports::{
    ReactionCatalog, ReactionKey, ReactionProviderError, ReactionProviderResult,
    ReactionSelectionPolicy, ReactionSourceSlug, ReactionSubjectAccess,
    ReactionSubjectAuthorization, ReactionSubjectKind, ReactionSubjectProvider,
    ReactionSubjectRequest,
};
use sea_orm::{
    ColumnTrait, DatabaseConnection, QueryFilter,
    sea_query::{Alias, Expr, ExprTrait},
};
use uuid::Uuid;

use crate::audience::SharedForumAudienceFactsPort;
use crate::entities::{forum_reply, forum_topic};
use crate::error::ForumError;
use crate::notification_recipient::{
    ForumNotificationRecipientContextResolver, SharedForumNotificationRecipientContextPort,
};
use crate::services::{
    ForumSettingsProviders, ForumTopicAudienceViewer, ForumTopicAudienceVisibilityService,
    ForumTopicVisibilityScope, RevisionService, enforce_scope,
};
use crate::state_machine::{ReplyStatus, TopicStatus};

pub const FORUM_REACTION_SOURCE: &str = "forum";
pub const FORUM_TOPIC_REACTION_KIND: &str = "topic";
pub const FORUM_REPLY_REACTION_KIND: &str = "reply";
pub const FORUM_REACTION_V1_KEY: &str = "like";
#[cfg(test)]
pub const FORUM_USE_REACTIONS_SETTING: &str = "use_reactions";

#[derive(Clone, Default)]
pub struct ForumReactionSubjectProviderFactory;

impl ReactionSubjectProviderFactory for ForumReactionSubjectProviderFactory {
    fn source(&self) -> ReactionSourceSlug {
        forum_reaction_source()
    }

    fn build(
        &self,
        host: &HostRuntimeContext,
    ) -> ReactionProviderResult<Arc<dyn ReactionSubjectProvider>> {
        Ok(Arc::new(
            ForumReactionSubjectProvider::new(
                host.db_clone(),
                host.shared_get::<SharedForumNotificationRecipientContextPort>(),
                host.shared_get::<SharedForumAudienceFactsPort>(),
                host.shared_get::<SharedStaticModuleSettingsReader>(),
            )
            .with_taxonomy_port(
                host.shared_get::<Arc<dyn crate::ForumTaxonomyPort>>()
                    .unwrap_or_else(|| Arc::new(crate::NoopForumTaxonomyPort)),
            ),
        ))
    }
}

#[derive(Clone)]
struct ForumReactionSubjectProvider {
    db: DatabaseConnection,
    recipient_context_port: Option<SharedForumNotificationRecipientContextPort>,
    facts_port: Option<SharedForumAudienceFactsPort>,
    settings_reader: Option<SharedStaticModuleSettingsReader>,
    taxonomy_port: Arc<dyn crate::ForumTaxonomyPort>,
}

impl ForumReactionSubjectProvider {
    fn new(
        db: DatabaseConnection,
        recipient_context_port: Option<SharedForumNotificationRecipientContextPort>,
        facts_port: Option<SharedForumAudienceFactsPort>,
        settings_reader: Option<SharedStaticModuleSettingsReader>,
    ) -> Self {
        Self {
            db,
            recipient_context_port,
            facts_port,
            settings_reader,
            taxonomy_port: Arc::new(crate::NoopForumTaxonomyPort),
        }
    }

    fn with_taxonomy_port(mut self, port: Arc<dyn crate::ForumTaxonomyPort>) -> Self {
        self.taxonomy_port = port;
        self
    }

    fn visibility_service(&self) -> ForumTopicAudienceVisibilityService {
        let settings = match self.settings_reader.clone() {
            Some(reader) => ForumSettingsProviders::default().with_static_reader(reader),
            None => ForumSettingsProviders::default(),
        };
        ForumTopicAudienceVisibilityService::new(self.db.clone(), self.facts_port.clone())
            .with_taxonomy_port(self.taxonomy_port.clone())
            .with_settings_providers(settings)
    }

    async fn reactions_enabled(&self, storage: StorageScope) -> ReactionProviderResult<bool> {
        let Some(settings_reader) = self.settings_reader.as_ref() else {
            return Err(ReactionProviderError::CapabilityUnavailable { retryable: false });
        };
        let Some(snapshot) = settings_reader
            .settings(storage.for_adapter(), crate::services::FORUM_MODULE_SLUG)
            .await
            .map_err(|error| match error.kind {
                PortErrorKind::Timeout | PortErrorKind::Unavailable => {
                    ReactionProviderError::CapabilityUnavailable { retryable: true }
                }
                PortErrorKind::InvariantViolation => {
                    ReactionProviderError::Internal { retryable: false }
                }
                _ => ReactionProviderError::InvalidRequest,
            })?
        else {
            return Ok(false);
        };
        if snapshot.enabled != Some(true) {
            return Ok(false);
        }
        let settings = serde_json::from_value::<crate::dto::ForumModuleSettings>(snapshot.settings)
            .map_err(|_| ReactionProviderError::Internal { retryable: false })?;
        settings
            .validate()
            .map_err(|_| ReactionProviderError::Internal { retryable: false })?;
        Ok(settings.use_reactions)
    }

    async fn authorize_topic(
        &self,
        storage: StorageScope,
        context: &PortContext,
        request: &ReactionSubjectRequest,
        actor_id: Option<Uuid>,
    ) -> ReactionProviderResult<ReactionSubjectAuthorization> {
        let subject = &request.subject;
        if !self.reactions_enabled(storage).await? {
            return Ok(ReactionSubjectAuthorization::Unavailable);
        }
        let viewer = self.resolve_viewer(context, storage, actor_id).await?;
        if enforce_scope(viewer.security(), Resource::ForumTopics, Action::Read).is_err() {
            return Ok(ReactionSubjectAuthorization::Unavailable);
        }
        let visibility = self.visibility_service();
        let scope = ForumTopicVisibilityScope::storefront_for_viewer(
            context.channel.as_deref(),
            viewer.is_authenticated(),
        )
        .map_err(map_forum_error)?;
        let Some(admission) = visibility
            .admit_exact_read(storage, subject.subject_id(), Some(&scope), &viewer)
            .await
            .map_err(map_forum_error)?
        else {
            return Ok(ReactionSubjectAuthorization::Unavailable);
        };
        let Some(topic) = self
            .load_active_topic(storage, subject.subject_id())
            .await?
        else {
            return Ok(ReactionSubjectAuthorization::Unavailable);
        };
        if topic.status != TopicStatus::Open {
            return Ok(ReactionSubjectAuthorization::Unavailable);
        }
        if !visibility
            .exact_read_still_current(storage, &admission, Some(&scope), &viewer)
            .await
            .map_err(map_forum_error)?
        {
            return Ok(ReactionSubjectAuthorization::Unavailable);
        }
        let current_revision = RevisionService::new(self.db.clone())
            .current_topic_revision(storage, topic.id)
            .await
            .map_err(map_forum_error)?;
        self.allow_exact_revision(request, current_revision)
    }

    async fn authorize_reply(
        &self,
        storage: StorageScope,
        context: &PortContext,
        request: &ReactionSubjectRequest,
        actor_id: Option<Uuid>,
    ) -> ReactionProviderResult<ReactionSubjectAuthorization> {
        let subject = &request.subject;
        if !self.reactions_enabled(storage).await? {
            return Ok(ReactionSubjectAuthorization::Unavailable);
        }
        let viewer = self.resolve_viewer(context, storage, actor_id).await?;
        let visibility = self.visibility_service();
        if enforce_scope(viewer.security(), Resource::ForumTopics, Action::Read).is_err()
            || enforce_scope(viewer.security(), Resource::ForumReplies, Action::Read).is_err()
            || (!viewer.is_authenticated()
                && !visibility
                    .anonymous_reading_allowed(storage)
                    .await
                    .map_err(map_forum_error)?)
        {
            return Ok(ReactionSubjectAuthorization::Unavailable);
        }
        let Some(initial_reply) = self
            .load_active_reply(storage, subject.subject_id())
            .await?
        else {
            return Ok(ReactionSubjectAuthorization::Unavailable);
        };
        if initial_reply.status != ReplyStatus::Approved {
            return Ok(ReactionSubjectAuthorization::Unavailable);
        }
        let scope = ForumTopicVisibilityScope::storefront_for_viewer(
            context.channel.as_deref(),
            viewer.is_authenticated(),
        )
        .map_err(map_forum_error)?;
        let Some(admission) = visibility
            .admit_exact_read(storage, initial_reply.topic_id, Some(&scope), &viewer)
            .await
            .map_err(map_forum_error)?
        else {
            return Ok(ReactionSubjectAuthorization::Unavailable);
        };
        let Some(reply) = self
            .load_active_reply(storage, subject.subject_id())
            .await?
        else {
            return Ok(ReactionSubjectAuthorization::Unavailable);
        };
        if reply.status != ReplyStatus::Approved || reply.topic_id != initial_reply.topic_id {
            return Ok(ReactionSubjectAuthorization::Unavailable);
        }
        if !visibility
            .exact_read_still_current(storage, &admission, Some(&scope), &viewer)
            .await
            .map_err(map_forum_error)?
        {
            return Ok(ReactionSubjectAuthorization::Unavailable);
        }
        let Some(current) = self.load_active_reply(storage, reply.id).await? else {
            return Ok(ReactionSubjectAuthorization::Unavailable);
        };
        if current != reply {
            return Ok(ReactionSubjectAuthorization::Unavailable);
        }
        let current_revision = RevisionService::new(self.db.clone())
            .current_reply_revision(storage, reply.id)
            .await
            .map_err(map_forum_error)?;
        self.allow_exact_revision(request, current_revision)
    }

    fn allow_exact_revision(
        &self,
        request: &ReactionSubjectRequest,
        current_revision: u64,
    ) -> ReactionProviderResult<ReactionSubjectAuthorization> {
        if request.subject.subject_revision() != current_revision {
            return Err(ReactionProviderError::Conflict);
        }
        Ok(ReactionSubjectAuthorization::Allowed {
            canonical_subject: request.subject.clone(),
            catalog: forum_reaction_catalog_v1()?,
        })
    }

    async fn resolve_viewer(
        &self,
        context: &PortContext,
        storage: StorageScope,
        actor_id: Option<Uuid>,
    ) -> ReactionProviderResult<ForumTopicAudienceViewer> {
        let Some(actor_id) = actor_id else {
            if context.actor.kind == PortActorKind::User {
                return Err(ReactionProviderError::InvalidRequest);
            }
            return Ok(ForumTopicAudienceViewer::public());
        };

        match context.actor.kind {
            PortActorKind::User => {
                let context_actor = Uuid::parse_str(&context.actor.id)
                    .map_err(|_| ReactionProviderError::InvalidRequest)?;
                if context_actor != actor_id {
                    return Err(ReactionProviderError::InvalidRequest);
                }
                let security =
                    SecurityContext::try_from_port_context(context).map_err(map_port_error)?;
                ForumTopicAudienceViewer::authenticated(security, context.clone())
                    .map_err(map_forum_error)
            }
            PortActorKind::Service | PortActorKind::System => {
                let recipient = ForumNotificationRecipientContextResolver::new(
                    self.recipient_context_port.clone(),
                )
                .resolve(context.clone(), storage, actor_id)
                .await
                .map_err(map_forum_error)?;
                recipient.into_topic_viewer().map_err(map_forum_error)
            }
        }
    }

    async fn load_active_topic(
        &self,
        storage: StorageScope,
        topic_id: Uuid,
    ) -> ReactionProviderResult<Option<forum_topic::Model>> {
        crate::services::topic::live_topic_rows(storage)
            .filter(forum_topic::Column::Id.eq(topic_id))
            .one(&self.db)
            .await
            .map_err(database_error)
    }

    async fn load_active_reply(
        &self,
        storage: StorageScope,
        reply_id: Uuid,
    ) -> ReactionProviderResult<Option<forum_reply::Model>> {
        storage
            .rows::<forum_reply::Entity>()
            .filter(forum_reply::Column::Id.eq(reply_id))
            .filter(Expr::col((forum_reply::Entity, Alias::new("deleted_at"))).is_null())
            .one(&self.db)
            .await
            .map_err(database_error)
    }
}

#[async_trait]
impl ReactionSubjectProvider for ForumReactionSubjectProvider {
    fn source(&self) -> ReactionSourceSlug {
        forum_reaction_source()
    }

    fn display_name(&self) -> &'static str {
        "Forum"
    }

    fn supported_kinds(&self) -> Vec<ReactionSubjectKind> {
        vec![forum_topic_reaction_kind(), forum_reply_reaction_kind()]
    }

    async fn authorize(
        &self,
        context: PortContext,
        request: ReactionSubjectRequest,
    ) -> ReactionProviderResult<ReactionSubjectAuthorization> {
        request
            .validate()
            .map_err(|_| ReactionProviderError::InvalidRequest)?;
        let storage = StorageScope::from_port(&context).map_err(map_port_error)?;
        if !storage.matches(request.subject.tenant_id())
            || request.subject.source().as_str() != FORUM_REACTION_SOURCE
        {
            return Err(ReactionProviderError::InvalidRequest);
        }

        let actor_id = actor_id_for_access(&request.access);
        match request.subject.kind().as_str() {
            FORUM_TOPIC_REACTION_KIND => {
                self.authorize_topic(storage, &context, &request, actor_id)
                    .await
            }
            FORUM_REPLY_REACTION_KIND => {
                self.authorize_reply(storage, &context, &request, actor_id)
                    .await
            }
            _ => Err(ReactionProviderError::InvalidRequest),
        }
    }
}

fn actor_id_for_access(access: &ReactionSubjectAccess) -> Option<Uuid> {
    match access {
        ReactionSubjectAccess::Read { actor_id } => *actor_id,
        ReactionSubjectAccess::Apply { command } => Some(command.identity().actor_id()),
    }
}

fn forum_reaction_catalog_v1() -> ReactionProviderResult<ReactionCatalog> {
    ReactionCatalog::try_new(
        ReactionSelectionPolicy::Single,
        vec![
            ReactionKey::new(FORUM_REACTION_V1_KEY)
                .map_err(|_| ReactionProviderError::Internal { retryable: false })?,
        ],
    )
    .map_err(|_| ReactionProviderError::Internal { retryable: false })
}

fn forum_reaction_source() -> ReactionSourceSlug {
    // INVARIANT: FORUM_REACTION_SOURCE is a compile-time constant matching validated slug format.
    ReactionSourceSlug::new(FORUM_REACTION_SOURCE)
        .expect("Forum reaction source constant must remain valid")
}

fn forum_topic_reaction_kind() -> ReactionSubjectKind {
    // INVARIANT: FORUM_TOPIC_REACTION_KIND is a compile-time constant matching validated kind format.
    ReactionSubjectKind::new(FORUM_TOPIC_REACTION_KIND)
        .expect("Forum topic reaction kind constant must remain valid")
}

fn forum_reply_reaction_kind() -> ReactionSubjectKind {
    // INVARIANT: FORUM_REPLY_REACTION_KIND is a compile-time constant matching validated kind format.
    ReactionSubjectKind::new(FORUM_REPLY_REACTION_KIND)
        .expect("Forum reply reaction kind constant must remain valid")
}

fn database_error(_error: sea_orm::DbErr) -> ReactionProviderError {
    ReactionProviderError::Internal { retryable: true }
}

fn map_port_error(error: PortError) -> ReactionProviderError {
    match error.kind {
        PortErrorKind::Validation => ReactionProviderError::InvalidRequest,
        PortErrorKind::Forbidden | PortErrorKind::NotFound => ReactionProviderError::Unavailable,
        PortErrorKind::Conflict => ReactionProviderError::Conflict,
        PortErrorKind::Timeout | PortErrorKind::Unavailable => {
            ReactionProviderError::CapabilityUnavailable { retryable: true }
        }
        PortErrorKind::InvariantViolation => ReactionProviderError::Internal { retryable: false },
    }
}

fn map_forum_error(error: ForumError) -> ReactionProviderError {
    match error {
        ForumError::CapabilityUnavailable { .. } => {
            ReactionProviderError::CapabilityUnavailable { retryable: false }
        }
        ForumError::CapabilityFailure { retryable, .. } => {
            ReactionProviderError::CapabilityUnavailable { retryable }
        }
        ForumError::Validation(_) => ReactionProviderError::InvalidRequest,
        ForumError::RelationRevisionUnavailable => {
            ReactionProviderError::Internal { retryable: false }
        }
        ForumError::RelationRevisionConflict => ReactionProviderError::Conflict,
        ForumError::Database(_) => ReactionProviderError::Internal { retryable: true },
        ForumError::Internal(error) => ReactionProviderError::Internal {
            // Only explicitly external dependency failures are expected to
            // recover on retry. Persisted-state/internal invariants must fail
            // closed instead of being reported as transient outages.
            retryable: matches!(error, rustok_core::Error::External(_)),
        },
        _ => ReactionProviderError::Unavailable,
    }
}

#[cfg(test)]
mod tests {
    use rustok_api::{PortActor, StaticModuleSettingsReader, StaticModuleSettingsSnapshot};
    use rustok_reactions_ports::{ReactionSelectionPolicy, ReactionSubjectRef};
    use sea_orm::Database;

    use super::*;

    struct PrivateForumWithReactions;

    #[async_trait]
    impl StaticModuleSettingsReader for PrivateForumWithReactions {
        async fn settings(
            &self,
            _tenant_id: Uuid,
            module_slug: &str,
        ) -> Result<Option<StaticModuleSettingsSnapshot>, PortError> {
            assert_eq!(module_slug, "forum");
            Ok(Some(StaticModuleSettingsSnapshot {
                enabled: Some(true),
                settings: serde_json::json!({
                    "use_reactions": true,
                    "allow_anonymous_reading": false
                }),
            }))
        }
    }

    #[tokio::test]
    async fn anonymous_reaction_on_private_topic_is_unavailable_before_row_lookup() {
        // No Forum tables: a public reaction read must deny from current owner
        // settings, rather than probing the topic or returning a stale count.
        let db = Database::connect("sqlite::memory:").await.expect("sqlite");
        let tenant_id = Uuid::new_v4();
        let subject = ReactionSubjectRef::new(
            tenant_id,
            forum_reaction_source(),
            forum_topic_reaction_kind(),
            Uuid::new_v4(),
            1,
        )
        .expect("topic subject");
        let provider = ForumReactionSubjectProvider::new(
            db,
            None,
            None,
            Some(SharedStaticModuleSettingsReader(Arc::new(
                PrivateForumWithReactions,
            ))),
        );
        let result = provider
            .authorize(
                PortContext::new(
                    tenant_id.to_string(),
                    PortActor::service("anonymous-reaction-check"),
                    "en",
                    "anonymous-reaction-check",
                ),
                ReactionSubjectRequest {
                    subject,
                    access: ReactionSubjectAccess::Read { actor_id: None },
                },
            )
            .await
            .expect("private reaction eligibility");
        assert_eq!(result, ReactionSubjectAuthorization::Unavailable);
    }

    #[test]
    fn forum_catalog_is_single_like_without_vote_reinterpretation() {
        let catalog = forum_reaction_catalog_v1().expect("fixed catalog should be valid");
        assert_eq!(catalog.selection(), ReactionSelectionPolicy::Single);
        assert_eq!(catalog.keys().len(), 1);
        assert_eq!(catalog.keys()[0].as_str(), FORUM_REACTION_V1_KEY);
    }

    #[test]
    fn forum_setting_uses_canonical_key() {
        assert_eq!(FORUM_USE_REACTIONS_SETTING, "use_reactions");
    }

    #[test]
    fn unavailable_owner_revision_is_not_reported_as_transient() {
        assert!(matches!(
            map_forum_error(ForumError::RelationRevisionUnavailable),
            ReactionProviderError::Internal { retryable: false }
        ));
    }
}
