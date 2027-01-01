use std::{sync::Arc, time::Duration};

use rustok_api::{
    PLATFORM_FALLBACK_LOCALE, PortActor, PortContext, PortError, PortErrorKind, RuntimeLocale,
};
use thiserror::Error;
use tracing::instrument;
use uuid::Uuid;

use rustok_channel_ports::{CHANNEL_LOCALE_POLICY_READ_CLAIM, SharedChannelLocalePolicyPort};
use rustok_region_ports::RegionResponse;
use rustok_region_ports::{RegionReadPort, RegionReadRequest, RegionReadSelector};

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

pub type StoreContextResult<T> = Result<T, StoreContextError>;

#[derive(Debug, Error)]
pub enum StoreContextError {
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
    #[error("channel boundary `{code}` failed: {message}")]
    ChannelBoundary {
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
    channel_locales: Option<SharedChannelLocalePolicyPort>,
    region_read_port: Option<Arc<dyn RegionReadPort>>,
}

impl StoreContextService {
    pub fn new(
        languages: SharedChannelLocalePolicyPort,
        region_read_port: Arc<dyn RegionReadPort>,
    ) -> Self {
        Self::with_selected_ports(Some(languages), Some(region_read_port))
    }

    /// Only the composition root selects the storefront language provider.
    pub fn with_selected_ports(
        channel_locales: Option<SharedChannelLocalePolicyPort>,
        region_read_port: Option<Arc<dyn RegionReadPort>>,
    ) -> Self {
        Self {
            channel_locales,
            region_read_port,
        }
    }

    pub fn from_host(host: &rustok_api::HostRuntimeContext) -> Self {
        Self::with_selected_ports(
            crate::graphql_runtime::channel_locales_from_host(host),
            crate::graphql_runtime::selected_region_read_from_host(host),
        )
    }

    /// Frozen Cart selection never uses the page's presentation preferences.
    pub(crate) async fn resolve_cart_context(
        &self,
        tenant_id: Uuid,
        cart: &crate::dto::CartResponse,
    ) -> StoreContextResult<StoreContextResponse> {
        if cart.tenant_id != tenant_id
            || cart.id.is_nil()
            || (cart.channel_id.is_some() && cart.locale_code.is_none())
        {
            return Err(StoreContextError::Validation(
                "Cart has no valid saved language scope".into(),
            ));
        }
        self.resolve_context(
            tenant_id,
            cart.channel_id,
            cart.channel_slug.as_deref(),
            ResolveStoreContextInput {
                region_id: cart.region_id,
                country_code: cart.country_code.clone(),
                locale: cart.locale_code.clone(),
                currency_code: Some(cart.currency_code.clone()),
            },
        )
        .await
    }

    #[instrument(skip(self, input), fields(tenant_id = %tenant_id))]
    pub async fn resolve_context(
        &self,
        tenant_id: Uuid,
        channel_id: Option<Uuid>,
        channel_slug: Option<&str>,
        input: ResolveStoreContextInput,
    ) -> StoreContextResult<StoreContextResponse> {
        self.resolve_context_observed(tenant_id, channel_id, channel_slug, input)
            .await
            .map(|(context, _)| context)
    }

    pub(crate) async fn resolve_cart_patch_context(
        &self,
        tenant_id: Uuid,
        cart: &crate::dto::CartResponse,
        input: ResolveStoreContextInput,
        reset: bool,
    ) -> StoreContextResult<(StoreContextResponse, Option<i64>)> {
        if cart.tenant_id != tenant_id
            || cart.id.is_nil()
            || (cart.channel_id.is_some() && input.locale.is_none() && !reset)
        {
            return Err(StoreContextError::Validation(
                "Cart has no valid saved language scope; explicitly select or reset language"
                    .into(),
            ));
        }
        self.resolve_context_observed(
            tenant_id,
            cart.channel_id,
            cart.channel_slug.as_deref(),
            input,
        )
        .await
    }

    /// A default reset carries the exact owner revision into the guarded
    /// Cart transaction. Explicit/prior effective locales are independently
    /// revalidated under that fence without drifting to a newer default.
    pub(crate) async fn resolve_context_observed(
        &self,
        tenant_id: Uuid,
        channel_id: Option<Uuid>,
        channel_slug: Option<&str>,
        input: ResolveStoreContextInput,
    ) -> StoreContextResult<(StoreContextResponse, Option<i64>)> {
        if tenant_id.is_nil()
            || channel_id.is_some_and(|id| id.is_nil())
            || (channel_id.is_none() && channel_slug.is_some())
        {
            return Err(StoreContextError::Validation(
                "Exact storefront storage and Channel scope required".into(),
            ));
        }
        let requested = input
            .locale
            .as_deref()
            .map(RuntimeLocale::new)
            .transpose()
            .map_err(|error| StoreContextError::Validation(error.to_string()))?;
        let (locale, default_locale, available_locales, revision) =
            if let Some(channel_id) = channel_id {
                let selected = self.channel_locales.as_deref().ok_or_else(|| {
                    map_channel_port_error(PortError::unavailable(
                        "commerce.storefront_channel_locale_provider_missing",
                        "Selected Channel locale authority is unavailable",
                    ))
                })?;
                let mut context = store_context_port_context(
                    tenant_id,
                    PLATFORM_FALLBACK_LOCALE,
                    "channel-locale-policy",
                )
                .with_claim(CHANNEL_LOCALE_POLICY_READ_CLAIM);
                if let Some(slug) = channel_slug {
                    context = context.with_channel(slug);
                }
                let proof = tokio::time::timeout(
                    STORE_CONTEXT_PORT_TIMEOUT,
                    selected.read_locale_policy(context, channel_id),
                )
                .await
                .map_err(|_| {
                    map_channel_port_error(PortError::timeout(
                        "commerce.channel_locale_deadline_exceeded",
                        "Channel locale policy exceeded its deadline",
                    ))
                })?
                .map_err(map_channel_port_error)?;
                let locale = proof
                    .authoring_locale_for(tenant_id, channel_id, channel_slug, requested.as_ref())
                    .map_err(|error| {
                        if error.kind == PortErrorKind::Validation {
                            StoreContextError::Validation(error.message)
                        } else {
                            map_channel_port_error(error)
                        }
                    })?;
                let policy = &proof.configuration.policy;
                let revision = requested.is_none().then_some(proof.configuration.revision);
                (
                    locale.as_str().to_owned(),
                    policy.default_locale.as_str().to_owned(),
                    policy
                        .locales
                        .iter()
                        .map(|locale| locale.as_str().to_owned())
                        .collect(),
                    revision,
                )
            } else {
                let locale = requested
                    .map(|locale| locale.as_str().to_owned())
                    .unwrap_or_else(|| PLATFORM_FALLBACK_LOCALE.to_owned());
                (locale.clone(), locale.clone(), vec![locale], None)
            };
        let region = self
            .resolve_region(
                tenant_id,
                &input,
                Some(&locale),
                if channel_id.is_some() {
                    &default_locale
                } else {
                    PLATFORM_FALLBACK_LOCALE
                },
            )
            .await?;
        let currency_code =
            Self::resolve_currency(input.currency_code.as_deref(), region.as_ref())?;
        Ok((
            StoreContextResponse {
                region,
                locale,
                default_locale,
                available_locales,
                currency_code,
            },
            revision,
        ))
    }

    fn resolve_currency(
        requested: Option<&str>,
        region: Option<&RegionResponse>,
    ) -> StoreContextResult<Option<String>> {
        let currency_code = match (requested, region) {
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
        Ok(currency_code)
    }

    /// The Cart owner has already admitted and persisted the exact language
    /// and pricing basis. Do not renegotiate it against a live publication
    /// policy, a request preference, or a Tenant default.
    pub(crate) async fn resolve_prepared_checkout_context(
        &self,
        tenant_id: Uuid,
        cart: &crate::dto::CartResponse,
    ) -> StoreContextResult<StoreContextResponse> {
        if cart.tenant_id != tenant_id || cart.id.is_nil() {
            return Err(StoreContextError::Validation(
                "Prepared Cart scope is invalid".into(),
            ));
        }
        if cart.channel_id.is_some() && cart.locale_code.is_none() {
            return Err(StoreContextError::Validation(
                "Prepared Channel Cart lacks its effective locale".into(),
            ));
        }
        let locale = cart
            .locale_code
            .as_deref()
            .map(rustok_api::RuntimeLocale::new)
            .transpose()
            .map_err(|error| StoreContextError::Validation(error.to_string()))?
            .map(|locale| locale.as_str().to_owned())
            .unwrap_or_else(|| PLATFORM_FALLBACK_LOCALE.to_owned());
        let input = ResolveStoreContextInput {
            region_id: cart.region_id,
            country_code: cart.country_code.clone(),
            locale: Some(locale.clone()),
            currency_code: Some(cart.currency_code.clone()),
        };
        let region = self
            .resolve_region(tenant_id, &input, Some(&locale), PLATFORM_FALLBACK_LOCALE)
            .await?;
        let currency_code =
            Self::resolve_currency(input.currency_code.as_deref(), region.as_ref())?;
        // Persist the existing wire/receipt shape. The completed operation
        // has exactly one admitted language, not a new live channel directory.
        Ok(StoreContextResponse {
            region,
            default_locale: locale.clone(),
            available_locales: vec![locale.clone()],
            locale,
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

fn map_channel_port_error(error: PortError) -> StoreContextError {
    StoreContextError::ChannelBoundary {
        code: error.code,
        message: error.message,
        kind: error.kind,
        retryable: error.retryable,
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
