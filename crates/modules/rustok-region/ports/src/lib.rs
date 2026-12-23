//! Public transport-neutral Region read contracts.
use async_trait::async_trait;
use chrono::{DateTime, Utc};
use rust_decimal::Decimal;
use rustok_api::{PortContext, PortError};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use utoipa::ToSchema;
use uuid::Uuid;

/// Transport-neutral selector for region read-projection consumers.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum RegionReadSelector {
    Id(Uuid),
    CountryCode(String),
}

/// Transport-neutral request for region read-projection consumers.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct RegionReadRequest {
    pub selector: RegionReadSelector,
    pub requested_locale: Option<String>,
    pub tenant_default_locale: Option<String>,
}

/// Transport-neutral request for region list consumers.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct RegionListRequest {
    pub requested_locale: Option<String>,
    pub tenant_default_locale: Option<String>,
}

/// Transport-neutral region projection exposed by the region owner module.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct RegionReadProjection {
    pub region: RegionResponse,
}

/// Transport-neutral owner boundary for region read projections.
#[async_trait]
pub trait RegionReadPort: Send + Sync {
    async fn read_region(
        &self,
        context: PortContext,
        request: RegionReadRequest,
    ) -> Result<Option<RegionReadProjection>, PortError>;

    async fn list_regions_for_tenant(
        &self,
        context: PortContext,
        request: RegionListRequest,
    ) -> Result<Vec<RegionReadProjection>, PortError>;
}

#[derive(Debug, Clone, Serialize, Deserialize, ToSchema)]
pub struct RegionResponse {
    pub id: Uuid,
    pub tenant_id: Uuid,
    pub name: String,
    pub currency_code: String,
    pub tax_provider_id: Option<String>,
    pub tax_rate: Decimal,
    pub tax_included: bool,
    pub country_tax_policies: Vec<RegionCountryTaxPolicyResponse>,
    pub countries: Vec<String>,
    pub metadata: Value,
    pub created_at: DateTime<Utc>,
    pub updated_at: DateTime<Utc>,
    pub requested_locale: Option<String>,
    pub effective_locale: Option<String>,
    pub available_locales: Vec<String>,
    pub translations: Vec<RegionTranslationResponse>,
}

#[derive(Debug, Clone, Serialize, Deserialize, ToSchema)]
pub struct RegionTranslationResponse {
    pub locale: String,
    pub name: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, ToSchema)]
pub struct RegionCountryTaxPolicyResponse {
    pub country_code: String,
    pub tax_rate: Decimal,
    pub tax_included: bool,
}

/// Region-owned tax configuration for an already selected cart region.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct RegionTaxPolicy {
    pub provider_id: Option<String>,
    pub channel_provider_id: Option<String>,
    pub tax_rate: Decimal,
    pub tax_included: bool,
    pub country_rules: Vec<RegionCountryTaxPolicyResponse>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct RegionTaxPolicyReadRequest {
    pub region_id: Uuid,
    pub channel_id: Option<Uuid>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct RegionTaxPolicyProjection {
    pub tenant_id: Uuid,
    pub region_id: Uuid,
    pub channel_id: Option<Uuid>,
    pub policy: RegionTaxPolicy,
}

/// Region's effective tax configuration for the selected region and channel.
/// Consumers which require a local write snapshot select a native transaction adapter.
#[async_trait]
pub trait RegionTaxPolicyReadPort: Send + Sync {
    async fn read_tax_policy(
        &self,
        context: PortContext,
        request: RegionTaxPolicyReadRequest,
    ) -> Result<Option<RegionTaxPolicyProjection>, PortError>;
}

/// Tenant-bound currency read from an already borrowed native snapshot.
/// The host supplies the transaction type; this package has no storage dependency.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RegionCurrencyProjection {
    pub tenant_id: Uuid,
    pub region_id: Uuid,
    pub currency_code: String,
}

pub type RegionCurrencyTransactionFuture<'a> = std::pin::Pin<
    Box<
        dyn std::future::Future<Output = Result<Option<RegionCurrencyProjection>, PortError>>
            + Send
            + 'a,
    >,
>;

/// The owner must read within the caller's transaction and must not end or replace it.
pub type RegionCurrencyTransactionRead<T> =
    for<'a> fn(&'a T, PortContext, Uuid) -> RegionCurrencyTransactionFuture<'a>;
