use std::sync::Arc;
use uuid::Uuid;

use rustok_api::{
    SharedStaticModuleSettingsReader, SharedStaticModuleSettingsTransactionReader,
    graphql::GraphqlRuntimeInputs,
};
use rustok_core::events::TransactionalEventBus;
use rustok_media_ports::{
    MediaAssetPorts, MediaAssetReadPort, MediaOwnReadyImageProvider, MediaPublicImageProvider,
};
use rustok_notifications_embedded::NotificationInboxReconciliationInspectPortFactory;
use rustok_notifications_ports::NotificationInboxReconciliationInspectPort;
use rustok_profiles_ports::ProfileSummaryReader;
use sea_orm::DatabaseConnection;

use crate::moderation_report::SharedForumModerationReportPort;
use crate::ports::taxonomy::ForumTaxonomyPort;
use crate::services::moderation_report::ForumModerationReportService;
use crate::{
    ForumCategoryAudienceReadService, ForumReplyAudienceReadService, ForumSettingsProviders,
    ForumStorefrontReadStateService, ForumTopicAudienceListService, ForumTopicAudienceReadService,
    ForumVisibilityScopedReadStateService, ModerationService, ReplyService,
    SharedForumAudienceFactsPort, SharedForumPostingPolicyFactsComposer, SubscriptionService,
    TopicService, VoteService,
};

/// Manifest-attached Forum GraphQL runtime capabilities.
///
/// The optional facts port is published by the host runtime extension registry.
/// Its absence is preserved so locally decidable create, moderation, and read
/// policies continue to work while trust, Channel, or Groups facts fail closed
/// in owners.
#[derive(Clone, Default)]
pub struct ForumGraphqlRuntimeData {
    flex_runtime: Option<crate::ForumTopicFlexRuntime>,
    event_bus: Option<TransactionalEventBus>,
    audience_facts: Option<SharedForumAudienceFactsPort>,
    posting_policy_facts: Option<SharedForumPostingPolicyFactsComposer>,
    moderation_report: Option<SharedForumModerationReportPort>,
    settings_providers: ForumSettingsProviders,
    attachment_hold_media: Option<Arc<dyn MediaAssetReadPort>>,
    notification_reconciliation: Option<Arc<dyn NotificationInboxReconciliationInspectPort>>,
    taxonomy_port: Option<Arc<dyn ForumTaxonomyPort>>,
    mention_reader: Option<crate::SharedForumMentionReader>,
    profile_summary_reader: Option<Arc<dyn ProfileSummaryReader>>,
    public_images: Option<MediaPublicImageProvider>,
    cover_media: Option<MediaAssetPorts>,
    own_images: Option<MediaOwnReadyImageProvider>,
}

/// Error returned when initializing Forum GraphQL runtime data fails.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
#[error("{0}")]
pub struct ForumGraphqlRuntimeError(pub String);

impl From<&str> for ForumGraphqlRuntimeError {
    fn from(s: &str) -> Self {
        Self(s.to_string())
    }
}

impl From<String> for ForumGraphqlRuntimeError {
    fn from(s: String) -> Self {
        Self(s)
    }
}

impl From<ForumGraphqlRuntimeError> for String {
    fn from(e: ForumGraphqlRuntimeError) -> Self {
        e.0
    }
}

pub fn attach_schema_data(
    inputs: &GraphqlRuntimeInputs,
) -> Result<ForumGraphqlRuntimeData, ForumGraphqlRuntimeError> {
    let settings_providers = ForumSettingsProviders::from_optional_readers(
        inputs.shared_get::<SharedStaticModuleSettingsReader>(),
        inputs.shared_get::<SharedStaticModuleSettingsTransactionReader>(),
    );

    let attachment_hold_media = inputs.shared_get::<Arc<dyn MediaAssetReadPort>>();
    let notification_reconciliation = inputs
        .shared_get::<Arc<dyn NotificationInboxReconciliationInspectPortFactory>>()
        .and_then(|factory| factory.build(inputs.host()).ok());
    let taxonomy_port = inputs.shared_get::<Arc<dyn ForumTaxonomyPort>>();

    Ok(ForumGraphqlRuntimeData {
        flex_runtime: inputs.shared_get(),
        event_bus: inputs.shared_get::<TransactionalEventBus>(),
        audience_facts: inputs.shared_get::<SharedForumAudienceFactsPort>(),
        posting_policy_facts: inputs.shared_get::<SharedForumPostingPolicyFactsComposer>(),
        moderation_report: inputs.shared_get::<SharedForumModerationReportPort>(),
        settings_providers,
        attachment_hold_media,
        notification_reconciliation,
        taxonomy_port,
        mention_reader: inputs.shared_get::<crate::SharedForumMentionReader>(),
        profile_summary_reader: inputs.shared_get::<Arc<dyn ProfileSummaryReader>>(),
        public_images: inputs.shared_get::<MediaPublicImageProvider>(),
        cover_media: inputs.shared_get::<MediaAssetPorts>(),
        own_images: inputs.shared_get::<MediaOwnReadyImageProvider>(),
    })
}

impl ForumGraphqlRuntimeData {
    pub(super) fn with_request_event_bus(
        mut self,
        event_bus: Option<&TransactionalEventBus>,
    ) -> Self {
        if self.event_bus.is_none() {
            self.event_bus = event_bus.cloned();
        }
        self
    }

    pub(crate) async fn anonymous_reading_allowed(
        &self,
        tenant_id: Uuid,
    ) -> crate::error::ForumResult<bool> {
        self.settings_providers
            .anonymous_reading_allowed(tenant_id)
            .await
    }

    pub(super) fn profile_summary_reader(&self) -> Option<&dyn ProfileSummaryReader> {
        self.profile_summary_reader.as_deref()
    }

    pub(crate) fn public_image_provider(&self) -> Option<MediaPublicImageProvider> {
        self.public_images.clone()
    }

    pub(crate) fn member_card_service(
        &self,
        db: DatabaseConnection,
    ) -> crate::services::user_stats::ForumMemberCardService {
        crate::services::user_stats::ForumMemberCardService::new(
            db,
            self.profile_summary_reader.clone(),
        )
        .with_avatar_provider(self.public_images.clone())
    }

    pub(crate) fn flex_runtime(&self) -> Option<crate::ForumTopicFlexRuntime> {
        self.flex_runtime.clone()
    }

    pub(crate) fn taxonomy_port(&self) -> Arc<dyn ForumTaxonomyPort> {
        self.taxonomy_port
            .clone()
            .unwrap_or_else(|| Arc::new(crate::NoopForumTaxonomyPort))
    }

    pub(crate) fn topic_cover_editor(
        &self,
        db: DatabaseConnection,
        security: rustok_core::SecurityContext,
        context: rustok_api::PortContext,
    ) -> Option<(
        crate::ForumAttachmentRelationService,
        crate::ForumTopicCoverScope,
    )> {
        let media = self.cover_media.as_ref()?;
        Some((
            crate::ForumAttachmentRelationService::new(db, media.write())
                .with_cover_images(media.read()),
            crate::ForumTopicCoverScope {
                security,
                context,
                settings: self.settings_providers.clone(),
                audience_facts: self.audience_facts.clone(),
                taxonomy: self.taxonomy_port(),
                own_images: self.own_images.clone(),
            },
        ))
    }

    pub(crate) fn attachment_hold_reconciliation_media(
        &self,
    ) -> Option<Arc<dyn MediaAssetReadPort>> {
        self.attachment_hold_media.clone()
    }

    pub(crate) fn notification_reconciliation_port(
        &self,
    ) -> Option<Arc<dyn NotificationInboxReconciliationInspectPort>> {
        self.notification_reconciliation.clone()
    }

    pub(crate) fn category_service(&self, db: DatabaseConnection) -> crate::CategoryService {
        let mut service = crate::CategoryService::new(db);
        if let Some(event_bus) = self.event_bus.clone() {
            service = service.with_event_bus(event_bus);
        }
        if let Some(taxonomy) = self.taxonomy_port.clone() {
            service = service.with_taxonomy_port(taxonomy);
        }
        service
    }

    pub(crate) fn category_route_service(
        &self,
        db: DatabaseConnection,
    ) -> crate::ForumCategoryRouteService {
        let service = crate::ForumCategoryRouteService::new(db);
        match self.taxonomy_port.clone() {
            Some(port) => service.with_port(port),
            None => service,
        }
    }

    pub(crate) fn category_audience_read_service(
        &self,
        db: DatabaseConnection,
    ) -> ForumCategoryAudienceReadService {
        let service = match self.audience_facts.clone() {
            Some(facts) => ForumCategoryAudienceReadService::with_audience_facts(db, facts),
            None => ForumCategoryAudienceReadService::new(db),
        };
        let service = match self.taxonomy_port.clone() {
            Some(port) => service.with_taxonomy_port(port),
            None => service,
        };
        service.with_settings_providers(self.settings_providers.clone())
    }

    pub(crate) fn topic_service(
        &self,
        db: DatabaseConnection,
        event_bus: TransactionalEventBus,
    ) -> TopicService {
        let mut service = match self.audience_facts.clone() {
            Some(facts) => TopicService::with_audience_facts(db, event_bus, facts),
            None => TopicService::new(db, event_bus),
        };
        if let Some(taxonomy) = self.taxonomy_port.clone() {
            service = service.with_taxonomy_port(taxonomy);
        }
        let service = service
            .with_flex_runtime(self.flex_runtime.clone())
            .with_settings_providers(self.settings_providers.clone())
            .with_mention_reader(self.mention_reader.clone());
        match self.posting_policy_facts.clone() {
            Some(composer) => service.with_posting_policy_facts(composer),
            None => service,
        }
    }

    pub(crate) fn moderation_report_service(
        &self,
        db: DatabaseConnection,
    ) -> ForumModerationReportService {
        let service = ForumModerationReportService::new(
            db,
            self.audience_facts.clone(),
            self.moderation_report.clone(),
        );
        match self.taxonomy_port.clone() {
            Some(port) => service.with_taxonomy_port(port),
            None => service,
        }
    }

    pub(crate) fn quote_content_read_service(
        &self,
        db: DatabaseConnection,
    ) -> crate::ForumQuoteContentReadService {
        let service = crate::ForumQuoteContentReadService::new(db, self.audience_facts.clone())
            .with_settings_providers(self.settings_providers.clone());
        match self.taxonomy_port.clone() {
            Some(port) => service.with_taxonomy_port(port),
            None => service,
        }
    }

    pub(crate) fn quote_command_service(
        &self,
        db: DatabaseConnection,
    ) -> crate::ForumQuoteCommandService {
        let mut service = crate::ForumQuoteCommandService::new(db)
            .with_settings_providers(self.settings_providers.clone())
            .with_quote_audience_facts(self.audience_facts.clone())
            .with_mention_reader(self.mention_reader.clone());
        if let Some(taxonomy) = self.taxonomy_port.clone() {
            service = service.with_taxonomy_port(taxonomy);
        }
        match self.event_bus.clone() {
            Some(event_bus) => service.with_event_bus(event_bus),
            None => service,
        }
    }

    pub(crate) fn vote_service(&self, db: DatabaseConnection) -> VoteService {
        let mut service =
            VoteService::new(db).with_settings_providers(self.settings_providers.clone());
        if let Some(event_bus) = self.event_bus.clone() {
            service = service.with_event_bus(event_bus);
        }
        let service = match self.taxonomy_port.clone() {
            Some(port) => service.with_taxonomy_port(port),
            None => service,
        };
        match self.audience_facts.clone() {
            Some(facts) => service.with_audience_facts(facts),
            None => service,
        }
    }

    pub(crate) fn subscription_service(&self, db: DatabaseConnection) -> SubscriptionService {
        let service = SubscriptionService::new(db);
        let service = match self.taxonomy_port.clone() {
            Some(port) => service.with_taxonomy_port(port),
            None => service,
        };
        match self.audience_facts.clone() {
            Some(facts) => service.with_audience_facts(facts),
            None => service,
        }
    }

    pub(crate) fn reply_service(
        &self,
        db: DatabaseConnection,
        event_bus: TransactionalEventBus,
    ) -> ReplyService {
        let service = match self.audience_facts.clone() {
            Some(facts) => ReplyService::with_audience_facts(db, event_bus, facts),
            None => ReplyService::new(db, event_bus),
        };
        let service = match self.taxonomy_port.clone() {
            Some(port) => service.with_taxonomy_port(port),
            None => service,
        };
        let service = service
            .with_settings_providers(self.settings_providers.clone())
            .with_mention_reader(self.mention_reader.clone());
        match self.posting_policy_facts.clone() {
            Some(composer) => service.with_posting_policy_facts(composer),
            None => service,
        }
    }

    pub(crate) fn reply_audience_read_service(
        &self,
        db: DatabaseConnection,
        event_bus: TransactionalEventBus,
    ) -> ForumReplyAudienceReadService {
        let service = match self.audience_facts.clone() {
            Some(facts) => ForumReplyAudienceReadService::with_audience_facts(db, event_bus, facts),
            None => ForumReplyAudienceReadService::new(db, event_bus),
        };
        let service = match self.taxonomy_port.clone() {
            Some(port) => service.with_taxonomy_port(port),
            None => service,
        };
        service.with_settings_providers(self.settings_providers.clone())
    }

    pub(crate) fn moderation_service(
        &self,
        db: DatabaseConnection,
        event_bus: TransactionalEventBus,
    ) -> ModerationService {
        let service = match self.audience_facts.clone() {
            Some(facts) => ModerationService::with_audience_facts(db, event_bus, facts),
            None => ModerationService::new(db, event_bus),
        };
        service.with_taxonomy_port(self.taxonomy_port())
    }

    pub(crate) fn topic_audience_read_service(
        &self,
        db: DatabaseConnection,
        event_bus: TransactionalEventBus,
    ) -> ForumTopicAudienceReadService {
        let service = match self.audience_facts.clone() {
            Some(facts) => ForumTopicAudienceReadService::with_audience_facts(db, event_bus, facts),
            None => ForumTopicAudienceReadService::new(db, event_bus),
        };
        let service = match self.taxonomy_port.clone() {
            Some(port) => service.with_taxonomy_port(port),
            None => service,
        };
        service
            .with_flex_runtime(self.flex_runtime.clone())
            .with_settings_providers(self.settings_providers.clone())
    }

    /// Owner-resolved default ordering for a list without explicit `order`.
    pub(crate) async fn default_topic_order(
        &self,
        tenant_id: Uuid,
    ) -> crate::error::ForumResult<crate::ForumTopicListOrder> {
        self.settings_providers.default_topic_order(tenant_id).await
    }

    /// Tenant default page size for topic lists when a request omits `perPage`.
    pub(crate) async fn default_topics_per_page(
        &self,
        tenant_id: Uuid,
    ) -> crate::error::ForumResult<u64> {
        self.settings_providers
            .default_topics_per_page(tenant_id)
            .await
    }

    /// Tenant default page size for reply lists when a request omits `perPage`.
    pub(crate) async fn default_replies_per_page(
        &self,
        tenant_id: Uuid,
    ) -> crate::error::ForumResult<u64> {
        self.settings_providers
            .default_replies_per_page(tenant_id)
            .await
    }

    pub(crate) fn topic_audience_list_service(
        &self,
        db: DatabaseConnection,
        event_bus: TransactionalEventBus,
    ) -> ForumTopicAudienceListService {
        let service = match self.audience_facts.clone() {
            Some(facts) => ForumTopicAudienceListService::with_audience_facts(db, event_bus, facts),
            None => ForumTopicAudienceListService::new(db, event_bus),
        };
        let service = match self.taxonomy_port.clone() {
            Some(port) => service.with_taxonomy_port(port),
            None => service,
        };
        service
            .with_flex_runtime(self.flex_runtime.clone())
            .with_settings_providers(self.settings_providers.clone())
    }

    pub(crate) fn storefront_read_state_service(
        &self,
        db: DatabaseConnection,
        event_bus: TransactionalEventBus,
    ) -> ForumStorefrontReadStateService {
        let service = match self.audience_facts.clone() {
            Some(facts) => {
                ForumStorefrontReadStateService::with_audience_facts(db, event_bus, facts)
            }
            None => ForumStorefrontReadStateService::new(db, event_bus),
        };
        let service = match self.taxonomy_port.clone() {
            Some(port) => service.with_taxonomy_port(port),
            None => service,
        };
        service
            .with_flex_runtime(self.flex_runtime.clone())
            .with_settings_providers(self.settings_providers.clone())
    }

    pub(crate) fn visibility_scoped_read_state_service(
        &self,
        db: DatabaseConnection,
    ) -> ForumVisibilityScopedReadStateService {
        let service = match self.audience_facts.clone() {
            Some(facts) => ForumVisibilityScopedReadStateService::with_audience_facts(db, facts),
            None => ForumVisibilityScopedReadStateService::new(db),
        };
        match self.taxonomy_port.clone() {
            Some(port) => service.with_taxonomy_port(port),
            None => service,
        }
    }
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;

    use async_trait::async_trait;
    use rustok_api::{HostRuntimeContext, PortContext, PortError};
    use sea_orm::Database;

    use crate::{ForumAudienceFacts, ForumAudienceFactsPort, ForumAudienceFactsRequest};

    use super::*;

    struct StaticFactsPort;

    #[async_trait]
    impl ForumAudienceFactsPort for StaticFactsPort {
        async fn resolve_forum_audience_facts(
            &self,
            _context: PortContext,
            request: ForumAudienceFactsRequest,
        ) -> Result<ForumAudienceFacts, PortError> {
            Ok(ForumAudienceFacts {
                tenant_id: request.tenant_id,
                user_id: request.user_id,
                ..ForumAudienceFacts::default()
            })
        }
    }

    #[tokio::test]
    async fn schema_factory_consumes_host_published_audience_facts_without_db_discovery() {
        let db = Database::connect("sqlite::memory:")
            .await
            .expect("GraphQL runtime test database should connect");
        let facts: SharedForumAudienceFactsPort = Arc::new(StaticFactsPort);
        let inputs =
            GraphqlRuntimeInputs::new(HostRuntimeContext::new(db).with_shared_value(facts.clone()));

        let runtime =
            attach_schema_data(&inputs).expect("Forum GraphQL runtime should materialize");
        assert!(runtime.audience_facts.is_some());
    }

    #[tokio::test]
    async fn schema_factory_preserves_optional_provider_absence() {
        let db = Database::connect("sqlite::memory:")
            .await
            .expect("GraphQL runtime test database should connect");
        let inputs = GraphqlRuntimeInputs::new(HostRuntimeContext::new(db));

        let runtime =
            attach_schema_data(&inputs).expect("Forum GraphQL runtime should materialize");
        assert!(runtime.audience_facts.is_none());
        assert!(runtime.attachment_hold_media.is_none());
        assert!(runtime.notification_reconciliation.is_none());
    }

    #[tokio::test]
    async fn schema_factory_consumes_host_published_media_reader() {
        let db = Database::connect("sqlite::memory:")
            .await
            .expect("in-memory sqlite should connect");
        let storage = rustok_storage::StorageRuntime::local(&rustok_storage::LocalStorageConfig {
            base_dir: std::env::temp_dir()
                .join(format!(
                    "rustok-forum-media-runtime-{}",
                    uuid::Uuid::new_v4()
                ))
                .display()
                .to_string(),
            base_url: String::new(),
            fsync: false,
        })
        .expect("local storage runtime should initialize");
        let media: Arc<dyn MediaAssetReadPort> =
            Arc::new(rustok_media::MediaService::new(db.clone(), storage));
        let host = HostRuntimeContext::new(db).with_shared_value(media);
        let inputs = GraphqlRuntimeInputs::new(host);

        let runtime =
            attach_schema_data(&inputs).expect("Forum GraphQL runtime should materialize");
        assert!(runtime.attachment_hold_media.is_some());
    }
}
