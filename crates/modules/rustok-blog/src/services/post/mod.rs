use sea_orm::{
    ActiveModelTrait, ColumnTrait, Condition, DatabaseConnection, DatabaseTransaction, EntityTrait,
    Order, QueryFilter, QueryOrder, QuerySelect, Select, Set, TransactionTrait,
    sea_query::{Query, SelectStatement},
};
use std::collections::HashMap;
use tracing::instrument;
use uuid::Uuid;

struct PostTranslationUpsertInput {
    title: Option<String>,
    excerpt: rustok_api::Patch<String>,
    seo_title: rustok_api::Patch<String>,
    seo_description: rustok_api::Patch<String>,
    article_body: Option<String>,
    now: chrono::DateTime<chrono::Utc>,
}

use rustok_api::locale::{
    available_locales_from, normalize_locale_code, resolve_by_locale_with_fallback,
};
use rustok_api::{Action, PLATFORM_FALLBACK_LOCALE, Patch, Resource};
use rustok_channel_ports::{ActiveChannelSelectionPort, ChannelWriteReferencePort};
use rustok_core::SecurityContext;
use rustok_core::events::TransactionalEventBus;
use rustok_events::DomainEvent;
use serde_json::Value;

use crate::dto::{
    AdminPostCursor, BulkOperationResult, CreatePostInput, PostListQuery, PostListResponse,
    PostResponse, PostSortField, PostSortOrder, PostStatusCounts, PostSummary, PublicPostPage,
    PublicPostsPageQuery, PublishedPostScanPage, PublishedSeoPost, UpdatePostInput,
};
use crate::entities::{
    blog_comment_projection_delivery, blog_post, blog_post_channel_visibility, blog_post_tag,
    blog_post_translation,
};
use crate::error::{BlogError, BlogResult};
use crate::richtext::{canonical_article_body, normalize_article, project_stored_article};
use crate::services::category::CategoryCommandCore;
use crate::services::rbac::{
    can_read_non_public_posts, enforce_create_author, enforce_owned_scope, enforce_scope,
};
use crate::services::tag::{
    load_post_tags_map, lock_tag_attachments_writer_in_tx, remove_post_tag_links_with_port_in_tx,
    resolve_tag_id_for_posts, sync_post_tags_in_tx,
};
use crate::state_machine::BlogPostStatus;

use std::sync::Arc;

use crate::ports::taxonomy::{BlogTaxonomyPort, NoopBlogTaxonomyPort};

/// Application boundary for Blog-owned post state and its durable side effects.
///
/// Hosts inject the database and transactional bus. Commands own authorization,
/// CAS, localized writes and commit ordering; transports must not reproduce them.
/// `commands`/`queries` orchestrate use cases, `repository` keeps storage private,
/// and `routes`/`scheduled` own their related invariants. See the connection map
/// in `docs/README.md` before attaching another platform capability.
pub struct PostService {
    db: DatabaseConnection,
    event_bus: TransactionalEventBus,
    pub(crate) taxonomy_port: Arc<dyn BlogTaxonomyPort>,
    channel_availability: crate::BlogChannelAvailability,
    channel_write_reference:
        Option<Arc<dyn ChannelWriteReferencePort<sea_orm::DatabaseTransaction, sea_orm::DbErr>>>,
    scheduled_publish_admission: Option<SharedScheduledPublishAdmission>,
    publication_locales: Option<rustok_api::SiteLocaleAdmission>,
}

#[derive(Debug, Clone)]
pub(crate) struct PostSubjectSnapshot {
    pub(crate) status: BlogPostStatus,
    pub(crate) channel_slugs: Vec<String>,
    pub(crate) version: i32,
}

struct ResolvedTranslationRecord<'a> {
    translation: Option<&'a blog_post_translation::Model>,
    effective_locale: String,
}

mod bulk;
mod commands;
mod pin;
mod queries;
mod repository;
mod routes;
mod scheduled;

pub use routes::{BLOG_POST_TARGET_TYPE, BLOG_ROUTE_PREFIX, BlogPostRedirect, BlogPostRouteOwner};
pub use scheduled::{
    ScheduledPublishAdmission, ScheduledPublishCursor, ScheduledPublishReport,
    SharedScheduledPublishAdmission,
};

pub(crate) use queries::{
    order_published_post_scan, published_post_scan_after_condition, published_post_scan_cursor,
};
pub(crate) use repository::load_post_subject_snapshot;

#[cfg(test)]
mod tests;

impl PostService {
    pub fn new(db: DatabaseConnection, event_bus: TransactionalEventBus) -> Self {
        Self {
            channel_availability: crate::BlogChannelAvailability::default(),
            channel_write_reference: None,
            db,
            event_bus,
            taxonomy_port: Arc::new(NoopBlogTaxonomyPort),
            scheduled_publish_admission: None,
            publication_locales: None,
        }
    }

    /// Exact request-local delivery selection; no owner lookup or mutation grant.
    pub(crate) fn with_publication_locales(
        mut self,
        policy: &rustok_api::SiteLocaleAdmission,
    ) -> Self {
        self.publication_locales = Some(policy.clone());
        self
    }

    /// Required for scheduled mutations; ordinary reads and editor commands do not use it.
    pub fn with_scheduled_publish_admission(
        mut self,
        admission: SharedScheduledPublishAdmission,
    ) -> Self {
        self.scheduled_publish_admission = Some(admission);
        self
    }

    pub fn with_taxonomy_port(mut self, port: Arc<dyn BlogTaxonomyPort>) -> Self {
        self.taxonomy_port = port;
        self
    }

    /// Compose the selected embedded write participant and portable read provider.
    pub fn with_channel_runtime(mut self, runtime: crate::BlogChannelRuntime) -> Self {
        self.channel_availability = runtime.availability();
        self.channel_write_reference = runtime.write_reference();
        self
    }

    /// Composes the selected Channel provider for public post reads.
    pub fn with_active_channel_selection_port(
        mut self,
        port: Arc<dyn ActiveChannelSelectionPort>,
    ) -> Self {
        self.channel_availability = crate::BlogChannelAvailability::new(Some(port));
        self
    }

    pub fn with_channel_availability(
        mut self,
        availability: crate::BlogChannelAvailability,
    ) -> Self {
        self.channel_availability = availability;
        self
    }
}

fn apply_tag_filter(
    select: Select<blog_post::Entity>,
    storage: rustok_api::StorageScope,
    tag_id: Uuid,
) -> Select<blog_post::Entity> {
    let tagged_post_ids = Query::select()
        .column(blog_post_tag::Column::PostId)
        .from(blog_post_tag::Entity)
        .and_where(storage.predicate::<blog_post_tag::Entity>())
        .and_where(blog_post_tag::Column::TagId.eq(tag_id))
        .to_owned();

    select.filter(blog_post::Column::Id.in_subquery(tagged_post_ids))
}

fn resolve_translation_record<'a>(
    translations: &'a [blog_post_translation::Model],
    requested: &str,
    fallback_locale: Option<&str>,
) -> ResolvedTranslationRecord<'a> {
    let resolved =
        resolve_by_locale_with_fallback(translations, requested, fallback_locale, |item| {
            item.locale.as_str()
        });
    ResolvedTranslationRecord {
        translation: resolved.item,
        effective_locale: resolved.effective_locale,
    }
}

fn admin_post_sort_column(field: PostSortField) -> blog_post::Column {
    match field {
        PostSortField::PublishedAt => blog_post::Column::PublishedAt,
        PostSortField::UpdatedAt => blog_post::Column::UpdatedAt,
        PostSortField::CreatedAt => blog_post::Column::CreatedAt,
    }
}

fn admin_post_sort_value(
    post: &blog_post::Model,
    field: PostSortField,
) -> Option<chrono::DateTime<chrono::FixedOffset>> {
    match field {
        PostSortField::PublishedAt => post.published_at,
        PostSortField::UpdatedAt => Some(post.updated_at),
        PostSortField::CreatedAt => Some(post.created_at),
    }
}

/// Orders an admin list by `(sort column IS NULL, sort column, id)` in the requested
/// direction. NULL sort values always come last, on every database.
fn apply_admin_post_order(
    select: Select<blog_post::Entity>,
    sort_by: PostSortField,
    sort_order: PostSortOrder,
) -> Select<blog_post::Entity> {
    let order = match sort_order {
        PostSortOrder::Asc => Order::Asc,
        PostSortOrder::Desc => Order::Desc,
    };
    select
        .order_by(admin_post_sort_column(sort_by).is_null(), Order::Asc)
        .order_by(admin_post_sort_column(sort_by), order.clone())
        .order_by(blog_post::Column::Id, order)
}

/// Restricts an admin list to rows strictly after `after` in the order built by
/// `apply_admin_post_order`.
fn apply_admin_post_keyset(
    select: Select<blog_post::Entity>,
    after: AdminPostCursor,
) -> Select<blog_post::Entity> {
    let column = admin_post_sort_column(after.sort_by);
    let descending = matches!(after.sort_order, PostSortOrder::Desc);
    let id_beyond = if descending {
        blog_post::Column::Id.lt(after.id)
    } else {
        blog_post::Column::Id.gt(after.id)
    };
    let condition = match after.value {
        // Non-null cursor: later non-null values, the same value with a later id,
        // or any NULL-valued row (NULLs follow every non-null value).
        Some(value) => {
            let value_beyond = if descending {
                column.lt(value)
            } else {
                column.gt(value)
            };
            Condition::any()
                .add(value_beyond)
                .add(Condition::all().add(column.eq(value)).add(id_beyond))
                .add(column.is_null())
        }
        // NULL cursor: only NULL-valued rows with a later id remain.
        None => Condition::all().add(column.is_null()).add(id_beyond),
    };
    select.filter(condition)
}

/// Validates the schedule of `create_post` and normalizes it for storage.
///
/// Called before the command opens its transaction: an invalid schedule is rejected
/// while no pooled connection is held, and a published post can never carry one.
fn validate_schedule_for_create(
    scheduled_at: Option<chrono::DateTime<chrono::Utc>>,
    publish: bool,
    now: chrono::DateTime<chrono::Utc>,
) -> BlogResult<Option<chrono::DateTime<chrono::FixedOffset>>> {
    let Some(scheduled) = scheduled_at else {
        return Ok(None);
    };
    if publish {
        return Err(BlogError::validation(
            "Cannot set scheduled_at when publish is true",
        ));
    }
    if scheduled <= now {
        return Err(BlogError::validation("scheduled_at must be in the future"));
    }
    let max_scheduled = now + chrono::Duration::days(MAX_SCHEDULED_PUBLISH_AHEAD_DAYS);
    if scheduled > max_scheduled {
        return Err(BlogError::validation(format!(
            "scheduled_at cannot be more than {MAX_SCHEDULED_PUBLISH_AHEAD_DAYS} days ahead"
        )));
    }
    Ok(Some(scheduled.fixed_offset()))
}

/// Validates the schedule patch of `update_post` and normalizes it for storage.
///
/// Called before the command opens its transaction, so a rejected schedule leaves no
/// transaction to roll back. A schedule is a draft-only intent, exactly as on the create
/// path: `publish_scheduled_posts` scans drafts, so a schedule stored on a published or
/// archived post would be persisted but never honoured. Clearing a schedule stays available
/// on every status, so a stale one can still be removed.
fn validate_schedule_for_update(
    scheduled_at: &Patch<chrono::DateTime<chrono::Utc>>,
    status: BlogPostStatus,
    now: chrono::DateTime<chrono::Utc>,
) -> BlogResult<Patch<chrono::DateTime<chrono::FixedOffset>>> {
    match scheduled_at {
        Patch::Keep => Ok(Patch::Keep),
        Patch::Clear => Ok(Patch::Clear),
        Patch::Set(scheduled) => {
            if status != BlogPostStatus::Draft {
                return Err(BlogError::validation(
                    "scheduled_at can only be set while the post is a draft",
                ));
            }
            if *scheduled <= now {
                return Err(BlogError::validation("scheduled_at must be in the future"));
            }
            let max_scheduled = now + chrono::Duration::days(MAX_SCHEDULED_PUBLISH_AHEAD_DAYS);
            if *scheduled > max_scheduled {
                return Err(BlogError::validation(format!(
                    "scheduled_at cannot be more than {MAX_SCHEDULED_PUBLISH_AHEAD_DAYS} days ahead"
                )));
            }
            Ok(Patch::Set(scheduled.fixed_offset()))
        }
    }
}

fn validate_title(title: &str) -> BlogResult<()> {
    if title.trim().is_empty() {
        return Err(BlogError::validation("Title cannot be empty"));
    }
    if title.chars().count() > 512 {
        return Err(BlogError::validation("Title cannot exceed 512 characters"));
    }
    Ok(())
}

fn validate_optional_title(title: Option<&str>) -> BlogResult<()> {
    if let Some(title) = title {
        validate_title(title)?;
    }
    Ok(())
}

pub(super) fn validate_tags(tags: &[String]) -> BlogResult<()> {
    if tags.len() > 20 {
        return Err(BlogError::validation("Cannot have more than 20 tags"));
    }
    // The Tag owner contract, enforced here at the post boundary so an invalid
    // name is a validation error for the caller instead of a Taxonomy or
    // database failure deep inside the tag sync transaction.
    for tag in tags {
        let name = tag.trim();
        if name.is_empty() {
            return Err(BlogError::validation("Tag name cannot be empty"));
        }
        if name.chars().count() > MAX_TAG_NAME_CHARS {
            return Err(BlogError::validation(format!(
                "Tag name cannot exceed {MAX_TAG_NAME_CHARS} characters"
            )));
        }
    }
    Ok(())
}

pub(crate) const MAX_TAG_NAME_CHARS: usize = 100;

fn validate_post_field_length(
    value: Option<&str>,
    max_chars: usize,
    field: &str,
) -> BlogResult<()> {
    if let Some(value) = value
        && value.chars().count() > max_chars
    {
        return Err(BlogError::validation(format!(
            "{field} cannot exceed {max_chars} characters"
        )));
    }
    Ok(())
}

/// Canonical-route `object_type` used by Blog posts in the shared
/// `canonical_url` / `url_alias` registry owned by `rustok-content`.
pub(crate) const BLOG_POST_TARGET_KIND: &str = "blog_post";

/// Locale under which every Blog post route is stored. Blog slugs are global
/// canonical identifiers (see `DECISIONS/2026-03-28-multilingual-content-contract.md`),
/// so the route does not vary by translation locale. `resolve_route` falls back
/// to the platform locale for every requested locale, so the route resolves
/// for any language.
pub const CANONICAL_POST_ROUTE_LOCALE: &str = PLATFORM_FALLBACK_LOCALE;

/// Canonical public route of a Blog post. Shared by Blog, content orchestration
/// and SEO target projection, so there is exactly one definition of the route.
/// The slug is already a route key (`[a-z0-9-]`), so it needs no escaping.
pub fn canonical_post_route(slug: &str) -> String {
    format!("/modules/blog?slug={slug}")
}

fn normalize_locale(locale: &str) -> BlogResult<String> {
    normalize_locale_code(locale).ok_or_else(|| BlogError::validation("Invalid locale"))
}

/// Normalizes a blog post slug through the shared Taxonomy route-key contract.
///
/// Blog post slugs are global canonical identifiers (see
/// `DECISIONS/2026-03-28-multilingual-content-contract.md`), so the same
/// normalizer is used for every locale. Non-ASCII titles are transliterated
/// instead of being dropped. Returns an empty string when nothing usable remains.
fn normalize_slug(slug: &str) -> String {
    crate::normalization::normalize_term_route_key(slug).unwrap_or_default()
}

const MAX_FEATURED_IMAGE_URL_CHARS: usize = 2048;

/// Validates a featured image reference.
///
/// Accepts an absolute `http`/`https` URL or a root-relative path (`/...`,
/// not protocol-relative `//...`). Any other scheme (`javascript:`, `data:`,
/// `file:`, ...) is rejected so that the value is safe to render in `<img src>`
/// and in feed/Open Graph metadata.
fn validate_featured_image_url(url: &str) -> BlogResult<()> {
    if url.trim() != url || url.is_empty() {
        return Err(BlogError::validation(
            "Featured image URL must be a non-empty URL without surrounding whitespace",
        ));
    }
    if url.chars().count() > MAX_FEATURED_IMAGE_URL_CHARS {
        return Err(BlogError::validation(format!(
            "Featured image URL cannot exceed {MAX_FEATURED_IMAGE_URL_CHARS} characters"
        )));
    }
    if url.chars().any(char::is_control) {
        return Err(BlogError::validation(
            "Featured image URL cannot contain control characters",
        ));
    }
    if url.starts_with('/') {
        if url.starts_with("//") {
            return Err(BlogError::validation(
                "Featured image URL cannot be protocol-relative",
            ));
        }
        return Ok(());
    }
    let parsed = url::Url::parse(url).map_err(|_| {
        BlogError::validation("Featured image URL must be an absolute or root-relative URL")
    })?;
    match parsed.scheme() {
        "http" | "https" => Ok(()),
        _ => Err(BlogError::validation(
            "Featured image URL must use http or https",
        )),
    }
}

fn validate_optional_featured_image_url(url: Option<&str>) -> BlogResult<()> {
    if let Some(url) = url {
        validate_featured_image_url(url)?;
    }
    Ok(())
}

const RESERVED_POST_METADATA_KEYS: &[&str] = &[
    "tags",
    "category_id",
    "featured_image_url",
    "seo_title",
    "seo_description",
    "channel_visibility",
    "channel_slugs",
];

const MAX_POST_METADATA_BYTES: usize = 64 * 1024;
const MAX_POST_CHANNEL_SLUGS: usize = 32;
const MAX_POST_CHANNEL_SLUG_BYTES: usize = 100;
const MAX_POST_SLUG_BYTES: usize = rustok_blog_ports::MAX_BLOG_POST_SLUG_BYTES;
const MAX_POST_EXCERPT_CHARS: usize = 1000;
const MAX_POST_SEO_TITLE_CHARS: usize = 255;
const MAX_POST_SEO_DESCRIPTION_CHARS: usize = 1000;
const MAX_POST_ARCHIVE_REASON_CHARS: usize = 1000;
/// Upper bound for one `publish_scheduled_posts` iteration. The scheduler is a host
/// boundary; a bounded batch keeps a large backlog from being processed in one pass.
pub(crate) const MAX_SCHEDULED_PUBLISH_BATCH: u32 = 200;
/// Upper bound on how far ahead a post can be scheduled: prevents indefinitely
/// far future dates from clogging the scheduled-publish scan.
pub(crate) const MAX_SCHEDULED_PUBLISH_AHEAD_DAYS: i64 = 730;

/// Upper bound of one canonical article document (per locale).
///
/// A post body is the largest field the write path accepts, and without a bound
/// the JSON document, its plain-text projection and every response that carries
/// it are unbounded. 1 MiB of canonical richtext is far above a real article
/// and still small enough that a page of summaries cannot exhaust memory.
pub(crate) const MAX_POST_ARTICLE_BYTES: usize = 1024 * 1024;

/// Rejects an article whose canonical JSON exceeds [`MAX_POST_ARTICLE_BYTES`].
fn ensure_article_body_within_bounds(article_body: &str) -> BlogResult<()> {
    if article_body.len() > MAX_POST_ARTICLE_BYTES {
        return Err(BlogError::validation(format!(
            "Post content cannot exceed {MAX_POST_ARTICLE_BYTES} bytes"
        )));
    }
    Ok(())
}

fn normalize_custom_metadata(metadata: Option<Value>) -> BlogResult<Value> {
    let metadata = metadata.unwrap_or_else(|| serde_json::json!({}));
    let Value::Object(map) = metadata else {
        return Err(BlogError::validation("Post metadata must be a JSON object"));
    };

    if let Some(key) = RESERVED_POST_METADATA_KEYS
        .iter()
        .find(|key| map.contains_key(**key))
    {
        return Err(BlogError::validation(format!(
            "Post metadata key '{key}' is reserved by a canonical typed field"
        )));
    }

    let normalized = Value::Object(map);
    let encoded = serde_json::to_vec(&normalized)
        .map_err(|_| BlogError::validation("Post metadata could not be serialized"))?;
    if encoded.len() > MAX_POST_METADATA_BYTES {
        return Err(BlogError::validation(format!(
            "Post metadata cannot exceed {MAX_POST_METADATA_BYTES} bytes"
        )));
    }

    Ok(normalized)
}

fn scrub_reserved_metadata(mut metadata: Value) -> Value {
    let Some(map) = metadata.as_object_mut() else {
        return serde_json::json!({});
    };
    for key in RESERVED_POST_METADATA_KEYS {
        map.remove(*key);
    }
    metadata
}

fn metadata_changed(previous: &Value, next: &Value) -> bool {
    previous != next
}

pub(crate) fn is_post_visible_for_channel(
    channel_slugs: &[String],
    channel_slug: Option<&str>,
) -> bool {
    if channel_slugs.is_empty() {
        return true;
    }

    let Some(channel_slug) = channel_slug else {
        return false;
    };

    let normalized = channel_slug.trim().to_ascii_lowercase();
    !normalized.is_empty() && channel_slugs.iter().any(|item| item == &normalized)
}

fn normalize_channel_slugs(channel_slugs: &[String]) -> BlogResult<Vec<String>> {
    let mut normalized = channel_slugs
        .iter()
        .map(|item| item.trim().to_ascii_lowercase())
        .filter(|item| !item.is_empty())
        .collect::<Vec<_>>();
    normalized.sort();
    normalized.dedup();

    if normalized.len() > MAX_POST_CHANNEL_SLUGS {
        return Err(BlogError::validation(format!(
            "A post cannot target more than {MAX_POST_CHANNEL_SLUGS} channels"
        )));
    }
    if normalized
        .iter()
        .any(|item| item.len() > MAX_POST_CHANNEL_SLUG_BYTES)
    {
        return Err(BlogError::validation(format!(
            "Channel slugs cannot exceed {MAX_POST_CHANNEL_SLUG_BYTES} bytes"
        )));
    }

    Ok(normalized)
}

pub(crate) fn apply_public_post_channel_filter(
    select: Select<blog_post::Entity>,
    storage: rustok_api::StorageScope,
    channel_slug: Option<&str>,
) -> Select<blog_post::Entity> {
    let unrestricted =
        blog_post::Column::Id.not_in_subquery(all_blog_post_channel_visibility_subquery(storage));
    let condition = match normalize_public_channel_slug(channel_slug) {
        Some(channel_slug) => {
            Condition::any()
                .add(unrestricted)
                .add(blog_post::Column::Id.in_subquery(
                    matching_blog_post_channel_visibility_subquery(storage, &channel_slug),
                ))
        }
        None => Condition::all().add(unrestricted),
    };

    select.filter(condition)
}

/// The owner values that can independently change a Search post document.
/// Comment count is derived state and does not advance the editorial revision.
pub(crate) struct PublishedPostSourceStamp {
    pub(crate) version: i32,
    pub(crate) comment_count: i32,
}

/// Current published source stamps across all channels. Search ingestion and SEO
/// bulk scans need the owner corpus; request-facing reads additionally apply
/// their channel-specific admission rule.
pub(crate) async fn published_post_source_stamps(
    db: &DatabaseConnection,
    storage: rustok_api::StorageScope,
    post_ids: &[Uuid],
) -> BlogResult<HashMap<Uuid, PublishedPostSourceStamp>> {
    if post_ids.is_empty() {
        return Ok(HashMap::new());
    }
    let versions = storage
        .rows::<blog_post::Entity>()
        .filter(blog_post::Column::Id.is_in(post_ids.iter().copied()))
        .filter(blog_post::Column::Status.eq(status_to_storage(BlogPostStatus::Published)))
        .filter(blog_post::Column::PublishedAt.is_not_null())
        .select_only()
        .column(blog_post::Column::Id)
        .column(blog_post::Column::Version)
        .column(blog_post::Column::CommentCount)
        .into_tuple::<(Uuid, i32, i32)>()
        .all(db)
        .await
        .map_err(BlogError::from)?;
    Ok(versions
        .into_iter()
        .map(|(id, version, comment_count)| {
            (
                id,
                PublishedPostSourceStamp {
                    version,
                    comment_count,
                },
            )
        })
        .collect())
}

fn all_blog_post_channel_visibility_subquery(storage: rustok_api::StorageScope) -> SelectStatement {
    Query::select()
        .column(blog_post_channel_visibility::Column::PostId)
        .from(blog_post_channel_visibility::Entity)
        .and_where(storage.predicate::<blog_post_channel_visibility::Entity>())
        .to_owned()
}

fn matching_blog_post_channel_visibility_subquery(
    storage: rustok_api::StorageScope,
    channel_slug: &str,
) -> SelectStatement {
    Query::select()
        .column(blog_post_channel_visibility::Column::PostId)
        .from(blog_post_channel_visibility::Entity)
        .and_where(storage.predicate::<blog_post_channel_visibility::Entity>())
        .and_where(blog_post_channel_visibility::Column::ChannelSlug.eq(channel_slug))
        .to_owned()
}

pub(crate) fn normalize_public_channel_slug(channel_slug: Option<&str>) -> Option<String> {
    channel_slug
        .map(str::trim)
        .filter(|slug| !slug.is_empty())
        .map(|slug| slug.to_ascii_lowercase())
}

pub(crate) fn storage_to_status(status: &str) -> BlogResult<BlogPostStatus> {
    match status {
        "draft" => Ok(BlogPostStatus::Draft),
        "published" => Ok(BlogPostStatus::Published),
        "archived" => Ok(BlogPostStatus::Archived),
        other => Err(BlogError::invariant(format!(
            "Unknown persisted Blog post status: {other}"
        ))),
    }
}

pub(crate) fn status_to_storage(status: BlogPostStatus) -> &'static str {
    match status {
        BlogPostStatus::Draft => "draft",
        BlogPostStatus::Published => "published",
        BlogPostStatus::Archived => "archived",
    }
}
