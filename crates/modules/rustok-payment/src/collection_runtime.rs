use crate::{PaymentService, ports::PaymentCollectionPort};
use sea_orm::DatabaseConnection;
use std::sync::Arc;

/// Native Payment collection adapter, constructed only at the host or explicit fixtures.
pub fn in_process_payment_collection_port(
    db: DatabaseConnection,
) -> Arc<dyn PaymentCollectionPort> {
    Arc::new(PaymentService::new(db))
}
