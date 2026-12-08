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
        let outcome = timeout_at(self.deadline, owner(remaining))
            .await
            .map_err(|_| DirectQueryTimeout)?;
        // Tokio can poll a ready owner before the timer when both become ready
        // in the same poll. The absolute request deadline still wins.
        if Instant::now() >= self.deadline {
            return Err(DirectQueryTimeout.into());
        }
        outcome
    }
}

/// The selected Direct operation could not complete within the caller's remaining budget.
#[derive(Debug, Clone, Copy)]
pub struct DirectQueryTimeout;

#[cfg(test)]
mod tests {
    use super::*;
    use std::{cell::Cell, future, time::Duration};

    #[derive(Debug, PartialEq, Eq)]
    enum Error {
        OwnerDenied,
        Timeout,
    }

    impl From<DirectQueryTimeout> for Error {
        fn from(_: DirectQueryTimeout) -> Self {
            Self::Timeout
        }
    }

    #[tokio::test(start_paused = true)]
    async fn executes_one_owner_and_keeps_its_result_or_failure() {
        for result in [Ok(vec![1]), Ok(vec![]), Err(Error::OwnerDenied)] {
            let calls = Cell::new(0);
            let plan = DirectQueryPlan::within("test", Duration::from_millis(50)).unwrap();
            let response = plan
                .execute(|remaining| {
                    calls.set(calls.get() + 1);
                    assert_eq!(remaining, Duration::from_millis(50));
                    future::ready(match &result {
                        Ok(rows) => Ok(rows.clone()),
                        Err(_) => Err(Error::OwnerDenied),
                    })
                })
                .await;
            assert_eq!(response, result);
            assert_eq!(calls.get(), 1);
        }
    }

    #[tokio::test(start_paused = true)]
    async fn result_ready_at_the_deadline_is_not_admitted() {
        let calls = Cell::new(0);
        let budget = Duration::from_millis(50);
        let plan = DirectQueryPlan::within("test", budget).unwrap();
        let response = plan
            .execute(|remaining| {
                calls.set(calls.get() + 1);
                async move {
                    tokio::time::sleep(remaining).await;
                    Ok::<_, Error>(vec![1])
                }
            })
            .await;
        assert_eq!(response, Err(Error::Timeout));
        assert_eq!(calls.get(), 1);
    }

    #[tokio::test(start_paused = true)]
    async fn expired_budget_dispatches_nothing_and_timeout_never_retries() {
        assert!(DirectQueryPlan::within("test", Duration::ZERO).is_none());
        assert!(DirectQueryPlan::within("test", Duration::MAX).is_none());
        let calls = Cell::new(0);
        let plan = DirectQueryPlan::within("test", Duration::from_millis(2)).unwrap();
        tokio::time::advance(Duration::from_millis(2)).await;
        let invoke = |_| {
            calls.set(calls.get() + 1);
            future::pending::<Result<(), Error>>()
        };
        assert_eq!(plan.execute(invoke).await, Err(Error::Timeout));
        assert_eq!(calls.get(), 0);
        let plan = DirectQueryPlan::within("test", Duration::from_millis(2)).unwrap();
        assert_eq!(plan.execute(invoke).await, Err(Error::Timeout));
        assert_eq!(calls.get(), 1);
    }
}
