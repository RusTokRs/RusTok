use crate::entities;
use sea_orm::{
    ColumnTrait, DatabaseTransaction, DbErr, EntityTrait, QueryFilter, QueryOrder, QuerySelect,
};
use tracing::instrument;
use uuid::Uuid;

use crate::domain::region::normalize_country_code;
use crate::dto::{RegionResponse, RegionTaxPolicy};
use crate::error::{RegionError, RegionResult};

use super::RegionService;
use super::repository::{load_region, load_regions_with_translations, load_tax_policy};

impl RegionService {
    /// Read only the tenant-owned region currency in the caller's snapshot.
    /// A missing ID and a foreign-tenant ID are indistinguishable.
    pub async fn read_currency_in_tx(
        tx: &DatabaseTransaction,
        tenant_id: Uuid,
        region_id: Uuid,
    ) -> Result<Option<String>, DbErr> {
        if tenant_id.is_nil() || region_id.is_nil() {
            return Ok(None);
        }
        entities::region::Entity::find_by_id(region_id)
            .filter(entities::region::Column::TenantId.eq(tenant_id))
            .select_only()
            .column(entities::region::Column::CurrencyCode)
            .into_tuple::<String>()
            .one(tx)
            .await
    }

    /// Read Region's tax configuration within the caller's local write transaction.
    ///
    /// The caller supplies the tenant and channel from the admitted cart. A
    /// missing region and a region outside that tenant both return `None`.
    /// The base rate and country rules are read in a single database statement.
    pub async fn read_tax_policy_in_tx(
        tx: &DatabaseTransaction,
        tenant_id: Uuid,
        region_id: Uuid,
        channel_id: Option<Uuid>,
    ) -> Result<Option<RegionTaxPolicy>, DbErr> {
        if tenant_id.is_nil() || region_id.is_nil() {
            return Ok(None);
        }
        let channel_id = channel_id.filter(|id| !id.is_nil());
        load_tax_policy(tx, tenant_id, region_id, channel_id).await
    }

    #[instrument(skip(self), fields(tenant_id = %tenant_id, region_id = %region_id))]
    pub async fn get_region(
        &self,
        tenant_id: Uuid,
        region_id: Uuid,
        requested_locale: Option<&str>,
        tenant_default_locale: Option<&str>,
    ) -> RegionResult<RegionResponse> {
        if tenant_id.is_nil() {
            return Err(RegionError::Validation(
                "tenant_id must not be nil".to_string(),
            ));
        }
        if region_id.is_nil() {
            return Err(RegionError::Validation(
                "region_id must not be nil".to_string(),
            ));
        }

        load_region(
            &self.db,
            tenant_id,
            region_id,
            requested_locale,
            tenant_default_locale,
        )
        .await
    }

    #[instrument(skip(self), fields(tenant_id = %tenant_id))]
    pub async fn list_regions(
        &self,
        tenant_id: Uuid,
        requested_locale: Option<&str>,
        tenant_default_locale: Option<&str>,
    ) -> RegionResult<Vec<RegionResponse>> {
        if tenant_id.is_nil() {
            return Err(RegionError::Validation(
                "tenant_id must not be nil".to_string(),
            ));
        }

        let rows = entities::region::Entity::find()
            .filter(entities::region::Column::TenantId.eq(tenant_id))
            .order_by_asc(entities::region::Column::CreatedAt)
            .all(&self.db)
            .await?;

        load_regions_with_translations(&self.db, rows, requested_locale, tenant_default_locale)
            .await
    }

    #[instrument(skip(self), fields(tenant_id = %tenant_id, country_code = %country_code))]
    pub async fn resolve_region_for_country(
        &self,
        tenant_id: Uuid,
        country_code: &str,
        requested_locale: Option<&str>,
        tenant_default_locale: Option<&str>,
    ) -> RegionResult<Option<RegionResponse>> {
        if tenant_id.is_nil() {
            return Err(RegionError::Validation(
                "tenant_id must not be nil".to_string(),
            ));
        }
        let normalized_country = normalize_country_code(country_code)?;
        let regions = self
            .list_regions(tenant_id, requested_locale, tenant_default_locale)
            .await?;
        Ok(regions.into_iter().find(|region| {
            region
                .countries
                .iter()
                .any(|country| country.eq_ignore_ascii_case(&normalized_country))
        }))
    }
}
