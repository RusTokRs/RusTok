use chrono::{DateTime, Utc};
use sea_orm::{
    ColumnTrait, ConnectionTrait, DatabaseBackend, DatabaseTransaction, EntityTrait, QueryFilter,
    QuerySelect, Statement,
};
use uuid::Uuid;

use rustok_channel_ports::{
    ChannelIdentity, ChannelReferenceConnection, ChannelReferenceReadError,
    ChannelReferenceReadPort, ChannelSelection, ChannelWriteReferenceError,
    ChannelWriteReferencePort,
};
use rustok_commerce_foundation::error::{CommerceError, CommerceResult};
use rustok_core::error::{ErrorKind, RichError};

use super::resolution::{self, ResolutionError};
use super::types::normalize_channel_slug;
use crate::entities;

/// Resolves both persisted channel aliases so transaction participants cannot
/// store an ID-only or slug-only scope that downstream projections cannot match.
pub(crate) async fn resolve_channel_scope_in_tx(
    owner: Option<&dyn ChannelWriteReferencePort<sea_orm::DatabaseTransaction, sea_orm::DbErr>>,
    txn: &DatabaseTransaction,
    tenant_id: Uuid,
    channel_id: Option<Uuid>,
    channel_slug: Option<&str>,
) -> CommerceResult<Option<(Uuid, String)>> {
    resolve_channel_identity_for_write(owner, txn, tenant_id, channel_id, channel_slug)
        .await
        .map(|channel| channel.map(|model| (model.id, model.slug)))
}

/// Resolve persisted aliases on the caller's storage view without taking a write lock.
pub(crate) async fn resolve_channel_identity(
    owner: Option<
        &dyn ChannelReferenceReadPort<
            sea_orm::DatabaseConnection,
            sea_orm::DatabaseTransaction,
            sea_orm::DbErr,
        >,
    >,
    conn: ChannelReferenceConnection<'_, sea_orm::DatabaseConnection, sea_orm::DatabaseTransaction>,
    tenant_id: Uuid,
    channel_id: Option<Uuid>,
    channel_slug: Option<&str>,
) -> CommerceResult<Option<ChannelIdentity>> {
    if tenant_id.is_nil() || channel_id.is_some_and(|id| id.is_nil()) {
        return Err(CommerceError::Validation(
            "Channel reference scope requires non-nil tenant and channel IDs".into(),
        ));
    }
    let slug = normalize_channel_slug(channel_slug);
    let selector = match (channel_id, slug.clone()) {
        (Some(id), Some(slug)) => ChannelSelection::IdAndSlug { id, slug },
        (Some(id), None) => ChannelSelection::Id(id),
        (None, Some(slug)) => ChannelSelection::Slug(slug),
        (None, None) => return Ok(None),
    };
    let owner = owner.ok_or_else(|| {
        RichError::new(
            ErrorKind::ExternalService,
            "Channel reference reader is unavailable",
        )
        .with_error_code("PRICING_CHANNEL_READ_REFERENCE_UNAVAILABLE")
    })?;
    let identity = owner
        .read_channel_reference(conn, tenant_id, selector)
        .await
        .map_err(|error| match error {
            ChannelReferenceReadError::InvalidReference(message) => {
                CommerceError::Validation(message)
            }
            ChannelReferenceReadError::Storage(error) => CommerceError::Database(error),
        })?;
    if !channel_identity_matches(&identity, channel_id, slug.as_deref()) {
        return Err(RichError::new(
            ErrorKind::Internal,
            "Channel reader returned an inconsistent identity",
        )
        .with_error_code("PRICING_CHANNEL_READ_REFERENCE_INVALID")
        .into());
    }
    Ok(Some(identity))
}

/// Keep the owner identity alive until the Pricing write commits.
pub(crate) async fn resolve_channel_identity_for_write(
    owner: Option<&dyn ChannelWriteReferencePort<sea_orm::DatabaseTransaction, sea_orm::DbErr>>,
    txn: &DatabaseTransaction,
    tenant_id: Uuid,
    channel_id: Option<Uuid>,
    channel_slug: Option<&str>,
) -> CommerceResult<Option<ChannelIdentity>> {
    if tenant_id.is_nil() || channel_id.is_some_and(|id| id.is_nil()) {
        return Err(CommerceError::Validation(
            "Channel write scope requires non-nil tenant and channel IDs".into(),
        ));
    }
    let slug = normalize_channel_slug(channel_slug);
    let selector = match (channel_id, slug.clone()) {
        (Some(id), Some(slug)) => ChannelSelection::IdAndSlug { id, slug },
        (Some(id), None) => ChannelSelection::Id(id),
        (None, Some(slug)) => ChannelSelection::Slug(slug),
        (None, None) => return Ok(None),
    };
    let owner = owner.ok_or_else(|| {
        RichError::new(
            ErrorKind::ExternalService,
            "Channel write reference is unavailable",
        )
        .with_error_code("PRICING_CHANNEL_WRITE_REFERENCE_UNAVAILABLE")
    })?;
    let identity = owner
        .lock_channel_reference(txn, tenant_id, selector)
        .await
        .map_err(|error| match error {
            ChannelWriteReferenceError::InvalidReference(message) => {
                CommerceError::Validation(message)
            }
            ChannelWriteReferenceError::RetryTransaction(message) => {
                RichError::new(ErrorKind::Conflict, message)
                    .with_error_code("PRICING_CHANNEL_WRITE_CONFLICT")
                    .into()
            }
            ChannelWriteReferenceError::Storage(error) => CommerceError::Database(error),
        })?;
    if !channel_identity_matches(&identity, channel_id, slug.as_deref()) {
        return Err(RichError::new(
            ErrorKind::Internal,
            "Channel write reference returned an inconsistent identity",
        )
        .with_error_code("PRICING_CHANNEL_WRITE_REFERENCE_INVALID")
        .into());
    }
    Ok(Some(identity))
}

fn channel_identity_matches(
    identity: &ChannelIdentity,
    channel_id: Option<Uuid>,
    channel_slug: Option<&str>,
) -> bool {
    !identity.id.is_nil()
        && channel_id.is_none_or(|id| id == identity.id)
        && normalize_channel_slug(Some(&identity.slug))
            .is_some_and(|actual| channel_slug.is_none_or(|expected| expected == actual))
}

pub(crate) async fn validate_channel_scope_in_tx(
    owner: Option<&dyn ChannelWriteReferencePort<sea_orm::DatabaseTransaction, sea_orm::DbErr>>,
    txn: &DatabaseTransaction,
    tenant_id: Uuid,
    channel_id: Option<Uuid>,
    channel_slug: Option<&str>,
) -> CommerceResult<()> {
    resolve_channel_identity_for_write(owner, txn, tenant_id, channel_id, channel_slug)
        .await
        .map(|_| ())
}

pub(crate) async fn load_variant_for_update_in_tx(
    owner: Option<&crate::NativeProductVariantPricingReferencePort>,
    txn: &DatabaseTransaction,
    tenant_id: Uuid,
    variant_id: Uuid,
) -> CommerceResult<Uuid> {
    if tenant_id.is_nil() || variant_id.is_nil() {
        return Err(CommerceError::Validation(
            "tenant_id and variant_id must not be nil UUIDs".to_string(),
        ));
    }
    let owner = owner.ok_or_else(product_reference_unavailable)?;
    let reference = owner
        .lock_variant_for_pricing_in_tx(txn, tenant_id, variant_id)
        .await?
        .ok_or(CommerceError::VariantNotFound(variant_id))?;
    validate_pricing_variant_reference(&reference, tenant_id, variant_id)?;
    Ok(reference.product_id)
}

#[allow(clippy::result_large_err)]
pub(crate) fn validate_pricing_variant_reference(
    reference: &rustok_product_ports::ProductVariantParentReference,
    tenant_id: Uuid,
    variant_id: Uuid,
) -> CommerceResult<()> {
    if reference.tenant_id != tenant_id
        || reference.variant_id != variant_id
        || reference.product_id.is_nil()
    {
        return Err(RichError::new(
            ErrorKind::Internal,
            "Product pricing reference returned an inconsistent identity",
        )
        .with_error_code("PRICING_PRODUCT_REFERENCE_INVALID")
        .into());
    }
    Ok(())
}

pub(crate) fn product_reference_unavailable() -> CommerceError {
    RichError::new(
        ErrorKind::ExternalService,
        "Selected Product pricing reference is unavailable",
    )
    .with_error_code("PRICING_PRODUCT_REFERENCE_UNAVAILABLE")
    .into()
}

pub(crate) async fn resolve_active_price_list(
    db: &impl ConnectionTrait,
    tenant_id: Uuid,
    price_list_id: Uuid,
) -> CommerceResult<entities::price_list::Model> {
    if tenant_id.is_nil() || price_list_id.is_nil() {
        return Err(CommerceError::Validation(
            "tenant_id and price_list_id must not be nil UUIDs".to_string(),
        ));
    }
    let price_list = entities::price_list::Entity::find_by_id(price_list_id)
        .filter(entities::price_list::Column::TenantId.eq(tenant_id))
        .one(db)
        .await?
        .ok_or_else(|| CommerceError::Validation("price_list_id was not found".to_string()))?;

    validate_active_price_list(&price_list)?;
    Ok(price_list)
}

pub(crate) async fn resolve_active_price_list_tx(
    txn: &DatabaseTransaction,
    tenant_id: Uuid,
    price_list_id: Uuid,
) -> CommerceResult<entities::price_list::Model> {
    if tenant_id.is_nil() || price_list_id.is_nil() {
        return Err(CommerceError::Validation(
            "tenant_id and price_list_id must not be nil UUIDs".to_string(),
        ));
    }
    let query = entities::price_list::Entity::find_by_id(price_list_id)
        .filter(entities::price_list::Column::TenantId.eq(tenant_id));
    let price_list = match txn.get_database_backend() {
        DatabaseBackend::Postgres | DatabaseBackend::MySql => {
            query.lock_exclusive().one(txn).await?
        }
        DatabaseBackend::Sqlite => {
            let statement = Statement::from_sql_and_values(
                DatabaseBackend::Sqlite,
                "UPDATE price_lists SET updated_at = updated_at WHERE tenant_id = ?1 AND id = ?2",
                [tenant_id.into(), price_list_id.into()],
            );
            txn.execute_raw(statement).await?;
            query.one(txn).await?
        }
        _ => query.one(txn).await?,
    }
    .ok_or_else(|| CommerceError::Validation("price_list_id was not found".to_string()))?;

    validate_active_price_list(&price_list)?;
    Ok(price_list)
}

#[allow(clippy::result_large_err)]
pub(crate) fn validate_active_price_list(
    price_list: &entities::price_list::Model,
) -> CommerceResult<()> {
    validate_active_price_list_at(price_list, Utc::now()).map_err(ResolutionError::into_commerce)
}

#[allow(clippy::result_large_err)]
pub(crate) fn validate_active_price_list_at(
    price_list: &entities::price_list::Model,
    now: DateTime<Utc>,
) -> Result<(), ResolutionError> {
    if price_list.channel_id.is_some_and(|id| id.is_nil())
        || price_list
            .channel_slug
            .as_deref()
            .is_some_and(|slug| slug.trim().is_empty())
        || !matches!(price_list.r#type.as_str(), "sale" | "override")
        || price_list
            .starts_at
            .zip(price_list.ends_at)
            .is_some_and(|(start, end)| start >= end)
    {
        return Err(resolution::invalid_data(
            "Stored price-list scope, type or window is invalid",
        ));
    }
    if !price_list.status.eq_ignore_ascii_case("active") {
        return Err(CommerceError::Validation(
            "price_list_id must reference an active price list".to_string(),
        )
        .into());
    }

    if price_list
        .starts_at
        .as_ref()
        .is_some_and(|starts_at| *starts_at > now)
    {
        return Err(
            CommerceError::Validation("price_list_id is not active yet".to_string()).into(),
        );
    }
    if price_list
        .ends_at
        .as_ref()
        .is_some_and(|ends_at| *ends_at <= now)
    {
        return Err(
            CommerceError::Validation("price_list_id is already expired".to_string()).into(),
        );
    }

    Ok(())
}

#[allow(clippy::result_large_err)]
pub(crate) fn validate_or_inherit_price_list_scope(
    price_list: &entities::price_list::Model,
    channel_id: Option<Uuid>,
    channel_slug: Option<String>,
) -> CommerceResult<(Option<Uuid>, Option<String>)> {
    let channel_slug = normalize_channel_slug(channel_slug.as_deref());

    if channel_id.is_none() && channel_slug.is_none() {
        return Ok((price_list.channel_id, price_list.channel_slug.clone()));
    }

    if channel_id != price_list.channel_id
        || channel_slug.as_deref()
            != normalize_channel_slug(price_list.channel_slug.as_deref()).as_deref()
    {
        return Err(CommerceError::Validation(
            "price rows for a selected price_list_id must match the price list channel scope"
                .to_string(),
        ));
    }

    Ok((channel_id, channel_slug))
}

#[cfg(test)]
#[path = "write_reference_tests.rs"]
mod write_reference_tests;
