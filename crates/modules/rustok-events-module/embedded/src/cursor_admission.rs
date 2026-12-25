use crate::ContractConsumer;
use rustok_iggy::IggyTransport;
use std::sync::Arc;

/// Admit a cursor from the already selected native transport. When a journal
/// is supplied, verify the route and generation before and after opening.
/// A stopped or refused cursor is always closed before returning.
pub async fn open_admitted_contract_consumer(
    transport: &Arc<IggyTransport>,
    journal_db: Option<&sea_orm::DatabaseConnection>,
    group: &str,
    topic: &str,
    stop: &tokio::sync::watch::Receiver<bool>,
) -> std::result::Result<Option<ContractConsumer>, ConsumerOpenError<rustok_core::Error>> {
    use rustok_iggy::postgres_journal::PostgresJournalTransport;
    if !rustok_runtime::may_admit_next_worker_operation(stop) {
        return Ok(None);
    }
    let generation = match journal_db {
        Some(db) => Some(
            PostgresJournalTransport::verify_consumer_group_route(db, transport, group, topic)
                .await
                .map_err(ConsumerOpenError::Open)?,
        ),
        None => None,
    };
    let opened = open_iggy_consumer(
        stop,
        || transport.open_persistent_contract_consumer_group(group, topic),
        |consumer| async move { consumer.shutdown().await },
    )
    .await?;
    let Some(cursor) = opened else {
        return Ok(None);
    };
    let checked = if let (Some(db), Some(expected)) = (journal_db, generation) {
        PostgresJournalTransport::verify_consumer_group_route(db, transport, group, topic)
            .await
            .and_then(|actual| {
                if actual == expected {
                    Ok(())
                } else {
                    Err(rustok_core::Error::Validation(
                        "Iggy consumer generation changed while joining".into(),
                    ))
                }
            })
    } else {
        Ok(())
    };
    // Route revalidation is asynchronous too. Do not return an admitted
    // cursor if shutdown began during that final check.
    let Some(cursor) =
        finish_contract_consumer_admission(cursor, stop, checked, |cursor| async move {
            cursor.shutdown().await
        })
        .await?
    else {
        return Ok(None);
    };
    let journal = journal_db.cloned().zip(generation);
    Ok(Some(ContractConsumer::new(
        cursor,
        Arc::clone(transport),
        group.to_owned(),
        journal,
    )))
}

/// Wait for a cancellation-safe consumer receive, never for a handler or ACK.
/// The outer option denotes stop; the receive result (including idle or
/// transport errors) is preserved while admission remains open.
pub async fn receive_delivery_until_stop<T>(
    stop: &mut tokio::sync::watch::Receiver<bool>,
    receive: impl std::future::Future<Output = T>,
) -> Option<T> {
    if !rustok_runtime::may_admit_next_worker_operation(stop) {
        return None;
    }
    let result = tokio::select! {
        biased;
        _ = stop.wait_for(|stopped| *stopped) => return None,
        result = receive => result,
    };
    rustok_runtime::may_admit_next_worker_operation(stop).then_some(result)
}

/// Terminal consumer outcome, independent of the cursor close result.
/// A stop during retry is not a processing failure; a failure must not
/// disappear merely because shutdown was requested afterwards.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ConsumerLoopExit {
    Stopped,
    Failed(&'static str),
}

/// Settle the cursor once and preserve the primary delivery failure, even
/// when closing the cursor succeeds or fails. The host joins this result.
pub async fn finish_iggy_consumer<E>(
    worker: &'static str,
    exit: ConsumerLoopExit,
    close: impl std::future::Future<Output = std::result::Result<(), E>>,
) -> rustok_core::Result<()> {
    let close_failed = close.await.is_err();
    match exit {
        ConsumerLoopExit::Failed(code) => {
            if close_failed {
                tracing::error!(
                    worker,
                    error_code = code,
                    "Consumer cursor close also failed"
                );
            }
            Err(rustok_core::Error::External(format!("{worker}: {code}")))
        }
        ConsumerLoopExit::Stopped if close_failed => Err(rustok_core::Error::External(format!(
            "{worker}: consumer group shutdown failed"
        ))),
        ConsumerLoopExit::Stopped => Ok(()),
    }
}

/// Distinguish startup failure from failure to close an unpublished cursor.
/// The host must record the latter as incomplete shutdown.
#[derive(Debug, PartialEq, Eq)]
pub enum ConsumerOpenError<E> {
    Open(E),
    Close(E),
}

impl<E: std::fmt::Display> std::fmt::Display for ConsumerOpenError<E> {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Open(error) => write!(formatter, "consumer open failed: {error}"),
            Self::Close(error) => write!(formatter, "unpublished consumer close failed: {error}"),
        }
    }
}

/// Complete the post-open route check without losing cleanup failures.
/// A refused cursor is closed even when stop and validation failure coincide.
async fn finish_contract_consumer_admission<T, CloseFuture>(
    cursor: T,
    stop: &tokio::sync::watch::Receiver<bool>,
    checked: rustok_core::Result<()>,
    close: impl FnOnce(T) -> CloseFuture,
) -> std::result::Result<Option<T>, ConsumerOpenError<rustok_core::Error>>
where
    CloseFuture: std::future::Future<Output = rustok_core::Result<()>>,
{
    match checked {
        Err(error) => match close(cursor).await {
            Ok(()) => Err(ConsumerOpenError::Open(error)),
            Err(cleanup) => Err(ConsumerOpenError::Close(rustok_core::Error::External(
                format!("{error}; failed to close refused Iggy cursor: {cleanup}"),
            ))),
        },
        Ok(()) if !rustok_runtime::may_admit_next_worker_operation(stop) => {
            close(cursor).await.map_err(ConsumerOpenError::Close)?;
            Ok(None)
        }
        Ok(()) => Ok(Some(cursor)),
    }
}

/// Open a consumer only while admission is open. Once admitted, opening
/// must settle: it can create broker membership or durable owner obligations.
/// If shutdown arrives during setup, close the unpublished consumer without
/// acknowledging any delivery. Neither open nor close errors are masked by
/// a concurrent stop. The caller still fences final worker publication.
pub async fn open_iggy_consumer<T, E, Open, Close, OpenFuture, CloseFuture>(
    stop: &tokio::sync::watch::Receiver<bool>,
    open: Open,
    close: Close,
) -> std::result::Result<Option<T>, ConsumerOpenError<E>>
where
    Open: FnOnce() -> OpenFuture,
    OpenFuture: std::future::Future<Output = std::result::Result<T, E>>,
    Close: FnOnce(T) -> CloseFuture,
    CloseFuture: std::future::Future<Output = std::result::Result<(), E>>,
{
    if !rustok_runtime::may_admit_next_worker_operation(stop) {
        return Ok(None);
    }
    let consumer = open().await.map_err(ConsumerOpenError::Open)?;
    if !rustok_runtime::may_admit_next_worker_operation(stop) {
        close(consumer).await.map_err(ConsumerOpenError::Close)?;
        return Ok(None);
    }
    Ok(Some(consumer))
}

#[cfg(test)]
mod tests {
    use super::*;
    #[tokio::test]
    async fn final_contract_admission_rechecks_shutdown_after_route_validation() {
        for close_failed in [false, true] {
            let (signal, stop) = tokio::sync::watch::channel(false);
            // The cursor is already open when route verification sees stop.
            signal.send(true).unwrap();
            let closed = std::cell::Cell::new(false);
            let result = finish_contract_consumer_admission(42, &stop, Ok(()), |cursor| {
                let closed = &closed;
                async move {
                    assert_eq!(cursor, 42);
                    closed.set(true);
                    if close_failed {
                        Err(rustok_core::Error::External("close failed".into()))
                    } else {
                        Ok(())
                    }
                }
            })
            .await;
            assert!(closed.get());
            if close_failed {
                assert!(matches!(result, Err(ConsumerOpenError::Close(_))));
            } else {
                assert!(matches!(result, Ok(None)));
            }
        }
    }

    #[tokio::test]
    async fn final_contract_admission_preserves_route_and_cleanup_failures() {
        for close_failed in [false, true] {
            let (signal, stop) = tokio::sync::watch::channel(false);
            signal.send(true).unwrap();
            let result = finish_contract_consumer_admission(
                (),
                &stop,
                Err(rustok_core::Error::Validation("generation changed".into())),
                |_| async move {
                    if close_failed {
                        Err(rustok_core::Error::External("close failed".into()))
                    } else {
                        Ok(())
                    }
                },
            )
            .await;
            match result {
                Err(ConsumerOpenError::Close(error)) if close_failed => {
                    assert!(error.to_string().contains("generation changed"));
                    assert!(error.to_string().contains("close failed"));
                }
                Err(ConsumerOpenError::Open(error)) if !close_failed => {
                    assert!(error.to_string().contains("generation changed"));
                }
                other => panic!("unexpected admission result: {other:?}"),
            }
        }
    }

    #[tokio::test]
    async fn final_contract_admission_returns_live_cursor_without_closing_it() {
        let (_signal, stop) = tokio::sync::watch::channel(false);
        let result = finish_contract_consumer_admission(42, &stop, Ok(()), |_| async {
            panic!("admitted cursor must not close")
        })
        .await;
        assert!(matches!(result, Ok(Some(42))));
    }
}
