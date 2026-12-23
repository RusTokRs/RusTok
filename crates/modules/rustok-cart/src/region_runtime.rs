//! Selected native transaction adapter for Region's portable tax policy projection.
use std::{future::Future, pin::Pin, sync::Arc};

use rustok_api::{PortContext, PortError};
use rustok_region_ports::{RegionTaxPolicyProjection, RegionTaxPolicyReadRequest};
use sea_orm::DatabaseTransaction;

pub type CartRegionPolicyFuture<'a> =
    Pin<Box<dyn Future<Output = Result<Option<RegionTaxPolicyProjection>, PortError>> + Send + 'a>>;

type ReadPolicy = dyn for<'a> Fn(
        &'a DatabaseTransaction,
        PortContext,
        RegionTaxPolicyReadRequest,
    ) -> CartRegionPolicyFuture<'a>
    + Send
    + Sync;

/// The Cart host selects a trusted, read-only native adapter that borrows the
/// existing writer snapshot without opening, committing or rolling back a
/// transaction. A separate Region projection read is not a substitute.
#[derive(Clone)]
pub struct CartRegionTaxPolicyRuntime(Arc<ReadPolicy>);

impl CartRegionTaxPolicyRuntime {
    pub fn new<F>(reader: F) -> Self
    where
        F: for<'a> Fn(
                &'a DatabaseTransaction,
                PortContext,
                RegionTaxPolicyReadRequest,
            ) -> CartRegionPolicyFuture<'a>
            + Send
            + Sync
            + 'static,
    {
        Self(Arc::new(reader))
    }

    pub async fn read_in(
        &self,
        tx: &DatabaseTransaction,
        context: PortContext,
        request: RegionTaxPolicyReadRequest,
    ) -> Result<Option<RegionTaxPolicyProjection>, PortError> {
        (self.0)(tx, context, request).await
    }
}

impl Default for CartRegionTaxPolicyRuntime {
    fn default() -> Self {
        Self::new(unavailable_region_policy)
    }
}

fn unavailable_region_policy<'a>(
    _: &'a DatabaseTransaction,
    _: PortContext,
    _: RegionTaxPolicyReadRequest,
) -> CartRegionPolicyFuture<'a> {
    Box::pin(async {
        Err(PortError::unavailable(
            "cart.region_policy_unavailable",
            "Cart Region tax policy provider is unavailable",
        ))
    })
}
