//! Host-owned HTTP transport; routing and request policy remain in Axum.

use std::{
    future::Future,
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

#[derive(Clone, Copy)]
pub(super) struct TransportPolicy {
    max_connections: usize,
    header_timeout: Duration,
    shutdown_grace: Duration,
}

impl TransportPolicy {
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

type StreamTasks = Mutex<Option<JoinSet<()>>>;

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
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        let Some(tasks) = guard.as_mut() else { return };
        while let Some(result) = tasks.try_join_next() {
            observe_task(result);
        }
        tasks.spawn(async move {
            let _ = future.await;
        });
    }
}

fn observe_task(result: std::result::Result<(), JoinError>) {
    if let Err(error) = result
        && !error.is_cancelled()
    {
        tracing::error!(
            failure_code = "http_transport_task_failed",
            panicked = error.is_panic(),
            "HTTP transport task failed"
        );
    }
}

async fn join_tasks(tasks: &mut JoinSet<()>) {
    while let Some(result) = tasks.join_next().await {
        observe_task(result);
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
    tokio::select! {
        biased;
        _ = shutdown.wait() => {
            conn.as_mut().graceful_shutdown();
            let _ = conn.await;
            return;
        }
        result = &mut conn => {
            if result.is_err() { tracing::debug!("HTTP connection ended with transport error"); }
            return;
        }
        _ = first_request.notified() => {}
        _ = tokio::time::sleep_until(accepted_at + policy.header_timeout) => {
            tracing::debug!(failure_code = "http_first_request_timeout", "HTTP first request deadline expired");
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

pub(super) async fn serve(
    listener: TcpListener,
    router: Router,
    shutdown: HttpShutdown,
    policy: TransportPolicy,
) -> Result<()> {
    let permits = Arc::new(Semaphore::new(policy.max_connections));
    let registry = Arc::new(Mutex::new(Some(JoinSet::new())));
    let executor = ScopedExecutor(Arc::downgrade(&registry));
    let mut connections = JoinSet::new();
    loop {
        tokio::select! {
            biased;
            _ = shutdown.wait() => break,
            result = connections.join_next(), if !connections.is_empty() => {
                if let Some(result) = result { observe_task(result); }
            }
            accepted = accept(&listener, Arc::clone(&permits)) => {
                match accepted {
                    Ok((io, peer)) => {
                        if shutdown.is_stopping() { break; }
                        connections.spawn(connection(io, peer, router.clone(), shutdown.clone(), policy, executor.clone(), Instant::now()));
                    }
                    Err(error) => {
                        tracing::warn!(kind = ?error.kind(), "HTTP socket accept failed");
                        tokio::select! {
                            biased;
                            _ = shutdown.wait() => break,
                            _ = tokio::time::sleep(Duration::from_millis(250)) => {}
                        }
                    }
                }
            }
        }
    }
    drop(listener);
    let forced = tokio::time::timeout(policy.shutdown_grace, join_tasks(&mut connections))
        .await
        .is_err();
    if forced {
        tracing::error!(
            failure_code = "http_connection_drain_timeout",
            pending = connections.len(),
            "HTTP connection drain expired; aborting remaining tasks"
        );
        connections.abort_all();
    }

    // All connection futures have finished or received abort. Close executor
    // admission atomically before taking the remaining stream tasks.
    let mut streams = registry
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
        .take()
        .unwrap_or_default();
    streams.abort_all();
    let joined = tokio::time::timeout(ABORT_JOIN_GRACE, async {
        tokio::join!(join_tasks(&mut connections), join_tasks(&mut streams));
    })
    .await;
    if joined.is_err() {
        tracing::error!(
            failure_code = "http_transport_abort_join_timeout",
            "HTTP tasks did not finish within abort-join grace"
        );
        return Err(Error::Message(
            "HTTP transport abort-join deadline expired".into(),
        ));
    }
    if forced {
        return Err(Error::Message(
            "HTTP connection drain deadline expired".into(),
        ));
    }
    Ok(())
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
        let _ = request_task.await;
        driver.abort();
        let _ = driver.await;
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
