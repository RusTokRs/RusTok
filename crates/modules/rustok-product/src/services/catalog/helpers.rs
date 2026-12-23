use crate::dto::{
    ProductResponse, ProductTranslationInput, ProductTranslationResponse, VariantAxisValueResponse,
    VariantResponse,
};
use crate::entities;
use crate::error::{CommerceError, CommerceResult};
use crate::index_channel_visibility::{
    MAX_PRODUCT_SALES_CHANNEL_VISIBILITY_SLUG_BYTES, MAX_PRODUCT_SALES_CHANNEL_VISIBILITY_SLUGS,
    ProductChannelVisibility, decode_product_visibility,
};
use crate::ports::AsTaxonomyConnection;
use crate::ports::NativeProductTaxonomyPort;
use crate::services::catalog_schema_service::effective_forms::load_taxonomy_category_parent_map;
use rustok_api::{PLATFORM_FALLBACK_LOCALE, locale_tags_match};
use rustok_core::field_schema::{
    CustomFieldsSchema, FieldDefinition, attached_values as field_values,
};
use rustok_product_ports::MAX_CATEGORY_FILTER_SUBTREE;
use std::collections::{HashMap, HashSet, VecDeque};

use super::attached_localized_storage;
use crate::services::flex_schema_projection::ProductFlexSchemaSource;
/// A literal substring search across SQLite and PostgreSQL. `LIKE` interprets
/// percent, underscore and the escape character unless escaped explicitly.
pub fn product_title_substring_like_pattern(search: &str) -> String {
    let mut pattern = String::from("%");
    for character in search.chars() {
        if matches!(character, '%' | '_' | '!') {
            pattern.push('!');
        }
        pattern.push(character);
    }
    pattern.push('%');
    pattern
}

/// Exact Product membership used by both the list and facet counters.
pub(super) fn storefront_brand_condition(tenant_id: Uuid, brand_id: Uuid) -> Condition {
    use crate::entities::product_brand::{Column, Entity};
    use sea_orm::sea_query::Query;

    let members = Query::select()
        .column(Column::ProductId)
        .from(Entity)
        .and_where(Column::TenantId.eq(tenant_id))
        .and_where(Column::BrandId.eq(brand_id))
        .to_owned();
    Condition::all().add(entities::product::Column::Id.in_subquery(members))
}

pub(super) fn validate_storefront_brand(brand_id: Option<Uuid>) -> CommerceResult<()> {
    if brand_id.is_some_and(|id| id.is_nil()) {
        return Err(CommerceError::Validation(
            "brand ID cannot be nil".to_owned(),
        ));
    }
    Ok(())
}

pub fn normalize_public_channel_slug(channel_slug: Option<&str>) -> Option<String> {
    channel_slug
        .map(str::trim)
        .filter(|slug| !slug.is_empty())
        .map(|slug| slug.to_ascii_lowercase())
}

pub fn extract_allowed_channel_slugs(metadata: &Value) -> Vec<String> {
    let Some(values) = metadata
        .as_object()
        .and_then(|object| object.get("channel_visibility"))
        .and_then(|value| value.as_object())
        .and_then(|object| object.get("allowed_channel_slugs"))
        .and_then(|value| value.as_array())
    else {
        return Vec::new();
    };

    let mut normalized = std::collections::BTreeSet::new();
    for value in values {
        if let Some(raw_slug) = value.as_str()
            && let Some(slug) = normalize_public_channel_slug(Some(raw_slug))
                .filter(|slug| slug.as_str() == raw_slug)
        {
            normalized.insert(slug);
        }
    }

    normalized.into_iter().collect()
}

pub fn is_allowlist_visible_for_public_channel(
    allowed_channel_slugs: &[String],
    public_channel_slug: Option<&str>,
) -> bool {
    if allowed_channel_slugs.is_empty() {
        return true;
    }

    let Some(public_channel_slug) = normalize_public_channel_slug(public_channel_slug) else {
        return false;
    };

    allowed_channel_slugs
        .iter()
        .any(|slug| slug == &public_channel_slug)
}

pub fn is_metadata_visible_for_public_channel(
    metadata: &Value,
    public_channel_slug: Option<&str>,
) -> bool {
    match decode_product_visibility(metadata) {
        Ok(ProductChannelVisibility::Unrestricted) => true,
        Ok(ProductChannelVisibility::Restricted(slugs)) => {
            is_allowlist_visible_for_public_channel(&slugs, public_channel_slug)
        }
        Err(_) => false,
    }
}
use sea_orm::{
    AccessMode, ColumnTrait, Condition, ConnectionTrait, DatabaseConnection, DatabaseTransaction,
    DbBackend, DbErr, EntityTrait, FromQueryResult, IsolationLevel, QueryFilter, QueryOrder,
    RuntimeErr, Statement, TransactionTrait, Value as SqlValue, sea_query::Expr,
};
use serde_json::Value;
use uuid::Uuid;

/// One owner SQL snapshot for a catalog response composed from multiple statements.
pub(crate) async fn begin_catalog_read_snapshot(
    db: &DatabaseConnection,
) -> Result<DatabaseTransaction, DbErr> {
    if db.get_database_backend() == DbBackend::Postgres {
        db.begin_with_config(
            Some(IsolationLevel::RepeatableRead),
            Some(AccessMode::ReadOnly),
        )
        .await
    } else {
        db.begin().await
    }
}

const CATALOG_READ_SQL_DEADLINE: &str = "Product catalog read SQL deadline elapsed";

/// Compute an owner SQL deadline with time for rollback and for the typed
/// response to reach the caller before the transport deadline.
pub(crate) fn catalog_sql_deadline(
    started: std::time::Instant,
    budget_ms: Option<u64>,
) -> Option<std::time::Instant> {
    budget_ms.map(|budget| {
        let reserve = (budget / 4).clamp(1, 100);
        started
            .checked_add(std::time::Duration::from_millis(
                budget.saturating_sub(reserve),
            ))
            .unwrap_or(started)
    })
}

/// Set only this transaction's PostgreSQL statement timeout to the remaining owner budget.
pub(crate) async fn configure_catalog_read_sql(
    connection: &impl ConnectionTrait,
    deadline: Option<std::time::Instant>,
) -> Result<(), DbErr> {
    let Some(deadline) = deadline else {
        return Ok(());
    };
    if connection.get_database_backend() != DbBackend::Postgres {
        return Ok(());
    }
    let remaining = || {
        deadline
            .saturating_duration_since(std::time::Instant::now())
            .as_millis()
    };
    let milliseconds = remaining().min(30_000);
    if milliseconds == 0 {
        return Err(DbErr::Custom(CATALOG_READ_SQL_DEADLINE.into()));
    }
    connection
        .execute_raw(Statement::from_sql_and_values(
            DbBackend::Postgres,
            "SELECT set_config(
                'statement_timeout',
                LEAST(COALESCE(NULLIF(setting::bigint, 0), $1::bigint), $1::bigint)::text,
                true
             ) FROM pg_settings WHERE name = 'statement_timeout'",
            [(milliseconds as i64).into()],
        ))
        .await?;
    if remaining() == 0 {
        return Err(DbErr::Custom(CATALOG_READ_SQL_DEADLINE.into()));
    }
    Ok(())
}

pub(crate) fn is_catalog_read_sql_timeout(error: &DbErr) -> bool {
    match error {
        DbErr::Custom(message) => message == CATALOG_READ_SQL_DEADLINE,
        DbErr::Query(RuntimeErr::SqlxError(driver))
        | DbErr::Exec(RuntimeErr::SqlxError(driver)) => {
            driver
                .as_database_error()
                .and_then(|error| error.code())
                .as_deref()
                == Some("57014")
        }
        _ => false,
    }
}

pub mod product_field_definitions_storage {
    rustok_core::define_field_definitions_entity!("product_field_definitions");
}

pub fn normalize_seller_id(value: Option<&str>) -> Option<String> {
    value
        .map(str::trim)
        .filter(|value| !value.is_empty())
        .map(|value| value.to_owned())
}

/// Canonical Product SKU representation shared by every Product write path.
/// Empty/whitespace-only values mean that the variant has no SKU.
pub fn normalize_variant_sku(value: Option<&str>) -> Option<String> {
    value
        .map(str::trim)
        .filter(|value| !value.is_empty())
        .map(str::to_owned)
}

pub use crate::slug::slugify;

/// Resolves a Product handle. An omitted or blank form value means "generate from the
/// localized title"; a nonblank authored value is preserved after trimming.
pub fn product_translation_handle(handle: Option<&str>, title: &str) -> String {
    handle
        .map(str::trim)
        .filter(|handle| !handle.is_empty())
        .map(str::to_owned)
        .unwrap_or_else(|| slugify(title))
}

pub fn generate_variant_title_from_axis_values(values: &[&str]) -> String {
    if values.is_empty() {
        "Default".to_string()
    } else {
        values.join(" / ")
    }
}

/// Display title of one variant: authored Translation copy first, then the readable
/// projection of its axis assignments.
///
/// The machine `combination_identity` (pairs of UUIDs) is never shown to a person:
/// an authored title wins, otherwise the localized option labels of the sparse
/// tuple are joined (`"Red / M"`), and a variant without assignments is `Default`.
pub fn variant_display_title(
    translations: &[entities::variant_translation::Model],
    axis_values: &[VariantAxisValueResponse],
    locale: &str,
    fallback_locale: &str,
) -> String {
    let authored = translations
        .iter()
        .find(|translation| {
            locale_tags_match(&translation.locale, locale)
                && translation
                    .title
                    .as_deref()
                    .is_some_and(|title| !title.trim().is_empty())
        })
        .or_else(|| {
            translations.iter().find(|translation| {
                locale_tags_match(&translation.locale, fallback_locale)
                    && translation
                        .title
                        .as_deref()
                        .is_some_and(|title| !title.trim().is_empty())
            })
        })
        .and_then(|translation| translation.title.clone());
    if let Some(title) = authored {
        return title;
    }
    let labels = axis_values
        .iter()
        .map(|value| {
            value
                .label
                .clone()
                .filter(|label| !label.trim().is_empty())
                .unwrap_or_else(|| value.option_id.to_string())
        })
        .collect::<Vec<_>>();
    let references = labels.iter().map(String::as_str).collect::<Vec<_>>();
    generate_variant_title_from_axis_values(references.as_slice())
}

const MAX_CATEGORY_FILTER_OWNER_ROWS: usize =
    rustok_taxonomy_ports::MAX_PRODUCT_CATEGORY_PARENT_IDS;

#[derive(Debug, sea_orm::FromQueryResult)]
struct CategoryFilterSubtreeRow {
    id: Uuid,
    kind: String,
    is_active: bool,
}

/// Resolves a category filter from Product lifecycle/kind state and Taxonomy-owned ancestry.
///
/// Product keeps lifecycle and category kind; Taxonomy alone supplies parent links. Deleted
/// Product rows are included in the owner read so an active child of a deleted parent is
/// not silently promoted to a root, but traversal only follows active structural nodes.
pub async fn load_category_filter_subtree<C>(
    conn: &C,
    taxonomy_port: &NativeProductTaxonomyPort,
    tenant_id: Uuid,
    category_id: Uuid,
) -> CommerceResult<Vec<Uuid>>
where
    C: ConnectionTrait + AsTaxonomyConnection,
{
    let rows = load_category_filter_rows(conn, tenant_id, category_id).await?;
    if rows.is_empty() {
        return Ok(Vec::new());
    }

    let category_ids = rows.iter().map(|row| row.id).collect::<Vec<_>>();
    let parent_map = load_taxonomy_category_parent_map(
        conn,
        taxonomy_port,
        tenant_id,
        &category_ids,
        PLATFORM_FALLBACK_LOCALE,
        Some(PLATFORM_FALLBACK_LOCALE),
    )
    .await?;

    category_filter_subtree_from_taxonomy(category_id, rows, &parent_map)
}

async fn load_category_filter_rows(
    conn: &impl ConnectionTrait,
    tenant_id: Uuid,
    category_id: Uuid,
) -> CommerceResult<Vec<CategoryFilterSubtreeRow>> {
    let backend = conn.get_database_backend();
    let rows = CategoryFilterSubtreeRow::find_by_statement(Statement::from_sql_and_values(
        backend,
        format!(
            "SELECT id, kind, (deleted_at IS NULL) AS is_active FROM catalog_categories WHERE tenant_id = {tenant} ORDER BY id ASC LIMIT {limit}",
            tenant = sql_placeholder(backend, 1),
            limit = MAX_CATEGORY_FILTER_OWNER_ROWS + 1,
        ),
        vec![tenant_id.into()],
    ))
    .all(conn)
    .await?;
    if rows.len() > MAX_CATEGORY_FILTER_OWNER_ROWS {
        return Err(CommerceError::Validation(format!(
            "category owner projection exceeds its bound of {MAX_CATEGORY_FILTER_OWNER_ROWS} rows"
        )));
    }
    if rows.is_empty()
        || !rows
            .iter()
            .any(|row| row.id == category_id && row.is_active && row.kind == "structural")
    {
        return Ok(Vec::new());
    }

    Ok(rows)
}

/// Product keeps its category lifecycle on the caller's snapshot. Only the
/// bounded membership identities cross the Taxonomy read boundary.
pub(super) async fn load_remote_category_filter_subtree(
    conn: &impl ConnectionTrait,
    port: &dyn rustok_taxonomy_ports::ProductCategoryParentsReadPort,
    context: &rustok_api::PortContext,
    tenant_id: Uuid,
    category_id: Uuid,
    deadline: Option<std::time::Instant>,
) -> CommerceResult<Vec<Uuid>> {
    let rows = load_category_filter_rows(conn, tenant_id, category_id).await?;
    if rows.is_empty() {
        return Ok(Vec::new());
    }
    let parents = read_remote_category_parent_map(
        port,
        context,
        rows.iter().map(|row| row.id).collect(),
        deadline,
    )
    .await?;
    category_filter_subtree_from_taxonomy(category_id, rows, &parents.into_iter().collect())
}

pub(crate) async fn read_remote_category_parent_map(
    port: &dyn rustok_taxonomy_ports::ProductCategoryParentsReadPort,
    context: &rustok_api::PortContext,
    ids: Vec<Uuid>,
    deadline: Option<std::time::Instant>,
) -> CommerceResult<std::collections::BTreeMap<Uuid, Option<Uuid>>> {
    use rustok_api::{PortActor, PortErrorKind};
    use rustok_core::error::Error as CoreError;

    let remaining = deadline.map_or(0, |deadline| {
        deadline
            .saturating_duration_since(std::time::Instant::now())
            .as_millis()
            .min(30_000) as u64
    });
    if remaining == 0 {
        return Err(DbErr::Custom(CATALOG_READ_SQL_DEADLINE.into()).into());
    }
    let mut hierarchy_context = context.clone();
    hierarchy_context.actor = PortActor::service("product.catalog.category_read");
    hierarchy_context.claims =
        vec![rustok_taxonomy_ports::TAXONOMY_PRODUCT_CATEGORY_PARENTS_READ_CLAIM.to_string()];
    hierarchy_context.roles.clear();
    hierarchy_context.deadline_ms = Some(remaining);
    tokio::time::timeout(
        std::time::Duration::from_millis(remaining),
        port.read_product_category_parents(hierarchy_context, ids),
    )
    .await
    .map_err(|_| DbErr::Custom(CATALOG_READ_SQL_DEADLINE.into()))?
    .map_err(|error| match error.kind {
        PortErrorKind::Timeout => {
            CommerceError::Database(DbErr::Custom(CATALOG_READ_SQL_DEADLINE.into()))
        }
        PortErrorKind::Forbidden => {
            CoreError::Forbidden("Taxonomy category hierarchy access denied".into()).into()
        }
        PortErrorKind::Unavailable => {
            CoreError::External("Taxonomy category hierarchy unavailable".into()).into()
        }
        PortErrorKind::Conflict => {
            CommerceError::Conflict("Taxonomy category hierarchy is inconsistent".into())
        }
        _ => CoreError::Internal("Taxonomy category hierarchy could not be read safely".into())
            .into(),
    })
}

/// Applies the storefront/admin subtree policy after the strict Taxonomy owner read.
/// Deleted or non-structural nodes are branch boundaries, matching the former recursive walk.
fn category_filter_subtree_from_taxonomy(
    root_id: Uuid,
    categories: Vec<CategoryFilterSubtreeRow>,
    parent_map: &HashMap<Uuid, Option<Uuid>>,
) -> CommerceResult<Vec<Uuid>> {
    let mut kinds = HashMap::with_capacity(categories.len());
    let mut active = HashMap::with_capacity(categories.len());
    for category in categories {
        if kinds.insert(category.id, category.kind).is_some() {
            return Err(
                crate::services::catalog_schema_service::taxonomy_projection_error(
                    "Product category filter contains duplicate category identities",
                ),
            );
        }
        active.insert(category.id, category.is_active);
    }
    if kinds.len() != parent_map.len()
        || kinds
            .keys()
            .any(|category_id| !parent_map.contains_key(category_id))
    {
        return Err(
            crate::services::catalog_schema_service::taxonomy_projection_error(
                "Product category filter and Taxonomy hierarchy projections do not match",
            ),
        );
    }
    if !active.get(&root_id).copied().unwrap_or(false)
        || kinds.get(&root_id).map(String::as_str) != Some("structural")
    {
        return Ok(Vec::new());
    }

    let mut children_by_parent = HashMap::<Uuid, Vec<Uuid>>::new();
    for (category_id, kind) in &kinds {
        if kind != "structural" || !active.get(category_id).copied().unwrap_or(false) {
            continue;
        }
        let parent_id = *parent_map.get(category_id).ok_or_else(|| {
            crate::services::catalog_schema_service::taxonomy_projection_error(
                "Product category is missing its Taxonomy parent projection",
            )
        })?;
        if let Some(parent_id) = parent_id
            && active.get(&parent_id).copied().unwrap_or(false)
            && kinds.get(&parent_id).map(String::as_str) == Some("structural")
        {
            children_by_parent
                .entry(parent_id)
                .or_default()
                .push(*category_id);
        }
    }
    for children in children_by_parent.values_mut() {
        children.sort_unstable();
    }

    let mut pending = VecDeque::new();
    pending.push_back(root_id);
    let mut visited = HashSet::new();
    let mut subtree = Vec::new();
    while let Some(category_id) = pending.pop_front() {
        if !visited.insert(category_id) {
            return Err(
                crate::services::catalog_schema_service::taxonomy_projection_error(
                    "Product category filter encountered a cyclic Taxonomy subtree",
                ),
            );
        }
        subtree.push(category_id);
        if subtree.len() > MAX_CATEGORY_FILTER_SUBTREE {
            return Err(CommerceError::Validation(format!(
                "category filter subtree exceeds its bound of {MAX_CATEGORY_FILTER_SUBTREE} live categories"
            )));
        }
        if let Some(children) = children_by_parent.get(&category_id) {
            pending.extend(children.iter().copied());
        }
    }
    Ok(subtree)
}

pub fn format_product_media_url(media_id: Uuid) -> String {
    format!("/api/v1/media/{media_id}")
}

pub fn preferred_product_locale_from_translations(
    translations: &[ProductTranslationInput],
) -> String {
    translations
        .iter()
        .find_map(|translation| {
            let trimmed = translation.locale.trim();
            if trimmed.is_empty() {
                None
            } else {
                Some(trimmed.to_string())
            }
        })
        .unwrap_or_else(|| PLATFORM_FALLBACK_LOCALE.to_string())
}

pub fn preferred_product_locale_from_metadata(metadata: &Value) -> String {
    metadata
        .get("locale")
        .and_then(Value::as_str)
        .filter(|value| !value.trim().is_empty())
        .map(|value| value.trim().to_string())
        .unwrap_or_else(|| PLATFORM_FALLBACK_LOCALE.to_string())
}

pub fn collect_translation_locales(translations: &[ProductTranslationInput]) -> Vec<String> {
    let mut locales = Vec::new();
    for translation in translations {
        if !locales.iter().any(|locale| locale == &translation.locale) {
            locales.push(translation.locale.clone());
        }
    }
    locales
}

pub fn normalize_tag_names(tag_names: &[String]) -> Vec<String> {
    let mut seen = HashSet::new();
    let mut normalized = Vec::new();
    for tag_name in tag_names {
        let trimmed = tag_name.trim();
        if trimmed.is_empty() {
            continue;
        }
        let key = trimmed.to_ascii_lowercase();
        if seen.insert(key) {
            normalized.push(trimmed.to_string());
        }
    }
    normalized
}

fn reject_reserved_tag_metadata(metadata: &Value) -> CommerceResult<()> {
    if metadata
        .as_object()
        .is_some_and(|object| object.contains_key("tags"))
    {
        return Err(CommerceError::Validation(
            "product metadata key `tags` is reserved; use the typed tags field".to_owned(),
        ));
    }
    Ok(())
}

pub fn normalize_shipping_profile_slug(value: &str) -> Option<String> {
    let normalized = value.trim().to_ascii_lowercase();
    if normalized.is_empty() {
        None
    } else {
        Some(normalized)
    }
}

pub fn extract_shipping_profile_slug(metadata: &Value) -> Option<String> {
    metadata
        .get("shipping_profile")
        .and_then(|profile| profile.get("slug"))
        .and_then(Value::as_str)
        .and_then(normalize_shipping_profile_slug)
        .or_else(|| {
            metadata
                .get("shipping_profile_slug")
                .and_then(Value::as_str)
                .and_then(normalize_shipping_profile_slug)
        })
}

/// Resolves the effective shipping profile without allowing a legacy metadata mirror
/// to override an explicitly supplied typed field.
pub fn resolve_shipping_profile_slug(typed_slug: Option<&str>, metadata: &Value) -> Option<String> {
    match typed_slug {
        Some(value) => normalize_shipping_profile_slug(value),
        None => extract_shipping_profile_slug(metadata),
    }
}

pub fn apply_shipping_profile_to_metadata(
    mut metadata: Value,
    shipping_profile_slug: Option<String>,
) -> Value {
    if let Some(slug_raw) = shipping_profile_slug {
        if let Some(normalized_slug) = normalize_shipping_profile_slug(&slug_raw) {
            if !metadata.is_object() {
                metadata = Value::Object(Default::default());
            }

            if let Some(object) = metadata.as_object_mut() {
                object.remove("shipping_profile_slug");
                object.insert(
                    "shipping_profile".to_string(),
                    serde_json::json!({ "slug": normalized_slug }),
                );
            }
        } else if let Some(object) = metadata.as_object_mut() {
            object.remove("shipping_profile_slug");
            object.remove("shipping_profile");
        }
    }

    metadata
}

/// Removes the legacy metadata shadow of the typed shipping-profile binding.
///
/// Used when an operator clears `shipping_profile_slug`: the typed column and the compatibility
/// shadow must not disagree, otherwise the projection resurrects a removed profile.
pub fn clear_shipping_profile_metadata_shadow(mut metadata: Value) -> Value {
    if let Some(object) = metadata.as_object_mut() {
        object.remove("shipping_profile_slug");
        object.remove("shipping_profile");
    }

    metadata
}

pub fn normalize_create_product_metadata(
    input_tags: Vec<String>,
    shipping_profile_slug: Option<String>,
    metadata: Value,
) -> (Value, Option<Vec<String>>) {
    let normalized_tags = normalize_tag_names(&input_tags);
    let metadata = apply_shipping_profile_to_metadata(metadata, shipping_profile_slug);

    (metadata, Some(normalized_tags))
}

pub fn normalize_update_product_metadata(
    input_tags: Option<Vec<String>>,
    shipping_profile_slug: Option<String>,
    metadata: Option<Value>,
    existing_metadata: Value,
) -> Option<(Value, Option<Vec<String>>)> {
    match (input_tags, shipping_profile_slug, metadata) {
        (Some(tags), profile_slug, metadata) => {
            let normalized_tags = normalize_tag_names(&tags);
            let metadata = metadata.unwrap_or(existing_metadata);
            Some((
                apply_shipping_profile_to_metadata(metadata, profile_slug),
                Some(normalized_tags),
            ))
        }
        (None, profile_slug, Some(metadata)) => Some((
            apply_shipping_profile_to_metadata(metadata, profile_slug),
            None,
        )),
        (None, Some(profile_slug), None) => Some((
            apply_shipping_profile_to_metadata(existing_metadata, Some(profile_slug)),
            None,
        )),
        (None, None, None) => None,
    }
}

// These values belong to Product, not to an independently authored Flex schema.
const PRODUCT_OWNER_METADATA_KEYS: &[&str] = &[
    "tags",
    "shipping_profile",
    "shipping_profile_slug",
    "channel_visibility",
];

pub(crate) fn product_custom_fields_schema(
    definitions: Vec<FieldDefinition>,
) -> CustomFieldsSchema {
    CustomFieldsSchema::new(
        definitions
            .into_iter()
            .filter(|field| !PRODUCT_OWNER_METADATA_KEYS.contains(&field.field_key.as_str()))
            .collect(),
    )
}

pub async fn load_product_custom_fields_schema<C>(
    db: &C,
    tenant_id: Uuid,
) -> CommerceResult<CustomFieldsSchema>
where
    C: ConnectionTrait,
{
    let rows = product_field_definitions_storage::Entity::find()
        .filter(product_field_definitions_storage::Column::TenantId.eq(tenant_id))
        .filter(product_field_definitions_storage::Column::IsActive.eq(true))
        .order_by_asc(product_field_definitions_storage::Column::Position)
        .all(db)
        .await
        .map_err(CommerceError::from)?;

    let definitions = rows
        .into_iter()
        .map(product_field_definition_from_row)
        .collect::<Result<Vec<_>, _>>()?;

    Ok(product_custom_fields_schema(definitions))
}

rustok_api::impl_field_definition_source!(product_field_definitions_storage::Model);

pub fn product_field_definition_from_row(
    row: product_field_definitions_storage::Model,
) -> Result<FieldDefinition, CommerceError> {
    rustok_core::field_schema::field_definition_from_source(&row)
        .map_err(|err| CommerceError::Validation(err.to_string()))
}

pub fn pick_product_translation<'a>(
    translations: &'a [entities::product_translation::Model],
    locale: &str,
    fallback_locale: &str,
) -> Option<&'a entities::product_translation::Model> {
    translations
        .iter()
        .find(|translation| locale_tags_match(&translation.locale, locale))
        .or_else(|| {
            (!locale_tags_match(fallback_locale, locale)).then(|| {
                translations
                    .iter()
                    .find(|translation| locale_tags_match(&translation.locale, fallback_locale))
            })?
        })
        // A missing requested/default locale must not depend on unspecified SQL
        // row order (or the order supplied by an external projection).
        .or_else(|| translations.iter().min_by(|a, b| a.locale.cmp(&b.locale)))
}

/// Public Product copy may use only the requested language or the current site
/// default. Admin/index consumers of the legacy row selector are not changed.
pub(crate) fn pick_public_product_translation<'a>(
    translations: &'a [entities::product_translation::Model],
    locale: &str,
    site_default: &str,
) -> Option<&'a entities::product_translation::Model> {
    let (exact, default) =
        public_translation_rows(translations, locale, site_default, |row| &row.locale);
    exact.or(default)
}

fn public_translation_rows<'a, T>(
    rows: &'a [T],
    requested: &str,
    site_default: &str,
    locale_of: impl Fn(&T) -> &str,
) -> (Option<&'a T>, Option<&'a T>) {
    let exact = rows
        .iter()
        .find(|row| locale_tags_match(locale_of(row), requested));
    let default = if locale_tags_match(requested, site_default) {
        exact
    } else {
        rows.iter()
            .find(|row| locale_tags_match(locale_of(row), site_default))
    };
    (exact, default)
}

fn project_public_product_copy(
    translations: &[ProductTranslationResponse],
    locale: &str,
    site_default: &str,
) -> Option<ProductTranslationResponse> {
    let (exact, default) =
        public_translation_rows(translations, locale, site_default, |row| &row.locale);
    // Title and handle are required translation fields. Keep their row and
    // locale together; only optional storefront copy can inherit independently.
    let mut copy = exact.or(default)?.clone();
    if let Some(source) = default {
        if copy.description.is_none() {
            copy.description = source.description.clone();
        }
        if copy.meta_title.is_none() {
            copy.meta_title = source.meta_title.clone();
        }
        if copy.meta_description.is_none() {
            copy.meta_description = source.meta_description.clone();
        }
    }
    Some(copy)
}

pub fn localize_product_response(
    mut product: ProductResponse,
    locale: &str,
    site_default: &str,
) -> ProductResponse {
    product.translations = project_public_product_copy(&product.translations, locale, site_default)
        .into_iter()
        .collect();
    product
}

pub(super) async fn prepare_product_custom_fields_and_schema_for_create(
    conn: &impl ConnectionTrait,
    source: ProductFlexSchemaSource,
    tenant_id: Uuid,
    locale: &str,
    payload: Value,
) -> CommerceResult<(
    field_values::PreparedAttachedValuesWrite,
    CustomFieldsSchema,
)> {
    reject_reserved_tag_metadata(&payload)?;
    let schema = source.load(conn, tenant_id).await?;
    let prepared =
        field_values::prepare_donor_attached_values_create(schema.clone(), &payload, locale)?;
    Ok((prepared, schema))
}

pub(super) async fn prepare_product_custom_fields_and_schema_for_update(
    conn: &impl ConnectionTrait,
    source: ProductFlexSchemaSource,
    tenant_id: Uuid,
    product_id: Uuid,
    locale: &str,
    existing_metadata: &Value,
    payload: Value,
) -> CommerceResult<(
    field_values::PreparedAttachedValuesWrite,
    CustomFieldsSchema,
)> {
    reject_reserved_tag_metadata(&payload)?;
    let schema = source.load(conn, tenant_id).await?;
    let existing_localized =
        attached_localized_storage::load_exact(conn, tenant_id, product_id, locale).await?;
    let prepared = field_values::prepare_donor_attached_values_update_from_values(
        schema.clone(),
        locale,
        existing_metadata,
        existing_localized,
        Some(&payload),
    )?;
    Ok((prepared, schema))
}

pub(super) async fn resolve_product_attached_payload<C>(
    conn: &C,
    tenant_id: Uuid,
    product_id: Uuid,
    metadata: &Value,
    locale: &str,
    fallback_locale: &str,
    schema: &CustomFieldsSchema,
) -> CommerceResult<Option<Value>>
where
    C: ConnectionTrait,
{
    // Public callers may supply a schema directly. Apply the same owner boundary
    // as the embedded and remote schema loaders before resolving any locale data.
    let schema =
        product_custom_fields_schema(schema.active_definitions().into_iter().cloned().collect());
    let localized_keys: HashSet<String> = schema
        .active_definitions()
        .into_iter()
        .filter(|field| field.is_localized)
        .map(|field| field.field_key.clone())
        .collect();
    let localized = if localized_keys.is_empty() {
        Default::default()
    } else {
        let mut rows =
            attached_localized_storage::load_by_locale(conn, tenant_id, product_id).await?;
        // Stale rows from removed or changed Flex definitions must never shadow
        // shared Product metadata. Empty rows must not suppress locale fallback.
        rows.retain(|_, values| {
            values.retain(|key, _| localized_keys.contains(key));
            !values.is_empty()
        });
        rows
    };
    field_values::resolve_attached_payload_from_values(
        &schema,
        metadata,
        &localized,
        locale,
        fallback_locale,
    )
    .map_err(CommerceError::from)
}

pub async fn resolve_product_metadata_with_schema<C>(
    conn: &C,
    tenant_id: Uuid,
    product_id: Uuid,
    metadata: &Value,
    locale: &str,
    fallback_locale: &str,
    schema: &CustomFieldsSchema,
) -> CommerceResult<Value>
where
    C: ConnectionTrait,
{
    resolve_product_attached_payload(
        conn,
        tenant_id,
        product_id,
        metadata,
        locale,
        fallback_locale,
        schema,
    )
    .await
    .map(|payload| payload.unwrap_or_else(|| serde_json::json!({})))
}

/// Positional placeholder for one bound value in a hand-written SQL fragment.
///
/// SQLite uses anonymous `?` markers while PostgreSQL numbers them; every `custom_condition`-style
/// fragment in the catalog service resolves its `{pN}` markers through this helper, and sea-query
/// re-numbers the emitted placeholders as the surrounding statement is written.
pub(crate) fn sql_placeholder(backend: DbBackend, index: usize) -> String {
    match backend {
        DbBackend::Sqlite => "?".to_string(),
        _ => format!("${index}"),
    }
}

pub fn product_channel_visibility_condition(
    backend: DbBackend,
    public_channel_slug: Option<&str>,
) -> Condition {
    let channel_slug = normalize_public_channel_slug(public_channel_slug);
    if backend == DbBackend::Sqlite {
        // Match Rust's Unicode edge whitespace and ASCII lowercasing.
        let valid = format!(
            "CASE
                WHEN NOT json_valid(products.metadata) THEN FALSE
                WHEN json_type(products.metadata) <> 'object' THEN FALSE
                WHEN json_type(products.metadata, '$.channel_visibility') IS NULL THEN TRUE
                WHEN json_type(products.metadata, '$.channel_visibility') = 'object'
                     AND json_type(products.metadata, '$.channel_visibility.allowed_channel_slugs') = 'array'
                THEN json_array_length(products.metadata, '$.channel_visibility.allowed_channel_slugs') <= {MAX_PRODUCT_SALES_CHANNEL_VISIBILITY_SLUGS}
                     AND NOT EXISTS (
                         SELECT 1 FROM json_each(products.metadata, '$.channel_visibility.allowed_channel_slugs')
                         WHERE type <> 'text'
                            OR length(CAST(value AS BLOB)) NOT BETWEEN 1 AND {MAX_PRODUCT_SALES_CHANNEL_VISIBILITY_SLUG_BYTES}
                            OR instr(value, char(0)) > 0
                            OR value COLLATE BINARY <> trim(value, char(9,10,11,12,13,32,133,160,5760,8192,8193,8194,8195,8196,8197,8198,8199,8200,8201,8202,8232,8233,8239,8287,12288))
                            OR value GLOB '*[A-Z]*'
                     )
                     AND (SELECT count(DISTINCT value COLLATE BINARY)
                          FROM json_each(products.metadata, '$.channel_visibility.allowed_channel_slugs'))
                         = json_array_length(products.metadata, '$.channel_visibility.allowed_channel_slugs')
                ELSE FALSE
             END"
        );
        let membership = match channel_slug.as_deref() {
            None => "COALESCE(json_extract(products.metadata, '$.channel_visibility.allowed_channel_slugs'), '[]') = '[]'",
            Some(_) => "(COALESCE(json_extract(products.metadata, '$.channel_visibility.allowed_channel_slugs'), '[]') = '[]'
                 OR EXISTS (
                     SELECT 1
                     FROM json_each(products.metadata, '$.channel_visibility.allowed_channel_slugs')
                     WHERE type = 'text' AND value COLLATE BINARY = ?
                 ))",
        };

        // SQLite can evaluate independent WHERE clauses in a different order.
        return Condition::all().add(Expr::cust_with_values(
            format!("CASE WHEN ({valid}) THEN ({membership}) ELSE FALSE END"),
            channel_slug.into_iter().map(SqlValue::from),
        ));
    }

    // PostgreSQL uses the same admission predicate as the metadata write trigger.
    let shape = Condition::all().add(Expr::cust(
        "rustok_product_channel_visibility_valid(products.metadata)",
    ));
    shape.add(match channel_slug {
        None => Condition::all().add(Expr::cust(
            "COALESCE(products.metadata #> '{channel_visibility,allowed_channel_slugs}', '[]'::jsonb) = '[]'::jsonb",
        )),
        Some(slug) => Condition::all().add(Expr::cust_with_values(
            "(COALESCE(products.metadata #> '{channel_visibility,allowed_channel_slugs}', '[]'::jsonb) = '[]'::jsonb
             OR products.metadata @> jsonb_build_object(
                 'channel_visibility',
                 jsonb_build_object('allowed_channel_slugs', jsonb_build_array($1::text))
             ))",
            vec![SqlValue::from(slug)],
        )),
    })
}

pub(super) fn resolve_variant_inventory_quantity(
    variant_id: Uuid,
    legacy_quantity: i32,
    inventory_quantities: &HashMap<Uuid, i32>,
) -> i32 {
    inventory_quantities
        .get(&variant_id)
        .copied()
        .unwrap_or(legacy_quantity)
}

pub(super) fn inventory_policy_allows_backorder(policy: &str) -> bool {
    policy.trim().eq_ignore_ascii_case("continue")
}

/// Missing entries are legitimate under the existing Inventory projection contract,
/// but unexpected identities are not. Never accept an overbroad owner response.
pub(super) fn validate_inventory_snapshot_scope(
    variant_ids: &[Uuid],
    quantities: &HashMap<Uuid, i32>,
) -> CommerceResult<()> {
    let requested: HashSet<_> = variant_ids.iter().copied().collect();
    if quantities
        .keys()
        .any(|variant_id| !requested.contains(variant_id))
    {
        return Err(rustok_core::error::Error::Internal(
            "Inventory returned stock outside the requested variant scope".into(),
        )
        .into());
    }
    Ok(())
}

pub async fn apply_public_channel_inventory_to_product(
    inventory_port: Option<&std::sync::Arc<crate::ports::NativeProductInventoryPort>>,
    db: &DatabaseConnection,
    tenant_id: Uuid,
    product: &mut ProductResponse,
    public_channel_slug: Option<&str>,
) -> CommerceResult<()> {
    let variant_ids = product
        .variants
        .iter()
        .map(|variant| variant.id)
        .collect::<Vec<_>>();
    let available_by_variant = if let Some(port) = inventory_port {
        port.load_available_inventory_by_variant_for_public_channel(
            crate::ports::InventoryConnection::Connection(db),
            tenant_id,
            public_channel_slug,
            &variant_ids,
        )
        .await?
    } else {
        std::collections::HashMap::new()
    };

    validate_inventory_snapshot_scope(&variant_ids, &available_by_variant)?;
    project_public_channel_inventory(&mut product.variants, &available_by_variant);

    Ok(())
}

/// The public channel projection has no unscoped stock fallback. A missing
/// Inventory identity or provider cannot prove that stock is available here.
fn project_public_channel_inventory(
    variants: &mut [VariantResponse],
    available_by_variant: &HashMap<Uuid, i32>,
) {
    for variant in variants {
        let available_inventory = available_by_variant.get(&variant.id).copied().unwrap_or(0);
        variant.inventory_quantity = available_inventory;
        variant.in_stock =
            available_inventory > 0 || inventory_policy_allows_backorder(&variant.inventory_policy);
    }
}

pub async fn find_published_product_id_by_handle(
    db: &DatabaseConnection,
    tenant_id: Uuid,
    handle: &str,
    locale: &str,
    fallback_locale: &str,
    public_channel_slug: Option<&str>,
) -> CommerceResult<Option<Uuid>> {
    if let Some(product_id) =
        find_published_product_id_for_locale(db, tenant_id, handle, locale, public_channel_slug)
            .await?
    {
        return Ok(Some(product_id));
    }

    if !locale_tags_match(fallback_locale, locale)
        && let Some(product_id) = find_published_product_id_for_locale(
            db,
            tenant_id,
            handle,
            fallback_locale,
            public_channel_slug,
        )
        .await?
    {
        return Ok(Some(product_id));
    }

    find_published_product_id_any_locale(db, tenant_id, handle, public_channel_slug).await
}

pub async fn find_published_product_id_for_locale(
    db: &DatabaseConnection,
    tenant_id: Uuid,
    handle: &str,
    locale: &str,
    public_channel_slug: Option<&str>,
) -> CommerceResult<Option<Uuid>> {
    let translations = entities::product_translation::Entity::find()
        .filter(entities::product_translation::Column::TenantId.eq(tenant_id))
        .filter(entities::product_translation::Column::Handle.eq(handle))
        .all(db)
        .await?
        .into_iter()
        .filter(|translation| locale_tags_match(&translation.locale, locale))
        .collect();

    find_first_published_product(db, tenant_id, translations, public_channel_slug).await
}

pub async fn find_published_product_id_any_locale(
    db: &DatabaseConnection,
    tenant_id: Uuid,
    handle: &str,
    public_channel_slug: Option<&str>,
) -> CommerceResult<Option<Uuid>> {
    let translations = entities::product_translation::Entity::find()
        .filter(entities::product_translation::Column::TenantId.eq(tenant_id))
        .filter(entities::product_translation::Column::Handle.eq(handle))
        .all(db)
        .await?;

    find_first_published_product(db, tenant_id, translations, public_channel_slug).await
}

pub async fn find_first_published_product(
    db: &DatabaseConnection,
    tenant_id: Uuid,
    mut translations: Vec<entities::product_translation::Model>,
    public_channel_slug: Option<&str>,
) -> CommerceResult<Option<Uuid>> {
    // Handles are unique per tenant and locale, not across locales. Preserve
    // the caller's requested/fallback tiers and make each tier deterministic.
    translations.sort_unstable_by(|a, b| {
        a.locale
            .cmp(&b.locale)
            .then_with(|| a.product_id.cmp(&b.product_id))
            .then_with(|| a.id.cmp(&b.id))
    });
    for translation in translations {
        let product = entities::product::Entity::find_by_id(translation.product_id)
            .filter(entities::product::Column::TenantId.eq(tenant_id))
            .filter(entities::product::Column::Status.eq(entities::product::ProductStatus::Active))
            .filter(entities::product::Column::PublishedAt.is_not_null())
            .one(db)
            .await?;

        if product.as_ref().is_some_and(|product| {
            is_metadata_visible_for_public_channel(&product.metadata, public_channel_slug)
        }) {
            return Ok(Some(translation.product_id));
        }
    }

    Ok(None)
}

pub async fn resolve_tag_locale_for_update<C>(
    conn: &C,
    tenant_id: Uuid,
    product_id: Uuid,
    translations: Option<&[ProductTranslationInput]>,
) -> CommerceResult<String>
where
    C: ConnectionTrait,
{
    if let Some(translations) = translations
        && !translations.is_empty()
    {
        return Ok(preferred_product_locale_from_translations(translations));
    }

    let existing = entities::product_translation::Entity::find()
        .filter(entities::product_translation::Column::TenantId.eq(tenant_id))
        .filter(entities::product_translation::Column::ProductId.eq(product_id))
        .all(conn)
        .await?;

    // Tags-only patches have no submitted translation order.
    if let Some(translation) = existing.iter().min_by(|a, b| a.locale.cmp(&b.locale)) {
        return Ok(translation.locale.clone());
    }

    Ok(PLATFORM_FALLBACK_LOCALE.to_string())
}

#[cfg(test)]
mod product_metadata_tests {
    use super::{
        normalize_variant_sku, reject_reserved_tag_metadata, resolve_product_metadata_with_schema,
    };
    use rustok_core::field_schema::{CustomFieldsSchema, FieldDefinition, FieldType};
    use serde_json::json;
    use std::collections::HashMap;
    use uuid::Uuid;

    fn definition(field_key: &str) -> FieldDefinition {
        FieldDefinition {
            field_key: field_key.to_string(),
            field_type: FieldType::Text,
            label: HashMap::from([("en".to_string(), field_key.to_string())]),
            description: None,
            is_localized: false,
            is_required: false,
            default_value: None,
            validation: None,
            position: 0,
            is_active: true,
        }
    }

    #[test]
    fn metadata_tags_are_a_rejected_reserved_key() {
        let error = reject_reserved_tag_metadata(&json!({"tags": ["sale"]}))
            .expect_err("metadata tags must be rejected");
        assert!(error.to_string().contains("typed tags field"));
        reject_reserved_tag_metadata(&json!({"source": "erp"}))
            .expect("unrelated metadata should remain valid");
    }

    #[test]
    fn variant_sku_is_trimmed_and_blank_values_become_unset() {
        assert_eq!(
            normalize_variant_sku(Some("  SKU-123 \n")),
            Some("SKU-123".to_owned())
        );
        assert_eq!(normalize_variant_sku(Some(" \t ")), None);
        assert_eq!(normalize_variant_sku(None), None);
    }

    #[test]
    fn shipping_profile_resolution_prefers_typed_value_and_supports_legacy_metadata() {
        let metadata = json!({
            "shipping_profile": { "slug": "legacy-nested" },
            "shipping_profile_slug": "legacy-flat"
        });
        assert_eq!(
            super::resolve_shipping_profile_slug(Some(" EXPRESS "), &metadata),
            Some("express".to_string())
        );
        assert_eq!(
            super::resolve_shipping_profile_slug(None, &metadata),
            Some("legacy-nested".to_string())
        );
        assert_eq!(
            super::resolve_shipping_profile_slug(
                None,
                &json!({"shipping_profile_slug": "  legacy-flat  "})
            ),
            Some("legacy-flat".to_string())
        );
        assert_eq!(
            super::resolve_shipping_profile_slug(Some("  "), &metadata),
            None
        );
    }

    #[test]
    fn shipping_profile_clears_from_metadata_when_empty_string_provided() {
        let metadata = json!({
            "source": "erp",
            "shipping_profile": { "slug": "express" },
            "shipping_profile_slug": "express"
        });
        let cleared = super::apply_shipping_profile_to_metadata(metadata, Some("   ".to_string()));
        assert_eq!(cleared.get("source"), Some(&json!("erp")));
        assert!(cleared.get("shipping_profile").is_none());
        assert!(cleared.get("shipping_profile_slug").is_none());
    }

    #[tokio::test]
    async fn resolve_product_metadata_with_schema_preserves_reserved_and_resolves_flex() {
        use sea_orm::ConnectionTrait;
        let db = sea_orm::Database::connect("sqlite::memory:")
            .await
            .expect("sqlite in-memory db");

        db.execute_raw(sea_orm::Statement::from_string(
            sea_orm::DatabaseBackend::Sqlite,
            r#"
            CREATE TABLE product_attached_localized_values (
                id TEXT PRIMARY KEY NOT NULL,
                tenant_id TEXT NOT NULL,
                product_id TEXT NOT NULL,
                field_key TEXT NOT NULL,
                locale TEXT NOT NULL,
                value TEXT NOT NULL,
                created_at TEXT NOT NULL DEFAULT CURRENT_TIMESTAMP,
                updated_at TEXT NOT NULL DEFAULT CURRENT_TIMESTAMP
            )
            "#
            .to_string(),
        ))
        .await
        .expect("create product_attached_localized_values");

        let tenant_id = Uuid::new_v4();
        let product_id = Uuid::new_v4();
        let mut headline = definition("headline");
        headline.is_localized = true;
        let mut collision = definition("channel_visibility");
        collision.is_localized = true;
        let definitions = vec![
            definition("fit"),
            definition("material"),
            headline,
            collision,
            definition("tags"),
            definition("shipping_profile"),
            definition("shipping_profile_slug"),
        ];
        let filtered = super::product_custom_fields_schema(definitions.clone());
        assert_eq!(filtered.active_definitions().len(), 3);
        // Pass an unfiltered schema to exercise the public resolver's own guard.
        let schema = CustomFieldsSchema::new(definitions);
        let visibility = json!({"allowed_channel_slugs": ["wholesale"]});
        for (key, locale, value) in [
            (
                "channel_visibility",
                "en",
                json!({"allowed_channel_slugs": []}),
            ),
            ("shipping_profile", "en", json!("wrong")),
            ("source", "en", json!("wrong")),
            ("material", "en", json!("wrong")),
            ("headline", "fr", json!("French headline")),
        ] {
            db.execute_raw(sea_orm::Statement::from_sql_and_values(
                sea_orm::DatabaseBackend::Sqlite,
                "INSERT INTO product_attached_localized_values
                 (id, tenant_id, product_id, field_key, locale, value)
                 VALUES (?, ?, ?, ?, ?, ?)",
                [
                    Uuid::new_v4().into(),
                    tenant_id.into(),
                    product_id.into(),
                    key.into(),
                    locale.into(),
                    value.into(),
                ],
            ))
            .await
            .expect("insert localized fixture");
        }

        let metadata = json!({
            "source": "erp",
            "fit": "oversized",
            "material": "cotton",
            "channel_visibility": visibility,
            "shipping_profile": {"slug": "standard"},
        });

        let resolved = resolve_product_metadata_with_schema(
            &db, tenant_id, product_id, &metadata, "en", "en", &schema,
        )
        .await
        .expect("resolve with schema");

        assert_eq!(resolved.get("source"), Some(&json!("erp")));
        assert_eq!(resolved.get("fit"), Some(&json!("oversized")));
        assert_eq!(resolved.get("material"), Some(&json!("cotton")));
        assert_eq!(
            resolved.get("channel_visibility"),
            metadata.get("channel_visibility")
        );
        assert_eq!(
            resolved.get("shipping_profile"),
            metadata.get("shipping_profile")
        );
        assert_eq!(resolved.get("headline"), Some(&json!("French headline")));
    }
}

#[cfg(test)]
mod variant_title_tests {
    use super::*;
    use rustok_api::PLATFORM_FALLBACK_LOCALE;

    fn translation(locale: &str, title: Option<&str>) -> entities::variant_translation::Model {
        entities::variant_translation::Model {
            id: Uuid::new_v4(),
            variant_id: Uuid::new_v4(),
            locale: locale.to_owned(),
            title: title.map(str::to_owned),
        }
    }

    fn axis_value(
        attribute_id: Uuid,
        option_id: Uuid,
        code: Option<&str>,
        label: Option<&str>,
    ) -> VariantAxisValueResponse {
        VariantAxisValueResponse {
            attribute_id,
            option_id,
            code: code.map(str::to_owned),
            label: label.map(str::to_owned),
        }
    }

    #[test]
    fn axis_value_labels_join_into_a_display_title() {
        assert_eq!(
            generate_variant_title_from_axis_values(&["Red", "M"]),
            "Red / M"
        );
        assert_eq!(
            generate_variant_title_from_axis_values(&["Relaxed"]),
            "Relaxed"
        );
        assert_eq!(
            generate_variant_title_from_axis_values(&[]),
            "Default",
            "a variant without assignments is titled Default"
        );
    }

    #[test]
    fn display_title_prefers_the_authored_title_of_the_requested_locale() {
        let translations = vec![
            translation("en", Some("Authored EN")),
            translation("ru", Some("Оригинальное название")),
        ];
        let values = vec![axis_value(
            Uuid::new_v4(),
            Uuid::new_v4(),
            Some("color"),
            Some("Red"),
        )];

        assert_eq!(
            variant_display_title(&translations, &values, "ru", PLATFORM_FALLBACK_LOCALE),
            "Оригинальное название"
        );
        assert_eq!(
            variant_display_title(&translations, &values, "en", PLATFORM_FALLBACK_LOCALE),
            "Authored EN"
        );
    }

    #[test]
    fn display_title_falls_back_to_fallback_locale_title_then_axis_labels() {
        let translations = vec![translation("en", Some("Authored EN"))];
        let values = vec![
            axis_value(Uuid::new_v4(), Uuid::new_v4(), Some("color"), Some("Red")),
            axis_value(Uuid::new_v4(), Uuid::new_v4(), Some("size"), Some("M")),
        ];

        assert_eq!(
            variant_display_title(&translations, &values, "de", "en"),
            "Authored EN",
            "the fallback locale's authored title wins before axis labels"
        );
        assert_eq!(
            variant_display_title(&translations, &values, "de", "fr"),
            "Red / M",
            "without any authored title the tuple labels become the title"
        );
    }

    #[test]
    fn display_title_treats_blank_authored_titles_as_absent() {
        let translations = vec![translation("de", Some("   ")), translation("fr", Some(""))];
        let values = vec![axis_value(
            Uuid::new_v4(),
            Uuid::new_v4(),
            Some("color"),
            Some("Red"),
        )];

        assert_eq!(
            variant_display_title(&translations, &values, "de", "fr"),
            "Red"
        );
    }

    #[test]
    fn display_title_renders_the_option_id_when_no_label_exists() {
        let option_id = Uuid::new_v4();
        let values = vec![axis_value(Uuid::new_v4(), option_id, Some("color"), None)];

        assert_eq!(
            variant_display_title(&[], &values, "de", "en"),
            option_id.to_string()
        );
    }

    #[test]
    fn display_title_defaults_without_translations_or_assignments() {
        assert_eq!(variant_display_title(&[], &[], "de", "en"), "Default");
    }
}

#[cfg(test)]
mod category_filter_subtree_tests {
    use super::*;

    fn node(id: Uuid, kind: &str, is_active: bool) -> CategoryFilterSubtreeRow {
        CategoryFilterSubtreeRow {
            id,
            kind: kind.to_string(),
            is_active,
        }
    }

    #[tokio::test]
    async fn remote_category_hierarchy_keeps_product_lifecycle_and_does_not_fallback() {
        use rustok_api::{PortActor, PortContext, PortError};
        use rustok_taxonomy_ports::{
            ProductCategoryParentsReadPort, TAXONOMY_PRODUCT_CATEGORY_PARENTS_READ_CLAIM,
        };
        use sea_orm::Database;
        use std::{
            collections::BTreeMap,
            time::{Duration, Instant},
        };

        struct Hierarchy {
            tenant: Uuid,
            parents: BTreeMap<Uuid, Option<Uuid>>,
            unavailable: bool,
        }

        #[async_trait::async_trait]
        impl ProductCategoryParentsReadPort for Hierarchy {
            async fn read_product_category_parents(
                &self,
                context: PortContext,
                ids: Vec<Uuid>,
            ) -> Result<BTreeMap<Uuid, Option<Uuid>>, PortError> {
                assert_eq!(context.tenant_id, self.tenant.to_string());
                assert_eq!(
                    context.claims,
                    [TAXONOMY_PRODUCT_CATEGORY_PARENTS_READ_CLAIM]
                );
                assert_eq!(context.correlation_id, "category-proof");
                assert_eq!(ids.len(), self.parents.len());
                assert!(ids.iter().all(|id| self.parents.contains_key(id)));
                if self.unavailable {
                    return Err(PortError::unavailable(
                        "taxonomy.unavailable",
                        "Taxonomy unavailable",
                    ));
                }
                Ok(self.parents.clone())
            }
        }

        let tenant = Uuid::new_v4();
        let other_tenant = Uuid::new_v4();
        let root = Uuid::new_v4();
        let child = Uuid::new_v4();
        let deleted = Uuid::new_v4();
        let grandchild = Uuid::new_v4();
        let foreign = Uuid::new_v4();
        let db = Database::connect("sqlite::memory:").await.unwrap();
        db.execute_unprepared("CREATE TABLE catalog_categories (id UUID NOT NULL, tenant_id UUID NOT NULL, kind TEXT NOT NULL, deleted_at TEXT)").await.unwrap();
        for (tenant_id, id, deleted_at) in [
            (tenant, root, None),
            (tenant, child, None),
            (tenant, deleted, Some("deleted")),
            (tenant, grandchild, None),
            (other_tenant, foreign, None),
        ] {
            db.execute_raw(Statement::from_sql_and_values(
                DbBackend::Sqlite,
                "INSERT INTO catalog_categories VALUES (?, ?, 'structural', ?)",
                [id.into(), tenant_id.into(), deleted_at.into()],
            ))
            .await
            .unwrap();
        }
        let context = PortContext::new(
            tenant.to_string(),
            PortActor::service("owner-fixture"),
            "en",
            "category-proof",
        );
        let mut hierarchy = Hierarchy {
            tenant,
            parents: [
                (root, None),
                (child, Some(root)),
                (deleted, Some(root)),
                (grandchild, Some(deleted)),
            ]
            .into_iter()
            .collect(),
            unavailable: false,
        };
        let deadline = || Some(Instant::now() + Duration::from_secs(2));
        let result = load_remote_category_filter_subtree(
            &db,
            &hierarchy,
            &context,
            tenant,
            root,
            deadline(),
        )
        .await
        .unwrap();
        assert_eq!(result, [root, child]);
        hierarchy.unavailable = true;
        let failure = load_remote_category_filter_subtree(
            &db,
            &hierarchy,
            &context,
            tenant,
            root,
            deadline(),
        )
        .await
        .unwrap_err();
        assert!(matches!(
            failure,
            CommerceError::Core(rustok_core::error::Error::External(_))
        ));
        let unknown = load_remote_category_filter_subtree(
            &db,
            &hierarchy,
            &context,
            tenant,
            foreign,
            deadline(),
        )
        .await
        .unwrap();
        assert!(unknown.is_empty());
    }

    #[test]
    fn subtree_walks_only_live_structural_descendants() {
        let root = Uuid::new_v4();
        let child = Uuid::new_v4();
        let grandchild = Uuid::new_v4();
        let deleted_child = Uuid::new_v4();
        let child_of_deleted = Uuid::new_v4();
        let categories = vec![
            node(root, "structural", true),
            node(child, "structural", true),
            node(grandchild, "structural", true),
            node(deleted_child, "structural", false),
            node(child_of_deleted, "structural", true),
        ];
        let parents = HashMap::from([
            (root, None),
            (child, Some(root)),
            (grandchild, Some(child)),
            (deleted_child, Some(root)),
            (child_of_deleted, Some(deleted_child)),
        ]);

        let mut subtree = category_filter_subtree_from_taxonomy(root, categories, &parents)
            .expect("resolve Taxonomy-backed subtree");
        subtree.sort_unstable();
        let mut expected = vec![root, child, grandchild];
        expected.sort_unstable();
        assert_eq!(subtree, expected);
    }

    #[test]
    fn subtree_stops_at_non_structural_categories_and_their_descendants() {
        let root = Uuid::new_v4();
        let virtual_child = Uuid::new_v4();
        let structural_grandchild = Uuid::new_v4();
        let categories = vec![
            node(root, "structural", true),
            node(virtual_child, "virtual", true),
            node(structural_grandchild, "structural", true),
        ];
        let parents = HashMap::from([
            (root, None),
            (virtual_child, Some(root)),
            (structural_grandchild, Some(virtual_child)),
        ]);

        assert_eq!(
            category_filter_subtree_from_taxonomy(root, categories, &parents)
                .expect("resolve structural subtree"),
            vec![root]
        );
        assert!(
            category_filter_subtree_from_taxonomy(
                virtual_child,
                vec![node(virtual_child, "virtual", true)],
                &HashMap::from([(virtual_child, Some(root))]),
            )
            .expect("non-structural root resolves to empty")
            .is_empty()
        );
    }

    #[test]
    fn subtree_returns_empty_for_unknown_or_deleted_roots() {
        let root = Uuid::new_v4();
        let categories = vec![node(root, "structural", false)];
        let parents = HashMap::from([(root, None)]);
        assert!(
            category_filter_subtree_from_taxonomy(root, categories, &parents)
                .expect("deleted root resolves to empty")
                .is_empty()
        );
        assert!(
            category_filter_subtree_from_taxonomy(
                Uuid::new_v4(),
                vec![node(root, "structural", true)],
                &parents,
            )
            .expect("unknown root resolves to empty")
            .is_empty()
        );
    }

    #[test]
    fn subtree_refuses_live_trees_that_exceed_the_bound() {
        let root = Uuid::new_v4();
        let mut categories = vec![node(root, "structural", true)];
        let mut parents = HashMap::from([(root, None)]);
        let mut parent = root;
        for _ in 0..MAX_CATEGORY_FILTER_SUBTREE {
            let child = Uuid::new_v4();
            categories.push(node(child, "structural", true));
            parents.insert(child, Some(parent));
            parent = child;
        }

        let error = category_filter_subtree_from_taxonomy(root, categories, &parents)
            .expect_err("oversized subtree must be refused");
        assert!(matches!(error, CommerceError::Validation(_)));
    }
}

#[cfg(test)]
mod public_channel_inventory_tests {
    use super::*;

    fn variant(policy: &str) -> VariantResponse {
        VariantResponse {
            id: Uuid::new_v4(),
            revision: "1".to_owned(),
            product_id: Uuid::new_v4(),
            image_id: None,
            sku: None,
            barcode: None,
            shipping_profile_slug: None,
            title: "Variant".to_owned(),
            translations: Vec::new(),
            combination_identity: None,
            axis_values: Vec::new(),
            prices: Vec::new(),
            inventory_quantity: 50,
            inventory_policy: policy.to_owned(),
            in_stock: true,
            weight: None,
            weight_unit: None,
            position: 0,
        }
    }

    #[test]
    fn inventory_snapshot_scope_preserves_missing_and_negative_quantities() {
        let first = Uuid::from_u128(1);
        let second = Uuid::from_u128(2);
        assert!(validate_inventory_snapshot_scope(&[first], &HashMap::new()).is_ok());
        assert!(validate_inventory_snapshot_scope(&[first], &HashMap::from([(first, -2)])).is_ok());
        assert!(matches!(
            validate_inventory_snapshot_scope(&[first], &HashMap::from([(second, 1)])),
            Err(CommerceError::Core(rustok_core::error::Error::Internal(_)))
        ));
    }

    #[test]
    fn channel_projection_never_reuses_unscoped_stock() {
        let mut variants = [
            variant("deny"),
            variant("continue"),
            variant("deny"),
            variant("deny"),
            variant("deny"),
        ];
        let channel_stock = HashMap::from([
            (variants[2].id, 0),
            (variants[3].id, 3),
            (variants[4].id, -2),
        ]);
        project_public_channel_inventory(&mut variants, &channel_stock);
        assert_eq!(
            variants.map(|variant| (variant.inventory_quantity, variant.in_stock)),
            [(0, false), (0, true), (0, false), (3, true), (-2, false)]
        );
    }

    #[test]
    fn absent_channel_provider_does_not_advertise_catalog_stock() {
        let mut variants = [variant("deny"), variant("continue")];
        project_public_channel_inventory(&mut variants, &HashMap::new());
        assert_eq!(
            variants.map(|variant| (variant.inventory_quantity, variant.in_stock)),
            [(0, false), (0, true)]
        );
    }
}

#[cfg(test)]
mod product_handle_and_visibility_tests {
    use super::{
        is_metadata_visible_for_public_channel, product_title_substring_like_pattern,
        product_translation_handle, slugify,
    };
    use serde_json::json;

    #[test]
    fn product_title_substring_search_treats_like_metacharacters_as_literals() {
        assert_eq!(
            product_title_substring_like_pattern("100%_ready!"),
            "%100!%!_ready!!%"
        );
        assert_eq!(product_title_substring_like_pattern("a b"), "%a b%");
        assert_eq!(product_title_substring_like_pattern(""), "%%");
    }

    #[test]
    fn public_product_copy_inherits_only_missing_fields_from_current_default() {
        use super::project_public_product_copy;
        use crate::dto::ProductTranslationResponse;

        let translation = |locale: &str, description: Option<&str>, meta: Option<&str>| {
            ProductTranslationResponse {
                locale: locale.to_owned(),
                title: format!("title-{locale}"),
                handle: format!("handle-{locale}"),
                description: description.map(str::to_owned),
                meta_title: meta.map(str::to_owned),
                meta_description: None,
            }
        };
        let en = translation("en", Some("English description"), Some("English meta"));
        let ru = translation("ru", Some("Описание"), None);
        let fr = translation("fr", None, Some(""));
        let rows = [en, fr, ru];

        let french = project_public_product_copy(&rows, "FR", "en").unwrap();
        assert_eq!(french.locale, "fr");
        assert_eq!(french.title, "title-fr");
        assert_eq!(french.handle, "handle-fr");
        assert_eq!(french.description.as_deref(), Some("English description"));
        // A stored empty value is not a missing value.
        assert_eq!(french.meta_title.as_deref(), Some(""));

        let after_default_change = project_public_product_copy(&rows, "fr", "ru").unwrap();
        assert_eq!(
            after_default_change.description.as_deref(),
            Some("Описание")
        );
        assert_eq!(after_default_change.title, french.title);
        assert!(rows[1].description.is_none());
        assert_eq!(
            project_public_product_copy(&rows, "ru", "fr")
                .unwrap()
                .meta_title
                .as_deref(),
            Some("")
        );
        assert!(
            project_public_product_copy(&rows, "ru", "ru")
                .unwrap()
                .meta_title
                .is_none()
        );
    }

    #[test]
    fn public_product_copy_does_not_use_a_third_language() {
        use super::project_public_product_copy;
        use crate::dto::ProductTranslationResponse;

        let rows = [ProductTranslationResponse {
            locale: "en".into(),
            title: "English-only title".into(),
            handle: "english-only".into(),
            description: None,
            meta_title: None,
            meta_description: None,
        }];
        assert!(project_public_product_copy(&rows, "fr", "ru").is_none());
        let fallback = project_public_product_copy(&rows, "fr", "en").unwrap();
        assert_eq!(fallback.locale, "en");
        assert_eq!(fallback.title, "English-only title");

        let untranslated = ProductTranslationResponse {
            locale: "fr".into(),
            title: "Titre français".into(),
            handle: "titre-fr".into(),
            ..rows[0].clone()
        };
        let third = ProductTranslationResponse {
            description: Some("English description".into()),
            ..rows[0].clone()
        };
        let localized = project_public_product_copy(&[third, untranslated], "fr", "ru").unwrap();
        assert_eq!(localized.title, "Titre français");
        assert!(localized.description.is_none());
    }

    #[test]
    fn slugify_preserves_unicode_letters_and_numbers() {
        assert_eq!(slugify("Красный чай 2026"), "красный-чай-2026");
        assert_eq!(slugify("東京 2026"), "東京-2026");
        assert_eq!(slugify("Café Déjà Vu"), "café-déjà-vu");
    }

    #[test]
    fn blank_product_handles_fall_back_to_the_localized_title() {
        assert_eq!(
            product_translation_handle(None, "Красный чай"),
            "красный-чай"
        );
        assert_eq!(product_translation_handle(Some(""), "Chair"), "chair");
        assert_eq!(product_translation_handle(Some("  \t "), "Chair"), "chair");
        assert_eq!(
            product_translation_handle(Some("custom-handle"), "Chair"),
            "custom-handle"
        );
    }

    #[tokio::test]
    async fn sqlite_channel_visibility_matches_owner_for_malformed_shapes() {
        use sea_orm::{
            ConnectionTrait, Database, DatabaseBackend, EntityTrait, QueryFilter, QuerySelect,
            QueryTrait, Statement,
        };

        let db = Database::connect("sqlite::memory:").await.unwrap();
        db.execute_raw(Statement::from_string(
            DatabaseBackend::Sqlite,
            "CREATE TABLE products (id TEXT PRIMARY KEY, metadata TEXT NOT NULL)",
        ))
        .await
        .unwrap();
        db.execute_unprepared(
            "INSERT INTO products (id, metadata) VALUES ('malformed', 'invalid JSON')",
        )
        .await
        .unwrap();

        let cases = [
            (json!({}), true, true),
            (
                json!({"channel_visibility": {"allowed_channel_slugs": []}}),
                true,
                true,
            ),
            (
                json!({"channel_visibility": {"allowed_channel_slugs": ["web"]}}),
                false,
                true,
            ),
            (
                json!({"channel_visibility": {"allowed_channel_slugs": ["mobile"]}}),
                false,
                false,
            ),
            (
                json!({"channel_visibility": {"allowed_channel_slugs": ["web", null]}}),
                false,
                false,
            ),
            (
                json!({"channel_visibility": {"allowed_channel_slugs": ["web", "web"]}}),
                false,
                false,
            ),
            (
                json!({"channel_visibility": {"allowed_channel_slugs": ["web", "WEB"]}}),
                false,
                false,
            ),
            (
                json!({"channel_visibility": {"allowed_channel_slugs": ["web", " x "]}}),
                false,
                false,
            ),
            (
                json!({"channel_visibility": {"allowed_channel_slugs": ["web", "\u{00a0}x"]}}),
                false,
                false,
            ),
            (
                json!({"channel_visibility": {"allowed_channel_slugs": ["web", "x".repeat(101)]}}),
                false,
                false,
            ),
            (
                json!({"channel_visibility": {"allowed_channel_slugs": vec!["web"; super::MAX_PRODUCT_SALES_CHANNEL_VISIBILITY_SLUGS + 1]}}),
                false,
                false,
            ),
            (
                json!({"channel_visibility": {"allowed_channel_slugs": "web"}}),
                false,
                false,
            ),
            (
                json!({"channel_visibility": {"allowed_channel_slugs": null}}),
                false,
                false,
            ),
            (json!({"channel_visibility": {}}), false, false),
            (json!({"channel_visibility": null}), false, false),
            (json!({"channel_visibility": "web"}), false, false),
            (json!({"channel_visibility": []}), false, false),
            (json!(null), false, false),
            (json!([]), false, false),
        ];

        for (metadata, without_channel, with_web) in cases {
            db.execute_unprepared("DELETE FROM products WHERE id = 'fixture'")
                .await
                .unwrap();
            db.execute_raw(Statement::from_sql_and_values(
                DatabaseBackend::Sqlite,
                "INSERT INTO products (id, metadata) VALUES ('fixture', ?)",
                [metadata.to_string().into()],
            ))
            .await
            .unwrap();
            for (channel, expected) in [(None, without_channel), (Some("web"), with_web)] {
                assert_eq!(
                    is_metadata_visible_for_public_channel(&metadata, channel),
                    expected,
                    "{metadata}, {channel:?}"
                );
                let query = super::entities::product::Entity::find()
                    .select_only()
                    .column(super::entities::product::Column::Id)
                    .filter(super::product_channel_visibility_condition(
                        DatabaseBackend::Sqlite,
                        channel,
                    ))
                    .build(DatabaseBackend::Sqlite);
                let rows = db.query_all_raw(query).await.unwrap();
                assert_eq!(rows.len(), usize::from(expected), "{metadata}, {channel:?}");
                if let Some(row) = rows.first() {
                    let id: String = row.try_get("", "id").unwrap();
                    assert_eq!(id, "fixture");
                }
            }
        }
    }

    #[test]
    fn malformed_nonempty_channel_allowlists_do_not_become_public() {
        let invalid_values = json!({
            "channel_visibility": { "allowed_channel_slugs": ["", 42, null] }
        });
        let noncanonical_values = json!({
            "channel_visibility": { "allowed_channel_slugs": ["WEB"] }
        });
        let wrong_shape = json!({
            "channel_visibility": { "allowed_channel_slugs": "web" }
        });
        let null_values = json!({
            "channel_visibility": { "allowed_channel_slugs": null }
        });
        let valid_values = json!({
            "channel_visibility": { "allowed_channel_slugs": ["web"] }
        });

        for metadata in [
            &invalid_values,
            &noncanonical_values,
            &wrong_shape,
            &null_values,
        ] {
            assert!(!is_metadata_visible_for_public_channel(
                metadata,
                Some("web")
            ));
            assert!(!is_metadata_visible_for_public_channel(metadata, None));
        }
        assert!(is_metadata_visible_for_public_channel(
            &valid_values,
            Some("web")
        ));
        assert!(!is_metadata_visible_for_public_channel(
            &valid_values,
            Some("mobile")
        ));
        assert!(is_metadata_visible_for_public_channel(
            &json!({ "channel_visibility": { "allowed_channel_slugs": [] } }),
            None
        ));
        assert!(is_metadata_visible_for_public_channel(
            &json!({}),
            Some("web")
        ));
    }
}
