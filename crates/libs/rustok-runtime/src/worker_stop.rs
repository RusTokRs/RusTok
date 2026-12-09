//! Shared durable-worker admission and retry policy.

/// A shutdown signal fences admission of new durable worker work.
///
/// Finish operations already claimed. Recheck immediately after awaited
/// preparation (broker receive, tenant policy, retry transition) and before
/// the next effectful owner call. A closed watch channel also fences new work.
pub fn may_admit_next_worker_operation(
    stop_rx: &tokio::sync::watch::Receiver<bool>,
) -> bool {
    stop_rx.has_changed().is_ok() && !*stop_rx.borrow()
}

/// Wait between durable attempts, prioritizing shutdown over a ready timer.
/// Recheck the current signal after waking: a timer becoming ready does not
/// grant admission if the shutdown sender has closed or requested stop.
pub async fn wait_for_worker_retry_or_stop(
    delay: std::time::Duration,
    stop_rx: &mut tokio::sync::watch::Receiver<bool>,
) -> bool {
    if !may_admit_next_worker_operation(stop_rx) {
        return true;
    }
    tokio::select! {
        biased;
        _ = stop_rx.changed() => {}
        _ = tokio::time::sleep(delay) => {}
    }
    !may_admit_next_worker_operation(stop_rx)
}
