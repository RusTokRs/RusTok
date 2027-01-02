use std::{
    collections::{HashMap, HashSet},
    sync::Arc,
};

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
    ColumnTrait, Condition, DatabaseConnection, DatabaseTransaction, QueryFilter, QueryOrder,
    QuerySelect,
};
use serde_json::json;
use uuid::Uuid;

use crate::entities::{
    forum_category, forum_reply, forum_reply_body, forum_topic_tag, forum_topic_translation,
};
use crate::ports::taxonomy::{
    ForumTaxonomyCategorySnapshot, ForumTaxonomyPort, NoopForumTaxonomyPort,
};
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
        storage: StorageScope,
        cursor: Option<ProjectionCursor>,
        limit: usize,
    ) -> Result<Vec<ProjectionCandidate>> {
        let mut candidates = Vec::with_capacity(limit);

        if !matches!(
            cursor.as_ref(),
            Some(ProjectionCursor::Topic { .. } | ProjectionCursor::Reply { .. })
        ) {
            candidates.extend(
                self.category_candidates(storage, cursor.as_ref(), limit)
                    .await?,
            );
        }

        let remaining = limit.saturating_sub(candidates.len());
        if remaining == 0 {
            return Ok(candidates);
        }

        if !matches!(cursor.as_ref(), Some(ProjectionCursor::Reply { .. })) {
            let mut query = storage
                .rows::<forum_topic_translation::Entity>()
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

        let mut query = storage
            .rows::<forum_reply_body::Entity>()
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
        storage: StorageScope,
        cursor: Option<&ProjectionCursor>,
        limit: usize,
    ) -> Result<Vec<ProjectionCandidate>> {
        let include_cursor_category = matches!(cursor, Some(ProjectionCursor::Category { .. }));
        let category_limit = limit.saturating_add(usize::from(include_cursor_category));
        let category_limit = u64::try_from(category_limit).map_err(|_| {
            Error::Validation("Forum Search category candidate bound overflow".to_string())
        })?;

        let mut query = storage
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
                storage.for_adapter(),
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
        let projection_by_taxonomy_id = validate_category_locales(&category_ids, projections)?;

        let mut candidates = Vec::with_capacity(limit);
        for category in categories {
            let locales = projection_by_taxonomy_id.get(&category.id).ok_or_else(|| {
                Error::External("Forum Search Taxonomy category projection is missing".into())
            })?;
            for locale in locales {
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
            storage,
            category.id,
            locale,
        )
        .await?;
        let owner = storage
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
            tenant_id: storage.for_adapter(),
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
        let route = exact_topic_route(&self.db, storage, topic.id, locale).await?;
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
            storage,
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
            tenant_id: storage.for_adapter(),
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
        let topic_route = exact_topic_route(&self.db, storage, topic.id, locale).await?;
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
            storage,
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
            tenant_id: storage.for_adapter(),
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
        storage: StorageScope,
        entity_type: &str,
        entity_id: Uuid,
    ) -> Result<Vec<ProjectionCandidate>> {
        match entity_type {
            FORUM_CATEGORY_ENTITY_TYPE => {
                let category = storage
                    .rows::<forum_category::Entity>()
                    .filter(forum_category::Column::Id.eq(entity_id))
                    .one(&self.db)
                    .await
                    .map_err(Error::Database)?;
                if category.is_none() {
                    return Ok(Vec::new());
                }
                let projections = self
                    .taxonomy_port
                    .load_scoped_categories(
                        (&self.db).into(),
                        storage.for_adapter(),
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
                let mut locales = validate_category_locales(&[entity_id], projections)?;
                Ok(locales
                    .remove(&entity_id)
                    .ok_or_else(|| {
                        Error::External(
                            "Forum Search Taxonomy category projection is missing".into(),
                        )
                    })?
                    .into_iter()
                    .map(|locale| ProjectionCandidate::Category { entity_id, locale })
                    .collect())
            }
            FORUM_TOPIC_ENTITY_TYPE => {
                let rows = storage
                    .rows::<forum_topic_translation::Entity>()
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
                let rows = storage
                    .rows::<forum_reply_body::Entity>()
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
        let storage = crate::services::storage_scope(tenant_id).map_err(map_forum_error)?;
        let mut query = storage
            .rows::<forum_reply::Entity>()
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
        let candidates = self.candidate_page(storage, cursor, limit).await?;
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
            .entity_candidates(storage, entity_type, entity_id)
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
        let locale = parts.next().unwrap_or_default().to_string();
        if entity_id.is_nil()
            || rustok_api::normalize_locale_tag(&locale).as_deref() != Some(locale.as_str())
        {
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
    storage: StorageScope,
    category_id: Uuid,
    locale: &str,
) -> Result<String> {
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
    storage: StorageScope,
    topic_id: Uuid,
    locale: &str,
) -> Result<String> {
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

/// Both rebuild and single-entity refresh consume the same exact provider proof.
fn validate_category_locales(
    requested: &[Uuid],
    projections: Vec<ForumTaxonomyCategorySnapshot>,
) -> Result<HashMap<Uuid, Vec<String>>> {
    let expected: HashSet<_> = requested.iter().copied().collect();
    let mut result = HashMap::with_capacity(expected.len());
    for projection in projections {
        if !expected.contains(&projection.id) || result.contains_key(&projection.id) {
            return Err(Error::External(
                "Forum Search Taxonomy returned duplicate or foreign category identity".into(),
            ));
        }
        let mut locales = projection.available_locales;
        ensure_locale_bound(locales.len())?;
        if locales.is_empty()
            || locales.iter().any(|locale| {
                rustok_api::normalize_locale_tag(locale).as_deref() != Some(locale.as_str())
            })
        {
            return Err(Error::External(
                "Forum Search Taxonomy category has invalid canonical locales".into(),
            ));
        }
        locales.sort_unstable();
        if locales.windows(2).any(|pair| pair[0] == pair[1]) {
            return Err(Error::External(
                "Forum Search Taxonomy category has duplicate locales".into(),
            ));
        }
        result.insert(projection.id, locales);
    }
    if result.len() != expected.len() {
        return Err(Error::External(
            "Forum Search Taxonomy category projection is missing".into(),
        ));
    }
    Ok(result)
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

#[cfg(test)]
mod bound_projection_tests {
    use super::*;

    fn snapshot(id: Uuid, locales: &[&str]) -> ForumTaxonomyCategorySnapshot {
        ForumTaxonomyCategorySnapshot {
            id,
            parent_id: None,
            position: 0,
            canonical_key: "forum".into(),
            slug: "forum".into(),
            name: "Forum".into(),
            description: None,
            icon_key: None,
            color: None,
            image_media_id: None,
            cover_media_id: None,
            available_locales: locales.iter().map(|locale| (*locale).into()).collect(),
            requested_locale: "en".into(),
            effective_locale: "en".into(),
        }
    }

    #[test]
    fn category_projection_validates_exact_batch_and_orders_locales_for_cursor() {
        let id = Uuid::new_v4();
        let foreign = Uuid::new_v4();
        let valid = snapshot(id, &["zh-Hant-TW", "en", "de"]);
        assert_eq!(
            validate_category_locales(&[id], vec![valid.clone()]).unwrap()[&id],
            ["de", "en", "zh-Hant-TW"]
        );
        for invalid in [
            vec![],
            vec![snapshot(foreign, &["en"])],
            vec![valid.clone(), valid.clone()],
            vec![valid.clone(), snapshot(foreign, &["en"])],
            vec![snapshot(id, &[])],
            vec![snapshot(id, &["en", "en"])],
            vec![snapshot(id, &["en_us"])],
        ] {
            assert!(validate_category_locales(&[id], invalid).is_err());
        }
    }

    #[test]
    fn cursor_uses_portable_locale_identity_without_a_second_width_or_grammar() {
        let id = Uuid::new_v4();
        let locale = rustok_api::normalize_locale_tag("sl-rozaj-biske-1994").unwrap();
        assert!(locale.len() > 16);
        let candidate = ProjectionCandidate::Category {
            entity_id: id,
            locale: locale.clone(),
        };
        assert!(
            matches!(ProjectionCursor::parse(&candidate.cursor()).unwrap(),
            ProjectionCursor::Category { entity_id, locale: parsed } if entity_id == id && parsed == locale)
        );
        assert!(ProjectionCursor::parse(&format!("category:{id}:en_us")).is_err());
        assert!(ProjectionCursor::parse(&format!("category:{id}:en-US-u-ca-gregory")).is_err());
        assert!(ProjectionCursor::parse(&format!("category:{}:en", Uuid::nil())).is_err());
    }

    #[tokio::test]
    async fn projection_candidates_and_children_keep_the_same_partition_and_cursor() {
        use sea_orm::{ConnectionTrait, EntityTrait, TransactionTrait};
        let db = sea_orm::Database::connect("sqlite::memory:").await.unwrap();
        // Minimal owner projection tables: the test exercises actual bound SQL,
        // not the broader migration/FK lifecycle (covered by owner integration).
        for ddl in [
            "CREATE TABLE forum_topic_translations (id BLOB PRIMARY KEY, tenant_id BLOB NOT NULL, topic_id BLOB NOT NULL, locale TEXT NOT NULL, title TEXT NOT NULL, slug TEXT, body TEXT NOT NULL, created_at TEXT NOT NULL, updated_at TEXT NOT NULL)",
            "CREATE TABLE forum_reply_bodies (id BLOB PRIMARY KEY, tenant_id BLOB NOT NULL, reply_id BLOB NOT NULL, locale TEXT NOT NULL, body TEXT NOT NULL, created_at TEXT NOT NULL, updated_at TEXT NOT NULL)",
            "CREATE TABLE forum_replies (id BLOB PRIMARY KEY, tenant_id BLOB NOT NULL, topic_id BLOB NOT NULL, author_id BLOB, parent_reply_id BLOB, status TEXT NOT NULL, position INTEGER NOT NULL, created_at TEXT NOT NULL, updated_at TEXT NOT NULL)",
        ] {
            db.execute_unprepared(ddl).await.unwrap();
        }
        let local = StorageScope::try_from(Uuid::new_v4()).unwrap();
        let foreign = StorageScope::try_from(Uuid::new_v4()).unwrap();
        let topic = Uuid::from_u128(10);
        let foreign_topic = Uuid::from_u128(9);
        let reply = Uuid::from_u128(20);
        let pending = Uuid::from_u128(21);
        let foreign_reply = Uuid::from_u128(19);
        let now = Utc::now().fixed_offset();
        let txn = db.begin().await.unwrap();
        for (scope, id, locale) in [
            (local, topic, "en"),
            (local, topic, "de"),
            (foreign, foreign_topic, "en"),
        ] {
            forum_topic_translation::Entity::insert(forum_topic_translation::ActiveModel::from(
                forum_topic_translation::Model {
                    id: Uuid::new_v4(),
                    tenant_id: scope.for_adapter(),
                    topic_id: id,
                    locale: locale.into(),
                    title: "Title".into(),
                    slug: None,
                    body: "Body".into(),
                    created_at: now,
                    updated_at: now,
                },
            ))
            .exec(&txn)
            .await
            .unwrap();
        }
        for (scope, id, status) in [
            (local, reply, ReplyStatus::Approved),
            (local, pending, ReplyStatus::Pending),
            (foreign, foreign_reply, ReplyStatus::Approved),
        ] {
            forum_reply::Entity::insert(forum_reply::ActiveModel::from(forum_reply::Model {
                id,
                tenant_id: scope.for_adapter(),
                topic_id: topic,
                author_id: None,
                parent_reply_id: None,
                status,
                position: 1,
                created_at: now,
                updated_at: now,
            }))
            .exec(&txn)
            .await
            .unwrap();
            forum_reply_body::Entity::insert(forum_reply_body::ActiveModel::from(
                forum_reply_body::Model {
                    id: Uuid::new_v4(),
                    tenant_id: scope.for_adapter(),
                    reply_id: id,
                    locale: "en".into(),
                    body: "Body".into(),
                    created_at: now,
                    updated_at: now,
                },
            ))
            .exec(&txn)
            .await
            .unwrap();
        }
        txn.commit().await.unwrap();
        let source = ForumSearchProjectionSource::new(
            db,
            ForumSettingsProviders::default(),
            Arc::new(NoopForumTaxonomyPort),
            None,
            None,
        );
        let first = source
            .candidate_page(
                local,
                Some(ProjectionCursor::Topic {
                    entity_id: Uuid::from_u128(1),
                    locale: "en".into(),
                }),
                1,
            )
            .await
            .unwrap();
        assert_eq!(first[0].cursor(), format!("topic:{topic}:de"));
        let second = source
            .candidate_page(
                local,
                Some(ProjectionCursor::parse(&first[0].cursor()).unwrap()),
                2,
            )
            .await
            .unwrap();
        assert_eq!(
            second
                .iter()
                .map(ProjectionCandidate::cursor)
                .collect::<Vec<_>>(),
            [format!("topic:{topic}:en"), format!("reply:{reply}:en")]
        );
        assert!(
            source
                .entity_candidates(local, FORUM_TOPIC_ENTITY_TYPE, foreign_topic)
                .await
                .unwrap()
                .is_empty()
        );
        assert!(
            source
                .entity_candidates(local, FORUM_REPLY_ENTITY_TYPE, foreign_reply)
                .await
                .unwrap()
                .is_empty()
        );
        assert_eq!(
            source
                .list_projection_child_ids(
                    local.for_adapter(),
                    FORUM_TOPIC_ENTITY_TYPE,
                    topic,
                    None,
                    10
                )
                .await
                .unwrap(),
            [reply]
        );
    }

    #[tokio::test]
    async fn projection_wire_refuses_missing_scope_before_database_or_provider_access() {
        let db = sea_orm::Database::connect("sqlite::memory:").await.unwrap();
        let source = ForumSearchProjectionSourceFactory.build(db);
        assert!(
            source
                .list_public_documents(Uuid::nil(), None, 10)
                .await
                .is_err()
        );
        assert!(
            source
                .load_public_entity(Uuid::nil(), FORUM_TOPIC_ENTITY_TYPE, Uuid::new_v4())
                .await
                .is_err()
        );
        assert!(
            source
                .list_projection_child_ids(
                    Uuid::nil(),
                    FORUM_TOPIC_ENTITY_TYPE,
                    Uuid::new_v4(),
                    None,
                    10
                )
                .await
                .is_err()
        );
    }
}
