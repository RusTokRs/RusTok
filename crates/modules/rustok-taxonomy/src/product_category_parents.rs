use std::{
    collections::BTreeMap,
    time::{Duration, Instant},
};

use rustok_api::{PortContext, PortError};
use rustok_taxonomy_ports::{
    ProductCategoryParentsReadPort, authorize_product_category_parents_read,
    validate_product_category_parent_ids,
};
use sea_orm::{AccessMode, ConnectionTrait, DbBackend, IsolationLevel, TransactionTrait};
use uuid::Uuid;

use crate::{
    TaxonomyError, TaxonomyOwnerCategoryReader, TaxonomyService, term_names::is_lookup_timeout,
};

#[async_trait::async_trait]
impl ProductCategoryParentsReadPort for TaxonomyService {
    async fn read_product_category_parents(
        &self,
        context: PortContext,
        category_ids: Vec<Uuid>,
    ) -> Result<BTreeMap<Uuid, Option<Uuid>>, PortError> {
        authorize_product_category_parents_read(&context)?;
        validate_product_category_parent_ids(&category_ids)?;
        let tenant = Uuid::parse_str(&context.tenant_id)
            .ok()
            .filter(|id| !id.is_nil())
            .ok_or_else(|| {
                PortError::validation(
                    "taxonomy.tenant_id_invalid",
                    "Taxonomy tenant identity is invalid",
                )
            })?;
        if category_ids.is_empty() {
            return Ok(BTreeMap::new());
        }

        let pg = self.database().get_database_backend() == DbBackend::Postgres;
        let deadline = pg.then(|| {
            let budget = context.deadline_ms.unwrap_or_default().min(30_000);
            Instant::now() + Duration::from_millis(budget.saturating_sub((budget / 4).clamp(1, 25)))
        });
        let result = async {
            let tx = if pg {
                self.database()
                    .begin_with_config(
                        Some(IsolationLevel::RepeatableRead),
                        Some(AccessMode::ReadOnly),
                    )
                    .await?
            } else {
                self.database().begin().await?
            };
            let parents =
                TaxonomyOwnerCategoryReader::load_module_category_parents_in_strict_before(
                    &tx,
                    tenant,
                    "product",
                    &category_ids,
                    deadline,
                    true,
                )
                .await;
            match parents {
                Ok(parents) => {
                    tx.commit().await?;
                    Ok(parents)
                }
                Err(error) => {
                    tx.rollback().await?;
                    Err(error)
                }
            }
        }
        .await;
        result
            .map(|parents| parents.into_iter().collect())
            .map_err(|error| match error {
                TaxonomyError::Database(ref error) if is_lookup_timeout(error) => {
                    PortError::timeout(
                        "taxonomy.product_category_parents_sql_deadline",
                        "Taxonomy hierarchy SQL deadline elapsed",
                    )
                }
                TaxonomyError::Database(_) => PortError::unavailable(
                    "taxonomy.product_category_parents_unavailable",
                    "Taxonomy hierarchy is temporarily unavailable",
                ),
                TaxonomyError::Conflict(_) => PortError::conflict(
                    "taxonomy.product_category_parents_conflict",
                    "Taxonomy hierarchy is incomplete or inconsistent",
                ),
                _ => PortError::invariant_violation(
                    "taxonomy.product_category_parents_invariant",
                    "Taxonomy hierarchy could not be read safely",
                ),
            })
    }
}
