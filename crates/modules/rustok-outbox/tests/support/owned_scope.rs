//! Test-only resource ownership for Outbox's external relay harness.
//! Do not depend on rustok-test-utils here: its event fallback would invalidate
//! Outbox's independent non-transactional transport rejection test.
use futures_util::FutureExt;
use std::{fmt, future::Future, panic::AssertUnwindSafe, pin::Pin};
use tokio::sync::oneshot;

pub enum PrimaryFailure<E> {
    Acquire(E),
    Work(E),
    Panicked,
    Cancelled,
    Supervisor,
}

pub struct ScopeFailure<E> {
    pub primary: Option<PrimaryFailure<E>>,
    pub cleanup: Option<E>,
}

impl<E> fmt::Display for ScopeFailure<E> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let stage = match &self.primary {
            Some(PrimaryFailure::Acquire(_)) => "exclusive acquisition failed",
            Some(PrimaryFailure::Work(_)) => "fixture work failed",
            Some(PrimaryFailure::Panicked) => "fixture work panicked",
            Some(PrimaryFailure::Cancelled) => "fixture work cancelled",
            Some(PrimaryFailure::Supervisor) => "fixture supervisor stopped",
            None => "fixture cleanup failed",
        };
        write!(f, "{stage}; cleanup failed: {}", self.cleanup.is_some())
    }
}

impl<E> fmt::Debug for ScopeFailure<E> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        fmt::Display::fmt(self, f)
    }
}

impl<E> std::error::Error for ScopeFailure<E> {}

type WorkFuture<'a, R, E> = Pin<Box<dyn Future<Output = Result<R, E>> + Send + 'a>>;

/// Acquire once, then own the resource until cleanup. The spawned supervisor
/// does not cancel acquisition on caller drop; an uncertain acquisition never
/// grants cleanup permission. Work cancellation drops the borrowed future,
/// not the owned resource. A live Tokio runtime is required for cleanup.
pub async fn run_owned_scope<A, R, E, Acquire, Work, Cleanup, CleanupFuture>(
    fixture_name: &str,
    acquire: Acquire,
    work: Work,
    cleanup: Cleanup,
) -> Result<R, ScopeFailure<E>>
where
    A: Send + 'static,
    R: Send + 'static,
    E: Send + 'static,
    Acquire: Future<Output = Result<A, E>> + Send + 'static,
    Work: for<'a> FnOnce(&'a mut A) -> WorkFuture<'a, R, E> + Send + 'static,
    Cleanup: FnOnce(A) -> CleanupFuture + Send + 'static,
    CleanupFuture: Future<Output = Result<(), E>> + Send + 'static,
{
    let (mut reply, result) = oneshot::channel();
    let fixture_name = fixture_name.to_owned();
    let _supervisor = tokio::spawn(async move {
        let mut owned = match acquire.await {
            Ok(owned) => owned,
            Err(error) => {
                if reply
                    .send(Err(ScopeFailure {
                        primary: Some(PrimaryFailure::Acquire(error)),
                        cleanup: None,
                    }))
                    .is_err()
                {
                    tracing::warn!(%fixture_name, "Outbox fixture acquisition unconfirmed after caller cancellation");
                }
                return;
            }
        };
        let outcome = tokio::select! {
            biased;
            _ = reply.closed() => Err(PrimaryFailure::Cancelled),
            work = AssertUnwindSafe(async { work(&mut owned).await }).catch_unwind() => {
                match work {
                    Ok(result) => result.map_err(PrimaryFailure::Work),
                    Err(_) => Err(PrimaryFailure::Panicked),
                }
            }
        };
        let cleanup = cleanup(owned).await.err();
        let result = match outcome {
            Ok(value) if cleanup.is_none() => Ok(value),
            outcome => Err(ScopeFailure {
                primary: outcome.err(),
                cleanup,
            }),
        };
        if let Err(Err(failure)) = reply.send(result) {
            if failure.cleanup.is_some() {
                tracing::warn!(%fixture_name, "Outbox fixture cleanup failed after caller cancellation");
            }
        }
    });
    result.await.unwrap_or_else(|_| {
        Err(ScopeFailure {
            primary: Some(PrimaryFailure::Supervisor),
            cleanup: None,
        })
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
    };
    use std::time::Duration;

    #[tokio::test]
    async fn failed_exclusive_acquisition_never_touches_foreign_resource() {
        let touched = Arc::new(AtomicBool::new(false));
        let work_touched = touched.clone();
        let cleanup_touched = touched.clone();
        let error = run_owned_scope(
            "synthetic_fixture",
            async { Err::<(), _>("foreign sentinel") },
            move |_| {
                Box::pin(async move {
                    work_touched.store(true, Ordering::SeqCst);
                    Ok(())
                })
            },
            move |_| async move {
                cleanup_touched.store(true, Ordering::SeqCst);
                Ok(())
            },
        )
        .await
        .unwrap_err();
        assert!(matches!(
            error.primary,
            Some(PrimaryFailure::Acquire("foreign sentinel"))
        ));
        assert!(error.cleanup.is_none());
        assert!(!touched.load(Ordering::SeqCst));
    }

    #[tokio::test]
    async fn successful_scope_closes_resource_and_retains_result() {
        let value = run_owned_scope(
            "synthetic_fixture",
            async { Ok::<_, &str>(5) },
            |owned| {
                Box::pin(async move {
                    *owned += 1;
                    Ok(*owned)
                })
            },
            |owned| async move {
                assert_eq!(owned, 6);
                Ok(())
            },
        )
        .await
        .unwrap();
        assert_eq!(value, 6);
    }

    #[tokio::test]
    async fn primary_and_cleanup_errors_remain_distinct_and_redacted() {
        let error = run_owned_scope(
            "synthetic_fixture",
            async { Ok::<_, &str>(()) },
            |_| Box::pin(async { Err::<(), _>("private work marker") }),
            |_| async { Err("private cleanup marker") },
        )
        .await
        .unwrap_err();
        assert!(matches!(
            error.primary,
            Some(PrimaryFailure::Work("private work marker"))
        ));
        assert_eq!(error.cleanup, Some("private cleanup marker"));
        assert!(!format!("{error:?} {error}").contains("private"));
    }

    #[tokio::test]
    async fn cancelled_acquisition_is_settled_before_cleanup() {
        let (started, started_rx) = oneshot::channel();
        let (confirmed, confirmed_rx) = oneshot::channel();
        let (cleaned, cleaned_rx) = oneshot::channel();
        let did_work = Arc::new(AtomicBool::new(false));
        let work_flag = did_work.clone();
        let caller = tokio::spawn(run_owned_scope(
            "synthetic_fixture",
            async move {
                started.send(()).unwrap();
                confirmed_rx.await.unwrap();
                Ok::<_, &str>(42)
            },
            move |_| {
                Box::pin(async move {
                    work_flag.store(true, Ordering::SeqCst);
                    Ok(())
                })
            },
            move |owned| async move {
                cleaned.send(owned).unwrap();
                Ok(())
            },
        ));
        started_rx.await.unwrap();
        caller.abort();
        assert!(caller.await.unwrap_err().is_cancelled());
        confirmed.send(()).unwrap();
        assert_eq!(
            tokio::time::timeout(Duration::from_secs(5), cleaned_rx)
                .await
                .unwrap()
                .unwrap(),
            42
        );
        assert!(!did_work.load(Ordering::SeqCst));
    }

    #[tokio::test]
    async fn panic_and_cancel_preserve_resource_for_cleanup() {
        let outcome: Result<(), ScopeFailure<&str>> = run_owned_scope(
            "synthetic_fixture",
            async { Ok::<_, &str>(42) },
            |owned| {
                Box::pin(async move {
                    *owned = 43;
                    panic!("synthetic panic")
                })
            },
            |owned| async move {
                assert_eq!(owned, 43);
                Ok(())
            },
        )
        .await;
        let error = outcome.unwrap_err();
        assert!(matches!(error.primary, Some(PrimaryFailure::Panicked)));
        assert!(error.cleanup.is_none());

        let (started, started_rx) = oneshot::channel();
        let (cleaned, cleaned_rx) = oneshot::channel();
        let caller = tokio::spawn(run_owned_scope(
            "synthetic_fixture",
            async { Ok::<_, &str>(42) },
            move |owned| {
                Box::pin(async move {
                    *owned = 44;
                    started.send(()).unwrap();
                    std::future::pending::<Result<(), &str>>().await
                })
            },
            move |owned| async move {
                cleaned.send(owned).unwrap();
                Ok(())
            },
        ));
        started_rx.await.unwrap();
        caller.abort();
        assert!(caller.await.unwrap_err().is_cancelled());
        assert_eq!(
            tokio::time::timeout(Duration::from_secs(5), cleaned_rx)
                .await
                .unwrap()
                .unwrap(),
            44
        );
    }
}
