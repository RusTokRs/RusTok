//! Supervised owner recovery over the existing Auth intent ledger.
use crate::services::stop_handle::{
    may_admit_next_worker_operation, run_admitted_worker_operation,
};
use rustok_auth::recovery_email::{
    RecoveryEmailListener, RecoveryEmailListenerBinding, RecoveryEmailRecoveryCursor,
};
use sea_orm::DatabaseConnection;
use std::time::Duration;
use tokio::{
    sync::watch,
    task::JoinHandle,
    time::{MissedTickBehavior, interval},
};

pub(crate) struct RecoveryEmailWorkerHandle(JoinHandle<()>);

impl RecoveryEmailWorkerHandle {
    pub(crate) fn is_finished(&self) -> bool {
        self.0.is_finished()
    }
    pub(crate) fn into_task(self) -> JoinHandle<()> {
        self.0
    }
}

pub(crate) fn spawn_recovery_email_worker(
    db: DatabaseConnection,
    binding: RecoveryEmailListenerBinding,
    mut stop: watch::Receiver<bool>,
) -> RecoveryEmailWorkerHandle {
    RecoveryEmailWorkerHandle(tokio::spawn(async move {
        let listener = RecoveryEmailListener::new(db, binding);
        let mut cursor = RecoveryEmailRecoveryCursor::default();
        let mut ticker = interval(Duration::from_secs(1));
        ticker.set_missed_tick_behavior(MissedTickBehavior::Delay);
        loop {
            if !may_admit_next_worker_operation(&stop) {
                break;
            }
            tokio::select! {
                biased;
                changed = stop.changed() => {
                    if changed.is_err() || !may_admit_next_worker_operation(&stop) { break; }
                    continue;
                }
                _ = ticker.tick() => {}
            }
            match run_admitted_worker_operation(&stop, || listener.recover_one(&mut cursor)).await {
                None => break,
                Some(Ok(_)) => {}
                Some(Err(_)) => tracing::warn!(
                    error_code = "auth_recovery_email_recovery_unconfirmed",
                    "Auth recovery email owner pass could not be confirmed"
                ),
            }
        }
    }))
}
