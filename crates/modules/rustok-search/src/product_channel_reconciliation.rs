use sea_orm::{ConnectionTrait, DatabaseConnection, DbBackend, Statement};
use uuid::Uuid;

use rustok_core::{Error, Result};
use rustok_search_ports::embedded::SearchProjectionSource;

use crate::{
    projection_driver::SearchProjectionDriver,
    projector::{CORE_PRODUCT_SCOPE_SQL, LEGACY_CHANNEL_VISIBILITY_SQL},
};

pub const DEFAULT_PRODUCT_CHANNEL_REPAIR_TENANT_LIMIT: usize = 32;
const MAX_PRODUCT_CHANNEL_REPAIR_TENANT_LIMIT: usize = 256;

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct ProductChannelProjectionSweepReport {
    pub due_tenants: usize,
    pub rebuilt_tenants: usize,
}

/// Repairs legacy or incomplete Product documents from the registered owner source.
pub struct ProductChannelProjectionReconciler {
    db: DatabaseConnection,
    source: std::sync::Arc<dyn SearchProjectionSource>,
    driver: SearchProjectionDriver,
}

impl ProductChannelProjectionReconciler {
    pub fn new(
        db: DatabaseConnection,
        source: std::sync::Arc<dyn SearchProjectionSource>,
    ) -> Self {
        Self {
            driver: SearchProjectionDriver::new(db.clone(), source.clone()),
            db,
            source,
        }
    }

    pub fn supports_background_reconciliation(&self) -> bool {
        self.db.get_database_backend() == DbBackend::Postgres && self.source.is_available()
    }

    pub async fn sweep_due(
        &self,
        tenant_limit: usize,
    ) -> Result<ProductChannelProjectionSweepReport> {
        if !self.supports_background_reconciliation() {
            return Err(Error::External(
                "Product channel projection reconciliation requires an available Product owner source on PostgreSQL"
                    .to_string(),
            ));
        }

        let tenant_limit = tenant_limit.clamp(1, MAX_PRODUCT_CHANNEL_REPAIR_TENANT_LIMIT);
        let statement = Statement::from_sql_and_values(
            DbBackend::Postgres,
            format!(
                "SELECT DISTINCT sd.tenant_id FROM search_documents sd
                 WHERE {CORE_PRODUCT_SCOPE_SQL}
                    OR (
                        sd.source_module = 'commerce' AND sd.entity_type = 'product'
                        AND (
                            jsonb_typeof(sd.facets -> 'category_ids') IS DISTINCT FROM 'array'
                            OR jsonb_typeof(sd.facets -> 'attribute_values') IS DISTINCT FROM 'array'
                            OR jsonb_typeof(sd.payload -> 'variant_axes') IS DISTINCT FROM 'array'
                            OR jsonb_typeof(sd.payload -> 'variant_commerce') IS DISTINCT FROM 'array'
                            OR {LEGACY_CHANNEL_VISIBILITY_SQL}
                        )
                    )
                 ORDER BY sd.tenant_id LIMIT $1"
            ),
            vec![(tenant_limit as i64).into()],
        );
        let tenant_ids = self
            .db
            .query_all_raw(statement)
            .await
            .map_err(Error::Database)?
            .into_iter()
            .map(|row| {
                row.try_get::<Uuid>("", "tenant_id")
                    .map_err(Error::Database)
            })
            .collect::<Result<Vec<_>>>()?;

        let mut report = ProductChannelProjectionSweepReport {
            due_tenants: tenant_ids.len(),
            rebuilt_tenants: 0,
        };
        for tenant_id in tenant_ids {
            if tenant_id.is_nil() {
                continue;
            }
            self.driver.rebuild_tenant(tenant_id).await?;
            report.rebuilt_tenants += 1;
        }
        Ok(report)
    }
}

#[cfg(test)]
mod tests {
    use super::MAX_PRODUCT_CHANNEL_REPAIR_TENANT_LIMIT;

    #[test]
    fn tenant_batch_is_bounded() {
        assert_eq!(MAX_PRODUCT_CHANNEL_REPAIR_TENANT_LIMIT, 256);
    }
}
