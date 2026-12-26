use std::collections::{BTreeSet, HashMap};
use std::sync::Arc;

use async_trait::async_trait;
use sea_orm::{
    ColumnTrait, Condition, DatabaseConnection, DatabaseTransaction, EntityTrait, QueryFilter,
    QuerySelect,
};
use serde_json::json;
use uuid::Uuid;

use rustok_api::PLATFORM_FALLBACK_LOCALE;
use rustok_core::{Error, ModuleRuntimeExtensions, Result};
use rustok_profiles_ports::{ProfileSummaryAudience, ProfileSummaryReader};
use rustok_search_embedded::{
    MAX_SEARCH_PROJECTION_PAGE_SIZE, SearchProjectionDocument, SearchProjectionPage,
    SearchProjectionSource, SearchProjectionSourceFactory,
};

use crate::domain::state_machine::BlogPostStatus;
use crate::dto::PublishedPostCursor;
use crate::entities::{
    blog_post, blog_post_channel_visibility, blog_post_tag, blog_post_translation,
};
use crate::error::{BlogError, BlogResult};
use crate::ports::taxonomy::{BlogTaxonomyPort, NoopBlogTaxonomyPort};
use crate::services::category::name_projection::{
    BlogCategoryProjectionInfo, load_category_projections_map,
};
use crate::services::post::{
    apply_public_post_channel_filter, normalize_public_channel_slug, published_post_source_stamps,
};
use crate::services::post::{
    order_published_post_scan, published_post_scan_after_condition, published_post_scan_cursor,
    status_to_storage,
};
use crate::services::tag::{list_tag_post_ids, load_post_tags_map};

pub const BLOG_SOURCE_MODULE: &str = "blog";
pub const BLOG_POST_ENTITY_TYPE: &str = "blog_post";

/// The Blog owner's live Search audience gate.
///
/// Search owns the indexed document and ranking, but only Blog can authorize a
/// stored candidate against *current* publication, post/channel allowlists and
/// the Channel owner's active Blog-module binding. This is a bounded batch read
/// and never trusts the stored projection payload as the authorization source.
///
/// The host adapter checks the tenant module lifecycle before invoking this
/// method. A missing channel means the unscoped public corpus, so only posts
/// with no explicit channel allowlist are eligible.
pub async fn filter_public_search_post_ids(
    db: &DatabaseConnection,
    channels: &crate::BlogChannelAvailability,
    storage: rustok_api::StorageScope,
    channel_slug: Option<&str>,
    candidate_ids: &[Uuid],
) -> BlogResult<Vec<Uuid>> {
    if candidate_ids.is_empty() {
        return Ok(Vec::new());
    }
    let normalized_channel = normalize_public_channel_slug(channel_slug);
    if let Some(slug) = &normalized_channel
        && !channels.by_slug(storage, slug.clone()).await?
    {
        return Ok(Vec::new());
    }

    let select = storage
        .rows::<blog_post::Entity>()
        .filter(blog_post::Column::Id.is_in(candidate_ids.iter().copied()))
        .filter(blog_post::Column::Status.eq(status_to_storage(BlogPostStatus::Published)))
        .filter(blog_post::Column::PublishedAt.is_not_null());
    // Status and allowlist must be read in the same SQL snapshot. Two
    // separate reads could admit a combination that was never public.
    let published_ids =
        apply_public_post_channel_filter(select, storage, normalized_channel.as_deref())
            .select_only()
            .column(blog_post::Column::Id)
            .into_tuple::<Uuid>()
            .all(db)
            .await
            .map_err(BlogError::from)?
            .into_iter()
            .collect::<std::collections::HashSet<_>>();
    Ok(candidate_ids
        .iter()
        .copied()
        .filter(|id| published_ids.contains(id))
        .collect())
}

#[derive(Clone, Default)]
pub struct BlogSearchProjectionSourceFactory;

impl SearchProjectionSourceFactory for BlogSearchProjectionSourceFactory {
    fn source_module(&self) -> &'static str {
        BLOG_SOURCE_MODULE
    }

    fn build(&self, db: DatabaseConnection) -> Arc<dyn SearchProjectionSource> {
        Arc::new(BlogSearchProjectionSource::new(
            db,
            None,
            Arc::new(NoopBlogTaxonomyPort),
        ))
    }

    fn build_with_extensions(
        &self,
        db: DatabaseConnection,
        extensions: &ModuleRuntimeExtensions,
    ) -> Arc<dyn SearchProjectionSource> {
        let profiles_reader = extensions.get::<Arc<dyn ProfileSummaryReader>>().cloned();
        let taxonomy_port = extensions
            .get::<Arc<dyn BlogTaxonomyPort>>()
            .cloned()
            .unwrap_or_else(|| Arc::new(NoopBlogTaxonomyPort));
        Arc::new(BlogSearchProjectionSource::new(
            db,
            profiles_reader,
            taxonomy_port,
        ))
    }
}

#[derive(Clone)]
pub struct BlogSearchProjectionSource {
    db: DatabaseConnection,
    profiles_reader: Option<Arc<dyn ProfileSummaryReader>>,
    taxonomy_port: Arc<dyn BlogTaxonomyPort>,
}

impl BlogSearchProjectionSource {
    pub fn new(
        db: DatabaseConnection,
        profiles_reader: Option<Arc<dyn ProfileSummaryReader>>,
        taxonomy_port: Arc<dyn BlogTaxonomyPort>,
    ) -> Self {
        Self {
            db,
            profiles_reader,
            taxonomy_port,
        }
    }

    async fn project_posts(
        &self,
        storage: rustok_api::StorageScope,
        posts: &[blog_post::Model],
    ) -> Result<Vec<SearchProjectionDocument>> {
        if posts.is_empty() {
            return Ok(Vec::new());
        }

        let post_ids = posts.iter().map(|p| p.id).collect::<Vec<_>>();

        // The translation table inherits tenant ownership from the post.
        let translations = storage
            .children::<blog_post::Entity, blog_post_translation::Entity>()
            .filter(blog_post_translation::Column::PostId.is_in(post_ids.clone()))
            .all(&self.db)
            .await
            .map_err(Error::Database)?;

        let mut translations_by_post: HashMap<Uuid, Vec<blog_post_translation::Model>> =
            HashMap::new();
        let mut locales = BTreeSet::new();
        for translation in translations {
            locales.insert(translation.locale.clone());
            translations_by_post
                .entry(translation.post_id)
                .or_default()
                .push(translation);
        }

        // Document cursor order must not depend on database row order.
        for translations in translations_by_post.values_mut() {
            translations.sort_by(|left, right| left.locale.cmp(&right.locale));
        }

        // 2. Load channel visibility
        let channel_visibilities = storage
            .rows::<blog_post_channel_visibility::Entity>()
            .filter(blog_post_channel_visibility::Column::PostId.is_in(post_ids.clone()))
            .all(&self.db)
            .await
            .map_err(Error::Database)?;

        let mut channels_by_post: HashMap<Uuid, Vec<String>> = HashMap::new();
        for vis in channel_visibilities {
            channels_by_post
                .entry(vis.post_id)
                .or_default()
                .push(vis.channel_slug);
        }

        // Blog owns post/tag attachment state, while Taxonomy owns each
        // term's stable canonical key, localized slug and display name.
        // Project all three as normalized *exact* keys: the Blog storefront
        // accepts tag filters by slug or name and SQL must filter the complete
        // result set before applying pagination.
        let tag_relations = storage
            .rows::<blog_post_tag::Entity>()
            .filter(blog_post_tag::Column::PostId.is_in(post_ids.clone()))
            .all(&self.db)
            .await
            .map_err(Error::Database)?;
        let mut tag_ids_by_post: HashMap<Uuid, Vec<Uuid>> = HashMap::new();
        for relation in tag_relations {
            tag_ids_by_post
                .entry(relation.post_id)
                .or_default()
                .push(relation.tag_id);
        }
        let mut distinct_tag_ids = tag_ids_by_post
            .values()
            .flatten()
            .copied()
            .collect::<Vec<_>>();
        distinct_tag_ids.sort_unstable();
        distinct_tag_ids.dedup();

        // 3. Collect the Category identities of the whole page
        let category_ids: Vec<Uuid> = posts.iter().filter_map(|p| p.category_id).collect();

        // 4. Load authors
        let author_ids: Vec<Uuid> = posts.iter().map(|p| p.author_id).collect();
        let author_names = self.load_author_names(storage, &author_ids).await?;

        // 5. Load the localized Category and Tag projections once per locale.
        //    Reading them per (post x locale) multiplied the Taxonomy and Tag
        //    queries by the page size.
        let fallback_locale = Some(PLATFORM_FALLBACK_LOCALE);
        let mut category_maps_by_locale: HashMap<
            String,
            HashMap<Uuid, BlogCategoryProjectionInfo>,
        > = HashMap::new();
        let mut tag_maps_by_locale: HashMap<String, HashMap<Uuid, Vec<String>>> = HashMap::new();
        let mut tag_keys_by_locale: HashMap<String, HashMap<Uuid, Vec<String>>> = HashMap::new();
        for locale in &locales {
            let category_map = load_category_projections_map(
                &*self.taxonomy_port,
                &self.db,
                storage,
                &category_ids,
                locale,
                fallback_locale,
            )
            .await
            .map_err(|error| Error::External(error.to_string()))?;
            category_maps_by_locale.insert(locale.clone(), category_map);

            let tag_map = load_post_tags_map(
                &*self.taxonomy_port,
                &self.db,
                storage,
                &post_ids,
                locale,
                fallback_locale,
            )
            .await
            .map_err(|error| Error::External(error.to_string()))?;
            tag_maps_by_locale.insert(locale.clone(), tag_map);
            let canonical_terms = self
                .taxonomy_port
                .load_scoped_tags(
                    (&self.db).into(),
                    storage,
                    Some(&distinct_tag_ids),
                    locale,
                    fallback_locale,
                )
                .await
                .map_err(|error| Error::External(error.to_string()))?;
            let terms_by_id = canonical_terms
                .into_iter()
                .map(|term| (term.id, term))
                .collect::<HashMap<_, _>>();
            let mut by_post = HashMap::new();
            for (post_id, ids) in &tag_ids_by_post {
                let mut keys = ids
                    .iter()
                    .filter_map(|id| terms_by_id.get(id))
                    .flat_map(|term| [&term.canonical_key, &term.slug, &term.name])
                    .map(|key| key.trim().to_lowercase())
                    .filter(|key| !key.is_empty())
                    .collect::<Vec<_>>();
                keys.sort();
                keys.dedup();
                by_post.insert(*post_id, keys);
            }
            tag_keys_by_locale.insert(locale.clone(), by_post);
        }

        let mut documents = Vec::new();

        for post in posts {
            let Some(post_translations) = translations_by_post.get(&post.id) else {
                continue;
            };

            let post_channels = channels_by_post.get(&post.id).cloned().unwrap_or_default();
            let author_name = author_names.get(&post.author_id).cloned();

            for translation in post_translations {
                let locale = &translation.locale;

                // Category projection for this specific locale
                let category_info = post.category_id.and_then(|cat_id| {
                    category_maps_by_locale
                        .get(locale)
                        .and_then(|cat_map| cat_map.get(&cat_id))
                        .cloned()
                });

                let category_name = category_info.as_ref().map(|c| c.name.clone());
                let category_slug = category_info.as_ref().map(|c| c.slug.clone());

                // Tags for this specific post and locale
                let post_tags = tag_maps_by_locale
                    .get(locale)
                    .and_then(|tags_map| tags_map.get(&post.id))
                    .cloned()
                    .unwrap_or_default();
                let tag_keys = tag_keys_by_locale
                    .get(locale)
                    .and_then(|keys| keys.get(&post.id))
                    .cloned()
                    .unwrap_or_default();

                let keywords_text = [
                    category_name.as_deref().unwrap_or(""),
                    author_name.as_deref().unwrap_or(""),
                    translation.seo_title.as_deref().unwrap_or(""),
                    translation.seo_description.as_deref().unwrap_or(""),
                    &post_tags.join(" "),
                ]
                .iter()
                .filter(|s| !s.trim().is_empty())
                .copied()
                .collect::<Vec<_>>()
                .join(" ");

                // The searchable body is the article's plain text, not the
                // excerpt: indexing only the excerpt made full-text search
                // blind to everything written in the article itself. A stored
                // body that no longer satisfies the article contract degrades
                // to the excerpt with a warning instead of aborting the page.
                let body_text = match crate::richtext::project_stored_article(&translation.body) {
                    Ok((_, text)) => text,
                    Err(error) => {
                        tracing::warn!(
                            storage = ?storage,
                            post_id = %post.id,
                            locale = %translation.locale,
                            %error,
                            "Blog Search projection could not project a stored article body; indexing the excerpt instead"
                        );
                        translation.excerpt.clone().unwrap_or_default()
                    }
                };

                documents.push(SearchProjectionDocument {
                    document_key: format!("blog_post:{}:{}", post.id, translation.locale),
                    tenant_id: storage.for_adapter(),
                    document_id: post.id,
                    source_module: BLOG_SOURCE_MODULE.to_string(),
                    entity_type: BLOG_POST_ENTITY_TYPE.to_string(),
                    locale: translation.locale.clone(),
                    status: post.status.clone(),
                    is_public: post.status == "published" && post.published_at.is_some(),
                    title: translation.title.clone(),
                    subtitle: category_name.clone(),
                    slug: Some(post.slug.clone()),
                    handle: None,
                    body: body_text,
                    keywords_text,
                    facets: json!({
                        // Search's category filter reads facets.category_id,
                        // not payload.category_id. Omitting it made every
                        // Blog post vanish under a category-scoped FTS query.
                        "category_id": post.category_id,
                        "has_category": post.category_id.is_some(),
                        "has_tags": !post_tags.is_empty(),
                        "tag_keys": tag_keys,
                        "has_channels": !post_channels.is_empty(),
                        "channel_slugs": post_channels,
                    }),
                    payload: json!({
                        "slug": post.slug,
                        "excerpt": translation.excerpt,
                        "seo_title": translation.seo_title,
                        "seo_description": translation.seo_description,
                        "featured_image_url": post.featured_image_url,
                        "category_id": post.category_id,
                        "category_name": category_name,
                        "category_slug": category_slug,
                        "author_id": post.author_id,
                        "author_name": author_name,
                        "tags": post_tags,
                        "channel_slugs": post_channels,
                        "comment_count": post.comment_count,
                        "version": post.version,
                        "published_at": post.published_at,
                        "archived_at": post.archived_at,
                    }),
                    published_at: post.published_at.map(Into::into),
                    created_at: post.created_at.into(),
                    updated_at: post.updated_at.max(translation.updated_at).into(),
                });
            }
        }

        // Never publish mixed revisions (for example a formerly published
        // row with newly edited private translations). A changed source is a
        // retryable projection failure, not a successful empty replacement.
        // Comment count has independent owner projection updates. Compare its
        // value too, but do not reject an unchanged count merely because an
        // event receipt advanced the comment projection generation.
        let stamps = published_post_source_stamps(&self.db, storage, &post_ids)
            .await
            .map_err(|error| Error::External(error.to_string()))?;
        if posts.iter().any(|post| {
            stamps.get(&post.id).is_none_or(|stamp| {
                stamp.version != post.version || stamp.comment_count != post.comment_count
            })
        }) {
            return Err(Error::External(
                "Blog Search source changed while projecting; retry the refresh".into(),
            ));
        }
        Ok(documents)
    }

    async fn load_author_names(
        &self,
        storage: rustok_api::StorageScope,
        author_ids: &[Uuid],
    ) -> Result<HashMap<Uuid, String>> {
        if author_ids.is_empty() {
            return Ok(HashMap::new());
        }

        let Some(reader) = &self.profiles_reader else {
            // The Profiles owner port is the only sanctioned source of public author
            // names. Reading the platform `users` table directly would publish the
            // account name of a profile whose visibility forbids it, because the
            // Profiles privacy decision is not applied there.
            tracing::warn!(
                storage = ?storage,
                author_count = author_ids.len(),
                "Blog Search projection has no Profiles owner port; public author names are omitted",
            );
            return Ok(HashMap::new());
        };

        let summaries = match reader
            .find_profile_summaries(
                storage,
                author_ids,
                None,
                Some(PLATFORM_FALLBACK_LOCALE),
                ProfileSummaryAudience::Anonymous,
            )
            .await
        {
            Ok(summaries) => summaries,
            Err(error) => {
                // A failing Profiles reader must not abort the whole projection, but
                // the degradation has to be visible in the platform log.
                tracing::warn!(
                    storage = ?storage,
                    author_count = author_ids.len(),
                    error = %error,
                    "Blog Search projection could not resolve public author names",
                );
                return Ok(HashMap::new());
            }
        };

        let mut result = HashMap::new();
        for (user_id, summary) in summaries {
            let name = if summary.display_name.trim().is_empty() {
                summary.handle
            } else {
                summary.display_name
            };
            result.insert(user_id, name);
        }
        Ok(result)
    }
}

#[async_trait]
impl SearchProjectionSource for BlogSearchProjectionSource {
    fn source_module(&self) -> &'static str {
        BLOG_SOURCE_MODULE
    }

    fn tag_reindex_target(&self) -> Option<&'static str> {
        Some(BLOG_SOURCE_MODULE)
    }

    async fn list_tag_reindex_ids(
        &self,
        transaction: &DatabaseTransaction,
        binding: Uuid,
        term_id: Uuid,
        after: Option<Uuid>,
        limit: u64,
    ) -> Result<Vec<Uuid>> {
        let storage = rustok_api::StorageScope::try_from(binding)
            .map_err(|_| Error::External("Invalid search storage binding".into()))?;
        list_tag_post_ids(transaction, storage, term_id, after, limit)
            .await
            .map_err(Error::Database)
    }

    async fn list_public_documents(
        &self,
        binding: Uuid,
        after: Option<String>,
        limit: usize,
    ) -> Result<SearchProjectionPage> {
        let storage = rustok_api::StorageScope::try_from(binding)
            .map_err(|_| Error::External("Invalid search storage binding".into()))?;
        if !(1..=MAX_SEARCH_PROJECTION_PAGE_SIZE).contains(&limit) {
            return Err(Error::Validation(format!(
                "Blog Search projection page size must be between 1 and {MAX_SEARCH_PROJECTION_PAGE_SIZE}"
            )));
        }

        // The public corpus is `published` **and** stamped, as in every other
        // Blog read path. Returning a `published_at = NULL` row here produced a
        // document the source itself marked `is_public: false`: the trait
        // contract says a source must never hand the storefront a document it
        // is not allowed to discover, and a row no other public surface shows
        // is exactly that.
        let mut select = storage
            .rows::<blog_post::Entity>()
            .filter(blog_post::Column::Status.eq(status_to_storage(BlogPostStatus::Published)))
            .filter(blog_post::Column::PublishedAt.is_not_null());

        // An optional locale suffix resumes *within* a multilingual post.
        // Old post-only cursors still resume strictly after that post.
        let mut resume_locale = None;
        if let Some(token) = after.as_deref() {
            let (post_token, locale) = token
                .split_once('.')
                .map_or((token, None), |(post, locale)| (post, Some(locale)));
            let cursor = PublishedPostCursor::decode(post_token)
                .map_err(|e| Error::Validation(format!("Invalid blog post cursor: {e}")))?;
            let mut condition = published_post_scan_after_condition(&cursor);
            if let Some(locale) = locale {
                if locale.is_empty()
                    || locale.len() > 128
                    || !locale
                        .bytes()
                        .all(|byte| byte.is_ascii_alphanumeric() || byte == b'-')
                {
                    return Err(Error::Validation(
                        "Invalid Blog Search locale cursor".into(),
                    ));
                }
                condition = condition.add(
                    Condition::all()
                        .add(blog_post::Column::PublishedAt.eq(cursor.published_at))
                        .add(blog_post::Column::Id.eq(cursor.id)),
                );
                resume_locale = Some((cursor.id, locale));
            }
            select = select.filter(condition);
        }

        // Immutable ordering: a walk must stay complete while posts are pinned
        // (pin state is not projected into Search and does not emit a reindex).
        select = order_published_post_scan(select);
        // Fetch one extra row: `posts.len() == limit` alone cannot tell a
        // full-but-final page from a page with a successor, and used to emit
        // a spurious cursor that resolved to an empty page.
        let mut posts = select
            .limit(limit as u64 + 1)
            .all(&self.db)
            .await
            .map_err(Error::Database)?;

        let has_next_page = posts.len() > limit;
        posts.truncate(limit);
        let next_cursor = if has_next_page {
            match posts.last().map(published_post_scan_cursor).transpose() {
                Ok(cursor) => cursor.map(|c| c.encode()),
                Err(error) => return Err(Error::Internal(error.to_string())),
            }
        } else {
            None
        };

        let mut documents = self.project_posts(storage, &posts).await?;
        if let Some((post_id, locale)) = resume_locale {
            documents.retain(|doc| doc.document_id != post_id || doc.locale.as_str() > locale);
        }
        // Search bounds documents, not posts. Each translation is a document.
        // If a raw page expands beyond the limit, resume at the last emitted
        // locale instead of discarding the remaining translations.
        let next_cursor = if documents.len() > limit {
            documents.truncate(limit);
            let last = documents
                .last()
                .ok_or_else(|| Error::Internal("Blog Search page has no last document".into()))?;
            let post = posts
                .iter()
                .find(|post| post.id == last.document_id)
                .ok_or_else(|| Error::Internal("Blog Search document has no source post".into()))?;
            let cursor = published_post_scan_cursor(post)
                .map_err(|error| Error::Internal(error.to_string()))?;
            Some(format!("{}.{}", cursor.encode(), last.locale))
        } else {
            next_cursor
        };

        Ok(SearchProjectionPage {
            documents,
            next_cursor,
        })
    }

    async fn load_public_entity(
        &self,
        binding: Uuid,
        entity_type: &str,
        entity_id: Uuid,
    ) -> Result<Vec<SearchProjectionDocument>> {
        let storage = rustok_api::StorageScope::try_from(binding)
            .map_err(|_| Error::External("Invalid search storage binding".into()))?;
        if entity_type != BLOG_POST_ENTITY_TYPE {
            return Ok(Vec::new());
        }

        // Same corpus rule as `list_public_documents`: a published row without
        // its publication timestamp is damaged state, not a discoverable
        // document.
        let post = blog_post::Entity::find_by_id(entity_id)
            .filter(storage.predicate::<blog_post::Entity>())
            .filter(blog_post::Column::Status.eq(status_to_storage(BlogPostStatus::Published)))
            .filter(blog_post::Column::PublishedAt.is_not_null())
            .one(&self.db)
            .await
            .map_err(Error::Database)?;

        let Some(post) = post else {
            return Ok(Vec::new());
        };

        self.project_posts(storage, &[post]).await
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn search_projection_rejects_stale_comment_count_without_editorial_revision_change() {
        use crate::tests::hardening::{
            admin, create_draft_post, post_service, setup_hardening_schema,
        };
        use sea_orm::{ActiveModelTrait, Set};

        let (db, events) = setup_hardening_schema().await;
        let tenant_id = Uuid::new_v4();
        let post_id = create_draft_post(&db, &events, tenant_id, "search-count-fence").await;
        post_service(&db, &events)
            .publish_post(
                rustok_api::StorageScope::try_from(tenant_id).unwrap(),
                post_id,
                admin(),
            )
            .await
            .unwrap();
        let source =
            BlogSearchProjectionSource::new(db.clone(), None, Arc::new(NoopBlogTaxonomyPort));
        let snapshot = blog_post::Entity::find_by_id(post_id)
            .one(&db)
            .await
            .unwrap()
            .unwrap();

        // A receipt that advances the derived generation without changing its
        // count does not invalidate the actual Search document.
        let mut post: blog_post::ActiveModel = snapshot.clone().into();
        post.comment_projection_revision = Set(snapshot.comment_projection_revision + 1);
        post.update(&db).await.unwrap();
        let unchanged = source
            .project_posts(
                rustok_api::StorageScope::try_from(tenant_id).unwrap(),
                std::slice::from_ref(&snapshot),
            )
            .await
            .unwrap();
        assert_eq!(unchanged.len(), 1);

        // Comments reconciliation changes the count without advancing the
        // post's business version. A stale source snapshot must be retried.
        let mut post: blog_post::ActiveModel = snapshot.clone().into();
        post.comment_count = Set(2);
        post.comment_projection_revision = Set(snapshot.comment_projection_revision + 2);
        let current = post.update(&db).await.unwrap();
        assert_eq!(current.version, snapshot.version);
        assert!(matches!(
            source
                .project_posts(
                    rustok_api::StorageScope::try_from(tenant_id).unwrap(),
                    &[snapshot]
                )
                .await,
            Err(Error::External(_))
        ));
        let documents = source
            .project_posts(
                rustok_api::StorageScope::try_from(tenant_id).unwrap(),
                &[current],
            )
            .await
            .unwrap();
        assert_eq!(documents.len(), 1);
        assert_eq!(documents[0].payload["comment_count"], 2);
    }

    #[test]
    fn factory_exposes_blog_module() {
        let factory = BlogSearchProjectionSourceFactory;
        assert_eq!(factory.source_module(), "blog");
    }
}
