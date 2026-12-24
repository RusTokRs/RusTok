//! Explicit server composition for the non-serving Pricing Index sweep.

use std::{collections::BTreeSet, sync::Arc, time::Duration};

use async_trait::async_trait;
use rustok_api::{Permission, PortActorKind, PortContext, PortError};
use rustok_auth::worker_context::{WorkerServiceContextRequest, WorkerServiceContextRuntime};
use rustok_core::{ModuleRegistry, events::TransactionalEventBus};
use rustok_distribution::pricing_index::{
    BASE_PRICE_SWEEP_WORKER, BasePriceSweepContexts, register_base_price_sweep_worker,
};
use rustok_modules::SharedModuleEffectivePolicyReader;
use rustok_pricing::{PricingService, STOREFRONT_CARD_PRICE_READ_CLAIM};
use rustok_product::{
    PRODUCT_VARIANT_REPLAY_READ_CLAIM, PostgresProductVariantReplay, ProductCatalogReadProfile,
    ProductCatalogReadRuntime, ProductVariantReplayPort,
};
use rustok_runtime::{HostRuntimeContext, ModuleWorkScheduler};
use uuid::Uuid;

use crate::error::{Error, Result};

const TENANTS_ENV: &str = "RUSTOK_PRICE_INDEX_SWEEP_TENANTS_JSON";

pub(super) fn configured_tenants() -> Result<Vec<Uuid>> {
    match std::env::var(TENANTS_ENV) {
        Ok(raw) => parse_tenants(&raw),
        Err(std::env::VarError::NotPresent) => Ok(Vec::new()),
        Err(_) => Err(configuration_error()),
    }
}

fn parse_tenants(raw: &str) -> Result<Vec<Uuid>> {
    if raw.len() > 16 * 1024 {
        return Err(configuration_error());
    }
    let tenants: Vec<Uuid> = serde_json::from_str(raw).map_err(|_| configuration_error())?;
    let unique: BTreeSet<_> = tenants.iter().copied().collect();
    if tenants.len() > 256 || unique.len() != tenants.len() || unique.contains(&Uuid::nil()) {
        return Err(configuration_error());
    }
    Ok(tenants)
}

fn configuration_error() -> Error {
    Error::BadRequest(format!(
        "{TENANTS_ENV} must be a bounded JSON array of unique non-nil tenant UUIDs"
    ))
}

fn missing_owner() -> Error {
    Error::Message("Pricing Index sweep requires the selected Product, Pricing, Index and worker Auth capabilities".to_owned())
}

pub(super) async fn register(
    host: &HostRuntimeContext,
    registry: &ModuleRegistry,
    scheduler: &ModuleWorkScheduler,
    tenants: Vec<Uuid>,
) -> Result<()> {
    if !["pricing", "product", "index"]
        .into_iter()
        .all(|module| registry.contains(module))
    {
        return Err(missing_owner());
    }
    let db = host.db_clone();
    let product = host
        .shared_get::<ProductCatalogReadRuntime>()
        .ok_or_else(missing_owner)?;
    let replay = match product.profile() {
        ProductCatalogReadProfile::EmbeddedNative => {
            Arc::new(PostgresProductVariantReplay::new(db.clone()))
                as Arc<dyn ProductVariantReplayPort>
        }
        ProductCatalogReadProfile::External => host
            .shared_get::<Arc<dyn ProductVariantReplayPort>>()
            .ok_or_else(missing_owner)?,
    };
    type Channel = rustok_pricing::PricingChannelRuntime;
    type Active = Arc<dyn rustok_channel_ports::ActiveChannelSelectionPort>;
    let channel = host
        .shared_get::<Option<Channel>>()
        .unwrap_or_else(|| host.shared_get::<Channel>());
    let selection = if matches!(host.shared_get::<Option<Active>>(), Some(None)) {
        None
    } else {
        channel.as_ref().and_then(Channel::active_selection)
    };
    let pricing = Arc::new(
        PricingService::new_with_product_catalog_read_runtime(
            db.clone(),
            host.shared_get::<TransactionalEventBus>()
                .ok_or_else(missing_owner)?,
            product,
        )
        .with_channel_runtime(channel)
        .with_channel_selection(selection),
    );
    let authority = Arc::new(ServerPriceSweepAuthority {
        contexts: host
            .shared_get::<WorkerServiceContextRuntime>()
            .ok_or_else(missing_owner)?,
        policy: host
            .shared_get::<SharedModuleEffectivePolicyReader>()
            .ok_or_else(missing_owner)?,
        pricing: pricing.clone(),
    });
    register_base_price_sweep_worker(
        scheduler,
        db,
        pricing,
        replay,
        authority,
        rustok_tenant::TenantService::new(host.db_clone()),
        tenants,
    )
    .await
    .map_err(|error| Error::Message(format!("Pricing Index sweep registration failed: {error}")))
}

struct ServerPriceSweepAuthority {
    contexts: WorkerServiceContextRuntime,
    policy: SharedModuleEffectivePolicyReader,
    pricing: Arc<PricingService>,
}

#[async_trait]
impl BasePriceSweepContexts for ServerPriceSweepAuthority {
    async fn current_contexts(
        &self,
        tenant: Uuid,
        correlation: Uuid,
        budget: Duration,
    ) -> std::result::Result<(PortContext, Vec<(PortContext, String)>), PortError> {
        let policy = self
            .policy
            .0
            .resolve(tenant)
            .await
            .map_err(|_| unavailable())?;
        if !["pricing", "product", "index"].into_iter().all(|module| {
            policy
                .decisions
                .iter()
                .any(|decision| decision.module_slug == module && decision.enabled)
        }) {
            return Err(forbidden());
        }
        let scopes = self
            .pricing
            .base_price_sweep_scopes(tenant)
            .await
            .map_err(|_| unavailable())?;
        let request =
            WorkerServiceContextRequest::new(tenant, BASE_PRICE_SWEEP_WORKER, correlation, budget)?;
        let context = delegate(self.contexts.current_context(request).await?, tenant)?;
        let scoped = scopes
            .into_iter()
            .map(|(slug, currency)| (context.clone().with_channel(slug), currency))
            .collect();
        Ok((context, scoped))
    }
}

fn delegate(mut context: PortContext, tenant: Uuid) -> std::result::Result<PortContext, PortError> {
    if tenant.is_nil()
        || Uuid::parse_str(&context.tenant_id).ok() != Some(tenant)
        || context.actor.kind != PortActorKind::Service
        || ![Permission::PRODUCTS_READ, Permission::MODULES_MANAGE]
            .into_iter()
            .all(|permission| {
                context
                    .claims
                    .iter()
                    .any(|claim| claim == &permission.to_string())
            })
    {
        return Err(forbidden());
    }
    for internal in [
        STOREFRONT_CARD_PRICE_READ_CLAIM,
        PRODUCT_VARIANT_REPLAY_READ_CLAIM,
    ] {
        if !context.claims.iter().any(|claim| claim == internal) {
            context.claims.push(internal.to_owned());
        }
    }
    Ok(context)
}

fn unavailable() -> PortError {
    PortError::unavailable(
        "pricing.index_sweep_unavailable",
        "current Pricing sweep configuration is unavailable",
    )
}

fn forbidden() -> PortError {
    PortError::forbidden(
        "pricing.index_sweep_forbidden",
        "the current tenant service needs products:read and modules:manage with Pricing and Index enabled",
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn tenant_allowlist_is_opt_in_and_strict() {
        let tenant = Uuid::from_u128(1);
        assert!(parse_tenants("[]").unwrap().is_empty());
        assert_eq!(
            parse_tenants(&serde_json::json!([tenant]).to_string()).unwrap(),
            [tenant]
        );
        assert!(parse_tenants(&serde_json::json!([tenant, tenant]).to_string()).is_err());
        assert!(parse_tenants(&serde_json::json!([Uuid::nil()]).to_string()).is_err());
    }

    #[test]
    fn only_current_tenant_service_with_both_permissions_gets_internal_claims() {
        let tenant = Uuid::from_u128(1);
        let base = PortContext::new(
            tenant.to_string(),
            rustok_api::PortActor::service("worker"),
            "und",
            "sweep",
        );
        assert!(delegate(base.clone(), tenant).is_err());
        let product = base.with_claim(Permission::PRODUCTS_READ.to_string());
        assert!(delegate(product.clone(), tenant).is_err());
        let service = product.with_claim(Permission::MODULES_MANAGE.to_string());
        assert!(delegate(service.clone(), Uuid::from_u128(2)).is_err());
        let mut human = service.clone();
        human.actor = rustok_api::PortActor::user("not-a-service");
        assert!(delegate(human, tenant).is_err());
        let scoped = delegate(service, tenant).unwrap();
        assert!(
            scoped
                .claims
                .iter()
                .any(|claim| claim == STOREFRONT_CARD_PRICE_READ_CLAIM)
        );
        assert!(
            scoped
                .claims
                .iter()
                .any(|claim| claim == PRODUCT_VARIANT_REPLAY_READ_CLAIM)
        );
    }
}
