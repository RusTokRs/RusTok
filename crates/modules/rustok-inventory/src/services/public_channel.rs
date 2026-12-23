use std::collections::{BTreeSet, HashMap, HashSet};

use rustok_commerce_foundation::{
    entities::stock_location,
    error::{CommerceError, CommerceResult},
};
use sea_orm::entity::prelude::DateTimeWithTimeZone;
use sea_orm::{
    ColumnTrait, ConnectionTrait, DatabaseConnection, EntityTrait, FromQueryResult, QueryFilter,
    QueryOrder, QuerySelect,
};
use serde_json::Value;
use uuid::Uuid;

mod storefront_stock;
pub use storefront_stock::in_process_storefront_stock_read_port;

pub fn normalize_public_channel_slug(channel_slug: Option<&str>) -> Option<String> {
    channel_slug
        .map(str::trim)
        .filter(|slug| !slug.is_empty())
        .map(|slug| slug.to_ascii_lowercase())
}

/// Best-effort extraction for display/legacy callers, not a visibility decision.
/// Use `is_metadata_visible_for_public_channel` for admission.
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

    let mut normalized = BTreeSet::new();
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
    let Some(object) = metadata.as_object() else {
        return false;
    };
    let Some(visibility) = object.get("channel_visibility") else {
        return true;
    };
    let Some(visibility) = visibility.as_object() else {
        return false;
    };
    // The location owner also treats an omitted allowlist in a valid settings
    // object as unrestricted. A malformed explicit value is never unrestricted.
    let Some(values) = visibility.get("allowed_channel_slugs") else {
        return true;
    };
    let Some(values) = values.as_array() else {
        return false;
    };
    let mut seen = BTreeSet::new();
    for value in values {
        let Some(raw) = value.as_str() else {
            return false;
        };
        if raw.contains('\0')
            || normalize_public_channel_slug(Some(raw)).as_deref() != Some(raw)
            || !seen.insert(raw)
        {
            return false;
        }
    }
    // Validate the entire array before matching: a valid first entry must not
    // hide an invalid later one. This also prevents duplicate/blank entries
    // from becoming a weaker restriction through lossy extraction.
    if seen.is_empty() {
        return true;
    }
    normalize_public_channel_slug(public_channel_slug)
        .is_some_and(|slug| seen.contains(slug.as_str()))
}

/// Only native pool/transaction handles can participate in the selected
/// Product transaction proof. No generic owner SQL fallback exists here.
pub trait AsInventoryProjectionConnection: ConnectionTrait {
    fn as_inventory_projection_connection(
        &self,
    ) -> rustok_product_ports::InventoryConnection<
        '_,
        DatabaseConnection,
        sea_orm::DatabaseTransaction,
    >;
}
impl AsInventoryProjectionConnection for DatabaseConnection {
    fn as_inventory_projection_connection(
        &self,
    ) -> rustok_product_ports::InventoryConnection<
        '_,
        DatabaseConnection,
        sea_orm::DatabaseTransaction,
    > {
        rustok_product_ports::InventoryConnection::Connection(self)
    }
}
impl AsInventoryProjectionConnection for sea_orm::DatabaseTransaction {
    fn as_inventory_projection_connection(
        &self,
    ) -> rustok_product_ports::InventoryConnection<
        '_,
        DatabaseConnection,
        sea_orm::DatabaseTransaction,
    > {
        rustok_product_ports::InventoryConnection::Transaction(self)
    }
}

/// Minimal location data needed by Inventory quantity projections. Avoid loading
/// address/contact fields merely to prove a tenant-owned level binding.
#[derive(Debug, Clone, FromQueryResult)]
pub(super) struct TenantLocationProjection {
    pub(super) id: Uuid,
    pub(super) tenant_id: Uuid,
    pub(super) deleted_at: Option<DateTimeWithTimeZone>,
    pub(super) metadata: Value,
}

fn tenant_location_identity_error() -> sea_orm::DbErr {
    sea_orm::DbErr::Custom("Inventory level references a missing or foreign tenant location".into())
}

fn validate_tenant_location_rows(
    tenant_id: Uuid,
    expected_ids: &BTreeSet<Uuid>,
    rows: Vec<TenantLocationProjection>,
) -> Result<HashMap<Uuid, TenantLocationProjection>, sea_orm::DbErr> {
    if tenant_id.is_nil() || expected_ids.iter().any(|id| id.is_nil()) {
        return Err(tenant_location_identity_error());
    }

    let mut locations = HashMap::with_capacity(expected_ids.len());
    for location in rows {
        if location.id.is_nil()
            || location.tenant_id != tenant_id
            || !expected_ids.contains(&location.id)
            || locations.insert(location.id, location).is_some()
        {
            return Err(tenant_location_identity_error());
        }
    }
    if locations.len() != expected_ids.len() {
        return Err(tenant_location_identity_error());
    }
    Ok(locations)
}

/// Proves every saved level location belongs to the requested tenant.
/// Archived same-tenant locations are returned so admin totals can retain them;
/// storefront callers apply active/visibility policy only after this proof.
pub(super) async fn load_tenant_locations<C: ConnectionTrait>(
    conn: &C,
    tenant_id: Uuid,
    location_ids: &BTreeSet<Uuid>,
) -> Result<HashMap<Uuid, TenantLocationProjection>, sea_orm::DbErr> {
    if tenant_id.is_nil() || location_ids.iter().any(|id| id.is_nil()) {
        return Err(tenant_location_identity_error());
    }
    if location_ids.is_empty() {
        return Ok(HashMap::new());
    }

    let requested = location_ids.iter().copied().collect::<Vec<_>>();
    let mut locations = HashMap::with_capacity(requested.len());
    for chunk in requested.chunks(256) {
        let expected = chunk.iter().copied().collect::<BTreeSet<_>>();
        let rows = stock_location::Entity::find()
            .select_only()
            .column(stock_location::Column::Id)
            .column(stock_location::Column::TenantId)
            .column(stock_location::Column::DeletedAt)
            .column(stock_location::Column::Metadata)
            .filter(stock_location::Column::TenantId.eq(tenant_id))
            .filter(stock_location::Column::Id.is_in(chunk.iter().copied()))
            .order_by_asc(stock_location::Column::Id)
            .limit((chunk.len() + 1) as u64)
            .into_model::<TenantLocationProjection>()
            .all(conn)
            .await?;
        locations.extend(validate_tenant_location_rows(tenant_id, &expected, rows)?);
    }

    if locations.len() != location_ids.len() {
        return Err(tenant_location_identity_error());
    }
    Ok(locations)
}

/// Validates request-level storefront inventory semantics before any DB lookup.
///
/// Returns `Ok(true)` when the variant policy allows the caller to skip an
/// availability lookup (for example, backorder/`continue` policy).
pub fn check_public_channel_inventory_request(
    inventory_policy: &str,
    requested_quantity: i32,
) -> CommerceResult<bool> {
    if requested_quantity < 0 {
        return Err(CommerceError::Validation(
            "requested inventory quantity must be non-negative".to_string(),
        ));
    }

    Ok(super::inventory_policy_allows_backorder(inventory_policy))
}

pub async fn check_variant_availability_for_public_channel(
    db: &DatabaseConnection,
    tenant_id: Uuid,
    variant: PublicChannelInventoryVariantProjectionInput<'_>,
    requested_quantity: i32,
    public_channel_slug: Option<&str>,
    product: &crate::InventoryProductAvailabilityRuntime,
) -> CommerceResult<bool> {
    // The projection input is retained for source compatibility, not authority.
    // Its policy can be stale or supplied by an untrusted caller.
    check_current_variant_availability_for_public_channel(
        db,
        tenant_id,
        variant.variant_id,
        requested_quantity,
        public_channel_slug,
        product,
    )
    .await
}

pub(super) async fn check_current_variant_availability_for_public_channel(
    db: &DatabaseConnection,
    tenant_id: Uuid,
    variant_id: Uuid,
    requested_quantity: i32,
    public_channel_slug: Option<&str>,
    product: &crate::InventoryProductAvailabilityRuntime,
) -> CommerceResult<bool> {
    if tenant_id.is_nil() {
        return Err(CommerceError::Validation(
            "tenant_id cannot be nil".to_string(),
        ));
    }
    if variant_id.is_nil() {
        return Err(CommerceError::Validation(
            "variant_id cannot be nil".to_string(),
        ));
    }
    // Validate quantity before any lookup, regardless of the saved policy.
    check_public_channel_inventory_request("deny", requested_quantity)?;
    let context =
        super::inventory::availability_context(tenant_id, variant_id, public_channel_slug);
    let variant = product
        .read(&context, variant_id)
        .await
        .map_err(|error| super::inventory::product_availability_error(variant_id, error))?;
    if check_public_channel_inventory_request(&variant.inventory_policy, requested_quantity)? {
        return Ok(true);
    }

    let stock =
        load_stock_for_verified_skus(db, tenant_id, &[variant_id], public_channel_slug).await?;
    Ok(stock.get(&variant_id).copied().unwrap_or(0) >= requested_quantity)
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct PublicChannelInventoryVariantProjectionInput<'a> {
    pub variant_id: Uuid,
    pub inventory_policy: &'a str,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct PublicChannelInventoryProjection {
    pub available_quantity: i32,
    pub in_stock: bool,
}

pub fn public_channel_inventory_projection(
    available_quantity: i32,
    inventory_policy: &str,
) -> PublicChannelInventoryProjection {
    PublicChannelInventoryProjection {
        available_quantity,
        in_stock: available_quantity > 0
            || super::inventory_policy_allows_backorder(inventory_policy),
    }
}

pub async fn load_inventory_projection_by_variant_for_public_channel(
    db: &DatabaseConnection,
    tenant_id: Uuid,
    variants: &[PublicChannelInventoryVariantProjectionInput<'_>],
    public_channel_slug: Option<&str>,
    product: &crate::InventoryProductAvailabilityRuntime,
) -> Result<HashMap<Uuid, PublicChannelInventoryProjection>, sea_orm::DbErr> {
    let variant_ids = variants
        .iter()
        .map(|variant| variant.variant_id)
        .collect::<Vec<_>>();
    let available_by_variant = load_available_inventory_by_variant_for_public_channel(
        db,
        tenant_id,
        &variant_ids,
        public_channel_slug,
        product,
    )
    .await?;

    Ok(public_channel_inventory_projection_map(
        variants,
        &available_by_variant,
    ))
}

fn public_channel_inventory_projection_map(
    variants: &[PublicChannelInventoryVariantProjectionInput<'_>],
    available_by_variant: &HashMap<Uuid, i32>,
) -> HashMap<Uuid, PublicChannelInventoryProjection> {
    variants
        .iter()
        .map(|variant| {
            let available_quantity = available_by_variant
                .get(&variant.variant_id)
                .copied()
                .unwrap_or(0);
            (
                variant.variant_id,
                public_channel_inventory_projection(available_quantity, variant.inventory_policy),
            )
        })
        .collect()
}

pub async fn load_available_inventory_by_variant_for_public_channel<
    C: AsInventoryProjectionConnection,
>(
    db: &C,
    tenant_id: Uuid,
    variant_ids: &[Uuid],
    public_channel_slug: Option<&str>,
    product: &crate::InventoryProductAvailabilityRuntime,
) -> Result<HashMap<Uuid, i32>, sea_orm::DbErr> {
    if tenant_id.is_nil() {
        return Err(sea_orm::DbErr::Custom("tenant_id cannot be nil".into()));
    }
    if variant_ids.iter().any(Uuid::is_nil) {
        return Err(sea_orm::DbErr::Custom("variant_id cannot be nil".into()));
    }
    crate::product_inventory_port::read_product_scoped_quantities(
        product,
        db.as_inventory_projection_connection(),
        tenant_id,
        variant_ids,
        crate::product_inventory_port::StockProjectionScope::PublicChannel(public_channel_slug),
    )
    .await
}

/// Called only after the selected Product authority has proved every SKU.
pub(crate) async fn load_stock_for_verified_skus<C: ConnectionTrait>(
    db: &C,
    tenant_id: Uuid,
    variant_ids: &[Uuid],
    public_channel_slug: Option<&str>,
) -> Result<HashMap<Uuid, i32>, sea_orm::DbErr> {
    let item_to_variant = super::quantity::load_projection_item_bindings(db, variant_ids).await?;
    let levels = super::quantity::load_projection_levels(db, &item_to_variant).await?;
    if levels.is_empty() {
        return super::quantity::available_by_variant(&item_to_variant, std::iter::empty());
    }

    let location_ids = levels
        .iter()
        .map(|level| level.location_id)
        .collect::<BTreeSet<_>>();
    let locations = load_tenant_locations(db, tenant_id, &location_ids).await?;
    let visible_location_ids = locations
        .into_iter()
        .filter_map(|(location_id, location)| {
            (location.deleted_at.is_none()
                && is_metadata_visible_for_public_channel(&location.metadata, public_channel_slug))
            .then_some(location_id)
        })
        .collect::<HashSet<_>>();

    super::quantity::available_by_variant(
        &item_to_variant,
        levels
            .iter()
            .filter(|level| visible_location_ids.contains(&level.location_id)),
    )
}

pub async fn load_available_inventory_for_variant_in_public_channel(
    db: &DatabaseConnection,
    tenant_id: Uuid,
    variant_id: Uuid,
    public_channel_slug: Option<&str>,
    product: &crate::InventoryProductAvailabilityRuntime,
) -> Result<i32, sea_orm::DbErr> {
    if tenant_id.is_nil() {
        return Err(sea_orm::DbErr::Custom(
            "tenant_id cannot be nil".to_string(),
        ));
    }
    if variant_id.is_nil() {
        return Err(sea_orm::DbErr::Custom(
            "variant_id cannot be nil".to_string(),
        ));
    }
    Ok(load_available_inventory_by_variant_for_public_channel(
        db,
        tenant_id,
        &[variant_id],
        public_channel_slug,
        product,
    )
    .await?
    .get(&variant_id)
    .copied()
    .unwrap_or(0))
}

#[cfg(test)]
mod tests {
    use super::{
        PublicChannelInventoryVariantProjectionInput, TenantLocationProjection,
        check_public_channel_inventory_request, extract_allowed_channel_slugs,
        is_allowlist_visible_for_public_channel, is_metadata_visible_for_public_channel,
        load_available_inventory_by_variant_for_public_channel, normalize_public_channel_slug,
        public_channel_inventory_projection_map, validate_tenant_location_rows,
    };

    use chrono::Utc;
    use std::collections::{BTreeSet, HashMap};
    use uuid::Uuid;

    #[test]
    fn tenant_location_projection_requires_complete_same_tenant_bindings() {
        let tenant_id = Uuid::new_v4();
        let location_id = Uuid::new_v4();
        let expected = BTreeSet::from([location_id]);

        let foreign = TenantLocationProjection {
            id: location_id,
            tenant_id: Uuid::new_v4(),
            deleted_at: None,
            metadata: serde_json::json!({}),
        };
        assert!(validate_tenant_location_rows(tenant_id, &expected, vec![foreign]).is_err());
        assert!(validate_tenant_location_rows(tenant_id, &expected, Vec::new()).is_err());

        let archived = TenantLocationProjection {
            id: location_id,
            tenant_id,
            deleted_at: Some(Utc::now().into()),
            metadata: serde_json::json!({}),
        };
        let loaded = validate_tenant_location_rows(tenant_id, &expected, vec![archived])
            .expect("an archived same-tenant location remains valid admin identity");
        assert!(
            loaded
                .get(&location_id)
                .is_some_and(|location| location.deleted_at.is_some())
        );
    }

    #[test]
    fn normalize_public_channel_slug_trims_and_lowercases() {
        assert_eq!(
            normalize_public_channel_slug(Some(" Web-Store ")).as_deref(),
            Some("web-store")
        );
        assert_eq!(normalize_public_channel_slug(Some("   ")), None);
        assert_eq!(normalize_public_channel_slug(None), None);
    }

    #[test]
    fn extract_allowed_channel_slugs_normalizes_and_deduplicates() {
        let metadata = serde_json::json!({
            "channel_visibility": {
                "allowed_channel_slugs": [" Web ", "mobile", "web", "", null]
            }
        });

        assert_eq!(
            extract_allowed_channel_slugs(&metadata),
            vec!["mobile".to_string(), "web".to_string()]
        );
    }

    #[test]
    fn allowlist_visibility_requires_matching_public_channel() {
        let allowlist = vec!["web".to_string()];

        assert!(is_allowlist_visible_for_public_channel(
            &allowlist,
            Some("web")
        ));
        assert!(!is_allowlist_visible_for_public_channel(
            &allowlist,
            Some("mobile")
        ));
        assert!(!is_allowlist_visible_for_public_channel(&allowlist, None));
    }

    #[test]
    fn empty_allowlist_is_visible_for_every_public_channel() {
        assert!(is_allowlist_visible_for_public_channel(&[], Some("web")));
        assert!(is_allowlist_visible_for_public_channel(&[], None));
    }

    #[test]
    fn metadata_visibility_uses_canonical_allowlist_and_normalized_request() {
        let metadata = serde_json::json!({
            "channel_visibility": {
                "allowed_channel_slugs": ["web"]
            }
        });

        assert!(is_metadata_visible_for_public_channel(
            &metadata,
            Some(" web ")
        ));
        assert!(!is_metadata_visible_for_public_channel(
            &metadata,
            Some("mobile")
        ));
        assert!(!is_metadata_visible_for_public_channel(&metadata, None));
    }

    #[test]
    fn malformed_nonempty_channel_allowlists_fail_closed() {
        let invalid_values = serde_json::json!({
            "channel_visibility": { "allowed_channel_slugs": ["", 42, null] }
        });
        let noncanonical_values = serde_json::json!({
            "channel_visibility": { "allowed_channel_slugs": ["WEB"] }
        });
        let wrong_shape = serde_json::json!({
            "channel_visibility": { "allowed_channel_slugs": "web" }
        });
        let null_values = serde_json::json!({
            "channel_visibility": { "allowed_channel_slugs": null }
        });
        let valid_values = serde_json::json!({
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
            &serde_json::json!({ "channel_visibility": { "allowed_channel_slugs": [] } }),
            None,
        ));
        assert!(is_metadata_visible_for_public_channel(
            &serde_json::json!({}),
            Some("web")
        ));
    }

    #[test]
    fn malformed_channel_settings_cannot_admit_stock_by_partial_match() {
        for metadata in [
            serde_json::json!(null),
            serde_json::json!([]),
            serde_json::json!({"channel_visibility": null}),
            serde_json::json!({"channel_visibility": "web"}),
            serde_json::json!({"channel_visibility": {"allowed_channel_slugs": ["web", null]}}),
            serde_json::json!({"channel_visibility": {"allowed_channel_slugs": ["web", "WEB"]}}),
            serde_json::json!({"channel_visibility": {"allowed_channel_slugs": ["web", "web"]}}),
            serde_json::json!({"channel_visibility": {"allowed_channel_slugs": ["web", ""]}}),
            serde_json::json!({"channel_visibility": {"allowed_channel_slugs": ["web", "bad\0slug"]}}),
        ] {
            for channel in [None, Some("web"), Some("mobile")] {
                assert!(
                    !is_metadata_visible_for_public_channel(&metadata, channel),
                    "invalid metadata admitted: {metadata:?}, {channel:?}"
                );
            }
        }
        for metadata in [
            serde_json::json!({}),
            serde_json::json!({"channel_visibility": {}}),
            serde_json::json!({"channel_visibility": {"allowed_channel_slugs": []}}),
        ] {
            assert!(is_metadata_visible_for_public_channel(&metadata, None));
            assert!(is_metadata_visible_for_public_channel(
                &metadata,
                Some("web")
            ));
        }
        let restricted = serde_json::json!({
            "channel_visibility": {"allowed_channel_slugs": ["web", "mobile"]}
        });
        assert!(is_metadata_visible_for_public_channel(
            &restricted,
            Some(" WEB ")
        ));
        assert!(is_metadata_visible_for_public_channel(
            &restricted,
            Some("mobile")
        ));
        assert!(!is_metadata_visible_for_public_channel(&restricted, None));
        assert!(!is_metadata_visible_for_public_channel(
            &restricted,
            Some("other")
        ));
    }

    #[tokio::test]
    async fn public_channel_stock_reads_prove_tenant_variant_identity_before_inventory_lookup() {
        use sea_orm::{ConnectionTrait, Database, DatabaseBackend, Statement};

        let db = Database::connect("sqlite::memory:")
            .await
            .expect("connect tenant identity fixture");
        db.execute_raw(Statement::from_string(
            DatabaseBackend::Sqlite,
            "CREATE TABLE products (id TEXT PRIMARY KEY NOT NULL, tenant_id TEXT NOT NULL)",
        ))
        .await
        .expect("create Product identity table");
        db.execute_raw(Statement::from_string(
            DatabaseBackend::Sqlite,
            "CREATE TABLE product_variants (id TEXT PRIMARY KEY NOT NULL, tenant_id TEXT NOT NULL, product_id TEXT NOT NULL)",
        ))
        .await
        .expect("create ProductVariant identity table");
        let tenant_id = Uuid::new_v4();
        let foreign_tenant_id = Uuid::new_v4();
        let foreign_product_id = Uuid::new_v4();
        let foreign_variant_id = Uuid::new_v4();
        db.execute_raw(Statement::from_sql_and_values(
            DatabaseBackend::Sqlite,
            "INSERT INTO products (id, tenant_id) VALUES (?, ?)",
            [foreign_product_id.into(), foreign_tenant_id.into()],
        ))
        .await
        .expect("insert foreign Product identity");
        db.execute_raw(Statement::from_sql_and_values(
            DatabaseBackend::Sqlite,
            "INSERT INTO product_variants (id, tenant_id, product_id) VALUES (?, ?, ?)",
            [
                foreign_variant_id.into(),
                tenant_id.into(),
                foreign_product_id.into(),
            ],
        ))
        .await
        .expect("insert tenant Variant with foreign parent");

        let error = load_available_inventory_by_variant_for_public_channel(
            &db,
            tenant_id,
            &[foreign_variant_id],
            Some("web"),
            &crate::InventoryProductAvailabilityRuntime::embedded_transaction(),
        )
        .await
        .expect_err("foreign Variant must fail before tenantless Inventory lookup");
        assert!(
            error
                .to_string()
                .contains("not all owned by the requested tenant")
        );

        let unscoped_error =
            crate::services::bootstrap::BootstrapService::load_available_quantities(
                &db,
                tenant_id,
                &[foreign_variant_id],
                &crate::InventoryProductAvailabilityRuntime::embedded_transaction(),
            )
            .await
            .expect_err("admin projection must prove the Variant parent tenant too");
        assert!(
            unscoped_error
                .to_string()
                .contains("not all owned by the requested tenant")
        );
    }

    #[test]
    fn public_channel_inventory_projection_map_defaults_missing_levels_and_keeps_policy_semantics()
    {
        let backorder_variant_id = Uuid::nil();
        let available_variant_id = Uuid::from_u128(1);
        let unavailable_variant_id = Uuid::from_u128(2);
        let variants = vec![
            PublicChannelInventoryVariantProjectionInput {
                variant_id: backorder_variant_id,
                inventory_policy: " CONTINUE ",
            },
            PublicChannelInventoryVariantProjectionInput {
                variant_id: available_variant_id,
                inventory_policy: "deny",
            },
            PublicChannelInventoryVariantProjectionInput {
                variant_id: unavailable_variant_id,
                inventory_policy: "deny",
            },
        ];
        let available_by_variant = HashMap::from([(available_variant_id, 3)]);

        let projections = public_channel_inventory_projection_map(&variants, &available_by_variant);

        assert_eq!(projections[&backorder_variant_id].available_quantity, 0);
        assert!(projections[&backorder_variant_id].in_stock);
        assert_eq!(projections[&available_variant_id].available_quantity, 3);
        assert!(projections[&available_variant_id].in_stock);
        assert_eq!(projections[&unavailable_variant_id].available_quantity, 0);
        assert!(!projections[&unavailable_variant_id].in_stock);
    }

    #[test]
    fn public_channel_inventory_request_rejects_negative_quantity() {
        let error = check_public_channel_inventory_request("continue", -1)
            .expect_err("negative quantities must fail before policy checks");

        assert!(
            error
                .to_string()
                .contains("requested inventory quantity must be non-negative")
        );
    }

    #[test]
    fn public_channel_inventory_request_skips_lookup_for_backorder_policy() {
        assert!(
            check_public_channel_inventory_request(" CONTINUE ", 0)
                .expect("backorderable request should be valid")
        );
        assert!(
            !check_public_channel_inventory_request("deny", 0)
                .expect("deny-policy zero request should still be valid")
        );
    }

    #[test]
    fn public_channel_inventory_projection_preserves_invariants() {
        let proj = super::public_channel_inventory_projection(5, "deny");
        assert_eq!(proj.available_quantity, 5);
        assert!(proj.in_stock);

        let out_of_stock = super::public_channel_inventory_projection(0, "deny");
        assert_eq!(out_of_stock.available_quantity, 0);
        assert!(!out_of_stock.in_stock);

        let backorder = super::public_channel_inventory_projection(0, "continue");
        assert_eq!(backorder.available_quantity, 0);
        assert!(backorder.in_stock);
    }
}
