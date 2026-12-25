//! Portable Tenant owner read contracts. No database or runtime dependencies.
use async_trait::async_trait;
use serde::{Deserialize, Serialize};
use std::sync::Arc;
use uuid::Uuid;

pub use rustok_api::{
    PortActor, PortCallPolicy, PortContext, PortError, PortErrorKind, TenantLocale,
};

/// Transport-neutral selector for tenant resolution/read consumers.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum TenantReadSelector {
    Id(Uuid),
    Slug(String),
    Domain(String),
}

/// Transport-neutral request for tenant read-projection consumers.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct TenantReadRequest {
    pub selector: TenantReadSelector,
    pub include_inactive: bool,
}

/// Transport-neutral tenant projection exposed by the tenant owner module.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct TenantReadProjection {
    pub id: Uuid,
    pub name: String,
    pub slug: String,
    pub domain: Option<String>,
    pub is_active: bool,
    pub default_locale: String,
    pub settings: serde_json::Value,
}

/// Transport-neutral owner boundary for tenant read projections.
#[async_trait]
pub trait TenantReadPort: Send + Sync {
    async fn read_tenant(
        &self,
        context: PortContext,
        request: TenantReadRequest,
    ) -> Result<TenantReadProjection, PortError>;

    async fn read_default_active_tenant(
        &self,
        context: PortContext,
    ) -> Result<TenantReadProjection, PortError>;
}

/// Installed Tenant owner factory for a selected native host connection type.
/// Consumers resolve the host binding and never construct an owner runtime.
/// The connection is supplied by the host, not the portable package.
pub struct TenantReadFactory<C>(pub fn(C) -> Arc<dyn TenantReadPort>);

// A function pointer is copyable even when its connection argument is not.
impl<C> Copy for TenantReadFactory<C> {}
impl<C> Clone for TenantReadFactory<C> {
    fn clone(&self) -> Self {
        *self
    }
}

/// One canonical tenant locale-policy entry.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct TenantLocalePolicyEntry {
    pub locale: TenantLocale,
    pub name: String,
    pub native_name: String,
    pub is_default: bool,
    pub is_enabled: bool,
    pub fallback_locale: Option<TenantLocale>,
}

/// Revisioned tenant-owned locale policy consumed by runtime and translation.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct TenantLocalePolicyProjection {
    pub tenant_id: Uuid,
    pub revision: i64,
    pub default_locale: TenantLocale,
    pub locales: Vec<TenantLocalePolicyEntry>,
}

/// Atomic replacement command for the locale-policy aggregate.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ReplaceTenantLocalePolicyRequest {
    pub expected_revision: i64,
    pub locales: Vec<TenantLocalePolicyEntry>,
}

/// Read-only locale policy shared with other modules.
#[async_trait]
pub trait TenantLocalePolicyPort: Send + Sync {
    async fn read_locale_policy(
        &self,
        context: PortContext,
    ) -> Result<TenantLocalePolicyProjection, PortError>;
}

/// Native owner projection on a caller-owned transaction. The caller must hold
/// the Tenant parent fence when locale admission must remain stable to commit.
#[async_trait]
pub trait TenantLocalePolicyTransactionPort<T: Sync>: Send + Sync {
    async fn read_on(
        &self,
        tx: &T,
        tenant_id: Uuid,
    ) -> Result<TenantLocalePolicyProjection, PortError>;
}
pub type SharedTenantLocalePolicyTransactionPort<T> = Arc<dyn TenantLocalePolicyTransactionPort<T>>;

/// Selected storefront tenant admission and revisioned locale authority.
/// The composition root binds both capabilities; an absent binding does not
/// authorize a consumer to recreate the Tenant owner.
#[derive(Clone)]
pub struct TenantStorefrontReadBinding {
    pub tenant: Arc<dyn TenantReadPort>,
    pub locales: Arc<dyn TenantLocalePolicyPort>,
}

impl TenantStorefrontReadBinding {
    pub fn new(tenant: Arc<dyn TenantReadPort>, locales: Arc<dyn TenantLocalePolicyPort>) -> Self {
        Self { tenant, locales }
    }
}
