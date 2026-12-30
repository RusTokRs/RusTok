use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::Duration;

use rustok_tenant::TenantService;
use tokio::task::JoinHandle;
use tokio::time::{MissedTickBehavior, interval};

use crate::services::server_runtime_context::ServerRuntimeContext;
use crate::services::stop_handle::may_admit_next_worker_operation;

static PAYMENT_PROVIDER_EVENT_WORKER_INSTANCE_IDS: AtomicU64 = AtomicU64::new(1);
const PAYMENT_PROVIDER_EVENT_SWEEP_INTERVAL: Duration = Duration::from_secs(10);
const PAYMENT_PROVIDER_EVENT_SWEEP_BATCH: u64 = 50;
const PAYMENT_PROVIDER_EVENT_TENANT_PAGE: u64 = 100;

pub struct PaymentProviderEventWorkerHandle {
    instance_id: u64,
    _handle: JoinHandle<()>,
}

impl PaymentProviderEventWorkerHandle {
    pub fn instance_id(&self) -> u64 {
        self.instance_id
    }

    pub fn is_finished(&self) -> bool {
        self._handle.is_finished()
    }

    /// Await a durable worker's current operation after the shutdown signal.
    pub async fn join(self) -> std::result::Result<(), tokio::task::JoinError> {
        self._handle.await
    }

    pub(crate) fn into_task(self) -> JoinHandle<()> {
        self._handle
    }
}

pub fn spawn_payment_provider_event_worker(
    runtime_ctx: ServerRuntimeContext,
    stop_rx: tokio::sync::watch::Receiver<bool>,
) -> PaymentProviderEventWorkerHandle {
    let instance_id = PAYMENT_PROVIDER_EVENT_WORKER_INSTANCE_IDS.fetch_add(1, Ordering::Relaxed);
    let db = runtime_ctx.db_clone();
    let observers = runtime_ctx
        .shared_get::<rustok_payment_ports::PaymentProviderEventObservers>()
        .unwrap_or_default();
    let recovery = rustok_payment::PaymentProviderEventRecoveryService::new(
        db.clone(),
        Arc::new(rustok_payment::PaymentObservedDomainEventApplier::new(
            db.clone(),
            observers,
        )),
    );
    let tenants = TenantService::new(db);

    tracing::info!(
        worker = "payment_provider_event_recovery",
        instance_id,
        "Starting runtime worker"
    );
    PaymentProviderEventWorkerHandle {
        instance_id,
        _handle: tokio::spawn(worker_loop(instance_id, tenants, recovery, stop_rx)),
    }
}

async fn worker_loop(
    instance_id: u64,
    tenants: TenantService,
    recovery: rustok_payment::PaymentProviderEventRecoveryService,
    mut stop_rx: tokio::sync::watch::Receiver<bool>,
) {
    let mut ticker = interval(PAYMENT_PROVIDER_EVENT_SWEEP_INTERVAL);
    ticker.set_missed_tick_behavior(MissedTickBehavior::Delay);

    loop {
        if !may_admit_next_worker_operation(&stop_rx) {
            tracing::info!(
                worker = "payment_provider_event_recovery",
                instance_id,
                "Runtime worker received shutdown signal"
            );
            return;
        }

        tokio::select! {
            biased;
            changed = stop_rx.changed() => {
                if changed.is_err() || *stop_rx.borrow() {
                    tracing::info!(
                        worker = "payment_provider_event_recovery",
                        instance_id,
                        "Runtime worker stopped"
                    );
                    return;
                }
            }
            _ = ticker.tick() => {
                sweep_tenants(instance_id, &tenants, &recovery, &stop_rx).await;
            }
        }
    }
}

/// External payment effects must be reconciled even after a tenant is disabled.
/// Tenant deactivation blocks user traffic, but it must not strand an already
/// verified provider event or leave captured/authorized state unresolved.
async fn sweep_tenants(
    instance_id: u64,
    tenants: &TenantService,
    recovery: &rustok_payment::PaymentProviderEventRecoveryService,
    stop_rx: &tokio::sync::watch::Receiver<bool>,
) {
    let mut after_tenant_id = None;
    loop {
        if !may_admit_next_worker_operation(stop_rx) {
            // Finish the current durable recovery call, then stop before
            // selecting more tenants or starting new provider work.
            return;
        }
        let items = match tenants
            .list_tenant_statuses_after(after_tenant_id, PAYMENT_PROVIDER_EVENT_TENANT_PAGE)
            .await
        {
            Ok(result) => result,
            Err(_error) => {
                tracing::error!(
                    worker = "payment_provider_event_recovery",
                    instance_id,
                    error_code = "payment_provider_event_tenant_batch_failed",
                    "Failed to list tenants for payment provider event recovery"
                );
                return;
            }
        };
        if items.is_empty() {
            return;
        }

        // Capture the cursor before consuming the batch; deletion of an earlier
        // tenant cannot shift future pages as it did under offset pagination.
        let batch_size = items.len();
        let Some(last_tenant_id) = items.last().map(|tenant| tenant.id) else {
            return;
        };
        for tenant in items {
            if !may_admit_next_worker_operation(stop_rx) {
                return;
            }
            let worker_id = format!(
                "payment-provider-event-worker:{instance_id}:tenant:{}",
                tenant.id
            );
            match recovery
                .run_with_admission(
                    tenant.id,
                    worker_id.as_str(),
                    Some(PAYMENT_PROVIDER_EVENT_SWEEP_BATCH),
                    || may_admit_next_worker_operation(stop_rx),
                )
                .await
            {
                Ok(report) if report.scanned > 0 => {
                    tracing::info!(
                        worker = "payment_provider_event_recovery",
                        instance_id,
                        tenant_id = %tenant.id,
                        tenant_active = tenant.is_active,
                        scanned = report.scanned,
                        processed = report.processed,
                        retryable = report.retryable,
                        dead_letter = report.dead_letter,
                        in_progress = report.in_progress,
                        errors = report.errors,
                        "Payment provider event recovery sweep completed"
                    );
                }
                Ok(_) => {}
                Err(_error) => {
                    tracing::error!(
                        worker = "payment_provider_event_recovery",
                        instance_id,
                        tenant_id = %tenant.id,
                        tenant_active = tenant.is_active,
                        error_code = "payment_provider_event_tenant_sweep_failed",
                        "Payment provider event recovery sweep failed"
                    );
                }
            }
        }

        after_tenant_id = Some(last_tenant_id);
        if batch_size < PAYMENT_PROVIDER_EVENT_TENANT_PAGE as usize {
            return;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    use sea_orm::{ConnectionTrait, DbBackend, Statement};

    #[tokio::test]
    async fn recovery_tenant_scan_does_not_skip_after_previous_tenant_is_deleted() {
        // This cursor contract needs only Tenant's identity/status
        // projection. The full distribution migrator contains unrelated
        // PostgreSQL-only Product migrations, so it is not a SQLite fixture.
        let db = sea_orm::Database::connect("sqlite::memory:").await.unwrap();
        db.execute_unprepared(
            "CREATE TABLE tenants (id BLOB PRIMARY KEY NOT NULL, is_active BOOLEAN NOT NULL);",
        )
        .await
        .unwrap();
        for i in 1..=3_u128 {
            db.execute_raw(Statement::from_sql_and_values(
                DbBackend::Sqlite,
                "INSERT INTO tenants VALUES (?1, 1)",
                [uuid::Uuid::from_u128(i).into()],
            ))
            .await
            .expect("tenant inserted");
        }

        let owner = TenantService::new(db.clone());
        let first = owner
            .list_tenant_statuses_after(None, PAYMENT_PROVIDER_EVENT_TENANT_PAGE)
            .await
            .expect("load recovery page");
        assert_eq!(first.len(), 3);
        let last_seen = first[0].id;
        let deleted = db
            .execute_raw(Statement::from_sql_and_values(
                DbBackend::Sqlite,
                "DELETE FROM tenants WHERE id = ?1",
                [last_seen.into()],
            ))
            .await
            .expect("delete preceding tenant");
        assert_eq!(deleted.rows_affected(), 1);

        let remaining = owner
            .list_tenant_statuses_after(Some(last_seen), PAYMENT_PROVIDER_EVENT_TENANT_PAGE)
            .await
            .expect("resume after deleted cursor");
        assert_eq!(
            remaining.iter().map(|item| item.id).collect::<Vec<_>>(),
            vec![uuid::Uuid::from_u128(2), uuid::Uuid::from_u128(3)]
        );
    }

    #[tokio::test]
    async fn recovery_scan_includes_inactive_legacy_text_tenants_in_uuid_order() {
        let db = sea_orm::Database::connect("sqlite::memory:").await.unwrap();
        db.execute_unprepared(
            "CREATE TABLE tenants (id BLOB PRIMARY KEY NOT NULL, is_active BOOLEAN NOT NULL);
             INSERT INTO tenants VALUES
                ('00000000-0000-0000-0000-000000000001', 0),
                (x'00000000000000000000000000000002', 1),
                ('00000000-0000-0000-0000-000000000003', 0)",
        )
        .await
        .unwrap();
        let owner = TenantService::new(db);
        let first = owner
            .list_tenant_statuses_after(None, PAYMENT_PROVIDER_EVENT_TENANT_PAGE)
            .await
            .unwrap();
        assert_eq!(
            first
                .iter()
                .map(|item| (item.id, item.is_active))
                .collect::<Vec<_>>(),
            vec![
                (uuid::Uuid::from_u128(1), false),
                (uuid::Uuid::from_u128(2), true),
                (uuid::Uuid::from_u128(3), false)
            ]
        );
        for (cursor, expected) in [(1, vec![2, 3]), (2, vec![3]), (3, vec![])] {
            let next = owner
                .list_tenant_statuses_after(
                    Some(uuid::Uuid::from_u128(cursor)),
                    PAYMENT_PROVIDER_EVENT_TENANT_PAGE,
                )
                .await
                .unwrap();
            assert_eq!(
                next.iter()
                    .map(|item| item.id.as_u128())
                    .collect::<Vec<_>>(),
                expected
            );
        }
    }

    #[test]
    fn worker_contract_is_bounded() {
        assert_eq!(PAYMENT_PROVIDER_EVENT_SWEEP_BATCH, 50);
        assert_eq!(PAYMENT_PROVIDER_EVENT_TENANT_PAGE, 100);
        assert!(PAYMENT_PROVIDER_EVENT_SWEEP_INTERVAL >= Duration::from_secs(1));
    }
}
