use std::{
    io,
    str::FromStr,
    time::{Duration, Instant},
};

use sea_orm::{
    TransactionTrait,
    sqlx::postgres::{PgConnectOptions, PgPoolOptions},
};
use tokio::{
    io::{AsyncRead, AsyncReadExt, AsyncWrite, AsyncWriteExt, copy},
    net::{TcpListener, TcpStream},
    sync::watch,
    task::JoinSet,
    time::{sleep, timeout},
};

use super::*;
use crate::{IndexQueryExecutionError, LocalizedEntityQuery};

async fn forward_replies(
    mut input: impl AsyncRead + Unpin,
    mut output: impl AsyncWrite + Unpin,
    mut enabled: watch::Receiver<bool>,
) -> io::Result<()> {
    let mut bytes = [0; 8192];
    loop {
        let n = input.read(&mut bytes).await?;
        if n == 0 {
            return output.shutdown().await;
        }
        enabled
            .wait_for(|open| *open)
            .await
            .map_err(io::Error::other)?;
        output.write_all(&bytes[..n]).await?;
    }
}

#[tokio::test]
#[ignore = "requires a disposable PostgreSQL database on loopback"]
async fn postgres_localized_page_deadline_does_not_wait_for_a_stalled_sql_reply() -> TestResult<()>
{
    let database = PostgresTestDb::setup().await?;
    let result = exercise_stalled_page_reply(&database).await;
    let cleanup = database.cleanup().await;
    result?;
    cleanup
}

async fn exercise_stalled_page_reply(database: &PostgresTestDb) -> TestResult<()> {
    let fixture = Fixture::new();
    let ordinary = query(vec![root_path("id")], None, Vec::new());
    let schema = &fixture.registry.get(&ordinary.schema).unwrap().schema;
    PostgresSchemaRegistrationStore::new(database.db.clone())
        .register(TENANT, schema)
        .await?;
    let localized = LocalizedEntityQuery::new(ordinary, None, None);

    // Gate only server-to-client bytes. PostgreSQL still receives and times out
    // its SQL; the driver cannot receive that result while the gate is closed.
    let options = PgConnectOptions::from_str(&postgres::database_url()?)?;
    let upstream = (options.get_host().to_owned(), options.get_port());
    let proxy = TcpListener::bind(("127.0.0.1", 0)).await?;
    let proxy_port = proxy.local_addr()?.port();
    let (forward, incoming) = watch::channel(true);
    let mut relay: JoinSet<io::Result<()>> = JoinSet::new();
    relay.spawn(async move {
        let mut connections = JoinSet::new();
        loop {
            tokio::select! {
                accepted = proxy.accept() => {
                    let (client, _) = accepted?;
                    let server = TcpStream::connect((upstream.0.as_str(), upstream.1)).await?;
                    let incoming = incoming.clone();
                    connections.spawn(async move {
                        let (mut client_in, client_out) = client.into_split();
                        let (server_in, mut server_out) = server.into_split();
                        tokio::try_join!(
                            async {
                                copy(&mut client_in, &mut server_out).await?;
                                server_out.shutdown().await
                            },
                            forward_replies(server_in, client_out, incoming),
                        )?;
                        Ok::<(), io::Error>(())
                    });
                }
                finished = connections.join_next(), if !connections.is_empty() => {
                    if let Some(result) = finished {
                        match result.map_err(io::Error::other)? {
                            Ok(()) => {}
                            Err(error) if matches!(error.kind(), io::ErrorKind::BrokenPipe | io::ErrorKind::ConnectionReset) => {}
                            Err(error) => return Err(error),
                        }
                    }
                }
            }
        }
    });

    let pool = PgPoolOptions::new()
        .max_connections(1)
        .connect_with(options.host("127.0.0.1").port(proxy_port).options([
            ("search_path", database.schema_name.as_str()),
            ("statement_timeout", "0"),
        ]))
        .await?;
    let reader = sea_orm::SqlxPostgresConnector::from_sqlx_postgres_pool(pool.clone());
    let pid: i32 = sea_orm::sqlx::query_scalar("SELECT pg_backend_pid()")
        .fetch_one(&pool)
        .await?;
    let port = PostgresIndexQueryPort::new(reader.clone(), fixture.registry);
    let lock = database.db.begin().await?;
    lock.execute_unprepared("LOCK TABLE index_entities IN ACCESS EXCLUSIVE MODE")
        .await?;
    let request = port
        .execute_localized_query_before(localized.clone(), Instant::now() + Duration::from_secs(2));
    tokio::pin!(request);

    let observe = timeout(Duration::from_secs(1), async {
        loop {
            let row = database.db.query_one_raw(Statement::from_sql_and_values(
                DbBackend::Postgres,
                "SELECT EXISTS (SELECT 1 FROM pg_stat_activity WHERE pid = $1 AND wait_event_type = 'Lock') AS waiting",
                [pid.into()],
            )).await?.ok_or("missing lock observation")?;
            if row.try_get::<bool>("", "waiting")? {
                return Ok::<(), Box<dyn std::error::Error + Send + Sync>>(());
            }
            sleep(Duration::from_millis(10)).await;
        }
    });
    tokio::select! {
        result = &mut request => return Err(format!("request ended before the transport stall: {result:?}").into()),
        observed = observe => observed??,
    }
    forward.send(false)?;
    let result = timeout(Duration::from_secs(3), &mut request).await;
    forward.send(true)?;
    lock.rollback().await?;
    assert!(matches!(
        result?,
        Err(IndexQueryExecutionError::BudgetExceeded { stage: "page" })
    ));
    let page = port
        .execute_localized_query_before(localized, Instant::now() + Duration::from_secs(2))
        .await?;
    assert_eq!(page.exact_count, Some(0));
    reader.close().await?;
    Ok(())
}
