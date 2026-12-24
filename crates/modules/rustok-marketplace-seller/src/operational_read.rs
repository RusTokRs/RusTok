//! Narrow native operational read adapter without administrative prose.
use crate::{MarketplaceSellerService, MarketplaceSellerStatus, entities::seller};
use async_trait::async_trait;
use rustok_api::{PortActorKind, PortCallPolicy, PortContext, PortError};
pub use rustok_marketplace_seller_ports::{
    MarketplaceSellerOperationalReadPort, MarketplaceSellerOperationalState,
};
use sea_orm::{ColumnTrait, EntityTrait, QueryFilter, QuerySelect};
use uuid::Uuid;

#[async_trait]
impl MarketplaceSellerOperationalReadPort for MarketplaceSellerService {
    async fn read_seller_operational_state(
        &self,
        context: PortContext,
        seller_id: Uuid,
    ) -> Result<Option<MarketplaceSellerOperationalState>, PortError> {
        context.require_policy(PortCallPolicy::read())?;
        if context.actor.kind != PortActorKind::Service || context.actor.id.trim().is_empty() {
            return Err(PortError::forbidden(
                "marketplace_seller.operational_read_not_admitted",
                "An admitted service is required",
            ));
        }
        let invalid = || {
            PortError::validation(
                "marketplace_seller.operational_read_invalid",
                "Tenant or seller identity is invalid",
            )
        };
        let tenant_id = context.tenant_id.parse::<Uuid>().map_err(|_| invalid())?;
        if tenant_id.is_nil() || seller_id.is_nil() {
            return Err(invalid());
        }

        seller::Entity::find()
            .select_only()
            .column(seller::Column::Status)
            .filter(seller::Column::TenantId.eq(tenant_id))
            .filter(seller::Column::Id.eq(seller_id))
            .into_tuple::<String>()
            .one(self.database())
            .await
            .map_err(|_| {
                PortError::unavailable(
                    "marketplace_seller.operational_read_unavailable",
                    "Seller owner storage is unavailable",
                )
            })?
            .map(|status| {
                let status = MarketplaceSellerStatus::parse(&status).ok_or_else(|| {
                    PortError::invariant_violation(
                        "marketplace_seller.operational_state_invalid",
                        "Stored seller status is not recognized",
                    )
                })?;
                Ok(MarketplaceSellerOperationalState {
                    tenant_id,
                    seller_id,
                    status,
                })
            })
            .transpose()
    }
}
