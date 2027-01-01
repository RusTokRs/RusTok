//! Selected Tenant locale authority for Cart reads and localized writes.
use crate::{CartError, CartResult};
use rustok_tenant_ports::{SharedTenantLocalePolicyTransactionPort, TenantLocalePolicyProjection};
use sea_orm::{DatabaseTransaction, DbErr};
use uuid::Uuid;

pub type CartLocalePolicy = SharedTenantLocalePolicyTransactionPort<DatabaseTransaction>;

fn map_error(error: rustok_api::PortError) -> CartError {
    match error.kind {
        rustok_api::PortErrorKind::Validation | rustok_api::PortErrorKind::Forbidden => {
            CartError::Validation(error.message)
        }
        _ => CartError::Database(DbErr::Custom(error.code)),
    }
}

pub(crate) async fn selected_policy_on(
    selected: Option<&CartLocalePolicy>,
    tx: &DatabaseTransaction,
    tenant_id: Uuid,
    authoring: bool,
) -> CartResult<TenantLocalePolicyProjection> {
    let port = selected.ok_or_else(|| {
        CartError::Database(DbErr::Custom(
            "Selected Cart Tenant locale authority is unavailable".into(),
        ))
    })?;
    tokio::time::timeout(std::time::Duration::from_secs(5), async {
        if authoring {
            port.read_for_authoring_on(tx, tenant_id).await
        } else {
            port.read_on(tx, tenant_id).await
        }
    })
    .await
    .map_err(|_| {
        CartError::Database(DbErr::Custom(
            "Cart Tenant locale authority timed out".into(),
        ))
    })?
    .map_err(map_error)
}

pub(crate) async fn default_locale_on(
    selected: Option<&CartLocalePolicy>,
    tx: &DatabaseTransaction,
    tenant_id: Uuid,
) -> CartResult<String> {
    let policy = selected_policy_on(selected, tx, tenant_id, false)
        .await?
        .into_validated_policy(tenant_id)
        .map_err(map_error)?;
    Ok(policy.default_locale.as_str().to_owned())
}

/// A single admitted policy snapshot supplies both the exact authored locale
/// and the tenant default for response display; never reread after commit.
pub(crate) fn authoring_locale(
    policy: TenantLocalePolicyProjection,
    tenant_id: Uuid,
    requested: Option<&str>,
) -> CartResult<(String, String)> {
    let default = policy.default_locale.as_str().to_owned();
    let locale = match requested {
        Some(locale) => rustok_api::RuntimeLocale::new(locale)
            .map_err(|error| CartError::Validation(error.to_string()))?
            .as_str()
            .to_owned(),
        None => default.clone(),
    };
    policy
        .authoring_fallback_for(tenant_id, &locale)
        .map_err(map_error)?;
    Ok((locale, default))
}
