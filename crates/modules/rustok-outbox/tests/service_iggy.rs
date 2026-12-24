#![cfg(feature = "service")]

use std::{fmt, io::Write, path::Path, time::Duration};

#[path = "support/owned_scope.rs"]
mod owned_scope;
use owned_scope::run_owned_scope;

use anyhow::{Context, Result, bail};
use rustok_events::{ContractEventPayload, DomainEvent, ProductIndexRefreshEvent};
use rustok_iggy::{
    ExternalConfig, IggyConfig, IggyMode, IggyTransport, PersistentContractConsumerGroup,
    TopologyConfig,
};
use rustok_outbox::{OutboxEventWriter, SysEvents, SysEventsMigration, entity::SysEventStatus};
use sea_orm::{
    ConnectOptions, ConnectionTrait, Database, DatabaseConnection, EntityTrait, TransactionTrait,
};
use sea_orm_migration::{MigrationTrait, SchemaManager};
use tokio::process::{Child, Command};
use url::Url;
use uuid::Uuid;

#[tokio::test]
#[ignore = "requires isolated PostgreSQL and Iggy fixtures"]
async fn standalone_relay_delivers_committed_product_facts_through_iggy() -> Result<()> {
    let admin_url = std::env::var("RUSTOK_OUTBOX_TEST_POSTGRES_ADMIN_URL")?;
    let database_name = format!("outbox_{}", Uuid::new_v4().simple());
    let mut url = Url::parse(&admin_url)?;
    if !matches!(url.scheme(), "postgres" | "postgresql") {
        bail!("Outbox fixture requires an explicit disposable PostgreSQL admin URL");
    }
    url.set_path(&database_name);

    let config = IggyConfig {
        mode: IggyMode::External,
        external: ExternalConfig {
            addresses: vec![std::env::var("RUSTOK_OUTBOX_TEST_IGGY_ADDRESS")?],
            username: std::env::var("RUSTOK_OUTBOX_TEST_IGGY_USERNAME")?,
            password: std::env::var("RUSTOK_OUTBOX_TEST_IGGY_PASSWORD")?,
            ..Default::default()
        },
        topology: TopologyConfig {
            stream_name: format!("outbox-{}", Uuid::new_v4().simple()),
            domain_partitions: 1,
            ..Default::default()
        },
        ..Default::default()
    };
    // Keep credentials in an exclusively acquired, private temporary file.
    let mut config_file = tempfile::NamedTempFile::new()?;
    config_file.write_all(&serde_json::to_vec(&config)?)?;
    config_file.flush()?;

    let recovery_name = database_name.clone();
    run_owned_scope(
        &recovery_name,
        async move {
            let admin = connect_fixture(&admin_url).await?;
            // Exclusive creation MUST succeed before returning an owned resource.
            // On collision or uncertain creation, no cleanup may drop this name.
            tokio::time::timeout(
                CLEANUP_TIMEOUT,
                admin.execute_unprepared(&format!("CREATE DATABASE \"{database_name}\"")),
            )
            .await
            .context("Outbox exclusive database creation timed out")??;
            Ok(OwnedRelayFixture {
                admin,
                database_name,
                url,
                config_file,
                database: None,
                broker: None,
                consumer: None,
                relay: None,
            })
        },
        move |fixture| Box::pin(verify_delivery(fixture, config)),
        |fixture| fixture.cleanup(),
    )
    .await
    .with_context(|| format!("Outbox disposable database candidate '{recovery_name}'"))?;
    Ok(())
}

const CLEANUP_TIMEOUT: Duration = Duration::from_secs(5);

async fn connect_fixture(url: &str) -> Result<DatabaseConnection> {
    let mut options = ConnectOptions::new(url.to_owned());
    options
        .connect_timeout(CLEANUP_TIMEOUT)
        .acquire_timeout(CLEANUP_TIMEOUT)
        .sqlx_logging(false);
    Ok(Database::connect(options).await?)
}

struct OwnedRelayFixture {
    admin: DatabaseConnection,
    database_name: String,
    url: Url,
    config_file: tempfile::NamedTempFile,
    database: Option<DatabaseConnection>,
    broker: Option<IggyTransport>,
    consumer: Option<PersistentContractConsumerGroup>,
    relay: Option<Child>,
}

struct RelayCleanupError {
    failures: Vec<(&'static str, anyhow::Error)>,
}

impl fmt::Display for RelayCleanupError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let stages: Vec<_> = self.failures.iter().map(|(stage, _)| *stage).collect();
        write!(f, "Outbox fixture cleanup failed: {}", stages.join(", "))
    }
}

impl fmt::Debug for RelayCleanupError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        fmt::Display::fmt(self, f)
    }
}

impl std::error::Error for RelayCleanupError {}

async fn stop_relay(relay: &mut Option<Child>) -> Result<()> {
    if let Some(child) = relay.as_mut() {
        tokio::time::timeout(CLEANUP_TIMEOUT, async {
            if child.try_wait()?.is_none() {
                child.kill().await?;
            }
            Ok::<_, std::io::Error>(())
        })
        .await
        .context("Outbox relay reap timed out")??;
    }
    *relay = None;
    Ok(())
}

impl OwnedRelayFixture {
    async fn cleanup(mut self) -> Result<()> {
        let mut failures = Vec::new();
        let reaped = match stop_relay(&mut self.relay).await {
            Ok(()) => true,
            Err(error) => {
                failures.push(("relay exit unconfirmed; database retained", error));
                false
            }
        };
        if let Some(consumer) = self.consumer.take() {
            let shutdown = tokio::time::timeout(CLEANUP_TIMEOUT, consumer.shutdown())
                .await
                .context("Outbox consumer shutdown timed out")
                .and_then(|result| result.map_err(Into::into));
            if let Err(error) = shutdown {
                failures.push(("consumer shutdown", error));
            }
        }
        if let Some(broker) = self.broker.take() {
            let shutdown = tokio::time::timeout(CLEANUP_TIMEOUT, broker.shutdown())
                .await
                .context("Outbox broker shutdown timed out")
                .and_then(|result| result.map_err(Into::into));
            if let Err(error) = shutdown {
                failures.push(("broker shutdown", error));
            }
        }
        if let Some(database) = self.database.take() {
            let close = tokio::time::timeout(CLEANUP_TIMEOUT, database.close())
                .await
                .context("Outbox database close timed out")
                .and_then(|result| result.map_err(Into::into));
            if let Err(error) = close {
                failures.push(("database close", error));
            }
        }
        // Do not race a child whose exit could not be confirmed. Only this
        // exclusively created database is eligible for DROP.
        if reaped {
            let statement = format!(
                "DROP DATABASE IF EXISTS \"{}\" WITH (FORCE)",
                self.database_name
            );
            let drop_database =
                tokio::time::timeout(CLEANUP_TIMEOUT, self.admin.execute_unprepared(&statement))
                    .await
                    .context("Outbox database drop timed out")
                    .and_then(|result| result.map_err(Into::into));
            if let Err(error) = drop_database {
                failures.push(("database drop", error));
            }
        }
        let close = tokio::time::timeout(CLEANUP_TIMEOUT, self.admin.close())
            .await
            .context("Outbox admin close timed out")
            .and_then(|result| result.map_err(Into::into));
        if let Err(error) = close {
            failures.push(("admin close", error));
        }
        if let Err(error) = self.config_file.close() {
            failures.push(("private config cleanup", error.into()));
        }
        if failures.is_empty() {
            Ok(())
        } else {
            Err(RelayCleanupError { failures }.into())
        }
    }
}

async fn verify_delivery(fixture: &mut OwnedRelayFixture, config: IggyConfig) -> Result<()> {
    let database = connect_fixture(fixture.url.as_str()).await?;
    fixture.database = Some(database.clone());
    SysEventsMigration
        .up(&SchemaManager::new(&database))
        .await?;
    fixture.broker = Some(
        tokio::time::timeout(Duration::from_secs(15), IggyTransport::new(config))
            .await
            .context("Iggy fixture did not become ready")??,
    );
    let broker = fixture.broker.as_ref().context("owned Iggy broker")?;
    fixture.consumer = Some(
        broker
            .open_persistent_contract_consumer_group("outbox-service-test", "domain")
            .await?,
    );
    let consumer = fixture.consumer.as_ref().context("owned consumer")?;
    let tenant_id = Uuid::new_v4();
    let product_id = Uuid::new_v4();
    fixture.relay = Some(start_relay(
        fixture.url.as_str(),
        fixture.config_file.path(),
    )?);

    let first = commit_product_events(&database, tenant_id, product_id, 1).await?;
    verify_received(
        consumer,
        fixture.relay.as_mut().context("owned relay")?,
        &database,
        first,
    )
    .await?;
    stop_relay(&mut fixture.relay).await?;

    let second = commit_product_events(&database, tenant_id, product_id, 2).await?;
    assert_eq!(
        SysEvents::find_by_id(second.refresh)
            .one(&database)
            .await?
            .context("pending refresh")?
            .status,
        SysEventStatus::Pending
    );
    fixture.relay = Some(start_relay(
        fixture.url.as_str(),
        fixture.config_file.path(),
    )?);
    verify_received(
        consumer,
        fixture.relay.as_mut().context("owned relay")?,
        &database,
        second,
    )
    .await?;
    stop_relay(&mut fixture.relay).await?;
    Ok(())
}

fn start_relay(database_url: &str, config_path: &Path) -> Result<Child> {
    Ok(Command::new(env!("CARGO_BIN_EXE_rustok-outbox-service"))
        .env("RUSTOK_OUTBOX_DATABASE_URL", database_url)
        .env("RUSTOK_OUTBOX_IGGY_CONFIG_PATH", config_path)
        .kill_on_drop(true)
        .spawn()?)
}

struct ProductEvents {
    tenant_id: Uuid,
    product_id: Uuid,
    root: Uuid,
    refresh: Uuid,
    source_version: u64,
}

async fn commit_product_events(
    database: &DatabaseConnection,
    tenant_id: Uuid,
    product_id: Uuid,
    source_version: u64,
) -> Result<ProductEvents> {
    let txn = database.begin().await?;
    let root = OutboxEventWriter::publish_root_in_tx_with_envelope_id(
        &txn,
        tenant_id,
        None,
        DomainEvent::ProductUpdated { product_id },
    )
    .await?;
    let refresh = Uuid::new_v4();
    OutboxEventWriter::publish_contract_once_direct_in_tx_with_envelope_id_and_causation(
        &txn,
        refresh,
        tenant_id,
        None,
        root,
        ProductIndexRefreshEvent::LocaleRefreshRequested {
            product_id,
            locale: "en".to_owned(),
            source_version,
        },
    )
    .await
    .map_err(|error| anyhow::anyhow!("refresh write failed: {error:?}"))?;
    txn.commit().await?;
    Ok(ProductEvents {
        tenant_id,
        product_id,
        root,
        refresh,
        source_version,
    })
}

async fn verify_received(
    consumer: &PersistentContractConsumerGroup,
    relay: &mut Child,
    database: &DatabaseConnection,
    events: ProductEvents,
) -> Result<()> {
    let ProductEvents {
        tenant_id,
        product_id,
        root,
        refresh,
        source_version,
    } = events;
    tokio::time::timeout(Duration::from_secs(30), async {
        let mut root_received = false;
        let mut refresh_received = false;
        while !(root_received && refresh_received) {
            if let Some(exit) = relay.try_wait()? {
                bail!("Outbox relay exited: {exit}");
            }
            let Some(delivered) = consumer.receive().await? else {
                tokio::time::sleep(Duration::from_millis(50)).await;
                continue;
            };
            let envelope = &delivered.envelope;
            assert_eq!(delivered.partition, 1);
            assert_eq!(envelope.tenant_id(), tenant_id);
            if envelope.id() == root && !root_received {
                assert_eq!(
                    envelope.payload()?,
                    &ContractEventPayload::Root(DomainEvent::ProductUpdated { product_id })
                );
                root_received = true;
            } else if envelope.id() == refresh && !refresh_received {
                assert_eq!(envelope.causation_id(), Some(root));
                assert_eq!(
                    envelope.payload()?,
                    &ContractEventPayload::ProductIndexRefresh(
                        ProductIndexRefreshEvent::LocaleRefreshRequested {
                            product_id,
                            locale: "en".to_owned(),
                            source_version
                        }
                    )
                );
                refresh_received = true;
            } else {
                bail!(
                    "Unexpected Outbox envelope in the isolated Iggy stream: {}",
                    envelope.id()
                );
            }
            consumer.acknowledge(&delivered).await?;
        }
        for id in [root, refresh] {
            loop {
                let status = SysEvents::find_by_id(id)
                    .one(database)
                    .await?
                    .context("Outbox event is missing")?
                    .status;
                if status == SysEventStatus::Dispatched {
                    break;
                }
                tokio::time::sleep(Duration::from_millis(50)).await;
            }
        }
        Ok(())
    })
    .await
    .context("Outbox events did not reach Iggy")?
}
