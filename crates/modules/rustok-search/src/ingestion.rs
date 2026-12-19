#![allow(clippy::items_after_test_module)]

use std::{collections::BTreeMap, sync::Arc};

use async_trait::async_trait;
use sea_orm::DatabaseConnection;
use uuid::Uuid;

use rustok_core::Error;
use rustok_core::events::{EventHandler, HandlerResult};
use rustok_events::{
    ContractEventEnvelope, ContractEventPayload, DomainEvent, EventEnvelope,
    InventoryReservationEvent,
};
use rustok_search_ports::embedded::SOURCE_REINDEX_TARGET_PREFIX;
use rustok_telemetry::metrics;
use tracing::Instrument;

use crate::SearchProjectionSource;
use crate::forum_inbox::{ForumProjectionInbox, ForumProjectionScope};
use crate::projection_driver::SearchProjectionDriver;
use crate::projector::{SearchNativeProjectionScopes, SearchProjector};

const FORUM_INBOX_EVENT_BATCH: usize = 64;
const FORUM_INBOX_OPPORTUNISTIC_BATCH: usize = 8;

#[derive(Clone)]
pub struct SearchIngestionHandler {
    projector: SearchProjector,
    blog_driver: Option<SearchProjectionDriver>,
    forum_driver: Option<SearchProjectionDriver>,
    forum_inbox: Option<ForumProjectionInbox>,
    pages_driver: Option<SearchProjectionDriver>,
    docs_driver: Option<SearchProjectionDriver>,
    additional_drivers: BTreeMap<&'static str, SearchProjectionDriver>,
}

impl SearchIngestionHandler {
    pub fn new(db: DatabaseConnection) -> Self {
        Self::with_forum_source(db, None)
    }

    pub fn with_forum_source(
        db: DatabaseConnection,
        forum_source: Option<Arc<dyn SearchProjectionSource>>,
    ) -> Self {
        Self::with_projection_sources(db, None, forum_source)
    }

    pub fn with_projection_sources(
        db: DatabaseConnection,
        blog_source: Option<Arc<dyn SearchProjectionSource>>,
        forum_source: Option<Arc<dyn SearchProjectionSource>>,
    ) -> Self {
        Self::with_all_projection_sources(db, blog_source, forum_source, None, None)
    }

    pub fn with_all_projection_sources(
        db: DatabaseConnection,
        blog_source: Option<Arc<dyn SearchProjectionSource>>,
        forum_source: Option<Arc<dyn SearchProjectionSource>>,
        pages_source: Option<Arc<dyn SearchProjectionSource>>,
        docs_source: Option<Arc<dyn SearchProjectionSource>>,
    ) -> Self {
        let forum_driver = build_projection_driver(&db, forum_source);
        let forum_inbox = forum_driver
            .as_ref()
            .map(|_| ForumProjectionInbox::new(db.clone()));
        Self {
            projector: SearchProjector::new(db.clone()),
            blog_driver: build_projection_driver(&db, blog_source),
            forum_driver,
            forum_inbox,
            pages_driver: build_projection_driver(&db, pages_source),
            docs_driver: build_projection_driver(&db, docs_source),
            additional_drivers: BTreeMap::new(),
        }
    }

    pub(crate) fn with_native_scopes(
        mut self,
        db: &DatabaseConnection,
        scopes: SearchNativeProjectionScopes,
    ) -> Self {
        self.projector = SearchProjector::with_native_scopes(db.clone(), scopes);
        self
    }

    pub(crate) fn with_additional_projection_sources(
        mut self,
        db: &DatabaseConnection,
        sources: impl IntoIterator<Item = Arc<dyn SearchProjectionSource>>,
    ) -> Self {
        self.additional_drivers
            .extend(sources.into_iter().filter_map(|source| {
                source.reindex_entity_type()?;
                Some((
                    source.source_module(),
                    SearchProjectionDriver::new(db.clone(), source),
                ))
            }));
        self
    }

    async fn rebuild_tenant(&self, tenant_id: Uuid) -> HandlerResult {
        if tenant_id.is_nil() {
            return Err(Error::Validation(
                "tenant_id cannot be nil for search rebuild".to_string(),
            ));
        }
        self.projector.rebuild_tenant(tenant_id).await?;
        for driver in self
            .owner_drivers()
            .into_iter()
            .flatten()
            .chain(self.additional_drivers.values())
        {
            driver.rebuild_tenant(tenant_id).await?;
        }
        Ok(())
    }

    /// The neutral storage drivers of every owner source that Search is hosting.
    ///
    /// Search does not ask which module a driver belongs to: each entry is the same
    /// `SearchProjectionDriver`, scoped by its own source module. The order is
    /// therefore not part of the contract — every driver replaces only its own
    /// `(tenant, source_module)` scope.
    fn owner_drivers(&self) -> [Option<&SearchProjectionDriver>; 4] {
        [
            self.blog_driver.as_ref(),
            self.forum_driver.as_ref(),
            self.pages_driver.as_ref(),
            self.docs_driver.as_ref(),
        ]
    }

    fn product_projection_driver(&self) -> Option<&SearchProjectionDriver> {
        self.additional_drivers.get("commerce")
    }

    fn additional_module_toggle_driver(
        &self,
        module_slug: &str,
    ) -> Option<&SearchProjectionDriver> {
        match module_slug {
            "product" => self.product_projection_driver(),
            // This is the Product storage-source key, not the owning module toggle.
            "commerce" => None,
            other => self.additional_drivers.get(other),
        }
    }

    async fn refresh_product_projection(&self, tenant_id: Uuid, product_id: Uuid) -> HandlerResult {
        refresh_owner_entity(
            self.product_projection_driver(),
            tenant_id,
            "product",
            product_id,
        )
        .await
    }

    async fn rebuild_product_projection_scope(&self, tenant_id: Uuid) -> HandlerResult {
        rebuild_owner_scope(self.product_projection_driver(), tenant_id).await
    }

    async fn handle_reindex_request(
        &self,
        tenant_id: Uuid,
        target_type: &str,
        target_id: Option<Uuid>,
    ) -> HandlerResult {
        if let Some(driver) = target_type
            .strip_prefix(SOURCE_REINDEX_TARGET_PREFIX)
            .and_then(|source| self.additional_drivers.get(source))
        {
            return match (target_id, driver.reindex_entity_type()) {
                (Some(id), Some(entity_type)) => {
                    driver.refresh_entity(tenant_id, entity_type, id).await
                }
                (None, _) => driver.rebuild_tenant(tenant_id).await,
                (Some(_), None) => Err(Error::Internal(
                    "Search owner has no entity reindex contract".into(),
                )),
            };
        }
        match (target_type, target_id) {
            ("search", _) => self.rebuild_tenant(tenant_id).await,
            ("content", Some(node_id)) => self.projector.upsert_node(tenant_id, node_id).await,
            ("content", None) => self.projector.rebuild_content_scope(tenant_id).await,
            ("product", Some(product_id)) => {
                self.refresh_product_projection(tenant_id, product_id).await
            }
            ("product", None) => self.rebuild_product_projection_scope(tenant_id).await,
            ("blog", Some(post_id)) => {
                refresh_owner_entity(self.blog_driver.as_ref(), tenant_id, "blog_post", post_id)
                    .await
            }
            ("blog", None) => rebuild_owner_scope(self.blog_driver.as_ref(), tenant_id).await,
            ("pages" | "page", Some(page_id)) => {
                refresh_owner_entity(self.pages_driver.as_ref(), tenant_id, "page", page_id).await
            }
            ("pages" | "page", None) => {
                rebuild_owner_scope(self.pages_driver.as_ref(), tenant_id).await
            }
            ("docs" | "doc" | "doc_page", Some(doc_id)) => {
                refresh_owner_entity(self.docs_driver.as_ref(), tenant_id, "doc_page", doc_id).await
            }
            ("docs" | "doc" | "doc_page", None) => {
                rebuild_owner_scope(self.docs_driver.as_ref(), tenant_id).await
            }
            _ => Ok(()),
        }
    }

    /// Replaces every Blog document that embeds a public author summary.
    ///
    /// The author name is a related-owner value: it is not part of the post row, so
    /// the source cannot enumerate "the documents of one author" from the storage
    /// side, and Search cannot filter stored rows by an owner payload key it does not
    /// own. A tenant-scoped rebuild is the only correct answer the neutral contract
    /// can give, and it is the same trade-off the Forum author projection already
    /// makes. It keeps the previous scope on failure, because the driver replaces it
    /// in one transaction.
    async fn refresh_blog_author_scope(&self, tenant_id: Uuid) -> HandlerResult {
        rebuild_owner_scope(self.blog_driver.as_ref(), tenant_id).await
    }

    async fn apply_forum_inbox_event(&self, envelope: &EventEnvelope) -> HandlerResult {
        let Some(forum_driver) = &self.forum_driver else {
            return Ok(());
        };
        match &envelope.event {
            DomainEvent::ForumTopicCreated { .. }
            | DomainEvent::ForumTopicReplied { .. }
            | DomainEvent::ForumTopicStatusChanged { .. }
            | DomainEvent::ForumTopicPinned { .. }
            | DomainEvent::ForumReplyStatusChanged { .. }
            | DomainEvent::ProfileUpdated { .. }
            | DomainEvent::UserDeleted { .. } => {
                forum_driver.rebuild_tenant(envelope.tenant_id).await
            }
            DomainEvent::TenantModuleToggled {
                module_slug,
                enabled,
                ..
            } if module_slug == "forum" => {
                toggle_owner_scope(Some(forum_driver), envelope.tenant_id, *enabled).await
            }
            DomainEvent::LocaleEnabled { .. }
            | DomainEvent::LocaleDisabled { .. }
            | DomainEvent::TenantCreated { .. }
            | DomainEvent::TenantUpdated { .. } => self.rebuild_tenant(envelope.tenant_id).await,
            DomainEvent::ReindexRequested {
                target_type,
                target_id,
            } => match (target_type.as_str(), target_id) {
                ("search", _) => self.rebuild_tenant(envelope.tenant_id).await,
                ("forum", _) | ("forum_topic", Some(_)) => {
                    forum_driver.rebuild_tenant(envelope.tenant_id).await
                }
                ("forum_category", Some(category_id)) => {
                    forum_driver
                        .refresh_entity(envelope.tenant_id, "forum_category", *category_id)
                        .await
                }
                ("forum_topic_tags", Some(topic_id)) => {
                    forum_driver
                        .refresh_entity_and_children(
                            envelope.tenant_id,
                            "forum_topic",
                            *topic_id,
                            "forum_reply",
                        )
                        .await
                }
                _ => Ok(()),
            },
            _ => Err(Error::Validation(format!(
                "Unsupported Forum projection inbox event `{}`",
                envelope.event.event_type()
            ))),
        }
    }

    async fn reconcile_forum_inbox(&self, tenant_id: Uuid, limit: usize) -> HandlerResult {
        let Some(inbox) = &self.forum_inbox else {
            return Ok(());
        };
        for _ in 0..limit {
            let Some(claim) = inbox.claim_next(tenant_id).await? else {
                break;
            };
            match self.apply_forum_inbox_event(claim.envelope()).await {
                Ok(()) => claim.complete().await?,
                Err(error) => {
                    claim.retry(&error).await?;
                    return Err(error);
                }
            }
        }
        Ok(())
    }
}

/// Builds the neutral storage driver for a source the host registered.
///
/// `None` means the host did not enable that module, which is not an error: the
/// handler simply stops claiming its events and reindex requests.
fn build_projection_driver(
    db: &DatabaseConnection,
    source: Option<Arc<dyn SearchProjectionSource>>,
) -> Option<SearchProjectionDriver> {
    source.map(|source| SearchProjectionDriver::new(db.clone(), source))
}

/// Re-projects one entity through the driver that owns it.
///
/// An unregistered source is a no-op rather than a failure: the module is not part
/// of this installation, so there is no document to refresh.
async fn refresh_owner_entity(
    driver: Option<&SearchProjectionDriver>,
    tenant_id: Uuid,
    entity_type: &str,
    entity_id: Uuid,
) -> HandlerResult {
    match driver {
        Some(driver) => {
            driver
                .refresh_entity(tenant_id, entity_type, entity_id)
                .await
        }
        None => Ok(()),
    }
}

/// Replaces the whole tenant scope of one owner.
async fn rebuild_owner_scope(
    driver: Option<&SearchProjectionDriver>,
    tenant_id: Uuid,
) -> HandlerResult {
    match driver {
        Some(driver) => driver.rebuild_tenant(tenant_id).await,
        None => Ok(()),
    }
}

/// Removes the stored documents of one entity that left the public corpus.
async fn delete_owner_entity(
    driver: Option<&SearchProjectionDriver>,
    tenant_id: Uuid,
    entity_type: &str,
    entity_id: Uuid,
) -> HandlerResult {
    match driver {
        Some(driver) => {
            driver
                .delete_entity(tenant_id, entity_type, entity_id)
                .await
        }
        None => Ok(()),
    }
}

/// Applies a module enable/disable switch to one owner scope.
async fn toggle_owner_scope(
    driver: Option<&SearchProjectionDriver>,
    tenant_id: Uuid,
    enabled: bool,
) -> HandlerResult {
    match driver {
        Some(driver) if enabled => driver.rebuild_tenant(tenant_id).await,
        Some(driver) => driver.delete_tenant(tenant_id).await,
        None => Ok(()),
    }
}

#[async_trait]
impl EventHandler for SearchIngestionHandler {
    fn name(&self) -> &'static str {
        "search_ingestion"
    }

    fn handles_contract(&self, payload: &ContractEventPayload) -> bool {
        match payload {
            ContractEventPayload::InventoryReservation(_) => {
                self.product_projection_driver().is_some()
            }
            ContractEventPayload::LocalizedIndexRefresh(event) => self
                .additional_drivers
                .get(event.module_slug.as_str())
                .is_some_and(|driver| {
                    driver.localized_refresh_entity_type() == Some(event.entity_type.as_str())
                }),
            _ => false,
        }
    }

    async fn handle_contract(&self, envelope: &ContractEventEnvelope) -> HandlerResult {
        let payload = envelope
            .payload()
            .map_err(|error| Error::Validation(error.to_string()))?;
        match payload {
            ContractEventPayload::LocalizedIndexRefresh(event) => {
                let driver = self
                    .additional_drivers
                    .get(event.module_slug.as_str())
                    .filter(|driver| {
                        driver.localized_refresh_entity_type() == Some(event.entity_type.as_str())
                    })
                    .ok_or_else(|| {
                        Error::Validation("Search localized refresh has no matching source".into())
                    })?;
                driver
                    .refresh_localized_entity(
                        envelope.tenant_id(),
                        &event.entity_type,
                        event.record_id,
                        event.source_version,
                    )
                    .await
            }
            ContractEventPayload::InventoryReservation(InventoryReservationEvent::Changed {
                product_id,
                ..
            }) => {
                // Refetch current owner state; never apply a quantity/delta from this fact.
                self.refresh_product_projection(envelope.tenant_id(), *product_id)
                    .instrument(tracing::info_span!(
                        "search.reservation_refetch",
                        handler = self.name(), event_id = %envelope.id(),
                        tenant_id = %envelope.tenant_id(), correlation_id = %envelope.correlation_id(),
                    )).await
            }
            _ => Err(Error::Validation(
                "Search listener received an unsupported sealed family".to_owned(),
            )),
        }
    }

    fn handles(&self, event: &DomainEvent) -> bool {
        match event {
            DomainEvent::NodeCreated { .. }
            | DomainEvent::NodeUpdated { .. }
            | DomainEvent::NodeTranslationUpdated { .. }
            | DomainEvent::NodePublished { .. }
            | DomainEvent::NodeUnpublished { .. }
            | DomainEvent::NodeDeleted { .. }
            | DomainEvent::BodyUpdated { .. }
            | DomainEvent::CategoryCreated { .. }
            | DomainEvent::CategoryUpdated { .. }
            | DomainEvent::CategoryDeleted { .. } => true,
            DomainEvent::ProductCreated { .. }
            | DomainEvent::ProductUpdated { .. }
            | DomainEvent::ProductPublished { .. }
            | DomainEvent::ProductUnpublished { .. }
            | DomainEvent::ProductArchived { .. }
            | DomainEvent::ProductDeleted { .. }
            | DomainEvent::ProductPrimaryCategoryChanged { .. }
            | DomainEvent::ProductCategoryAssignmentsChanged { .. }
            | DomainEvent::ProductAttributeValuesChanged { .. }
            | DomainEvent::ProductAttributeCreated { .. }
            | DomainEvent::ProductAttributeUpdated { .. }
            | DomainEvent::ProductAttributeDeleted { .. }
            | DomainEvent::ProductAttributeOptionCreated { .. }
            | DomainEvent::ProductAttributeOptionUpdated { .. }
            | DomainEvent::ProductAttributeOptionDeleted { .. }
            | DomainEvent::ProductAttributeSchemaCreated { .. }
            | DomainEvent::ProductAttributeSchemaUpdated { .. }
            | DomainEvent::ProductAttributeSchemaDeleted { .. }
            | DomainEvent::ProductAttributeSchemaBindingsChanged { .. }
            | DomainEvent::CatalogCategoryCreated { .. }
            | DomainEvent::CatalogCategoryUpdated { .. }
            | DomainEvent::CatalogCategoryDeleted { .. }
            | DomainEvent::CatalogCategorySchemaModeChanged { .. }
            | DomainEvent::CatalogCategoryAttributesChanged { .. }
            | DomainEvent::InventoryLow { .. }
            | DomainEvent::VariantCreated { .. }
            | DomainEvent::VariantUpdated { .. }
            | DomainEvent::VariantDeleted { .. }
            | DomainEvent::InventoryUpdated { .. }
            | DomainEvent::PriceUpdated { .. } => self.product_projection_driver().is_some(),
            DomainEvent::BlogPostPublished { .. }
            | DomainEvent::BlogPostUnpublished { .. }
            | DomainEvent::BlogPostUpdated { .. }
            | DomainEvent::BlogPostArchived { .. }
            | DomainEvent::BlogPostDeleted { .. }
            | DomainEvent::UserUpdated { .. }
            | DomainEvent::UserDeleted { .. }
            | DomainEvent::LocaleEnabled { .. }
            | DomainEvent::LocaleDisabled { .. }
            | DomainEvent::TenantCreated { .. }
            | DomainEvent::TenantUpdated { .. } => true,
            DomainEvent::ForumTopicCreated { .. }
            | DomainEvent::ForumTopicReplied { .. }
            | DomainEvent::ForumTopicStatusChanged { .. }
            | DomainEvent::ForumTopicPinned { .. }
            | DomainEvent::ForumReplyStatusChanged { .. } => self.forum_driver.is_some(),
            // A public author summary is embedded in both Forum and Blog documents,
            // so either hosted source makes the profile event relevant.
            DomainEvent::ProfileUpdated { .. } => {
                self.forum_driver.is_some() || self.blog_driver.is_some()
            }
            DomainEvent::TagAttached { target_type, .. }
            | DomainEvent::TagDetached { target_type, .. } => target_type == "node",
            DomainEvent::TenantModuleToggled { module_slug, .. } => {
                module_slug == "blog"
                    || (module_slug == "forum" && self.forum_driver.is_some())
                    || (module_slug == "pages" && self.pages_driver.is_some())
                    || (module_slug == "docs" && self.docs_driver.is_some())
                    || self.additional_module_toggle_driver(module_slug).is_some()
            }
            DomainEvent::ReindexRequested {
                target_type,
                target_id,
            } => {
                target_type
                    .strip_prefix(SOURCE_REINDEX_TARGET_PREFIX)
                    .is_some_and(|source| self.additional_drivers.contains_key(source))
                    || target_type == "search"
                    || target_type == "content"
                    || (target_type == "product" && self.product_projection_driver().is_some())
                    || target_type == "blog"
                    || (self.forum_driver.is_some()
                        && target_id.is_some()
                        && target_type == "forum_topic_tags")
                    || (self.forum_driver.is_some()
                        && matches!(
                            target_type.as_str(),
                            "forum" | "forum_category" | "forum_topic"
                        ))
                    || (self.pages_driver.is_some()
                        && matches!(target_type.as_str(), "pages" | "page"))
                    || (self.docs_driver.is_some()
                        && matches!(target_type.as_str(), "docs" | "doc" | "doc_page"))
            }
            _ => false,
        }
    }

    async fn handle(&self, envelope: &EventEnvelope) -> HandlerResult {
        let operation = projector_operation_for_event(&envelope.event);
        let span = tracing::info_span!(
            "search.projector.dispatch",
            handler = self.name(),
            operation,
            event_id = %envelope.id,
            event_type = envelope.event.event_type(),
            tenant_id = %envelope.tenant_id,
            correlation_id = %envelope.correlation_id,
            causation_id = ?envelope.causation_id,
            trace_id = envelope.trace_id.as_deref().unwrap_or("")
        );

        async {
            // The Blog documents embed a public author summary, so an author identity
            // change has to refresh them before the Forum inbox is given the event:
            // `UserDeleted` and `ProfileUpdated` are Forum inbox scopes, and the early
            // return below would otherwise keep the stale Blog author name forever.
            if matches!(
                &envelope.event,
                DomainEvent::UserUpdated { .. }
                    | DomainEvent::UserDeleted { .. }
                    | DomainEvent::ProfileUpdated { .. }
            ) {
                self.refresh_blog_author_scope(envelope.tenant_id).await?;
            }

            if let Some(scope) = ForumProjectionScope::for_event(&envelope.event)
                && let Some(inbox) = &self.forum_inbox
            {
                inbox.enqueue(envelope, &scope).await?;
                return self
                    .reconcile_forum_inbox(envelope.tenant_id, FORUM_INBOX_EVENT_BATCH)
                    .await;
            }

            if self.forum_inbox.is_some()
                && let Err(error) = self
                    .reconcile_forum_inbox(envelope.tenant_id, FORUM_INBOX_OPPORTUNISTIC_BATCH)
                    .await
            {
                tracing::warn!(
                    tenant_id = %envelope.tenant_id,
                    event_id = %envelope.id,
                    error = %error,
                    "Forum projection inbox opportunistic reconciliation failed"
                );
            }

            match &envelope.event {
                DomainEvent::NodeCreated { node_id, kind, .. }
                | DomainEvent::NodeUpdated { node_id, kind }
                | DomainEvent::NodePublished { node_id, kind }
                | DomainEvent::NodeUnpublished { node_id, kind } => {
                    if kind == "page" {
                        // A redelivered unpublish can follow a newer publication.
                        refresh_owner_entity(
                            self.pages_driver.as_ref(),
                            envelope.tenant_id,
                            "page",
                            *node_id,
                        )
                        .await
                    } else {
                        self.projector
                            .upsert_node(envelope.tenant_id, *node_id)
                            .await
                    }
                }
                DomainEvent::NodeTranslationUpdated { node_id, locale }
                | DomainEvent::BodyUpdated { node_id, locale } => {
                    self.projector
                        .upsert_node_locale(envelope.tenant_id, *node_id, locale)
                        .await
                }
                DomainEvent::NodeDeleted { node_id, kind } => {
                    if kind == "page" {
                        delete_owner_entity(
                            self.pages_driver.as_ref(),
                            envelope.tenant_id,
                            "page",
                            *node_id,
                        )
                        .await
                    } else {
                        self.projector
                            .delete_node(envelope.tenant_id, *node_id)
                            .await
                    }
                }
                DomainEvent::TagAttached { target_id, .. }
                | DomainEvent::TagDetached { target_id, .. } => {
                    self.projector
                        .upsert_node(envelope.tenant_id, *target_id)
                        .await
                }
                DomainEvent::CategoryCreated { category_id }
                | DomainEvent::CategoryUpdated { category_id }
                | DomainEvent::CategoryDeleted { category_id } => {
                    self.projector
                        .reindex_category(envelope.tenant_id, *category_id)
                        .await
                }
                DomainEvent::ProductCreated { product_id }
                | DomainEvent::ProductUpdated { product_id }
                | DomainEvent::ProductPublished { product_id }
                | DomainEvent::ProductUnpublished { product_id }
                | DomainEvent::ProductArchived { product_id }
                | DomainEvent::ProductPrimaryCategoryChanged { product_id, .. }
                | DomainEvent::ProductCategoryAssignmentsChanged { product_id }
                | DomainEvent::ProductAttributeValuesChanged { product_id }
                | DomainEvent::VariantCreated { product_id, .. }
                | DomainEvent::VariantUpdated { product_id, .. }
                | DomainEvent::VariantDeleted { product_id, .. }
                | DomainEvent::InventoryUpdated { product_id, .. }
                | DomainEvent::InventoryLow { product_id, .. }
                | DomainEvent::PriceUpdated { product_id, .. } => {
                    self.refresh_product_projection(envelope.tenant_id, *product_id)
                        .await
                }
                DomainEvent::ProductDeleted { product_id } => {
                    self.refresh_product_projection(envelope.tenant_id, *product_id)
                        .await
                }
                DomainEvent::ProductAttributeCreated { .. }
                | DomainEvent::ProductAttributeUpdated { .. }
                | DomainEvent::ProductAttributeDeleted { .. }
                | DomainEvent::ProductAttributeOptionCreated { .. }
                | DomainEvent::ProductAttributeOptionUpdated { .. }
                | DomainEvent::ProductAttributeOptionDeleted { .. }
                | DomainEvent::ProductAttributeSchemaCreated { .. }
                | DomainEvent::ProductAttributeSchemaUpdated { .. }
                | DomainEvent::ProductAttributeSchemaDeleted { .. }
                | DomainEvent::ProductAttributeSchemaBindingsChanged { .. }
                | DomainEvent::CatalogCategoryCreated { .. }
                | DomainEvent::CatalogCategoryUpdated { .. }
                | DomainEvent::CatalogCategoryDeleted { .. }
                | DomainEvent::CatalogCategorySchemaModeChanged { .. }
                | DomainEvent::CatalogCategoryAttributesChanged { .. } => {
                    self.rebuild_product_projection_scope(envelope.tenant_id)
                        .await
                }
                // Draft creation does not change the public corpus. A create-and-publish
                // command emits BlogPostPublished in the same owner transaction, so
                // consuming both events would refresh the same entity twice.
                DomainEvent::BlogPostPublished { post_id, .. }
                | DomainEvent::BlogPostUpdated { post_id, .. } => {
                    refresh_owner_entity(
                        self.blog_driver.as_ref(),
                        envelope.tenant_id,
                        "blog_post",
                        *post_id,
                    )
                    .await
                }
                // Unpublishing or archiving removes the post from the public corpus,
                // so the stored document is deleted without asking the source to
                // re-resolve a row it can no longer see there.
                DomainEvent::BlogPostUnpublished { post_id }
                | DomainEvent::BlogPostArchived { post_id, .. }
                | DomainEvent::BlogPostDeleted { post_id } => {
                    delete_owner_entity(
                        self.blog_driver.as_ref(),
                        envelope.tenant_id,
                        "blog_post",
                        *post_id,
                    )
                    .await
                }
                DomainEvent::TenantModuleToggled {
                    module_slug,
                    enabled,
                    ..
                } if module_slug == "blog" => {
                    toggle_owner_scope(self.blog_driver.as_ref(), envelope.tenant_id, *enabled)
                        .await
                }
                DomainEvent::TenantModuleToggled {
                    module_slug,
                    enabled,
                    ..
                } if module_slug == "pages" => {
                    toggle_owner_scope(self.pages_driver.as_ref(), envelope.tenant_id, *enabled)
                        .await
                }
                DomainEvent::TenantModuleToggled {
                    module_slug,
                    enabled,
                    ..
                } if module_slug == "docs" => {
                    toggle_owner_scope(self.docs_driver.as_ref(), envelope.tenant_id, *enabled)
                        .await
                }
                DomainEvent::TenantModuleToggled {
                    module_slug,
                    enabled,
                    ..
                } => {
                    toggle_owner_scope(
                        self.additional_module_toggle_driver(module_slug),
                        envelope.tenant_id,
                        *enabled,
                    )
                    .await
                }
                DomainEvent::LocaleEnabled { .. }
                | DomainEvent::LocaleDisabled { .. }
                | DomainEvent::TenantCreated { .. }
                | DomainEvent::TenantUpdated { .. } => {
                    self.rebuild_tenant(envelope.tenant_id).await
                }
                DomainEvent::ReindexRequested {
                    target_type,
                    target_id,
                } => {
                    self.handle_reindex_request(
                        envelope.tenant_id,
                        target_type.as_str(),
                        *target_id,
                    )
                    .await
                }
                _ => Ok(()),
            }
        }
        .instrument(span)
        .await
    }

    async fn on_error(&self, envelope: &EventEnvelope, error: &Error) {
        let operation = projector_operation_for_event(&envelope.event);
        metrics::record_search_indexing_operation(operation, "event_handler", "error", 0.0);
        metrics::record_module_error("search", classify_error(error), "error");
        tracing::error!(
            handler = self.name(),
            event_id = %envelope.id,
            event_type = envelope.event.event_type(),
            tenant_id = %envelope.tenant_id,
            correlation_id = %envelope.correlation_id,
            causation_id = ?envelope.causation_id,
            trace_id = envelope.trace_id.as_deref().unwrap_or(""),
            error = %error,
            "Search ingestion handler error"
        );
    }
}

#[cfg(test)]
mod tests {
    use rustok_core::events::EventHandler;
    use sea_orm::Database;

    use super::*;

    #[tokio::test]
    async fn handler_matches_search_relevant_events() {
        let db = Database::connect("sqlite::memory:")
            .await
            .expect("in-memory sqlite");
        let handler = SearchIngestionHandler::new(db);

        assert!(handler.handles(&DomainEvent::NodeCreated {
            node_id: Uuid::new_v4(),
            kind: "page".to_string(),
            author_id: None,
        }));
        // Content also consumes shared Taxonomy category events.
        assert!(handler.handles(&DomainEvent::CategoryCreated {
            category_id: Uuid::new_v4(),
        }));
        assert!(!handler.handles(&DomainEvent::ProductUpdated {
            product_id: Uuid::new_v4(),
        }));
        assert!(!handler.handles(&DomainEvent::VariantUpdated {
            variant_id: Uuid::new_v4(),
            product_id: Uuid::new_v4(),
        }));
        assert!(handler.handles(&DomainEvent::ReindexRequested {
            target_type: "search".to_string(),
            target_id: None,
        }));
        assert!(handler.handles(&DomainEvent::UserUpdated {
            user_id: Uuid::new_v4(),
        }));
        assert!(handler.handles(&DomainEvent::UserDeleted {
            user_id: Uuid::new_v4(),
        }));
        assert!(handler.handles(&DomainEvent::TenantModuleToggled {
            tenant_id: Uuid::new_v4(),
            module_slug: "blog".to_string(),
            enabled: false,
        }));
    }

    struct TestCommerceSearchSource;

    #[async_trait]
    impl SearchProjectionSource for TestCommerceSearchSource {
        fn source_module(&self) -> &'static str {
            "commerce"
        }

        fn reindex_entity_type(&self) -> Option<&'static str> {
            Some("product")
        }

        async fn list_public_documents(
            &self,
            _tenant_id: Uuid,
            _after: Option<String>,
            _limit: usize,
        ) -> rustok_core::Result<rustok_search_ports::embedded::SearchProjectionPage> {
            Ok(rustok_search_ports::embedded::SearchProjectionPage {
                documents: Vec::new(),
                next_cursor: None,
            })
        }

        async fn load_public_entity(
            &self,
            _tenant_id: Uuid,
            _entity_type: &str,
            _entity_id: Uuid,
        ) -> rustok_core::Result<Vec<rustok_search_ports::embedded::SearchProjectionDocument>>
        {
            Ok(Vec::new())
        }
    }

    pub(super) fn commerce_source() -> Arc<dyn SearchProjectionSource> {
        Arc::new(TestCommerceSearchSource)
    }

    #[tokio::test]
    async fn product_module_toggle_is_routed_to_the_commerce_source() {
        let db = Database::connect("sqlite::memory:")
            .await
            .expect("in-memory sqlite");
        let handler = SearchIngestionHandler::new(db.clone())
            .with_additional_projection_sources(&db, [commerce_source()]);

        assert!(handler.handles(&DomainEvent::TenantModuleToggled {
            tenant_id: Uuid::new_v4(),
            module_slug: "product".to_string(),
            enabled: false,
        }));
        assert!(!handler.handles(&DomainEvent::TenantModuleToggled {
            tenant_id: Uuid::new_v4(),
            module_slug: "commerce".to_string(),
            enabled: false,
        }));
    }

    #[tokio::test]
    async fn handler_ignores_non_search_events() {
        let db = Database::connect("sqlite::memory:")
            .await
            .expect("in-memory sqlite");
        let handler = SearchIngestionHandler::new(db);

        assert!(!handler.handles(&DomainEvent::OrderPlaced {
            order_id: Uuid::new_v4(),
            customer_id: None,
            total: 1000,
            currency: "USD".to_string(),
        }));
        assert!(!handler.handles(&DomainEvent::TenantModuleToggled {
            tenant_id: Uuid::new_v4(),
            module_slug: "forum".to_string(),
            enabled: false,
        }));
        assert!(!handler.handles(&DomainEvent::ForumTopicCreated {
            topic_id: Uuid::new_v4(),
            category_id: Uuid::new_v4(),
            author_id: None,
            locale: "en".to_string(),
        }));
        assert!(!handler.handles(&DomainEvent::ProfileUpdated {
            user_id: Uuid::new_v4(),
            handle: "public-author".to_string(),
            locale: Some("en".to_string()),
        }));
    }

    #[test]
    fn blog_lifecycle_metrics_match_the_public_corpus_transition() {
        let post_id = Uuid::new_v4();
        assert_eq!(
            projector_operation_for_event(&DomainEvent::BlogPostPublished {
                post_id,
                author_id: None,
            }),
            "upsert_blog_post"
        );
        assert_eq!(
            projector_operation_for_event(&DomainEvent::BlogPostUpdated {
                post_id,
                locale: "en".to_string(),
            }),
            "upsert_blog_post"
        );
        for event in [
            DomainEvent::BlogPostUnpublished { post_id },
            DomainEvent::BlogPostArchived {
                post_id,
                reason: None,
            },
            DomainEvent::BlogPostDeleted { post_id },
        ] {
            assert_eq!(projector_operation_for_event(&event), "delete_blog_post");
        }
    }
}

fn classify_error(error: &Error) -> &'static str {
    match error {
        Error::Database(_) => "database",
        Error::Validation(_) => "validation",
        Error::External(_) => "external",
        Error::NotFound(_) => "not_found",
        Error::Forbidden(_) => "forbidden",
        Error::Auth(_) => "auth",
        Error::Cache(_) => "cache",
        Error::Serialization(_) => "serialization",
        Error::Scripting(_) => "scripting",
        Error::InvalidIdFormat(_) => "invalid_id",
        Error::Internal(_) => "internal",
    }
}

fn projector_operation_for_event(event: &DomainEvent) -> &'static str {
    match event {
        DomainEvent::ReindexRequested { target_type, .. } => match target_type.as_str() {
            "content" => "rebuild_content_scope",
            "product" => "rebuild_product_scope",
            "blog" => "rebuild_blog_scope",
            "forum" | "forum_topic" => "rebuild_forum_scope",
            "forum_category" => "refresh_forum_category",
            "forum_topic_tags" => "refresh_forum_tag_documents",
            _ => "rebuild_tenant",
        },
        DomainEvent::TenantModuleToggled {
            module_slug,
            enabled,
            ..
        } if module_slug == "product" => {
            if *enabled {
                "rebuild_product_projection_scope"
            } else {
                "delete_product_projection_scope"
            }
        }
        DomainEvent::TenantModuleToggled {
            module_slug,
            enabled,
            ..
        } if module_slug == "blog" => {
            if *enabled {
                "rebuild_blog_scope"
            } else {
                "delete_blog_scope"
            }
        }
        DomainEvent::TenantModuleToggled {
            module_slug,
            enabled,
            ..
        } if module_slug == "forum" => {
            if *enabled {
                "rebuild_forum_scope"
            } else {
                "delete_forum_scope"
            }
        }
        DomainEvent::ProfileUpdated { .. } => "rebuild_forum_author_projection",
        DomainEvent::UserUpdated { .. } | DomainEvent::UserDeleted { .. } => {
            "refresh_blog_author_projection"
        }
        DomainEvent::ForumTopicCreated { .. }
        | DomainEvent::ForumTopicReplied { .. }
        | DomainEvent::ForumTopicStatusChanged { .. }
        | DomainEvent::ForumTopicPinned { .. }
        | DomainEvent::ForumReplyStatusChanged { .. } => "rebuild_forum_scope",
        DomainEvent::NodeTranslationUpdated { .. } | DomainEvent::BodyUpdated { .. } => {
            "upsert_node_locale"
        }
        DomainEvent::NodeDeleted { .. } => "delete_node",
        DomainEvent::TagAttached { .. }
        | DomainEvent::TagDetached { .. }
        | DomainEvent::NodeCreated { .. }
        | DomainEvent::NodeUpdated { .. }
        | DomainEvent::NodePublished { .. }
        | DomainEvent::NodeUnpublished { .. } => "upsert_node",
        DomainEvent::CategoryCreated { .. }
        | DomainEvent::CategoryUpdated { .. }
        | DomainEvent::CategoryDeleted { .. } => "reindex_category",
        DomainEvent::ProductDeleted { .. } => "refresh_product_projection",
        DomainEvent::ProductCreated { .. }
        | DomainEvent::ProductUpdated { .. }
        | DomainEvent::ProductPublished { .. }
        | DomainEvent::ProductUnpublished { .. }
        | DomainEvent::ProductArchived { .. }
        | DomainEvent::ProductPrimaryCategoryChanged { .. }
        | DomainEvent::ProductCategoryAssignmentsChanged { .. }
        | DomainEvent::ProductAttributeValuesChanged { .. }
        | DomainEvent::VariantCreated { .. }
        | DomainEvent::VariantUpdated { .. }
        | DomainEvent::VariantDeleted { .. }
        | DomainEvent::InventoryUpdated { .. }
        | DomainEvent::InventoryLow { .. }
        | DomainEvent::PriceUpdated { .. } => "refresh_product_projection",
        DomainEvent::ProductAttributeCreated { .. }
        | DomainEvent::ProductAttributeUpdated { .. }
        | DomainEvent::ProductAttributeDeleted { .. }
        | DomainEvent::ProductAttributeOptionCreated { .. }
        | DomainEvent::ProductAttributeOptionUpdated { .. }
        | DomainEvent::ProductAttributeOptionDeleted { .. }
        | DomainEvent::ProductAttributeSchemaCreated { .. }
        | DomainEvent::ProductAttributeSchemaUpdated { .. }
        | DomainEvent::ProductAttributeSchemaDeleted { .. }
        | DomainEvent::ProductAttributeSchemaBindingsChanged { .. }
        | DomainEvent::CatalogCategoryCreated { .. }
        | DomainEvent::CatalogCategoryUpdated { .. }
        | DomainEvent::CatalogCategoryDeleted { .. }
        | DomainEvent::CatalogCategorySchemaModeChanged { .. }
        | DomainEvent::CatalogCategoryAttributesChanged { .. } => {
            "rebuild_product_projection_scope"
        }
        DomainEvent::BlogPostPublished { .. } | DomainEvent::BlogPostUpdated { .. } => {
            "upsert_blog_post"
        }
        DomainEvent::BlogPostUnpublished { .. }
        | DomainEvent::BlogPostArchived { .. }
        | DomainEvent::BlogPostDeleted { .. } => "delete_blog_post",
        DomainEvent::LocaleEnabled { .. }
        | DomainEvent::LocaleDisabled { .. }
        | DomainEvent::TenantCreated { .. }
        | DomainEvent::TenantUpdated { .. } => "rebuild_tenant",
        _ => "noop",
    }
}

#[cfg(test)]
mod reservation_contract_tests {
    use super::{tests::commerce_source, *};
    use rustok_events::ProductIndexRefreshEvent;
    use sea_orm::Database;

    #[tokio::test]
    async fn search_opts_into_inventory_without_impersonating_product_refresh() {
        let db = Database::connect("sqlite::memory:").await.unwrap();
        let handler = SearchIngestionHandler::new(db.clone())
            .with_additional_projection_sources(&db, [commerce_source()]);
        let inventory = ContractEventEnvelope::new(
            Uuid::new_v4(),
            None,
            InventoryReservationEvent::Changed {
                product_id: Uuid::new_v4(),
                variant_id: Uuid::new_v4(),
            },
        )
        .unwrap();
        let inventory = inventory.payload().unwrap();
        assert!(!SearchIngestionHandler::new(db).handles_contract(inventory));
        assert!(handler.handles_contract(inventory));
        let product = ContractEventEnvelope::new(
            Uuid::new_v4(),
            None,
            ProductIndexRefreshEvent::VariantRefreshRequested {
                product_id: Uuid::new_v4(),
                variant_id: Uuid::new_v4(),
                source_version: 1,
            },
        )
        .unwrap();
        assert!(!handler.handles_contract(product.payload().unwrap()));
        assert!(matches!(
            handler.handle_contract(&product).await,
            Err(Error::Validation(_))
        ));
    }

    #[tokio::test]
    async fn search_backend_refusal_propagates_before_sealed_delivery_can_acknowledge() {
        let db = Database::connect("sqlite::memory:").await.unwrap();
        let handler = SearchIngestionHandler::new(db.clone())
            .with_additional_projection_sources(&db, [commerce_source()]);
        let envelope = ContractEventEnvelope::new(
            Uuid::new_v4(),
            Some(Uuid::new_v4()),
            InventoryReservationEvent::Changed {
                product_id: Uuid::new_v4(),
                variant_id: Uuid::new_v4(),
            },
        )
        .unwrap();
        let error = handler
            .handle_contract(&envelope)
            .await
            .expect_err("SQLite cannot fabricate a Search projection");
        assert!(matches!(error, Error::External(_)));
    }

    #[tokio::test]
    async fn product_variant_and_membership_events_are_search_relevant() {
        let db = Database::connect("sqlite::memory:")
            .await
            .expect("in-memory sqlite");
        let handler = SearchIngestionHandler::new(db.clone())
            .with_additional_projection_sources(&db, [commerce_source()]);
        let product_id = Uuid::from_u128(502);
        let variant_id = Uuid::from_u128(503);

        assert!(handler.handles(&DomainEvent::VariantCreated {
            variant_id,
            product_id,
        }));
        assert!(handler.handles(&DomainEvent::VariantUpdated {
            variant_id,
            product_id,
        }));
        assert!(handler.handles(&DomainEvent::VariantDeleted {
            variant_id,
            product_id,
        }));
        assert!(handler.handles(&DomainEvent::ProductDeleted { product_id }));
        assert!(handler.handles(&DomainEvent::CategoryCreated {
            category_id: Uuid::new_v4(),
        }));
        assert!(handler.handles(&DomainEvent::CategoryDeleted {
            category_id: Uuid::new_v4(),
        }));
        assert_eq!(
            projector_operation_for_event(&DomainEvent::ProductDeleted { product_id }),
            "refresh_product_projection",
        );
        assert_eq!(
            projector_operation_for_event(&DomainEvent::CategoryUpdated {
                category_id: Uuid::new_v4(),
            }),
            "reindex_category",
        );
        assert_eq!(
            projector_operation_for_event(&DomainEvent::CatalogCategoryUpdated {
                category_id: Uuid::new_v4(),
            }),
            "rebuild_product_projection_scope",
        );
        assert!(handler.handles(&DomainEvent::ProductCategoryAssignmentsChanged { product_id }));
        assert!(handler.handles(&DomainEvent::ProductAttributeValuesChanged { product_id }));
    }
}
