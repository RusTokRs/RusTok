//! Non-serving MVCC evidence for the embedded PostgreSQL fixture only.
//! The observer never certifies remote ports or deployment readiness.

use std::time::Duration;

use rustok_api::{PortContext, PortError};
use rustok_core::{ModuleRuntimeExtensions, events::TransactionalEventBus};
use rustok_index::materialize_postgres_index_query_runtime;
use rustok_product::{ProductCatalogReadRuntime, StorefrontProductListQuery};
use sea_orm::{ConnectionTrait, DatabaseConnection, DbBackend, Statement};
use tokio::time::timeout;
use uuid::Uuid;

use super::storefront_projection::ProductStorefrontIndexCardDifference;
use super::storefront_shadow_executor::{
    ProductStorefrontIndexShadowExecution, ProductStorefrontIndexShadowExecutor,
};

const SNAPSHOT_SAMPLE_LIMIT: Duration = Duration::from_millis(250);

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum EmbeddedReadConsistency {
    StableVisibility,
    ConcurrentChange,
    Unavailable,
}

pub(super) struct EmbeddedStorefrontObservation {
    pub(super) consistency: EmbeddedReadConsistency,
    /// The owner result and diagnostics survive an inconclusive observation.
    pub(super) execution: ProductStorefrontIndexShadowExecution,
}

impl EmbeddedStorefrontObservation {
    /// None is not parity or a comparable discrepancy.
    pub(super) fn comparable_card_parity(
        &self,
    ) -> Option<Result<(), ProductStorefrontIndexCardDifference>> {
        use ProductStorefrontIndexCardDifference as Difference;
        if self.consistency != EmbeddedReadConsistency::StableVisibility {
            return None;
        }
        match self.execution.card_parity.as_ref()? {
            Err(
                Difference::PublicProjectionUnavailable
                | Difference::TagsUnavailable
                | Difference::DetailsUnavailable,
            ) => None,
            result => Some(*result),
        }
    }
}

/// Every SQL read in this evidence path is composed from the same PostgreSQL
/// connection; there are no injected remote Taxonomy/Pricing/Product ports.
/// No read transaction is kept open across phases and no snapshot is exported.
pub(super) struct EmbeddedStorefrontConsistencyEvidence {
    db: DatabaseConnection,
    executor: ProductStorefrontIndexShadowExecutor,
}

impl EmbeddedStorefrontConsistencyEvidence {
    pub(super) fn new(
        extensions: &mut ModuleRuntimeExtensions,
        db: DatabaseConnection,
    ) -> Result<Self, Box<dyn std::error::Error + Send + Sync>> {
        if db.get_database_backend() != DbBackend::Postgres {
            return Err("embedded Storefront consistency evidence requires PostgreSQL".into());
        }
        let index = materialize_postgres_index_query_runtime(extensions, db.clone())?
            .ok_or("embedded Storefront evidence requires a materialized Index query runtime")?;
        let product =
            ProductCatalogReadRuntime::in_process(db.clone(), TransactionalEventBus::read_only());
        Ok(Self {
            db,
            executor: ProductStorefrontIndexShadowExecutor::new(product, index),
        })
    }

    pub(super) async fn observe(
        &self,
        context: PortContext,
        fallback_locale: String,
        public_channel_slug: String,
        public_channel_id: Uuid,
        query: StorefrontProductListQuery,
    ) -> Result<EmbeddedStorefrontObservation, PortError> {
        let before = self.sample().await;
        let execution = self
            .executor
            .execute(
                context,
                fallback_locale,
                Some(public_channel_slug),
                Some(public_channel_id),
                query,
            )
            .await?;
        let after = self.sample().await;
        let consistency = match (before, after) {
            (Some(before), Some(after)) if before == after => {
                EmbeddedReadConsistency::StableVisibility
            }
            (Some(_), Some(_)) => EmbeddedReadConsistency::ConcurrentChange,
            _ => EmbeddedReadConsistency::Unavailable,
        };
        Ok(EmbeddedStorefrontObservation {
            consistency,
            execution,
        })
    }

    async fn sample(&self) -> Option<String> {
        let row = timeout(
            SNAPSHOT_SAMPLE_LIMIT,
            self.db.query_one_raw(Statement::from_string(
                DbBackend::Postgres,
                "SELECT pg_current_snapshot()::text AS read_visibility WHERE NOT pg_is_in_recovery()",
            )),
        )
        .await
        .ok()?
        .ok()??;
        row.try_get("", "read_visibility").ok()
    }
}
