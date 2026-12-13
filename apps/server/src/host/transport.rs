//! Host-owned HTTP transport; routing and request policy remain in Axum.

use std::{
    future::{Future, poll_fn},
    io,
    net::SocketAddr,
    pin::Pin,
    sync::{Arc, Mutex, Weak},
    task::{Context, Poll},
    time::Duration,
};

use axum::{Router, body::Body, extract::ConnectInfo};
use hyper::{body::Incoming, rt::Executor, service::service_fn};
use hyper_util::{
    rt::{TokioIo, TokioTimer},
    server::conn::auto::Builder,
};
use tokio::{
    io::{AsyncRead, AsyncWrite, ReadBuf},
    net::{TcpListener, TcpStream},
    sync::{Notify, OwnedSemaphorePermit, Semaphore},
    task::{JoinError, JoinSet},
    time::Instant,
};
use tower::Service;

use crate::{
    error::{Error, Result},
    services::stop_handle::HttpShutdown,
};

const ABORT_JOIN_GRACE: Duration = Duration::from_secs(2);
const ACCEPT_RETRY_DELAY: Duration = Duration::from_millis(250);

#[derive(Clone, Copy)]
pub(super) struct TransportPolicy {
    max_connections: usize,
    header_timeout: Duration,
    shutdown_grace: Duration,
}

impl TransportPolicy {
    pub(super) fn candidate() -> Self {
        Self {
            max_connections: 8,
            header_timeout: Duration::from_secs(2),
            shutdown_grace: Duration::from_secs(3),
        }
    }

    pub(super) fn from_env() -> Result<Self> {
        fn setting(name: &str, default: u64, max: u64) -> Result<u64> {
            let raw = super::read_optional_env(name)?;
            parse_limit(name, raw.as_deref(), default, max)
        }
        Ok(Self {
            max_connections: setting("RUSTOK_HTTP_MAX_CONNECTIONS", 1024, 16384)? as usize,
            header_timeout: Duration::from_secs(setting(
                "RUSTOK_HTTP_HEADER_TIMEOUT_SECONDS",
                15,
                120,
            )?),
            shutdown_grace: Duration::from_secs(setting(
                "RUSTOK_HTTP_SHUTDOWN_GRACE_SECONDS",
                30,
                3600,
            )?),
        })
    }
}

fn parse_limit(name: &str, raw: Option<&str>, default: u64, max: u64) -> Result<u64> {
    match raw {
        None => Ok(default),
        Some(raw) => raw
            .trim()
            .parse::<u64>()
            .ok()
            .filter(|value| (1..=max).contains(value))
            .ok_or_else(|| Error::BadRequest(format!("{name} must be between 1 and {max}"))),
    }
}

// The permit belongs to the socket, not the connection future: an upgraded
// WebSocket takes ownership of the same IO and continues counting against it.
struct AcceptedIo {
    stream: TcpStream,
    _permit: OwnedSemaphorePermit,
}

impl AsyncRead for AcceptedIo {
    fn poll_read(
        mut self: Pin<&mut Self>,
        cx: &mut Context<'_>,
        buf: &mut ReadBuf<'_>,
    ) -> Poll<io::Result<()>> {
        Pin::new(&mut self.stream).poll_read(cx, buf)
    }
}

impl AsyncWrite for AcceptedIo {
    fn poll_write(
        mut self: Pin<&mut Self>,
        cx: &mut Context<'_>,
        buf: &[u8],
    ) -> Poll<io::Result<usize>> {
        Pin::new(&mut self.stream).poll_write(cx, buf)
    }

    fn poll_flush(mut self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<io::Result<()>> {
        Pin::new(&mut self.stream).poll_flush(cx)
    }

    fn poll_shutdown(mut self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<io::Result<()>> {
        Pin::new(&mut self.stream).poll_shutdown(cx)
    }

    fn is_write_vectored(&self) -> bool {
        self.stream.is_write_vectored()
    }

    fn poll_write_vectored(
        mut self: Pin<&mut Self>,
        cx: &mut Context<'_>,
        bufs: &[io::IoSlice<'_>],
    ) -> Poll<io::Result<usize>> {
        Pin::new(&mut self.stream).poll_write_vectored(cx, bufs)
    }
}

/// The serving future is the sole join consumer. Hyper can add tasks from
/// connection futures without owning the registry or its join lifecycle.
struct StreamTasks {
    tasks: Mutex<Option<JoinSet<()>>>,
    changed: Notify,
}

impl StreamTasks {
    fn new() -> Self {
        Self {
            tasks: Mutex::new(Some(JoinSet::new())),
            changed: Notify::new(),
        }
    }

    /// Wait for a completion even if the registry is currently empty. A new
    /// spawn stores a notification permit; polling a nonempty JoinSet
    /// registers the serving task's waker for task completion.
    async fn next_finished(&self) -> std::result::Result<(), JoinError> {
        loop {
            let result = poll_fn(|cx| {
                let mut guard = self
                    .tasks
                    .lock()
                    .unwrap_or_else(std::sync::PoisonError::into_inner);
                match guard.as_mut() {
                    Some(tasks) => tasks.poll_join_next(cx),
                    None => Poll::Ready(None),
                }
            })
            .await;
            if let Some(result) = result {
                return result;
            }
            // Only called before close_and_take, by the serving future.
            self.changed.notified().await;
        }
    }

    fn close_and_take(&self) -> JoinSet<()> {
        self.tasks
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .take()
            .unwrap_or_default()
    }
}

// Hyper can spawn HTTP/2 stream futures via its executor. Keep those tasks
// owned too; a weak reference prevents a task from keeping the registry alive.
#[derive(Clone)]
struct ScopedExecutor(Weak<StreamTasks>);

impl<F> Executor<F> for ScopedExecutor
where
    F: Future + Send + 'static,
{
    fn execute(&self, future: F) {
        let Some(registry) = self.0.upgrade() else {
            return;
        };
        let mut guard = registry
            .tasks
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        let Some(tasks) = guard.as_mut() else { return };
        tasks.spawn(async move {
            let _ = future.await;
        });
        drop(guard);
        registry.changed.notify_one();
    }
}

#[derive(Default)]
struct TransportFailures {
    first: Option<&'static str>,
}

impl TransportFailures {
    fn record(&mut self, message: &'static str) {
        if self.first.is_none() {
            self.first = Some(message);
        }
    }

    fn observe_task(
        &mut self,
        failure_message: &'static str,
        result: std::result::Result<(), JoinError>,
        cancellation_expected: bool,
    ) {
        if let Err(error) = result
            && !(cancellation_expected && error.is_cancelled())
        {
            tracing::error!(
                failure_code = "http_transport_task_failed",
                task_failure = failure_message,
                panicked = error.is_panic(),
                cancelled = error.is_cancelled(),
                "HTTP transport task failed"
            );
            self.record(failure_message);
        }
    }

    fn result(self) -> Result<()> {
        match self.first {
            Some(message) => Err(Error::Message(message.into())),
            None => Ok(()),
        }
    }
}

const CONNECTION_TASK_FAILURE: &str = "HTTP connection task failed";
const STREAM_TASK_FAILURE: &str = "HTTP/2 executor task failed";

async fn join_tasks(
    connections: &mut JoinSet<()>,
    streams: &mut JoinSet<()>,
    failures: &mut TransportFailures,
    cancellation_expected: bool,
) {
    while !connections.is_empty() || !streams.is_empty() {
        tokio::select! {
            result = connections.join_next(), if !connections.is_empty() => {
                if let Some(result) = result {
                    failures.observe_task(CONNECTION_TASK_FAILURE, result, cancellation_expected);
                }
            }
            result = streams.join_next(), if !streams.is_empty() => {
                if let Some(result) = result {
                    failures.observe_task(STREAM_TASK_FAILURE, result, cancellation_expected);
                }
            }
        }
    }
}

/// Keep observing executor completions while connections may still submit
/// tasks. Closing executor admission earlier could discard accepted HTTP/2
/// work; closing it later would race the final task snapshot.
async fn drain_connections(
    connections: &mut JoinSet<()>,
    registry: &StreamTasks,
    failures: &mut TransportFailures,
) {
    while !connections.is_empty() {
        tokio::select! {
            biased;
            result = connections.join_next() => {
                if let Some(result) = result {
                    failures.observe_task(CONNECTION_TASK_FAILURE, result, false);
                }
            }
            result = registry.next_finished() => {
                failures.observe_task(STREAM_TASK_FAILURE, result, false);
            }
        }
    }
}

async fn drain_transport(
    connections: &mut JoinSet<()>,
    registry: &StreamTasks,
    failures: &mut TransportFailures,
    grace: Duration,
) {
    let deadline = Instant::now() + grace;
    let connection_timeout =
        tokio::time::timeout_at(deadline, drain_connections(connections, registry, failures))
            .await
            .is_err();
    if connection_timeout {
        tracing::error!(
            failure_code = "http_connection_drain_timeout",
            pending = connections.len(),
            "HTTP connection drain expired; aborting remaining tasks"
        );
        failures.record("HTTP connection drain deadline expired");
        connections.abort_all();
    }

    let mut streams = registry.close_and_take();
    if !connection_timeout {
        // A connection join does not establish that its executor tasks have
        // completed. Give those tasks the remaining shared grace, not an
        // immediate abort or a new full timeout.
        if tokio::time::timeout_at(
            deadline,
            join_tasks(connections, &mut streams, failures, false),
        )
        .await
        .is_ok()
        {
            return;
        }
        tracing::error!(
            failure_code = "http_stream_drain_timeout",
            pending = streams.len(),
            "HTTP executor task drain expired; aborting remaining tasks"
        );
        failures.record("HTTP stream drain deadline expired");
    }

    // Abort both groups before joining either: task cleanup can depend on
    // resources held by another task. All forced paths have already failed.
    connections.abort_all();
    streams.abort_all();
    if tokio::time::timeout(
        ABORT_JOIN_GRACE,
        join_tasks(connections, &mut streams, failures, true),
    )
    .await
    .is_err()
    {
        tracing::error!(
            failure_code = "http_transport_abort_join_timeout",
            "HTTP tasks did not finish within abort-join grace"
        );
        failures.record("HTTP transport abort-join deadline expired");
    }
}

async fn accept(
    listener: &TcpListener,
    permits: Arc<Semaphore>,
) -> io::Result<(AcceptedIo, SocketAddr)> {
    let permit = permits
        .acquire_owned()
        .await
        .map_err(|_| io::Error::other("HTTP connection admission closed"))?;
    let (stream, peer) = listener.accept().await?;
    Ok((
        AcceptedIo {
            stream,
            _permit: permit,
        },
        peer,
    ))
}

enum FirstRequest<T> {
    Shutdown,
    Dispatched,
    DeadlineExpired,
    ConnectionEnded(T),
}

async fn wait_for_first_request<T>(
    shutdown: &HttpShutdown,
    first_request: &Notify,
    deadline: Instant,
    connection: impl Future<Output = T>,
) -> FirstRequest<T> {
    let timer = tokio::time::sleep_until(deadline);
    tokio::pin!(timer);
    tokio::select! {
        biased;
        // Preserve work dispatched in a previous poll even if shutdown
        // and the initial deadline are now both ready.
        _ = first_request.notified() => FirstRequest::Dispatched,
        _ = shutdown.wait() => FirstRequest::Shutdown,
        _ = poll_fn(|cx| {
            // A socket wake can arrive after the deadline but before the timer
            // wheel wakes us. Do not poll Hyper again in that case.
            if Instant::now() >= deadline {
                Poll::Ready(())
            } else {
                timer.as_mut().poll(cx)
            }
        }) => FirstRequest::DeadlineExpired,
        result = connection => FirstRequest::ConnectionEnded(result),
    }
}

async fn connection(
    io: AcceptedIo,
    peer: SocketAddr,
    router: Router,
    shutdown: HttpShutdown,
    policy: TransportPolicy,
    executor: ScopedExecutor,
    accepted_at: Instant,
) {
    let first_request = Arc::new(Notify::new());
    let seen = Arc::clone(&first_request);
    let service = service_fn(move |mut request: hyper::Request<Incoming>| {
        seen.notify_one();
        request.extensions_mut().insert(ConnectInfo(peer));
        let mut router = router.clone();
        async move { router.call(request.map(Body::new)).await }
    });
    let mut builder = Builder::new(executor);
    builder
        .http1()
        .timer(TokioTimer::new())
        .header_read_timeout(policy.header_timeout);
    // Match Axum's HTTP/2 extended CONNECT negotiation for upgrades.
    builder
        .http2()
        .timer(TokioTimer::new())
        .enable_connect_protocol();
    let conn = builder.serve_connection_with_upgrades(TokioIo::new(io), service);
    tokio::pin!(conn);
    // Bound protocol detection as well as waiting for the first complete
    // headers; an idle socket must not permanently occupy a connection slot.
    match wait_for_first_request(
        &shutdown,
        &first_request,
        accepted_at + policy.header_timeout,
        conn.as_mut(),
    )
    .await
    {
        // No request entered Axum. Drop the socket instead of polling
        // graceful shutdown through an unfinished protocol handshake.
        FirstRequest::Shutdown => return,
        FirstRequest::ConnectionEnded(result) => {
            if result.is_err() {
                tracing::debug!("HTTP connection ended with transport error");
            }
            return;
        }
        FirstRequest::Dispatched => {}
        FirstRequest::DeadlineExpired => {
            tracing::debug!(
                failure_code = "http_first_request_timeout",
                "HTTP first request deadline expired"
            );
            return;
        }
    }
    tokio::select! {
        biased;
        _ = shutdown.wait() => {
            conn.as_mut().graceful_shutdown();
            if conn.await.is_err() { tracing::debug!("HTTP connection drain ended with transport error"); }
        }
        result = &mut conn => {
            if result.is_err() { tracing::debug!("HTTP connection ended with transport error"); }
        }
    }
}

enum TransportEvent {
    Stop,
    TaskFinished(&'static str, std::result::Result<(), JoinError>),
    Accepted(io::Result<(AcceptedIo, SocketAddr)>),
}

async fn next_transport_event(
    shutdown: &HttpShutdown,
    connections: &mut JoinSet<()>,
    registry: &StreamTasks,
    accept_retry_at: Option<Instant>,
    accept_connection: impl Future<Output = io::Result<(AcceptedIo, SocketAddr)>>,
) -> TransportEvent {
    tokio::select! {
        biased;
        _ = shutdown.wait() => TransportEvent::Stop,
        Some(result) = connections.join_next(), if !connections.is_empty() => {
            TransportEvent::TaskFinished(CONNECTION_TASK_FAILURE, result)
        }
        result = registry.next_finished() => {
            TransportEvent::TaskFinished(STREAM_TASK_FAILURE, result)
        }
        accepted = async {
            if let Some(deadline) = accept_retry_at {
                tokio::time::sleep_until(deadline).await;
            }
            accept_connection.await
        } => TransportEvent::Accepted(accepted),
    }
}

pub(super) async fn serve(
    listener: TcpListener,
    router: Router,
    shutdown: HttpShutdown,
    policy: TransportPolicy,
) -> Result<()> {
    let permits = Arc::new(Semaphore::new(policy.max_connections));
    let registry = Arc::new(StreamTasks::new());
    let executor = ScopedExecutor(Arc::downgrade(&registry));
    let mut connections = JoinSet::new();
    let mut failures = TransportFailures::default();
    let mut accept_retry_at = None;
    loop {
        // Back off only the socket accept. The owner must keep observing
        // task failures and shutdown while it waits for the next attempt.
        match next_transport_event(
            &shutdown,
            &mut connections,
            &registry,
            accept_retry_at,
            accept(&listener, Arc::clone(&permits)),
        )
        .await
        {
            TransportEvent::Stop => break,
            TransportEvent::TaskFinished(worker, result) => {
                failures.observe_task(worker, result, false);
                if failures.first.is_some() {
                    break;
                }
            }
            TransportEvent::Accepted(Ok((io, peer))) => {
                if shutdown.is_stopping() {
                    break;
                }
                accept_retry_at = None;
                connections.spawn(connection(
                    io,
                    peer,
                    router.clone(),
                    shutdown.clone(),
                    policy,
                    executor.clone(),
                    Instant::now(),
                ));
            }
            TransportEvent::Accepted(Err(error)) => {
                tracing::warn!(kind = ?error.kind(), "HTTP socket accept failed");
                accept_retry_at = Some(Instant::now() + ACCEPT_RETRY_DELAY);
            }
        }
    }
    // A task failure is also a terminal stop: fence upgrades and signal
    // existing connections before draining them.
    drop(listener);
    shutdown.begin().await;
    drain_transport(
        &mut connections,
        &registry,
        &mut failures,
        policy.shutdown_grace,
    )
    .await;
    failures.result()
}

#[cfg(test)]
mod tests {
    use super::*;
    use axum::routing::get;
    use futures_util::FutureExt;
    use tokio::io::{AsyncReadExt, AsyncWriteExt};

    fn shutdown() -> HttpShutdown {
        let ctx = crate::services::server_runtime_context::ServerRuntimeContext::new(
            sea_orm::DatabaseConnection::default(),
            Default::default(),
        );
        HttpShutdown::ensure(&ctx)
    }

    #[test]
    fn limits_fail_closed() {
        for raw in ["0", "121", "-1", "bad", ""] {
            assert!(parse_limit("LIMIT", Some(raw), 15, 120).is_err());
        }
        assert_eq!(parse_limit("LIMIT", None, 15, 120).unwrap(), 15);
        assert_eq!(parse_limit("LIMIT", Some("120"), 15, 120).unwrap(), 120);
    }

    #[tokio::test]
    async fn first_request_deadline_precedes_a_ready_connection_poll() {
        let stop = shutdown();
        let first = Notify::new();
        let outcome = wait_for_first_request(
            &stop,
            &first,
            Instant::now(),
            poll_fn(|_| -> Poll<()> { panic!("an expired connection must not be polled again") }),
        )
        .await;
        assert!(matches!(outcome, FirstRequest::DeadlineExpired));
    }

    #[tokio::test]
    async fn first_request_already_dispatched_is_not_discarded_at_deadline() {
        let stop = shutdown();
        let first = Notify::new();
        first.notify_one();
        let outcome = wait_for_first_request(
            &stop,
            &first,
            Instant::now(),
            poll_fn(|_| -> Poll<()> {
                panic!("the existing dispatch must be observed before polling again")
            }),
        )
        .await;
        assert!(matches!(outcome, FirstRequest::Dispatched));
    }

    #[tokio::test]
    async fn first_request_wait_preserves_shutdown_and_early_connection_end() {
        let stop = shutdown();
        let first = Notify::new();
        let deadline = Instant::now() + Duration::from_secs(60);
        let outcome = wait_for_first_request(&stop, &first, deadline, async { 7_u8 }).await;
        assert!(matches!(outcome, FirstRequest::ConnectionEnded(7)));

        stop.begin().await;
        let outcome = wait_for_first_request(
            &stop,
            &first,
            Instant::now(),
            poll_fn(|_| -> Poll<()> {
                panic!("shutdown must be observed before polling the connection")
            }),
        )
        .await;
        assert!(matches!(outcome, FirstRequest::Shutdown));
    }

    #[tokio::test]
    async fn first_request_already_dispatched_enters_graceful_drain_on_stop() {
        let stop = shutdown();
        let first = Notify::new();
        first.notify_one();
        stop.begin().await;
        let outcome = wait_for_first_request(
            &stop,
            &first,
            Instant::now(),
            poll_fn(|_| -> Poll<()> {
                panic!("the existing dispatch must be observed before polling again")
            }),
        )
        .await;
        assert!(matches!(outcome, FirstRequest::Dispatched));
    }

    #[tokio::test]
    async fn accept_backoff_keeps_observing_http_task_failures() {
        for failing_worker in [CONNECTION_TASK_FAILURE, STREAM_TASK_FAILURE] {
            let stop = shutdown();
            let registry = Arc::new(StreamTasks::new());
            let mut connections = JoinSet::new();
            if failing_worker == CONNECTION_TASK_FAILURE {
                connections.spawn(async { panic!("test connection task failure") });
            } else {
                ScopedExecutor(Arc::downgrade(&registry))
                    .execute(async { panic!("test executor task failure") });
            }

            let result = tokio::time::timeout(
                Duration::from_secs(1),
                next_transport_event(
                    &stop,
                    &mut connections,
                    &registry,
                    Some(Instant::now() + Duration::from_secs(60)),
                    async { panic!("the socket accept retry is not due yet") },
                ),
            )
            .await
            .expect("task failure must be observed before the socket retry");
            match result {
                TransportEvent::TaskFinished(worker, Err(error)) => {
                    assert_eq!(worker, failing_worker);
                    assert!(error.is_panic());
                }
                _ => panic!("a failed task must wake the serving owner"),
            }
        }
    }

    #[tokio::test]
    async fn ready_socket_retry_does_not_override_shutdown() {
        let stop = shutdown();
        stop.begin().await;
        let mut connections = JoinSet::new();
        let registry = StreamTasks::new();
        let result = next_transport_event(
            &stop,
            &mut connections,
            &registry,
            Some(Instant::now()),
            async { panic!("socket accept must not run after shutdown") },
        )
        .await;
        assert!(matches!(result, TransportEvent::Stop));
    }

    #[tokio::test]
    async fn executor_completion_is_observed_without_another_spawn() {
        let registry = Arc::new(StreamTasks::new());
        let executor = ScopedExecutor(Arc::downgrade(&registry));
        let mut completion = Box::pin(registry.next_finished());
        assert!(
            tokio::time::timeout(Duration::from_millis(10), completion.as_mut())
                .await
                .is_err()
        );
        executor.execute(async {
            panic!("test executor task failure");
        });
        let result = tokio::time::timeout(Duration::from_secs(1), completion)
            .await
            .expect("executor completion wakes the owner");
        let mut failures = TransportFailures::default();
        failures.observe_task(STREAM_TASK_FAILURE, result, false);
        assert!(
            failures
                .result()
                .unwrap_err()
                .to_string()
                .contains(STREAM_TASK_FAILURE)
        );
        assert!(registry.close_and_take().is_empty());
    }

    #[tokio::test]
    async fn residual_executor_work_is_drained_instead_of_immediately_aborted() {
        let registry = Arc::new(StreamTasks::new());
        let executor = ScopedExecutor(Arc::downgrade(&registry));
        let (entered_tx, entered_rx) = tokio::sync::oneshot::channel();
        let (release_tx, release_rx) = tokio::sync::oneshot::channel();
        let (finished_tx, finished_rx) = tokio::sync::oneshot::channel();
        executor.execute(async move {
            entered_tx.send(()).expect("executor task started");
            release_rx.await.expect("release executor work");
            finished_tx.send(()).expect("executor task completed");
        });
        entered_rx.await.expect("executor work is pending");
        let mut connections = JoinSet::new();
        let mut failures = TransportFailures::default();
        let mut drain = Box::pin(drain_transport(
            &mut connections,
            &registry,
            &mut failures,
            Duration::from_secs(2),
        ));
        assert!(
            tokio::time::timeout(Duration::from_millis(10), drain.as_mut())
                .await
                .is_err()
        );
        release_tx
            .send(())
            .expect("executor work must still be owned");
        drain.await;
        finished_rx.await.expect("executor work completed normally");
        failures.result().expect("residual work drained cleanly");
    }

    #[tokio::test]
    async fn residual_executor_timeout_is_not_clean_shutdown() {
        let registry = Arc::new(StreamTasks::new());
        let executor = ScopedExecutor(Arc::downgrade(&registry));
        executor.execute(std::future::pending::<()>());
        let mut connections = JoinSet::new();
        let mut failures = TransportFailures::default();
        drain_transport(
            &mut connections,
            &registry,
            &mut failures,
            Duration::from_millis(10),
        )
        .await;
        assert!(
            failures
                .result()
                .unwrap_err()
                .to_string()
                .contains("stream drain deadline")
        );
    }

    #[tokio::test]
    async fn cleanup_timeout_does_not_replace_first_transport_failure() {
        let registry = Arc::new(StreamTasks::new());
        let executor = ScopedExecutor(Arc::downgrade(&registry));
        executor.execute(std::future::pending::<()>());
        let mut connections = JoinSet::new();
        let mut failures = TransportFailures::default();
        failures.record(CONNECTION_TASK_FAILURE);
        drain_transport(
            &mut connections,
            &registry,
            &mut failures,
            Duration::from_millis(10),
        )
        .await;
        assert!(
            failures
                .result()
                .unwrap_err()
                .to_string()
                .contains(CONNECTION_TASK_FAILURE)
        );
    }

    async fn panic_handler() -> &'static str {
        panic!("test HTTP handler panic");
    }

    #[tokio::test]
    async fn http1_task_panic_stops_admission_and_fails_transport() {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let address = listener.local_addr().unwrap();
        let stop = shutdown();
        let task = tokio::spawn(serve(
            listener,
            Router::new().route("/", get(panic_handler)),
            stop.clone(),
            TransportPolicy {
                max_connections: 1,
                header_timeout: Duration::from_secs(2),
                shutdown_grace: Duration::from_secs(2),
            },
        ));
        let mut client = TcpStream::connect(address).await.unwrap();
        client
            .write_all(b"GET / HTTP/1.1\r\nHost: localhost\r\n\r\n")
            .await
            .unwrap();
        let error = tokio::time::timeout(Duration::from_secs(5), task)
            .await
            .expect("transport stops without an OS signal")
            .expect("transport owner joins")
            .unwrap_err();
        assert!(error.to_string().contains(CONNECTION_TASK_FAILURE));
        assert!(stop.is_stopping());
    }

    #[tokio::test]
    async fn http2_task_panic_stops_admission_without_another_stream() {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let address = listener.local_addr().unwrap();
        let stop = shutdown();
        let task = tokio::spawn(serve(
            listener,
            Router::new().route("/", get(panic_handler)),
            stop.clone(),
            TransportPolicy {
                max_connections: 1,
                header_timeout: Duration::from_secs(2),
                shutdown_grace: Duration::from_secs(2),
            },
        ));
        let client = TcpStream::connect(address).await.unwrap();
        let (mut sender, connection) = hyper::client::conn::http2::handshake(
            hyper_util::rt::TokioExecutor::new(),
            TokioIo::new(client),
        )
        .await
        .unwrap();
        let driver = tokio::spawn(connection);
        let request = hyper::Request::builder()
            .uri("http://localhost/")
            .body(Body::empty())
            .unwrap();
        let request_task = tokio::spawn(async move { sender.send_request(request).await });
        let error = tokio::time::timeout(Duration::from_secs(5), task)
            .await
            .expect("executor failure stops transport without another stream")
            .expect("transport owner joins")
            .unwrap_err();
        assert!(error.to_string().contains(STREAM_TASK_FAILURE));
        assert!(stop.is_stopping());
        request_task.abort();
        drop(request_task.await);
        driver.abort();
        drop(driver.await);
    }

    #[tokio::test]
    async fn socket_permit_precedes_accept_and_releases_on_drop() {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let address = listener.local_addr().unwrap();
        let permits = Arc::new(Semaphore::new(1));
        let _client = TcpStream::connect(address).await.unwrap();
        let (io, _) = accept(&listener, permits.clone()).await.unwrap();
        let _second = TcpStream::connect(address).await.unwrap();
        assert!(
            tokio::time::timeout(
                Duration::from_millis(20),
                accept(&listener, permits.clone())
            )
            .await
            .is_err()
        );
        drop(io);
        assert!(
            tokio::time::timeout(Duration::from_secs(1), accept(&listener, permits))
                .await
                .unwrap()
                .is_ok()
        );
    }

    #[tokio::test]
    async fn incomplete_first_request_releases_socket() {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let address = listener.local_addr().unwrap();
        let stop = shutdown();
        let task = tokio::spawn(serve(
            listener,
            Router::new(),
            stop.clone(),
            TransportPolicy {
                max_connections: 1,
                header_timeout: Duration::from_millis(50),
                shutdown_grace: Duration::from_secs(1),
            },
        ));
        let mut client = TcpStream::connect(address).await.unwrap();
        client.write_all(b"G").await.unwrap();
        let mut response = Vec::new();
        // A transport close or reset both release the incomplete request.
        let _read_result =
            tokio::time::timeout(Duration::from_secs(2), client.read_to_end(&mut response))
                .await
                .expect("incomplete request must close");
        stop.begin().await;
        task.await.unwrap().unwrap();
    }

    #[tokio::test]
    async fn graceful_http1_drain_finishes_admitted_request() {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let address = listener.local_addr().unwrap();
        let stop = shutdown();
        let entered = Arc::new(Notify::new());
        let release = Arc::new(Notify::new());
        let router = Router::new().route(
            "/",
            get({
                let entered = entered.clone();
                let release = release.clone();
                move || {
                    let entered = entered.clone();
                    let release = release.clone();
                    async move {
                        entered.notify_one();
                        release.notified().await;
                        "finished"
                    }
                }
            }),
        );
        let task = tokio::spawn(serve(
            listener,
            router,
            stop.clone(),
            TransportPolicy {
                max_connections: 1,
                header_timeout: Duration::from_secs(2),
                shutdown_grace: Duration::from_secs(2),
            },
        ));
        let mut client = TcpStream::connect(address).await.unwrap();
        client
            .write_all(b"GET / HTTP/1.1\r\nHost: localhost\r\n\r\n")
            .await
            .unwrap();
        tokio::time::timeout(Duration::from_secs(1), entered.notified())
            .await
            .unwrap();
        stop.begin().await;
        release.notify_one();
        let mut response = Vec::new();
        tokio::time::timeout(Duration::from_secs(3), client.read_to_end(&mut response))
            .await
            .unwrap()
            .unwrap();
        assert!(String::from_utf8_lossy(&response).contains("finished"));
        task.await.unwrap().unwrap();
    }

    #[tokio::test]
    async fn http2_stream_task_is_cancelled_before_forced_drain_returns() {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let address = listener.local_addr().unwrap();
        let stop = shutdown();
        let entered = Arc::new(Notify::new());
        let dropped = Arc::new(Notify::new());
        struct DropNotice(Arc<Notify>);
        impl Drop for DropNotice {
            fn drop(&mut self) {
                self.0.notify_one();
            }
        }
        let router = Router::new().route(
            "/",
            get({
                let entered = entered.clone();
                let dropped = dropped.clone();
                move |ConnectInfo(peer): ConnectInfo<SocketAddr>| {
                    let entered = entered.clone();
                    let dropped = dropped.clone();
                    async move {
                        assert!(peer.ip().is_loopback());
                        let _notice = DropNotice(dropped);
                        entered.notify_one();
                        std::future::pending::<&'static str>().await
                    }
                }
            }),
        );
        let task = tokio::spawn(serve(
            listener,
            router,
            stop.clone(),
            TransportPolicy {
                max_connections: 1,
                header_timeout: Duration::from_secs(2),
                shutdown_grace: Duration::from_millis(50),
            },
        ));
        let client = TcpStream::connect(address).await.unwrap();
        let (mut sender, connection) = hyper::client::conn::http2::handshake(
            hyper_util::rt::TokioExecutor::new(),
            TokioIo::new(client),
        )
        .await
        .unwrap();
        let driver = tokio::spawn(connection);
        let request = hyper::Request::builder()
            .uri("http://localhost/")
            .body(Body::empty())
            .unwrap();
        let request_task = tokio::spawn(async move { sender.send_request(request).await });
        tokio::time::timeout(Duration::from_secs(2), entered.notified())
            .await
            .unwrap();
        stop.begin().await;
        let result = tokio::time::timeout(Duration::from_secs(3), task)
            .await
            .unwrap()
            .unwrap();
        assert!(result.unwrap_err().to_string().contains("drain deadline"));
        // The transport must join the cancelled stream, not just issue abort.
        assert!(dropped.notified().now_or_never().is_some());
        request_task.abort();
        drop(request_task.await);
        driver.abort();
        drop(driver.await);
    }

    #[tokio::test]
    async fn forced_drain_aborts_pending_request_and_preserves_peer_identity() {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let address = listener.local_addr().unwrap();
        let stop = shutdown();
        let entered = Arc::new(Notify::new());
        let dropped = Arc::new(Notify::new());
        struct DropNotice(Arc<Notify>);
        impl Drop for DropNotice {
            fn drop(&mut self) {
                self.0.notify_one();
            }
        }
        let router = Router::new().route(
            "/",
            get({
                let entered = entered.clone();
                let dropped = dropped.clone();
                move |ConnectInfo(peer): ConnectInfo<SocketAddr>| {
                    let entered = entered.clone();
                    let dropped = dropped.clone();
                    async move {
                        assert!(peer.ip().is_loopback());
                        let _notice = DropNotice(dropped);
                        entered.notify_one();
                        std::future::pending::<&'static str>().await
                    }
                }
            }),
        );
        let task = tokio::spawn(serve(
            listener,
            router,
            stop.clone(),
            TransportPolicy {
                max_connections: 1,
                header_timeout: Duration::from_secs(2),
                shutdown_grace: Duration::from_millis(50),
            },
        ));
        let mut client = TcpStream::connect(address).await.unwrap();
        client
            .write_all(b"GET / HTTP/1.1\r\nHost: localhost\r\n\r\n")
            .await
            .unwrap();
        tokio::time::timeout(Duration::from_secs(1), entered.notified())
            .await
            .unwrap();
        stop.begin().await;
        let result = tokio::time::timeout(Duration::from_secs(3), task)
            .await
            .unwrap()
            .unwrap();
        assert!(result.unwrap_err().to_string().contains("drain deadline"));
        tokio::time::timeout(Duration::from_secs(1), dropped.notified())
            .await
            .unwrap();
    }
}
