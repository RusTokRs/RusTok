use std::{collections::HashMap, sync::Arc};

use async_trait::async_trait;
use chrono::{DateTime, Utc};
use rustok_api::{SharedStaticModuleSettingsReader, StorageScope};
use rustok_core::events::TransactionalEventBus;
use rustok_core::{Error, ModuleRuntimeExtensions, Result};
use rustok_profiles_ports::ProfileSummaryReader;
use rustok_search_embedded::{
    MAX_SEARCH_PROJECTION_PAGE_SIZE, SearchProjectionDocument, SearchProjectionPage,
    SearchProjectionRefreshScope, SearchProjectionSource, SearchProjectionSourceFactory,
};
use sea_orm::{
    ColumnTrait, Condition, DatabaseConnection, DatabaseTransaction, EntityTrait, QueryFilter,
    QueryOrder, QuerySelect,
};
use serde_json::json;
use uuid::Uuid;

use crate::entities::{
    forum_category, forum_reply, forum_reply_body, forum_topic_tag, forum_topic_translation,
};
use crate::ports::taxonomy::{ForumTaxonomyPort, NoopForumTaxonomyPort};
use crate::search_projection_author::{
    load_public_author_summary, public_author_handle, public_author_id, public_author_keywords,
    public_author_payload,
};
use crate::state_machine::ReplyStatus;
use crate::{
    ForumCategoryRouteService, ForumPublicDiscoveryService, ForumSettingsProviders,
    ForumTopicRouteService,
};

const FORUM_SOURCE_MODULE: &str = "forum";
const FORUM_CATEGORY_ENTITY_TYPE: &str = "forum_category";
const FORUM_TOPIC_ENTITY_TYPE: &str = "forum_topic";
const FORUM_TOPIC_TAGS_TARGET: &str = "forum_topic_tags";
const FORUM_REPLY_ENTITY_TYPE: &str = "forum_reply";
const MAX_ENTITY_LOCALES: u64 = 32;
const CATEGORY_LOCALE_PROJECTION_REQUEST_LOCALE: &str = "en";

#[derive(Clone, Default)]
pub struct ForumSearchProjectionSourceFactory;

impl SearchProjectionSourceFactory for ForumSearchProjectionSourceFactory {
    fn source_module(&self) -> &'static str {
        FORUM_SOURCE_MODULE
    }

    fn build(&self, db: DatabaseConnection) -> Arc<dyn SearchProjectionSource> {
        // Standalone composition without the settings owner fails closed on public reads.
        Arc::new(ForumSearchProjectionSource::new(
            db,
            ForumSettingsProviders::default(),
            Arc::new(NoopForumTaxonomyPort),
            None,
            None,
        ))
    }

    fn build_with_extensions(
        &self,
        db: DatabaseConnection,
        extensions: &ModuleRuntimeExtensions,
    ) -> Arc<dyn SearchProjectionSource> {
        let settings = match extensions
            .get::<SharedStaticModuleSettingsReader>()
            .cloned()
        {
            Some(reader) => ForumSettingsProviders::default().with_static_reader(reader),
            None => ForumSettingsProviders::default(),
        };
        let taxonomy_port = extensions
            .get::<Arc<dyn ForumTaxonomyPort>>()
            .cloned()
            .unwrap_or_else(|| Arc::new(NoopForumTaxonomyPort));
        let profiles_reader = extensions.get::<Arc<dyn ProfileSummaryReader>>().cloned();
        Arc::new(ForumSearchProjectionSource::new(
            db,
            settings,
            taxonomy_port,
            profiles_reader,
            extensions.get::<crate::ForumTopicFlexRuntime>().cloned(),
        ))
    }
}

#[derive(Clone)]
struct ForumSearchProjectionSource {
    db: DatabaseConnection,
    discovery: Arc<ForumPublicDiscoveryService>,
    taxonomy_port: Arc<dyn ForumTaxonomyPort>,
    profiles_reader: Option<Arc<dyn ProfileSummaryReader>>,
}

impl ForumSearchProjectionSource {
    fn new(
        db: DatabaseConnection,
        settings: ForumSettingsProviders,
        taxonomy_port: Arc<dyn ForumTaxonomyPort>,
        profiles_reader: Option<Arc<dyn ProfileSummaryReader>>,
        flex_runtime: Option<crate::ForumTopicFlexRuntime>,
    ) -> Self {
        Self {
            discovery: Arc::new(
                ForumPublicDiscoveryService::new(db.clone(), TransactionalEventBus::read_only())
                    .with_flex_runtime(flex_runtime)
                    .with_settings_providers(settings)
                    .with_taxonomy_port(taxonomy_port.clone()),
            ),
            db,
            taxonomy_port,
            profiles_reader,
        }
    }

    async fn candidate_page(
        &self,
        tenant_id: Uuid,
        cursor: Option<ProjectionCursor>,
        limit: usize,
    ) -> Result<Vec<ProjectionCandidate>> {
        let mut candidates = Vec::with_capacity(limit);

        if !matches!(
            cursor.as_ref(),
            Some(ProjectionCursor::Topic { .. } | ProjectionCursor::Reply { .. })
        ) {
            candidates.extend(
                self.category_candidates(tenant_id, cursor.as_ref(), limit)
                    .await?,
            );
        }

        let remaining = limit.saturating_sub(candidates.len());
        if remaining == 0 {
            return Ok(candidates);
        }

        if !matches!(cursor.as_ref(), Some(ProjectionCursor::Reply { .. })) {
            let mut query = forum_topic_translation::Entity::find()
                .filter(forum_topic_translation::Column::TenantId.eq(tenant_id))
                .order_by_asc(forum_topic_translation::Column::TopicId)
                .order_by_asc(forum_topic_translation::Column::Locale)
                .limit(remaining as u64);
            if let Some(ProjectionCursor::Topic { entity_id, locale }) = cursor.as_ref() {
                query = query.filter(
                    Condition::any()
                        .add(forum_topic_translation::Column::TopicId.gt(*entity_id))
                        .add(
                            Condition::all()
                                .add(forum_topic_translation::Column::TopicId.eq(*entity_id))
                                .add(forum_topic_translation::Column::Locale.gt(locale.clone())),
                        ),
                );
            }
            let rows = query.all(&self.db).await.map_err(Error::Database)?;
            for row in rows {
                candidates.push(ProjectionCandidate::Topic {
                    entity_id: row.topic_id,
                    locale: row.locale,
                });
            }
        }

        let remaining = limit.saturating_sub(candidates.len());
        if remaining == 0 {
            return Ok(candidates);
        }

        let mut query = forum_reply_body::Entity::find()
            .filter(forum_reply_body::Column::TenantId.eq(tenant_id))
            .order_by_asc(forum_reply_body::Column::ReplyId)
            .order_by_asc(forum_reply_body::Column::Locale)
            .limit(remaining as u64);
        if let Some(ProjectionCursor::Reply { entity_id, locale }) = cursor.as_ref() {
            query = query.filter(
                Condition::any()
                    .add(forum_reply_body::Column::ReplyId.gt(*entity_id))
                    .add(
                        Condition::all()
                            .add(forum_reply_body::Column::ReplyId.eq(*entity_id))
                            .add(forum_reply_body::Column::Locale.gt(locale.clone())),
                    ),
            );
        }
        let rows = query.all(&self.db).await.map_err(Error::Database)?;
        for row in rows {
            candidates.push(ProjectionCandidate::Reply {
                entity_id: row.reply_id,
                locale: row.locale,
            });
        }
        Ok(candidates)
    }

    async fn category_candidates(
        &self,
        tenant_id: Uuid,
        cursor: Option<&ProjectionCursor>,
        limit: usize,
    ) -> Result<Vec<ProjectionCandidate>> {
        let include_cursor_category = matches!(cursor, Some(ProjectionCursor::Category { .. }));
        let category_limit = limit.saturating_add(usize::from(include_cursor_category));
        let category_limit = u64::try_from(category_limit).map_err(|_| {
            Error::Validation("Forum Search category candidate bound overflow".to_string())
        })?;

        let mut query = crate::services::storage_scope(tenant_id)
            .map_err(map_forum_error)?
            .rows::<forum_category::Entity>()
            .order_by_asc(forum_category::Column::Id)
            .limit(category_limit);
        if let Some(ProjectionCursor::Category { entity_id, .. }) = cursor {
            query = query.filter(forum_category::Column::Id.gte(*entity_id));
        }
        let categories = query.all(&self.db).await.map_err(Error::Database)?;
        if categories.is_empty() {
            return Ok(Vec::new());
        }

        let category_ids = categories
            .iter()
            .map(|category| category.id)
            .collect::<Vec<_>>();

        let projections = self
            .taxonomy_port
            .load_scoped_categories(
                (&self.db).into(),
                tenant_id,
                Some(&category_ids),
                CATEGORY_LOCALE_PROJECTION_REQUEST_LOCALE,
                None,
            )
            .await
            .map_err(|e| {
                Error::External(format!(
                    "Forum Search Taxonomy category projection failed: {e}"
                ))
            })?;
        let projection_by_taxonomy_id = projections
            .into_iter()
            .map(|projection| (projection.id, projection))
            .collect::<HashMap<_, _>>();

        let mut candidates = Vec::with_capacity(limit);
        for category in categories {
            let projection = projection_by_taxonomy_id.get(&category.id).ok_or_else(|| {
                Error::External(format!(
                    "Forum Search category {} Taxonomy Category projection is missing",
                    category.id
                ))
            })?;
            ensure_locale_bound(projection.available_locales.len())?;
            if projection.available_locales.is_empty() {
                return Err(Error::External(format!(
                    "Forum Search category {} Taxonomy Category has no canonical locales",
                    category.id
                )));
            }

            for locale in &projection.available_locales {
                if let Some(ProjectionCursor::Category {
                    entity_id,
                    locale: after_locale,
                }) = cursor
                    && (category.id < *entity_id
                        || (category.id == *entity_id && locale <= after_locale))
                {
                    continue;
                }
                candidates.push(ProjectionCandidate::Category {
                    entity_id: category.id,
                    locale: locale.clone(),
                });
                if candidates.len() == limit {
                    return Ok(candidates);
                }
            }
        }
        Ok(candidates)
    }

    async fn project_candidate(
        &self,
        storage: StorageScope,
        candidate: &ProjectionCandidate,
    ) -> Result<Option<SearchProjectionDocument>> {
        match candidate {
            ProjectionCandidate::Category { entity_id, locale } => {
                self.project_category(storage, *entity_id, locale).await
            }
            ProjectionCandidate::Topic { entity_id, locale } => {
                self.project_topic(storage, *entity_id, locale).await
            }
            ProjectionCandidate::Reply { entity_id, locale } => {
                self.project_reply(storage, *entity_id, locale).await
            }
        }
    }

    async fn project_category(
        &self,
        storage: StorageScope,
        category_id: Uuid,
        locale: &str,
    ) -> Result<Option<SearchProjectionDocument>> {
        let tenant_id = storage.for_adapter();
        let category = self
            .discovery
            .get_public_category_with_locale_fallback(storage, category_id, locale, None)
            .await
            .map_err(map_forum_error)?;
        let Some(category) = category else {
            return Ok(None);
        };
        if category.effective_locale != locale {
            return Ok(None);
        }
        let route = exact_category_route(
            &self.db,
            self.taxonomy_port.clone(),
            tenant_id,
            category.id,
            locale,
        )
        .await?;
        let owner = crate::services::storage_scope(tenant_id)
            .map_err(map_forum_error)?
            .rows::<forum_category::Entity>()
            .filter(forum_category::Column::Id.eq(category.id))
            .one(&self.db)
            .await
            .map_err(Error::Database)?;
        let Some(owner) = owner else {
            return Ok(None);
        };
        let created_at = owner.created_at.with_timezone(&Utc);
        let updated_at = owner.updated_at.with_timezone(&Utc);
        let description = category.description.clone().unwrap_or_default();
        Ok(Some(SearchProjectionDocument {
            document_key: format!("forum_category:{}:{locale}", category.id),
            tenant_id,
            document_id: category.id,
            source_module: FORUM_SOURCE_MODULE.to_string(),
            entity_type: FORUM_CATEGORY_ENTITY_TYPE.to_string(),
            locale: locale.to_string(),
            status: "public".to_string(),
            is_public: true,
            title: category.name.clone(),
            subtitle: None,
            slug: Some(category.slug.clone()),
            handle: None,
            body: description.clone(),
            keywords_text: format!("{} {} {}", category.name, category.slug, description),
            facets: json!({
                "kind": "forum_category",
                "has_parent": category.parent_id.is_some()
            }),
            payload: json!({
                "category_id": category.id,
                "parent_id": category.parent_id,
                "topic_count": category.topic_count,
                "reply_count": category.reply_count,
                "route": route
            }),
            published_at: Some(created_at),
            created_at,
            updated_at,
        }))
    }

    async fn project_topic(
        &self,
        storage: StorageScope,
        topic_id: Uuid,
        locale: &str,
    ) -> Result<Option<SearchProjectionDocument>> {
        let tenant_id = storage.for_adapter();
        let topic = self
            .discovery
            .get_public_topic_with_locale_fallback(storage, topic_id, locale, None, None)
            .await
            .map_err(map_forum_error)?;
        let Some(topic) = topic else {
            return Ok(None);
        };
        if topic.effective_locale != locale {
            return Ok(None);
        }
        let route = exact_topic_route(&self.db, tenant_id, topic.id, locale).await?;
        let category = self
            .discovery
            .get_public_category_with_locale_fallback(storage, topic.category_id, locale, None)
            .await
            .map_err(map_forum_error)?;
        let Some(category) = category else {
            return Ok(None);
        };
        let author = load_public_author_summary(
            self.profiles_reader.as_deref(),
            tenant_id,
            topic.author_id,
            locale,
        )
        .await?;
        let author_id = public_author_id(author.as_ref());
        let author_handle = public_author_handle(author.as_ref());
        let author_keywords = public_author_keywords(author.as_ref());
        let author_payload = public_author_payload(author.as_ref());
        let created_at = parse_timestamp(&topic.created_at, "created_at")?;
        let updated_at = parse_timestamp(&topic.updated_at, "updated_at")?;
        let tags = topic.tags.clone();
        let channels = topic.channel_slugs.clone();
        let body = topic.body_plain_text.clone();
        Ok(Some(SearchProjectionDocument {
            document_key: format!("forum_topic:{}:{locale}", topic.id),
            tenant_id,
            document_id: topic.id,
            source_module: FORUM_SOURCE_MODULE.to_string(),
            entity_type: FORUM_TOPIC_ENTITY_TYPE.to_string(),
            locale: locale.to_string(),
            status: topic.status.clone(),
            is_public: true,
            title: topic.title.clone(),
            subtitle: Some(category.name.clone()),
            slug: Some(topic.slug.clone()),
            handle: author_handle,
            body,
            keywords_text: format!(
                "{} {} {} {} {}",
                category.name,
                topic.slug,
                tags.join(" "),
                channels.join(" "),
                author_keywords
            ),
            facets: json!({
                "kind": "forum_topic",
                "category_id": topic.category_id,
                "author_id": author_id,
                "has_public_author": author_id.is_some(),
                "has_tags": !tags.is_empty(),
                "has_channels": !channels.is_empty(),
                "channel_slugs": channels
            }),
            payload: json!({
                "topic_id": topic.id,
                "category_id": topic.category_id,
                "author": author_payload,
                "tags": tags,
                "channel_slugs": topic.channel_slugs,
                "reply_count": topic.reply_count,
                "is_pinned": topic.is_pinned,
                "is_locked": topic.is_locked,
                "solution_reply_id": topic.solution_reply_id,
                "published_at": created_at.to_rfc3339(),
                "route": route
            }),
            published_at: Some(created_at),
            created_at,
            updated_at,
        }))
    }

    async fn project_reply(
        &self,
        storage: StorageScope,
        reply_id: Uuid,
        locale: &str,
    ) -> Result<Option<SearchProjectionDocument>> {
        let tenant_id = storage.for_adapter();
        let reply = self
            .discovery
            .get_public_reply_with_locale_fallback(
                storage,
                reply_id,
                locale,
                None,
                None,
                Some(&[ReplyStatus::Approved]),
            )
            .await
            .map_err(map_forum_error)?;
        let Some(reply) = reply else {
            return Ok(None);
        };
        if reply.effective_locale != locale {
            return Ok(None);
        }
        let topic = self
            .discovery
            .get_public_topic_with_locale_fallback(storage, reply.topic_id, locale, None, None)
            .await
            .map_err(map_forum_error)?;
        let Some(topic) = topic else {
            return Ok(None);
        };
        if topic.effective_locale != locale {
            return Ok(None);
        }
        let topic_route = exact_topic_route(&self.db, tenant_id, topic.id, locale).await?;
        let category = self
            .discovery
            .get_public_category_with_locale_fallback(storage, topic.category_id, locale, None)
            .await
            .map_err(map_forum_error)?;
        let Some(category) = category else {
            return Ok(None);
        };
        let author = load_public_author_summary(
            self.profiles_reader.as_deref(),
            tenant_id,
            reply.author_id,
            locale,
        )
        .await?;
        let author_id = public_author_id(author.as_ref());
        let author_handle = public_author_handle(author.as_ref());
        let author_keywords = public_author_keywords(author.as_ref());
        let author_payload = public_author_payload(author.as_ref());
        let topic_tags = topic.tags.clone();
        let topic_channel_slugs = topic.channel_slugs.clone();

        let created_at = parse_timestamp(&reply.created_at, "reply.created_at")?;
        let updated_at = parse_timestamp(&reply.updated_at, "reply.updated_at")?;
        let is_solution = reply.is_solution && topic.solution_reply_id == Some(reply_id);
        let route = format!("{topic_route}?reply={reply_id}");
        let body = reply.content_plain_text;
        Ok(Some(SearchProjectionDocument {
            document_key: format!("forum_reply:{reply_id}:{locale}"),
            tenant_id,
            document_id: reply_id,
            source_module: FORUM_SOURCE_MODULE.to_string(),
            entity_type: FORUM_REPLY_ENTITY_TYPE.to_string(),
            locale: locale.to_string(),
            status: reply.status,
            is_public: true,
            title: topic.title.clone(),
            subtitle: Some(category.name.clone()),
            slug: None,
            handle: author_handle,
            body,
            keywords_text: format!(
                "{} {} {} {}",
                category.name, topic.title, topic.slug, author_keywords
            ),
            facets: json!({
                "kind": "forum_reply",
                "category_id": topic.category_id,
                "topic_id": topic.id,
                "author_id": author_id,
                "has_public_author": author_id.is_some(),
                "has_parent": reply.parent_reply_id.is_some(),
                "is_solution": is_solution
            }),
            payload: json!({
                "reply_id": reply_id,
                "topic_id": topic.id,
                "category_id": topic.category_id,
                "author": author_payload,
                "topic_tags": topic_tags,
                "topic_channel_slugs": topic_channel_slugs,
                "parent_reply_id": reply.parent_reply_id,
                "is_solution": is_solution,
                "published_at": created_at.to_rfc3339(),
                "route": route
            }),
            published_at: Some(created_at),
            created_at,
            updated_at,
        }))
    }

    async fn entity_candidates(
        &self,
        tenant_id: Uuid,
        entity_type: &str,
        entity_id: Uuid,
    ) -> Result<Vec<ProjectionCandidate>> {
        match entity_type {
            FORUM_CATEGORY_ENTITY_TYPE => {
                let category = crate::services::storage_scope(tenant_id)
                    .map_err(map_forum_error)?
                    .rows::<forum_category::Entity>()
                    .filter(forum_category::Column::Id.eq(entity_id))
                    .one(&self.db)
                    .await
                    .map_err(Error::Database)?;
                if category.is_none() {
                    return Ok(Vec::new());
                }
                let mut projections = self
                    .taxonomy_port
                    .load_scoped_categories(
                        (&self.db).into(),
                        tenant_id,
                        Some(&[entity_id]),
                        CATEGORY_LOCALE_PROJECTION_REQUEST_LOCALE,
                        None,
                    )
                    .await
                    .map_err(|e| {
                        Error::External(format!(
                            "Forum Search Taxonomy category projection failed: {e}"
                        ))
                    })?;
                let projection = projections.pop().ok_or_else(|| {
                    Error::External(format!(
                        "Forum Search category {entity_id} Taxonomy Category projection is missing"
                    ))
                })?;
                if !projections.is_empty() || projection.id != entity_id {
                    return Err(Error::External(format!(
                        "Forum Search category {entity_id} Taxonomy projection returned an inconsistent identity"
                    )));
                }
                ensure_locale_bound(projection.available_locales.len())?;
                if projection.available_locales.is_empty() {
                    return Err(Error::External(format!(
                        "Forum Search category {entity_id} Taxonomy Category has no canonical locales"
                    )));
                }
                Ok(projection
                    .available_locales
                    .into_iter()
                    .map(|locale| ProjectionCandidate::Category { entity_id, locale })
                    .collect())
            }
            FORUM_TOPIC_ENTITY_TYPE => {
                let rows = forum_topic_translation::Entity::find()
                    .filter(forum_topic_translation::Column::TenantId.eq(tenant_id))
                    .filter(forum_topic_translation::Column::TopicId.eq(entity_id))
                    .order_by_asc(forum_topic_translation::Column::Locale)
                    .limit(MAX_ENTITY_LOCALES + 1)
                    .all(&self.db)
                    .await
                    .map_err(Error::Database)?;
                ensure_locale_bound(rows.len())?;
                Ok(rows
                    .into_iter()
                    .map(|row| ProjectionCandidate::Topic {
                        entity_id,
                        locale: row.locale,
                    })
                    .collect())
            }
            FORUM_REPLY_ENTITY_TYPE => {
                let rows = forum_reply_body::Entity::find()
                    .filter(forum_reply_body::Column::TenantId.eq(tenant_id))
                    .filter(forum_reply_body::Column::ReplyId.eq(entity_id))
                    .order_by_asc(forum_reply_body::Column::Locale)
                    .limit(MAX_ENTITY_LOCALES + 1)
                    .all(&self.db)
                    .await
                    .map_err(Error::Database)?;
                ensure_locale_bound(rows.len())?;
                Ok(rows
                    .into_iter()
                    .map(|row| ProjectionCandidate::Reply {
                        entity_id,
                        locale: row.locale,
                    })
                    .collect())
            }
            _ => Err(Error::Validation(format!(
                "Unsupported Forum Search projection entity type `{entity_type}`"
            ))),
        }
    }
}

#[async_trait]
impl SearchProjectionSource for ForumSearchProjectionSource {
    fn source_module(&self) -> &'static str {
        FORUM_SOURCE_MODULE
    }

    /// A topic owns its replies: changing one topic changes the reply documents that
    /// belong to it, and a reply document is derived from its topic as well as itself.
    /// Every other Forum entity is replaceable on its own.
    fn refresh_scope(&self, entity_type: &str) -> SearchProjectionRefreshScope {
        if entity_type == FORUM_TOPIC_ENTITY_TYPE {
            SearchProjectionRefreshScope::Tenant
        } else {
            SearchProjectionRefreshScope::Entity
        }
    }

    fn tag_reindex_target(&self) -> Option<&'static str> {
        Some(FORUM_TOPIC_TAGS_TARGET)
    }

    async fn list_tag_reindex_ids(
        &self,
        transaction: &DatabaseTransaction,
        tenant_id: Uuid,
        term_id: Uuid,
        after: Option<Uuid>,
        limit: u64,
    ) -> Result<Vec<Uuid>> {
        let mut links = crate::services::storage_scope(tenant_id)
            .map_err(map_forum_error)?
            .rows::<forum_topic_tag::Entity>()
            .filter(forum_topic_tag::Column::TermId.eq(term_id));
        if let Some(after) = after {
            links = links.filter(forum_topic_tag::Column::TopicId.gt(after));
        }
        links
            .select_only()
            .column(forum_topic_tag::Column::TopicId)
            .order_by_asc(forum_topic_tag::Column::TopicId)
            .limit(limit)
            .into_tuple()
            .all(transaction)
            .await
            .map_err(Error::Database)
    }

    async fn list_projection_child_ids(
        &self,
        tenant_id: Uuid,
        entity_type: &str,
        topic_id: Uuid,
        after: Option<Uuid>,
        limit: u64,
    ) -> Result<Vec<Uuid>> {
        if entity_type != FORUM_TOPIC_ENTITY_TYPE {
            return Err(Error::Validation(format!(
                "Unknown Forum parent entity type {entity_type}"
            )));
        }
        let mut query = forum_reply::Entity::find()
            .filter(forum_reply::Column::TenantId.eq(tenant_id))
            .filter(forum_reply::Column::TopicId.eq(topic_id))
            .filter(forum_reply::Column::Status.eq(ReplyStatus::Approved));
        if let Some(after) = after {
            query = query.filter(forum_reply::Column::Id.gt(after));
        }
        query
            .select_only()
            .column(forum_reply::Column::Id)
            .order_by_asc(forum_reply::Column::Id)
            .limit(limit)
            .into_tuple()
            .all(&self.db)
            .await
            .map_err(Error::Database)
    }

    async fn list_public_documents(
        &self,
        tenant_id: Uuid,
        after: Option<String>,
        limit: usize,
    ) -> Result<SearchProjectionPage> {
        if !(1..=MAX_SEARCH_PROJECTION_PAGE_SIZE).contains(&limit) {
            return Err(Error::Validation(format!(
                "Forum Search projection page size must be between 1 and {MAX_SEARCH_PROJECTION_PAGE_SIZE}"
            )));
        }
        let storage = crate::services::storage_scope(tenant_id).map_err(map_forum_error)?;
        if !self
            .discovery
            .anonymous_reading_allowed(storage)
            .await
            .map_err(map_forum_error)?
        {
            return Ok(SearchProjectionPage::default());
        }
        let cursor = after.as_deref().map(ProjectionCursor::parse).transpose()?;
        let candidates = self.candidate_page(tenant_id, cursor, limit).await?;
        let next_cursor = (candidates.len() == limit)
            .then(|| candidates.last().map(ProjectionCandidate::cursor))
            .flatten();
        let mut documents = Vec::with_capacity(candidates.len());
        for candidate in candidates {
            if let Some(document) = self.project_candidate(storage, &candidate).await? {
                documents.push(document);
            }
        }
        Ok(SearchProjectionPage {
            documents,
            next_cursor,
        })
    }

    async fn load_public_entity(
        &self,
        tenant_id: Uuid,
        entity_type: &str,
        entity_id: Uuid,
    ) -> Result<Vec<SearchProjectionDocument>> {
        let storage = crate::services::storage_scope(tenant_id).map_err(map_forum_error)?;
        if !self
            .discovery
            .anonymous_reading_allowed(storage)
            .await
            .map_err(map_forum_error)?
        {
            return Ok(Vec::new());
        }
        let candidates = self
            .entity_candidates(tenant_id, entity_type, entity_id)
            .await?;
        let mut documents = Vec::with_capacity(candidates.len());
        for candidate in candidates {
            if let Some(document) = self.project_candidate(storage, &candidate).await? {
                documents.push(document);
            }
        }
        Ok(documents)
    }
}

#[derive(Clone, Debug)]
enum ProjectionCandidate {
    Category { entity_id: Uuid, locale: String },
    Topic { entity_id: Uuid, locale: String },
    Reply { entity_id: Uuid, locale: String },
}

impl ProjectionCandidate {
    fn cursor(&self) -> String {
        match self {
            Self::Category { entity_id, locale } => format!("category:{entity_id}:{locale}"),
            Self::Topic { entity_id, locale } => format!("topic:{entity_id}:{locale}"),
            Self::Reply { entity_id, locale } => format!("reply:{entity_id}:{locale}"),
        }
    }
}

#[derive(Clone, Debug)]
enum ProjectionCursor {
    Category { entity_id: Uuid, locale: String },
    Topic { entity_id: Uuid, locale: String },
    Reply { entity_id: Uuid, locale: String },
}

impl ProjectionCursor {
    fn parse(value: &str) -> Result<Self> {
        let mut parts = value.splitn(3, ':');
        let kind = parts.next().unwrap_or_default();
        let entity_id = parts
            .next()
            .ok_or_else(|| Error::Validation("Invalid Forum Search projection cursor".to_string()))
            .and_then(|value| {
                Uuid::parse_str(value).map_err(|_| {
                    Error::Validation("Invalid Forum Search projection cursor UUID".to_string())
                })
            })?;
        let locale = parts.next().unwrap_or_default().trim().to_string();
        if locale.is_empty() || locale.len() > 16 || locale.contains(':') {
            return Err(Error::Validation(
                "Invalid Forum Search projection cursor locale".to_string(),
            ));
        }
        match kind {
            "category" => Ok(Self::Category { entity_id, locale }),
            "topic" => Ok(Self::Topic { entity_id, locale }),
            "reply" => Ok(Self::Reply { entity_id, locale }),
            _ => Err(Error::Validation(
                "Invalid Forum Search projection cursor kind".to_string(),
            )),
        }
    }
}

async fn exact_category_route(
    db: &DatabaseConnection,
    taxonomy_port: Arc<dyn ForumTaxonomyPort>,
    tenant_id: Uuid,
    category_id: Uuid,
    locale: &str,
) -> Result<String> {
    let storage = crate::services::storage_scope(tenant_id).map_err(map_forum_error)?;
    let descriptor = ForumCategoryRouteService::new(db.clone())
        .with_port(taxonomy_port)
        .canonical_descriptor(storage, category_id, locale, None)
        .await
        .map_err(map_forum_error)?;
    if descriptor.category_id != category_id || descriptor.locale != locale {
        return Err(Error::External(
            "Forum Search category route owner returned a non-exact descriptor".to_string(),
        ));
    }
    Ok(descriptor.path)
}

async fn exact_topic_route(
    db: &DatabaseConnection,
    tenant_id: Uuid,
    topic_id: Uuid,
    locale: &str,
) -> Result<String> {
    let storage = crate::services::storage_scope(tenant_id).map_err(map_forum_error)?;
    let descriptor = ForumTopicRouteService::new(db.clone())
        .canonical_descriptor(storage, topic_id, locale)
        .await
        .map_err(map_forum_error)?;
    if descriptor.topic_id != topic_id || descriptor.locale != locale {
        return Err(Error::External(
            "Forum Search topic route owner returned a non-exact descriptor".to_string(),
        ));
    }
    Ok(descriptor.path)
}

fn ensure_locale_bound(count: usize) -> Result<()> {
    if count as u64 > MAX_ENTITY_LOCALES {
        Err(Error::Validation(format!(
            "Forum Search projection entity exceeds {MAX_ENTITY_LOCALES} locales"
        )))
    } else {
        Ok(())
    }
}

fn parse_timestamp(value: &str, field: &str) -> Result<DateTime<Utc>> {
    DateTime::parse_from_rfc3339(value)
        .map(|timestamp| timestamp.with_timezone(&Utc))
        .map_err(|_| Error::Validation(format!("Forum Search projection {field} is not RFC3339")))
}

fn map_forum_error(error: crate::ForumError) -> Error {
    Error::External(format!("Forum Search projection source failed: {error}"))
}

/// Batch counterpart to `TopicService::load_topic_tags` — single DB round-trip
/// for `N` topics instead of `N` sequential `SELECT … WHERE topic_id = $1`.
/// Keeps Search ingestion bounded for the tenant-wide reindex path (Finding 9.2).
pub async fn load_topic_tags_for_topics(
    db: &DatabaseConnection,
    storage: rustok_api::StorageScope,
    topic_ids: &[Uuid],
    locale: &str,
    fallback_locale: Option<&str>,
) -> Result<HashMap<Uuid, Vec<String>>> {
    load_topic_tags_for_topics_with_port(
        &NoopForumTaxonomyPort,
        db,
        storage,
        topic_ids,
        locale,
        fallback_locale,
    )
    .await
}

pub async fn load_topic_tags_for_topics_with_port(
    port: &dyn ForumTaxonomyPort,
    db: &DatabaseConnection,
    storage: rustok_api::StorageScope,
    topic_ids: &[Uuid],
    locale: &str,
    fallback_locale: Option<&str>,
) -> Result<HashMap<Uuid, Vec<String>>> {
    use sea_orm::ColumnTrait;
    use std::collections::{HashMap, HashSet};

    if topic_ids.is_empty() {
        return Ok(HashMap::new());
    }
    let rows = storage
        .rows::<forum_topic_tag::Entity>()
        .filter(forum_topic_tag::Column::TopicId.is_in(topic_ids.to_vec()))
        .order_by_asc(forum_topic_tag::Column::TopicId)
        .order_by_asc(forum_topic_tag::Column::CreatedAt)
        .all(db)
        .await
        .map_err(Error::Database)?;
    if rows.is_empty() {
        return Ok(topic_ids.iter().map(|id| (*id, Vec::new())).collect());
    }
    let mut topic_to_terms: HashMap<Uuid, Vec<Uuid>> = HashMap::new();
    let mut all_term_ids = HashSet::new();
    for row in rows {
        topic_to_terms
            .entry(row.topic_id)
            .or_default()
            .push(row.term_id);
        all_term_ids.insert(row.term_id);
    }
    let all_term_ids: Vec<Uuid> = all_term_ids.into_iter().collect();
    let resolved = port
        .resolve_term_names(
            (db).into(),
            storage.for_adapter(),
            &all_term_ids,
            locale,
            fallback_locale,
        )
        .await
        .map_err(|e| Error::External(format!("Forum Search taxonomy batch failed: {e}")))?;
    let mut result: HashMap<Uuid, Vec<String>> = HashMap::new();
    for topic_id in topic_ids {
        if let Some(term_ids) = topic_to_terms.get(topic_id) {
            let mut tags = term_ids
                .iter()
                .filter_map(|tid| resolved.get(tid).cloned())
                .collect::<Vec<_>>();
            tags.sort();
            tags.dedup();
            result.insert(*topic_id, tags);
        } else {
            result.insert(*topic_id, Vec::new());
        }
    }
    Ok(result)
}
