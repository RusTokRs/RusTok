use std::{collections::HashSet, sync::Arc, time::Duration};

use rustok_api::{
    PLATFORM_FALLBACK_LOCALE, PortActor, PortContext, PortError, PortErrorKind, TenantLocale,
};
use thiserror::Error;
use tracing::instrument;
use uuid::Uuid;

use rustok_region_ports::RegionResponse;
use rustok_region_ports::{RegionReadPort, RegionReadRequest, RegionReadSelector};
use rustok_tenant_ports::{
    TenantLocalePolicyPort, TenantReadPort, TenantReadRequest, TenantReadSelector,
    TenantStorefrontReadBinding,
};

use crate::dto::{ResolveStoreContextInput, StoreContextResponse};

const STORE_CONTEXT_PORT_TIMEOUT: Duration = Duration::from_secs(3);

/// An independently selected Region provider cannot prolong the consumer's wait.
pub(crate) async fn bounded_region_read<T>(
    read: impl std::future::Future<Output = Result<T, PortError>>,
) -> Result<T, PortError> {
    tokio::time::timeout(STORE_CONTEXT_PORT_TIMEOUT, read)
        .await
        .map_err(|_| {
            PortError::timeout(
                "commerce.region_read_deadline_exceeded",
                "Region read exceeded its deadline",
            )
        })?
}

async fn bounded_tenant_read<T>(
    read: impl std::future::Future<Output = Result<T, PortError>>,
) -> Result<T, PortError> {
    tokio::time::timeout(STORE_CONTEXT_PORT_TIMEOUT, read)
        .await
        .map_err(|_| {
            PortError::timeout(
                "commerce.tenant_read_deadline_exceeded",
                "Tenant read exceeded its deadline",
            )
        })?
}

pub type StoreContextResult<T> = Result<T, StoreContextError>;

#[derive(Debug, Error)]
pub enum StoreContextError {
    #[error("tenant {0} not found")]
    TenantNotFound(Uuid),
    #[error("validation failed: {0}")]
    Validation(String),
    #[error(
        "currency `{currency_code}` does not match region currency `{region_currency_code}` for region {region_id}"
    )]
    CurrencyRegionMismatch {
        currency_code: String,
        region_currency_code: String,
        region_id: Uuid,
    },
    #[error("tenant boundary `{code}` failed: {message}")]
    TenantBoundary {
        code: String,
        message: String,
        kind: PortErrorKind,
        retryable: bool,
    },
    #[error("region boundary `{code}` failed: {message}")]
    RegionBoundary {
        code: String,
        message: String,
        kind: PortErrorKind,
        retryable: bool,
    },
    #[error(transparent)]
    Database(#[from] sea_orm::DbErr),
}

pub struct StoreContextService {
    tenant_read: Option<TenantStorefrontReadBinding>,
    region_read_port: Option<Arc<dyn RegionReadPort>>,
}

impl StoreContextService {
    pub fn new(
        tenant: TenantStorefrontReadBinding,
        region_read_port: Arc<dyn RegionReadPort>,
    ) -> Self {
        Self::with_selected_ports(Some(tenant), Some(region_read_port))
    }

    /// Only the composition root may choose a Tenant owner.
    pub fn with_selected_ports(
        tenant_read: Option<TenantStorefrontReadBinding>,
        region_read_port: Option<Arc<dyn RegionReadPort>>,
    ) -> Self {
        Self {
            tenant_read,
            region_read_port,
        }
    }

    pub fn with_ports(
        tenant_read_port: Arc<dyn TenantReadPort>,
        tenant_locale_policy_port: Arc<dyn TenantLocalePolicyPort>,
        region_read_port: Arc<dyn RegionReadPort>,
    ) -> Self {
        Self::new(
            TenantStorefrontReadBinding::new(tenant_read_port, tenant_locale_policy_port),
            region_read_port,
        )
    }

    pub fn from_host(host: &rustok_api::HostRuntimeContext) -> Self {
        Self::with_selected_ports(
            crate::graphql_runtime::selected_tenant_read_from_host(host),
            crate::graphql_runtime::selected_region_read_from_host(host),
        )
    }

    pub(crate) fn selected_tenant_read_binding(&self) -> Option<TenantStorefrontReadBinding> {
        self.tenant_read.clone()
    }

    pub(crate) fn selected_region_read_port(&self) -> Option<Arc<dyn RegionReadPort>> {
        self.region_read_port.clone()
    }

    /// Resolves the canonical tenant default locale through the tenant owner ports.
    pub async fn load_tenant_default_locale(&self, tenant_id: Uuid) -> StoreContextResult<String> {
        let (default_locale, _) = self.load_tenant_locale_context(tenant_id).await?;
        Ok(default_locale)
    }

    pub(crate) async fn resolve_cart_context(
        &self,
        tenant_id: Uuid,
        cart: &crate::dto::CartResponse,
        request_locale: &str,
    ) -> StoreContextResult<StoreContextResponse> {
        self.resolve_context(
            tenant_id,
            ResolveStoreContextInput {
                region_id: cart.region_id,
                country_code: cart.country_code.clone(),
                locale: cart
                    .locale_code
                    .clone()
                    .or_else(|| Some(request_locale.to_owned())),
                currency_code: Some(cart.currency_code.clone()),
            },
        )
        .await
    }

    #[instrument(skip(self, input), fields(tenant_id = %tenant_id))]
    pub async fn resolve_context(
        &self,
        tenant_id: Uuid,
        input: ResolveStoreContextInput,
    ) -> StoreContextResult<StoreContextResponse> {
        let (default_locale, available_locales) =
            self.load_tenant_locale_context(tenant_id).await?;

        let admitted_locale = input
            .locale
            .as_deref()
            .map(normalize_locale)
            .transpose()?
            .filter(|locale| available_locales.contains(locale));
        let locale = admitted_locale
            .clone()
            .unwrap_or_else(|| default_locale.clone());

        let region = self
            .resolve_region(
                tenant_id,
                &input,
                admitted_locale.as_deref(),
                &default_locale,
            )
            .await?;
        let currency_code = match (input.currency_code.as_deref(), region.as_ref()) {
            (Some(currency_code), Some(region)) => {
                let normalized = normalize_currency(currency_code)?;
                if normalized != region.currency_code {
                    return Err(StoreContextError::CurrencyRegionMismatch {
                        currency_code: normalized,
                        region_currency_code: region.currency_code.clone(),
                        region_id: region.id,
                    });
                }
                Some(normalized)
            }
            (Some(currency_code), None) => Some(normalize_currency(currency_code)?),
            (None, Some(region)) => Some(region.currency_code.clone()),
            (None, None) => None,
        };

        Ok(StoreContextResponse {
            region,
            locale,
            default_locale,
            available_locales,
            currency_code,
        })
    }

    async fn resolve_region(
        &self,
        tenant_id: Uuid,
        input: &ResolveStoreContextInput,
        admitted_locale: Option<&str>,
        tenant_default_locale: &str,
    ) -> StoreContextResult<Option<RegionResponse>> {
        let selector = if let Some(region_id) = input.region_id {
            RegionReadSelector::Id(region_id)
        } else if let Some(country_code) = input.country_code.as_deref() {
            RegionReadSelector::CountryCode(country_code.to_string())
        } else {
            return Ok(None);
        };
        let context = store_context_port_context(
            tenant_id,
            admitted_locale.unwrap_or(tenant_default_locale),
            "region",
        );
        let port = self.region_read_port.as_deref().ok_or_else(|| {
            map_region_port_error(PortError::unavailable(
                "commerce.storefront_region_provider_missing",
                "Storefront Region provider is unavailable",
            ))
        })?;
        let projection = bounded_region_read(port.read_region(
            context,
            RegionReadRequest {
                selector,
                requested_locale: admitted_locale.map(str::to_string),
                tenant_default_locale: Some(tenant_default_locale.to_string()),
            },
        ))
        .await
        .map_err(map_region_port_error)?;

        let region = projection.map(|projection| projection.region);
        if input.region_id.is_some() && region.is_none() {
            return Err(StoreContextError::Validation(
                "The requested region is unavailable".into(),
            ));
        }
        if let Some(region) = &region {
            if region.tenant_id != tenant_id || region.id.is_nil() {
                return Err(StoreContextError::RegionBoundary {
                    code: "commerce.region_projection_scope_mismatch".into(),
                    message: "Region owner returned an invalid tenant or region identity".into(),
                    kind: PortErrorKind::InvariantViolation,
                    retryable: false,
                });
            }
            if input.region_id.is_some_and(|id| region.id != id) {
                return Err(StoreContextError::Validation(
                    "Region owner returned another region".into(),
                ));
            }
            if let Some(country) = input.country_code.as_deref() {
                let country = country.trim().to_ascii_uppercase();
                if !region
                    .countries
                    .iter()
                    .any(|value| value.eq_ignore_ascii_case(&country))
                {
                    return Err(StoreContextError::Validation(
                        "Country is not part of the requested region".into(),
                    ));
                }
            }
        }
        Ok(region)
    }

    async fn load_tenant_locale_context(
        &self,
        tenant_id: Uuid,
    ) -> StoreContextResult<(String, Vec<String>)> {
        if tenant_id.is_nil() {
            return Err(StoreContextError::Validation(
                "Tenant ID must not be nil".into(),
            ));
        }
        let binding = self.tenant_read.as_ref().ok_or_else(|| {
            map_tenant_port_error(
                tenant_id,
                PortError::unavailable(
                    "commerce.storefront_tenant_provider_missing",
                    "Storefront Tenant provider is unavailable",
                ),
            )
        })?;
        let tenant = bounded_tenant_read(binding.tenant.read_tenant(
            store_context_port_context(tenant_id, PLATFORM_FALLBACK_LOCALE, "tenant"),
            TenantReadRequest {
                selector: TenantReadSelector::Id(tenant_id),
                include_inactive: false,
            },
        ))
        .await
        .map_err(|error| map_tenant_port_error(tenant_id, error))?;
        if tenant.id != tenant_id {
            return Err(StoreContextError::TenantBoundary {
                code: "tenant.read_identity_mismatch".to_string(),
                message: "tenant owner returned a different tenant".to_string(),
                kind: PortErrorKind::InvariantViolation,
                retryable: false,
            });
        }
        if !tenant.is_active {
            return Err(StoreContextError::TenantNotFound(tenant_id));
        }
        // The admission projection may predate a concurrent locale commit.
        // Its default is not authority for the revisioned policy response.
        let policy = bounded_tenant_read(binding.locales.read_locale_policy(
            store_context_port_context(tenant_id, PLATFORM_FALLBACK_LOCALE, "locale-policy"),
        ))
        .await
        .map_err(|error| map_tenant_port_error(tenant_id, error))?;
        if policy.tenant_id != tenant_id {
            return Err(StoreContextError::TenantBoundary {
                code: "tenant.locale_policy_identity_mismatch".to_string(),
                message: "tenant locale policy belongs to a different tenant".to_string(),
                kind: PortErrorKind::InvariantViolation,
                retryable: false,
            });
        }
        // Preserve the owner's legacy zero-revision projection with no rows,
        // but never manufacture an enabled default for a populated policy.
        if policy.revision == 0 && policy.locales.is_empty() {
            let default_locale = policy.default_locale.into_inner();
            return Ok((default_locale.clone(), vec![default_locale]));
        }
        let mut seen = HashSet::with_capacity(policy.locales.len());
        if policy
            .locales
            .iter()
            .any(|entry| !seen.insert(entry.locale.as_str()))
        {
            return Err(StoreContextError::TenantBoundary {
                code: "tenant.locale_policy_duplicate_locale".into(),
                message: "tenant locale policy contains a duplicate locale".into(),
                kind: PortErrorKind::InvariantViolation,
                retryable: false,
            });
        }
        let mut defaults = policy.locales.iter().filter(|locale| locale.is_default);
        if policy.revision < 0
            || !defaults
                .next()
                .is_some_and(|locale| locale.is_enabled && locale.locale == policy.default_locale)
            || defaults.next().is_some()
        {
            return Err(StoreContextError::TenantBoundary {
                code: "tenant.locale_policy_invalid_default".to_string(),
                message: "tenant locale policy has no unique enabled default".to_string(),
                kind: PortErrorKind::InvariantViolation,
                retryable: false,
            });
        }
        let default_locale = policy.default_locale.into_inner();
        let available_locales = policy
            .locales
            .into_iter()
            .filter(|locale| locale.is_enabled)
            .map(|locale| locale.locale.into_inner())
            .collect();

        Ok((default_locale, available_locales))
    }
}

fn store_context_port_context(tenant_id: Uuid, locale: &str, operation: &str) -> PortContext {
    PortContext::new(
        tenant_id.to_string(),
        PortActor::service("commerce.store-context"),
        locale,
        format!("store-context:{operation}:{tenant_id}"),
    )
    .with_deadline(STORE_CONTEXT_PORT_TIMEOUT)
}

fn map_tenant_port_error(tenant_id: Uuid, error: PortError) -> StoreContextError {
    if error.kind == PortErrorKind::NotFound {
        StoreContextError::TenantNotFound(tenant_id)
    } else {
        StoreContextError::TenantBoundary {
            code: error.code,
            message: error.message,
            kind: error.kind,
            retryable: error.retryable,
        }
    }
}

fn map_region_port_error(error: PortError) -> StoreContextError {
    StoreContextError::RegionBoundary {
        code: error.code,
        message: error.message,
        kind: error.kind,
        retryable: error.retryable,
    }
}

fn normalize_locale(value: &str) -> StoreContextResult<String> {
    TenantLocale::new(value)
        .map(TenantLocale::into_inner)
        .map_err(|error| StoreContextError::Validation(error.to_string()))
}

fn normalize_currency(value: &str) -> StoreContextResult<String> {
    let normalized = value.trim().to_ascii_uppercase();
    if normalized.len() == 3 {
        Ok(normalized)
    } else {
        Err(StoreContextError::Validation(
            "currency_code must be a 3-letter code".to_string(),
        ))
    }
}

/// Explicit compatibility composition for a native Commerce host. Product owns
/// both reference implementations; Inventory only receives the capabilities.
#[cfg(test)]
pub(crate) fn embedded_inventory_product_reference(
    db: &sea_orm::DatabaseConnection,
) -> rustok_inventory::InventoryProductAvailabilityRuntime {
    rustok_inventory::InventoryProductAvailabilityRuntime::from_native_ports(
        rustok_product::in_process_product_inventory_reference_ports(db),
    )
}

/// A co-located write participant must use the caller's transaction.
#[cfg(test)]
pub(crate) fn embedded_inventory_transaction_reference()
-> rustok_inventory::InventoryProductAvailabilityRuntime {
    rustok_inventory::InventoryProductAvailabilityRuntime::from_native_transaction(
        rustok_product::in_process_product_variant_inventory_transaction_port(),
    )
}

#[cfg(test)]
pub(crate) fn inventory_product_reference_from_catalog(
    runtime: &rustok_product::ProductCatalogReadRuntime,
) -> rustok_inventory::InventoryProductAvailabilityRuntime {
    rustok_inventory::InventoryProductAvailabilityRuntime::new(
        runtime.variant_inventory_reference_read_port(),
    )
    .with_native_reference(runtime.variant_inventory_transaction_port())
}
