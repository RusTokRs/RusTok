//! Cart's selected Channel language authority, separate from storage scope.
use crate::{CartError, CartResult, entities};
use rustok_api::{PLATFORM_FALLBACK_LOCALE, PortActor, PortContext, RuntimeLocale};
use rustok_channel_ports::{
    CHANNEL_LOCALE_POLICY_READ_CLAIM, ChannelLocaleProjection,
    SharedChannelLocalePolicyTransactionPort,
};
use sea_orm::{DatabaseTransaction, DbErr};
use uuid::Uuid;

pub type CartLocalePolicy = SharedChannelLocalePolicyTransactionPort<DatabaseTransaction>;

fn map_error(error: rustok_api::PortError) -> CartError {
    match error.kind {
        rustok_api::PortErrorKind::Validation | rustok_api::PortErrorKind::Forbidden => {
            CartError::Validation(error.message)
        }
        _ => CartError::Database(DbErr::Custom(error.code)),
    }
}

pub(crate) async fn admit_namespace(tx: &DatabaseTransaction, tenant_id: Uuid) -> CartResult<()> {
    if !rustok_api::storage_namespace::lock_active_storage_namespace(tx, tenant_id).await? {
        return Err(CartError::Validation(
            "Active Cart storage namespace required".into(),
        ));
    }
    Ok(())
}

async fn selected_policy_on(
    selected: Option<&CartLocalePolicy>,
    tx: &DatabaseTransaction,
    tenant_id: Uuid,
    channel_id: Option<Uuid>,
    channel_slug: Option<&str>,
    authoring: bool,
) -> CartResult<Option<ChannelLocaleProjection>> {
    let Some(channel_id) = channel_id else {
        if channel_slug.is_some() {
            return Err(CartError::Validation(
                "Exact Cart Channel ID required".into(),
            ));
        }
        return Ok(None);
    };
    let port = selected.ok_or_else(|| {
        CartError::Database(DbErr::Custom(
            "Selected Cart Channel locale authority is unavailable".into(),
        ))
    })?;
    let mut context = PortContext::new(
        tenant_id.to_string(),
        PortActor::service("cart"),
        PLATFORM_FALLBACK_LOCALE,
        format!("cart-locale:{channel_id}"),
    )
    .with_deadline(std::time::Duration::from_secs(5))
    .with_claim(CHANNEL_LOCALE_POLICY_READ_CLAIM);
    if let Some(slug) = channel_slug {
        context = context.with_channel(slug);
    }
    let proof = tokio::time::timeout(std::time::Duration::from_secs(5), async {
        if authoring {
            port.read_for_authoring_in(tx, context, channel_id, channel_slug)
                .await
        } else {
            port.read_in(tx, context, channel_id, channel_slug).await
        }
    })
    .await
    .map_err(|_| {
        CartError::Database(DbErr::Custom(
            "Cart Channel locale authority timed out".into(),
        ))
    })?
    .map_err(map_error)?;
    proof
        .verify_scope(tenant_id, channel_id, channel_slug)
        .map_err(map_error)?;
    if authoring {
        proof
            .authoring_locale_for(tenant_id, channel_id, channel_slug, None)
            .map_err(map_error)?;
    }
    Ok(Some(proof))
}

pub(crate) async fn create_policy_on(
    selected: Option<&CartLocalePolicy>,
    tx: &DatabaseTransaction,
    tenant_id: Uuid,
    channel_id: Option<Uuid>,
    channel_slug: Option<&str>,
) -> CartResult<Option<ChannelLocaleProjection>> {
    admit_namespace(tx, tenant_id).await?;
    selected_policy_on(selected, tx, tenant_id, channel_id, channel_slug, true).await
}

/// Observe the scope before taking the Channel fence, and compare again after
/// acquiring the Cart lock. Namespace -> Channel -> Cart is the lock order.
pub(crate) async fn observe_authoring_policy(
    selected: Option<&CartLocalePolicy>,
    tx: &DatabaseTransaction,
    tenant_id: Uuid,
    cart_id: Uuid,
) -> CartResult<(entities::cart::Model, Option<ChannelLocaleProjection>)> {
    admit_namespace(tx, tenant_id).await?;
    let cart = crate::services::cart::helpers::load_cart_in_tx(tx, tenant_id, cart_id).await?;
    let policy = selected_policy_on(
        selected,
        tx,
        tenant_id,
        cart.channel_id,
        cart.channel_slug.as_deref(),
        true,
    )
    .await?;
    Ok((cart, policy))
}

pub(crate) fn verify_channel_binding(
    observed: &entities::cart::Model,
    locked: &entities::cart::Model,
) -> CartResult<()> {
    if observed.tenant_id != locked.tenant_id
        || observed.id != locked.id
        || observed.channel_id != locked.channel_id
        || observed.channel_slug != locked.channel_slug
    {
        return Err(CartError::PricingContextChanged);
    }
    Ok(())
}

fn display_fallback(policy: &ChannelLocaleProjection, preferred: Option<&RuntimeLocale>) -> String {
    let policy = &policy.configuration.policy;
    preferred
        .and_then(|locale| policy.fallbacks.get(locale))
        .unwrap_or(&policy.default_locale)
        .as_str()
        .to_owned()
}

pub(crate) async fn default_locale_on(
    selected: Option<&CartLocalePolicy>,
    tx: &DatabaseTransaction,
    cart: &entities::cart::Model,
) -> CartResult<String> {
    if cart.status != crate::services::cart::helpers::STATUS_ACTIVE {
        return Ok(cart
            .locale_code
            .clone()
            .unwrap_or_else(|| PLATFORM_FALLBACK_LOCALE.into()));
    }
    let proof = selected_policy_on(
        selected,
        tx,
        cart.tenant_id,
        cart.channel_id,
        cart.channel_slug.as_deref(),
        false,
    )
    .await?;
    let preferred = cart
        .locale_code
        .as_deref()
        .map(RuntimeLocale::new)
        .transpose()
        .map_err(|err| CartError::Validation(err.to_string()))?;
    Ok(proof
        .as_ref()
        .map(|policy| display_fallback(policy, preferred.as_ref()))
        .unwrap_or_else(|| PLATFORM_FALLBACK_LOCALE.into()))
}

/// Fresh channel-scoped Cart mutations must use the effective locale already
/// materialized into the pricing scope. Only empty Cart creation can select a
/// default here. Independent operations may use the neutral presentation seed.
pub(crate) fn authoring_locale(
    policy: Option<&ChannelLocaleProjection>,
    tenant_id: Uuid,
    channel_id: Option<Uuid>,
    channel_slug: Option<&str>,
    requested: Option<&str>,
    allow_channel_default: bool,
) -> CartResult<(String, String)> {
    let requested = requested
        .map(RuntimeLocale::new)
        .transpose()
        .map_err(|err| CartError::Validation(err.to_string()))?;
    if let Some(channel_id) = channel_id {
        if requested.is_none() && !allow_channel_default {
            return Err(CartError::Validation(
                "Select and price an effective Cart Channel locale before mutation".into(),
            ));
        }
        let proof = policy.ok_or_else(|| {
            CartError::Database(DbErr::Custom(
                "Cart Channel authoring proof unavailable".into(),
            ))
        })?;
        let locale = proof
            .authoring_locale_for(tenant_id, channel_id, channel_slug, requested.as_ref())
            .map_err(map_error)?;
        let fallback = display_fallback(proof, Some(&locale));
        Ok((locale.as_str().to_owned(), fallback))
    } else {
        let locale = requested
            .map(|locale| locale.as_str().to_owned())
            .unwrap_or_else(|| PLATFORM_FALLBACK_LOCALE.into());
        Ok((locale, PLATFORM_FALLBACK_LOCALE.into()))
    }
}
