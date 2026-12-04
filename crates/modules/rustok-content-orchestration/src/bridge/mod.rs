use std::sync::Arc;

use async_trait::async_trait;
use rustok_blog::{BlogPostRouteOwner, ports::BlogTaxonomyPort};
use rustok_content::{
    ContentOrchestrationBridge, ContentResult, DemotePostToTopicInput, DemotePostToTopicOutput,
    MergeTopicsInput, MergeTopicsOutput, PromoteTopicToPostInput, PromoteTopicToPostOutput,
    SplitTopicInput, SplitTopicOutput,
};
use rustok_core::SecurityContext;
use rustok_core::events::TransactionalEventBus;
use rustok_forum::services::topic_routes::ForumTopicRouteOwner;
use rustok_taxonomy::TaxonomyService;
use sea_orm::{DatabaseConnection, DatabaseTransaction};
use uuid::Uuid;

pub(crate) mod demote;
pub(crate) mod helpers;
pub(crate) mod merge;
pub(crate) mod promote;
pub(crate) mod split;
pub(crate) mod tags;

/// Route owners and the Events publisher used inside conversion transactions.
/// Each owner keeps its own redirect table.
pub(crate) struct OwnerRoutes {
    pub(crate) events: TransactionalEventBus,
    pub(crate) blog: BlogPostRouteOwner,
    pub(crate) forum: ForumTopicRouteOwner,
}

pub struct ServerContentOrchestrationBridge {
    taxonomy: TaxonomyService,
    blog_taxonomy: Arc<dyn BlogTaxonomyPort>,
    routes: OwnerRoutes,
}

impl std::fmt::Debug for ServerContentOrchestrationBridge {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("ServerContentOrchestrationBridge").finish()
    }
}

impl ServerContentOrchestrationBridge {
    pub fn new(db: DatabaseConnection, event_bus: TransactionalEventBus) -> Self {
        Self {
            blog_taxonomy: crate::in_process_blog_taxonomy_port(db.clone()),
            taxonomy: TaxonomyService::with_event_bus(db, event_bus.clone()),
            routes: OwnerRoutes {
                blog: BlogPostRouteOwner::new(event_bus.clone()),
                forum: ForumTopicRouteOwner::new(event_bus.clone()),
                events: event_bus,
            },
        }
    }
}

#[async_trait]
impl ContentOrchestrationBridge for ServerContentOrchestrationBridge {
    async fn promote_topic_to_post(
        &self,
        txn: &DatabaseTransaction,
        tenant_id: Uuid,
        security: &SecurityContext,
        input: &PromoteTopicToPostInput,
    ) -> ContentResult<PromoteTopicToPostOutput> {
        promote::promote_topic_to_post(
            self.blog_taxonomy.as_ref(),
            &self.routes,
            txn,
            tenant_id,
            security,
            input,
        )
        .await
    }

    async fn demote_post_to_topic(
        &self,
        txn: &DatabaseTransaction,
        tenant_id: Uuid,
        actor_id: Option<Uuid>,
        input: &DemotePostToTopicInput,
    ) -> ContentResult<DemotePostToTopicOutput> {
        demote::demote_post_to_topic(
            &self.taxonomy,
            self.blog_taxonomy.as_ref(),
            &self.routes,
            txn,
            tenant_id,
            actor_id,
            input,
        )
        .await
    }

    async fn split_topic(
        &self,
        txn: &DatabaseTransaction,
        tenant_id: Uuid,
        actor_id: Option<Uuid>,
        input: &SplitTopicInput,
    ) -> ContentResult<SplitTopicOutput> {
        split::split_topic(&self.taxonomy, txn, tenant_id, actor_id, input).await
    }

    async fn merge_topics(
        &self,
        txn: &DatabaseTransaction,
        tenant_id: Uuid,
        actor_id: Option<Uuid>,
        input: &MergeTopicsInput,
    ) -> ContentResult<MergeTopicsOutput> {
        merge::merge_topics(&self.routes, txn, tenant_id, actor_id, input).await
    }
}
