//! Direct Query Graph execution. No materialized registry, query port or database is needed.

use std::{future::Future, time::Duration};

use tokio::time::{Instant, timeout_at};

/// One root plan, selected before execution. The typed owner remains responsible for the
/// result contract. No second root is available after an empty result, failure or timeout.
pub struct DirectQueryPlan {
    operation: &'static str,
    deadline: Instant,
}

impl DirectQueryPlan {
    pub fn within(operation: &'static str, budget: Duration) -> Option<Self> {
        if budget.is_zero() {
            return None;
        }
        Some(Self {
            operation,
            deadline: Instant::now().checked_add(budget)?,
        })
    }

    pub async fn execute<T, E, F, Fut>(self, owner: F) -> Result<T, E>
    where
        F: FnOnce(Duration) -> Fut,
        Fut: Future<Output = Result<T, E>>,
        E: From<DirectQueryTimeout>,
    {
        let remaining = self.deadline.saturating_duration_since(Instant::now());
        // Port budgets use whole milliseconds. Never dispatch a call with a zero wire budget.
        if remaining.as_millis() == 0 {
            return Err(DirectQueryTimeout.into());
        }
        tracing::debug!(
            operation = self.operation,
            strategy = "direct",
            "Query Graph selected root"
        );
        timeout_at(self.deadline, owner(remaining))
            .await
            .map_err(|_| DirectQueryTimeout)?
    }
}

/// The selected Direct operation could not complete within the caller's remaining budget.
#[derive(Debug, Clone, Copy)]
pub struct DirectQueryTimeout;
