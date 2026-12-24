use std::sync::Arc;

use rustok_api::{PortContext, PortErrorKind};
use rustok_core::events::TransactionalEventBus;
use rustok_marketplace_seller_ports::{
    MarketplaceSellerReadPort, MarketplaceSellerStatus, ReadMarketplaceSellerRequest,
};
use rustok_product_ports::{
    ProductVariantIdentityReadPort, ProductVariantPublicationReadPort,
    ProductVariantPublicationRequest, ProductVariantPublicationSnapshot,
    validate_variant_publication_response,
};
use sea_orm::{
    ColumnTrait, Condition, ConnectionTrait, DatabaseBackend, DatabaseConnection,
    DatabaseTransaction, EntityTrait, PaginatorTrait, QueryFilter, QueryOrder, QuerySelect,
};
use uuid::Uuid;

use crate::dto::{
    ListMarketplaceListingsInput, MarketplaceListingApprovalStatus,
    MarketplaceListingEligibilityProjection, MarketplaceListingEligibilityRequest,
    MarketplaceListingListResponse, MarketplaceListingResponse, MarketplaceListingStatus,
    MarketplaceListingTermsResponse,
};
use crate::entities::{listing, listing_terms};
use crate::error::{MarketplaceListingError, MarketplaceListingResult};

const MAX_LISTINGS_PER_PAGE: u64 = 100;
const MAX_ELIGIBILITY_LISTINGS: u64 = 128;

pub struct MarketplaceListingService {
    db: DatabaseConnection,
    event_bus: TransactionalEventBus,
    seller_reader: Arc<dyn MarketplaceSellerReadPort>,
    product_reader: Option<Arc<dyn ProductVariantIdentityReadPort>>,
    product_publication_reader: Option<Arc<dyn ProductVariantPublicationReadPort>>,
}

impl MarketplaceListingService {
    pub fn new(
        db: DatabaseConnection,
        event_bus: TransactionalEventBus,
        seller_reader: Arc<dyn MarketplaceSellerReadPort>,
        product_reader: Option<Arc<dyn ProductVariantIdentityReadPort>>,
    ) -> Self {
        Self {
            db,
            event_bus,
            seller_reader,
            product_reader,
            product_publication_reader: None,
        }
    }

    pub fn with_product_publication_reader(
        mut self,
        reader: Option<Arc<dyn ProductVariantPublicationReadPort>>,
    ) -> Self {
        self.product_publication_reader = reader;
        self
    }

    /// A current Product-owned editorial observation. Rebind the explicit
    /// Listing channel, not the operator's incidental administrative channel.
    /// Missing/withdrawn capability is not a negative owner observation.
    pub(crate) async fn observe_master_publication(
        &self,
        context: &PortContext,
        variant_id: Uuid,
        channel_slug: &str,
    ) -> MarketplaceListingResult<Option<ProductVariantPublicationSnapshot>> {
        let unavailable = || {
            MarketplaceListingError::ProductUnavailable(
                "product.variant_publication_unavailable".into(),
            )
        };
        let reader = self
            .product_publication_reader
            .as_deref()
            .ok_or_else(unavailable)?;
        let context = context.clone().with_channel(channel_slug);
        let request = ProductVariantPublicationRequest {
            variant_id,
            channel_slug: channel_slug.to_owned(),
        };
        rustok_product_ports::validate_variant_publication_request(&context, &request)
            .map_err(|_| unavailable())?;
        let observed = tokio::time::timeout(
            std::time::Duration::from_millis(context.deadline_ms.unwrap_or_default()),
            reader.read_variant_publication(context.clone(), request.clone()),
        )
        .await
        .map_err(|_| unavailable())?
        .map_err(|_| unavailable())?;
        if let Some(ref proof) = observed {
            validate_variant_publication_response(&context, &request, proof)
                .map_err(|_| unavailable())?;
        }
        Ok(observed)
    }

    pub fn database(&self) -> &DatabaseConnection {
        &self.db
    }

    pub(crate) fn event_bus(&self) -> &TransactionalEventBus {
        &self.event_bus
    }

    pub(crate) fn seller_reader(&self) -> &dyn MarketplaceSellerReadPort {
        self.seller_reader.as_ref()
    }

    pub(crate) fn product_reader(&self) -> Option<&dyn ProductVariantIdentityReadPort> {
        self.product_reader.as_deref()
    }

    pub async fn get_listing(
        &self,
        tenant_id: Uuid,
        listing_id: Uuid,
    ) -> MarketplaceListingResult<MarketplaceListingResponse> {
        if tenant_id.is_nil() || listing_id.is_nil() {
            return Err(MarketplaceListingError::Validation(
                "tenant_id and listing_id must not be nil".to_string(),
            ));
        }
        load_listing_response(&self.db, tenant_id, listing_id).await
    }

    pub async fn list_listings(
        &self,
        tenant_id: Uuid,
        input: ListMarketplaceListingsInput,
    ) -> MarketplaceListingResult<MarketplaceListingListResponse> {
        if tenant_id.is_nil() {
            return Err(MarketplaceListingError::Validation(
                "tenant_id must not be nil".to_string(),
            ));
        }
        if input.seller_id.is_some_and(|id| id.is_nil()) {
            return Err(MarketplaceListingError::Validation(
                "seller_id must not be nil".to_string(),
            ));
        }
        if input.master_variant_id.is_some_and(|id| id.is_nil()) {
            return Err(MarketplaceListingError::Validation(
                "master_variant_id must not be nil".to_string(),
            ));
        }
        let page = input.page.max(1);
        let per_page = input.per_page.clamp(1, MAX_LISTINGS_PER_PAGE);
        let mut query = listing::Entity::find().filter(listing::Column::TenantId.eq(tenant_id));
        if let Some(seller_id) = input.seller_id {
            query = query.filter(listing::Column::SellerId.eq(seller_id));
        }
        if let Some(variant_id) = input.master_variant_id {
            query = query.filter(listing::Column::MasterVariantId.eq(variant_id));
        }
        if let Some(market_slug) = normalize_optional_text(input.market_slug) {
            query = query.filter(listing::Column::MarketSlug.eq(market_slug));
        }
        if let Some(channel_slug) = normalize_optional_text(input.channel_slug) {
            query = query.filter(listing::Column::ChannelSlug.eq(channel_slug));
        }
        if let Some(status) = input.status {
            query = query.filter(listing::Column::Status.eq(status.as_str()));
        }
        if let Some(status) = input.approval_status {
            query = query.filter(listing::Column::ApprovalStatus.eq(status.as_str()));
        }
        if let Some(search) = normalize_optional_text(input.search) {
            query = query.filter(
                Condition::any()
                    .add(listing::Column::SellerSku.contains(search.as_str()))
                    .add(listing::Column::MarketSlug.contains(search.as_str()))
                    .add(listing::Column::ChannelSlug.contains(search.as_str())),
            );
        }
        let paginator = query
            .order_by_desc(listing::Column::UpdatedAt)
            .paginate(&self.db, per_page);
        let total = paginator.num_items().await?;
        let models = paginator.fetch_page(page.saturating_sub(1)).await?;
        let items = load_responses_for_models(&self.db, models).await?;
        Ok(MarketplaceListingListResponse { items, total })
    }

    pub async fn list_eligibility(
        &self,
        context: PortContext,
        request: MarketplaceListingEligibilityRequest,
    ) -> MarketplaceListingResult<Vec<MarketplaceListingEligibilityProjection>> {
        let tenant_id = parse_tenant_id(&context)?;
        if request.master_variant_id.is_nil() {
            return Err(MarketplaceListingError::Validation(
                "master_variant_id must not be nil".to_string(),
            ));
        }
        let market_slug = required_slug(request.market_slug, "market_slug")?;
        let channel_slug = required_slug(request.channel_slug, "channel_slug")?;
        let budget = context
            .deadline_ms
            .filter(|ms| (1..=30_000).contains(ms))
            .ok_or_else(|| {
                MarketplaceListingError::Validation(
                    "eligibility requires a bounded read deadline".into(),
                )
            })?;
        let deadline = tokio::time::Instant::now() + std::time::Duration::from_millis(budget);
        tokio::time::timeout_at(deadline, async {
            let models = listing::Entity::find()
                .filter(listing::Column::TenantId.eq(tenant_id))
                .filter(listing::Column::MasterVariantId.eq(request.master_variant_id))
                .filter(listing::Column::MarketSlug.eq(market_slug))
                .filter(listing::Column::ChannelSlug.eq(&channel_slug))
                .order_by_asc(listing::Column::SellerId)
                .order_by_asc(listing::Column::Id)
                .limit(MAX_ELIGIBILITY_LISTINGS + 1)
                .all(&self.db)
                .await?;
            if models.len() as u64 > MAX_ELIGIBILITY_LISTINGS {
                return Err(MarketplaceListingError::Validation(
                    "listing eligibility scope exceeds its complete read bound".into(),
                ));
            }
            let responses = load_responses_for_models(&self.db, models).await?;
            if responses.is_empty() {
                return Ok(Vec::new());
            }
            // Every offer in this request shares the exact SKU and Channel.
            // Ask the selected Product once, then check each retained parent.
            let observation = self
                .observe_master_publication(
                    &context.clone().with_deadline(
                        deadline.saturating_duration_since(tokio::time::Instant::now()),
                    ),
                    request.master_variant_id,
                    &channel_slug,
                )
                .await;
            let mut output = Vec::with_capacity(responses.len());
            for response in responses {
                let mut reasons = listing_reason_codes(&response);
                match &observation {
                    Ok(None) => reasons.push("master_variant_missing".into()),
                    Ok(Some(proof)) if proof.product_id != response.master_product_id => {
                        reasons.push("master_variant_parent_mismatch".into());
                    }
                    Ok(Some(proof)) if !proof.published_in_channel => {
                        reasons.push("master_product_not_published".into());
                    }
                    Ok(Some(_)) => {}
                    Err(_) => reasons.push("master_product_unavailable".into()),
                }
                match self
                    .seller_reader
                    .read_seller(
                        context.clone().with_deadline(
                            deadline.saturating_duration_since(tokio::time::Instant::now()),
                        ),
                        ReadMarketplaceSellerRequest {
                            seller_id: response.seller_id,
                        },
                    )
                    .await
                {
                    Ok(seller)
                        if seller.tenant_id != tenant_id || seller.id != response.seller_id =>
                    {
                        reasons.push("seller_unavailable".into());
                    }
                    Ok(seller) if seller.status == MarketplaceSellerStatus::Active => {}
                    Ok(_) => reasons.push("seller_not_active".into()),
                    Err(_) => reasons.push("seller_unavailable".into()),
                }
                output.push(MarketplaceListingEligibilityProjection {
                    eligible: reasons.is_empty(),
                    listing: response,
                    reason_codes: reasons,
                });
            }
            Ok(output)
        })
        .await
        .map_err(|_| {
            MarketplaceListingError::ProductUnavailable("listing.eligibility_timeout".into())
        })?
    }
}

pub(crate) async fn ensure_listing_identity_available<C: ConnectionTrait>(
    connection: &C,
    tenant_id: Uuid,
    seller_id: Uuid,
    variant_id: Uuid,
    market_slug: &str,
    channel_slug: &str,
    seller_sku: &str,
) -> MarketplaceListingResult<()> {
    if listing::Entity::find()
        .filter(listing::Column::TenantId.eq(tenant_id))
        .filter(listing::Column::SellerId.eq(seller_id))
        .filter(listing::Column::MasterVariantId.eq(variant_id))
        .filter(listing::Column::MarketSlug.eq(market_slug))
        .filter(listing::Column::ChannelSlug.eq(channel_slug))
        .one(connection)
        .await?
        .is_some()
    {
        return Err(MarketplaceListingError::DuplicateScope);
    }
    if listing::Entity::find()
        .filter(listing::Column::TenantId.eq(tenant_id))
        .filter(listing::Column::SellerId.eq(seller_id))
        .filter(listing::Column::SellerSku.eq(seller_sku))
        .one(connection)
        .await?
        .is_some()
    {
        return Err(MarketplaceListingError::DuplicateSellerSku(
            seller_sku.to_string(),
        ));
    }
    Ok(())
}

pub(crate) async fn find_listing<C: ConnectionTrait>(
    connection: &C,
    tenant_id: Uuid,
    listing_id: Uuid,
) -> MarketplaceListingResult<listing::Model> {
    if tenant_id.is_nil() || listing_id.is_nil() {
        return Err(MarketplaceListingError::Validation(
            "tenant_id and listing_id must not be nil".to_string(),
        ));
    }
    listing::Entity::find_by_id(listing_id)
        .filter(listing::Column::TenantId.eq(tenant_id))
        .one(connection)
        .await?
        .ok_or(MarketplaceListingError::ListingNotFound(listing_id))
}

/// Serialize owner-local lifecycle and term transitions on the Listing row.
/// The fresh command receipt has already inserted into this transaction;
/// SQLite therefore holds its write lock before this read. No Product/Seller
/// lock is manufactured for independent owners.
pub(crate) async fn find_listing_for_update(
    txn: &DatabaseTransaction,
    tenant_id: Uuid,
    listing_id: Uuid,
) -> MarketplaceListingResult<listing::Model> {
    if tenant_id.is_nil() || listing_id.is_nil() {
        return Err(MarketplaceListingError::Validation(
            "tenant_id and listing_id must not be nil".into(),
        ));
    }
    let query =
        listing::Entity::find_by_id(listing_id).filter(listing::Column::TenantId.eq(tenant_id));
    let query = match txn.get_database_backend() {
        DatabaseBackend::Postgres | DatabaseBackend::MySql => query.lock_exclusive(),
        DatabaseBackend::Sqlite => query,
        _ => {
            return Err(MarketplaceListingError::Validation(
                "listing lifecycle transaction backend unsupported".into(),
            ));
        }
    };
    query
        .one(txn)
        .await?
        .ok_or(MarketplaceListingError::ListingNotFound(listing_id))
}

pub(crate) async fn find_current_terms<C: ConnectionTrait>(
    connection: &C,
    tenant_id: Uuid,
    listing_id: Uuid,
    version: i32,
) -> MarketplaceListingResult<listing_terms::Model> {
    if tenant_id.is_nil() || listing_id.is_nil() || version <= 0 {
        return Err(MarketplaceListingError::Validation(
            "tenant_id and listing_id must not be nil and version must be positive".to_string(),
        ));
    }
    listing_terms::Entity::find()
        .filter(listing_terms::Column::TenantId.eq(tenant_id))
        .filter(listing_terms::Column::ListingId.eq(listing_id))
        .filter(listing_terms::Column::Version.eq(version))
        .one(connection)
        .await?
        .ok_or(MarketplaceListingError::TermsNotFound {
            listing_id,
            version,
        })
}

pub(crate) async fn load_listing_response<C: ConnectionTrait>(
    connection: &C,
    tenant_id: Uuid,
    listing_id: Uuid,
) -> MarketplaceListingResult<MarketplaceListingResponse> {
    let model = find_listing(connection, tenant_id, listing_id).await?;
    load_response_for_model(connection, model).await
}

pub(crate) async fn load_response_for_model<C: ConnectionTrait>(
    connection: &C,
    model: listing::Model,
) -> MarketplaceListingResult<MarketplaceListingResponse> {
    let terms = find_current_terms(
        connection,
        model.tenant_id,
        model.id,
        model.current_terms_version,
    )
    .await?;
    map_listing(model, terms)
}

pub(crate) async fn load_responses_for_models<C: ConnectionTrait>(
    connection: &C,
    models: Vec<listing::Model>,
) -> MarketplaceListingResult<Vec<MarketplaceListingResponse>> {
    if models.is_empty() {
        return Ok(Vec::new());
    }
    let tenant_id = models[0].tenant_id;
    let listing_ids: Vec<Uuid> = models.iter().map(|m| m.id).collect();

    let all_terms = listing_terms::Entity::find()
        .filter(listing_terms::Column::TenantId.eq(tenant_id))
        .filter(listing_terms::Column::ListingId.is_in(listing_ids))
        .all(connection)
        .await?;

    let mut terms_map: std::collections::HashMap<(Uuid, i32), listing_terms::Model> =
        std::collections::HashMap::with_capacity(all_terms.len());
    for term in all_terms {
        terms_map.insert((term.listing_id, term.version), term);
    }

    let mut responses = Vec::with_capacity(models.len());
    for model in models {
        let terms = terms_map
            .remove(&(model.id, model.current_terms_version))
            .ok_or(MarketplaceListingError::TermsNotFound {
                listing_id: model.id,
                version: model.current_terms_version,
            })?;
        responses.push(map_listing(model, terms)?);
    }
    Ok(responses)
}

pub(crate) fn map_listing(
    model: listing::Model,
    terms: listing_terms::Model,
) -> MarketplaceListingResult<MarketplaceListingResponse> {
    let status = MarketplaceListingStatus::parse(model.status.as_str()).ok_or_else(|| {
        MarketplaceListingError::Validation(format!(
            "unknown marketplace listing status `{}`",
            model.status
        ))
    })?;
    let approval_status = MarketplaceListingApprovalStatus::parse(model.approval_status.as_str())
        .ok_or_else(|| {
        MarketplaceListingError::Validation(format!(
            "unknown marketplace listing approval status `{}`",
            model.approval_status
        ))
    })?;
    Ok(MarketplaceListingResponse {
        id: model.id,
        tenant_id: model.tenant_id,
        seller_id: model.seller_id,
        master_product_id: model.master_product_id,
        master_variant_id: model.master_variant_id,
        seller_sku: model.seller_sku,
        market_slug: model.market_slug,
        channel_slug: model.channel_slug,
        status,
        approval_status,
        current_terms_version: model.current_terms_version,
        current_terms: MarketplaceListingTermsResponse {
            id: terms.id,
            listing_id: terms.listing_id,
            version: terms.version,
            pricing_reference: terms.pricing_reference,
            inventory_reference: terms.inventory_reference,
            fulfillment_profile_slug: terms.fulfillment_profile_slug,
            metadata: terms.metadata,
            created_at: terms.created_at,
        },
        metadata: model.metadata,
        published_at: model.published_at,
        approved_at: model.approved_at,
        created_at: model.created_at,
        updated_at: model.updated_at,
    })
}

pub(crate) fn listing_reason_codes_without_lifecycle(
    listing: &MarketplaceListingResponse,
) -> Vec<String> {
    let mut reasons = Vec::new();
    if listing.approval_status != MarketplaceListingApprovalStatus::Approved {
        reasons.push("listing_not_approved".to_string());
    }
    if listing.current_terms.pricing_reference.is_none() {
        reasons.push("pricing_reference_missing".to_string());
    }
    if listing.current_terms.inventory_reference.is_none() {
        reasons.push("inventory_reference_missing".to_string());
    }
    reasons
}

pub(crate) fn map_seller_port_error(error: rustok_api::PortError) -> MarketplaceListingError {
    match error.kind {
        PortErrorKind::Validation | PortErrorKind::NotFound | PortErrorKind::Conflict => {
            MarketplaceListingError::Validation(error.message)
        }
        _ => MarketplaceListingError::SellerUnavailable(error.code),
    }
}

pub(crate) fn map_product_port_error(error: rustok_api::PortError) -> MarketplaceListingError {
    match error.kind {
        PortErrorKind::Validation | PortErrorKind::NotFound | PortErrorKind::Conflict => {
            MarketplaceListingError::Validation(
                "master variant identity could not be verified".into(),
            )
        }
        _ => MarketplaceListingError::ProductUnavailable(
            "product.variant_identity_unavailable".into(),
        ),
    }
}

pub(crate) fn map_listing_insert_error(error: sea_orm::DbErr) -> MarketplaceListingError {
    if matches!(
        error.sql_err(),
        Some(sea_orm::SqlErr::UniqueConstraintViolation(_))
    ) {
        MarketplaceListingError::DuplicateScope
    } else {
        error.into()
    }
}

fn listing_reason_codes(listing: &MarketplaceListingResponse) -> Vec<String> {
    let mut reasons = listing_reason_codes_without_lifecycle(listing);
    if listing.status != MarketplaceListingStatus::Active {
        reasons.push("listing_not_active".to_string());
    }
    if listing.published_at.is_none() {
        reasons.push("listing_not_published".to_string());
    }
    reasons
}

fn parse_tenant_id(context: &PortContext) -> MarketplaceListingResult<Uuid> {
    let id = Uuid::parse_str(context.tenant_id.as_str()).map_err(|_| {
        MarketplaceListingError::Validation(
            "PortContext.tenant_id must be a UUID for marketplace listing ports".to_string(),
        )
    })?;
    if id.is_nil() {
        return Err(MarketplaceListingError::Validation(
            "PortContext.tenant_id must not be nil for marketplace listing ports".to_string(),
        ));
    }
    Ok(id)
}

fn required_slug(value: String, field: &str) -> MarketplaceListingResult<String> {
    let value = value.trim().to_ascii_lowercase().replace('_', "-");
    if value.is_empty()
        || value.starts_with('-')
        || value.ends_with('-')
        || value
            .chars()
            .any(|character| !(character.is_ascii_alphanumeric() || character == '-'))
    {
        return Err(MarketplaceListingError::Validation(format!(
            "{field} must contain lowercase ASCII letters, digits, or internal hyphens"
        )));
    }
    Ok(value)
}

fn normalize_optional_text(value: Option<String>) -> Option<String> {
    value.and_then(|value| {
        let value = value.trim();
        (!value.is_empty()).then(|| value.to_string())
    })
}
