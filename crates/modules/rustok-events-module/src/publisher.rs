use std::sync::Arc;

use crate::{EventDeliveryProfile, EventModuleSelection};

use rustok_core::{
    Error, Result,
    events::{EventTransport, ReliabilityLevel, TransactionalEventBus},
};
#[cfg(feature = "iggy-publisher")]
use rustok_iggy::postgres_journal::PostgresJournalTransport;
#[cfg(all(test, feature = "outbox-publisher"))]
use rustok_outbox_storage::SysEvents;
use rustok_runtime::{HostRuntimeContext, db_clone};
use sea_orm::DatabaseConnection;
#[cfg(all(test, feature = "outbox-publisher"))]
use sea_orm::EntityTrait;

pub use rustok_events_embedded::{DatabaseEventWriter, database_publisher, database_transport};

/// Check the installer request against the existing database writer without
/// constructing a broker, starting workers or mutating the delivery profile.
pub async fn verify_installation_publisher_profile(
    db: &DatabaseConnection,
    requested: EventDeliveryProfile,
) -> Result<()> {
    let transport = database_transport(db).await?;
    match (requested, transport.reliability_level()) {
        (EventDeliveryProfile::Outbox, ReliabilityLevel::Outbox) => Ok(()),
        #[cfg(feature = "iggy-publisher")]
        (EventDeliveryProfile::Iggy, ReliabilityLevel::Streaming) => {
            PostgresJournalTransport::verify_installation_admission(db).await
        }
        _ => Err(Error::Validation(
            "Installer event delivery does not match the admitted database writer".into(),
        )),
    }
}

/// A registry-only host starts no delivery workers. An admitted Iggy journal
/// is authoritative even when this host has an older Outbox default, but an
/// explicit Iggy selection cannot use an Outbox publisher as a fallback.
pub async fn registry_database_transport(
    db: &DatabaseConnection,
    desired: EventDeliveryProfile,
    selection: &EventModuleSelection,
) -> Result<Arc<dyn EventTransport>> {
    selection
        .require_profile(desired)
        .map_err(|error| Error::Validation(error.to_string()))?;
    let transport = database_transport(db).await?;
    selection
        .require_resolved_writer(transport.reliability_level())
        .map_err(|error| Error::Validation(error.to_string()))?;
    if desired == EventDeliveryProfile::Iggy
        && transport.reliability_level() != ReliabilityLevel::Streaming
    {
        return Err(Error::Validation(
            "Iggy event runtime admission failed: start the Iggy journal worker and bind its broker before starting the registry host".into(),
        ));
    }
    Ok(transport)
}

/// Admit the SQL writer for an explicit Outbox (or historical drain) runtime.
/// A bound Iggy journal must never silently become an Outbox publisher.
#[cfg(feature = "outbox-publisher")]
pub async fn outbox_database_transport(db: &DatabaseConnection) -> Result<Arc<dyn EventTransport>> {
    let transport = database_transport(db).await?;
    if transport.reliability_level() != ReliabilityLevel::Outbox {
        return Err(Error::Validation(
            "The Iggy journal is bound. An Outbox profile requires a reverse cutover.".into(),
        ));
    }
    Ok(transport)
}

/// Uses the publisher already selected by a composed host when available.
pub async fn runtime_publisher(host: &HostRuntimeContext) -> Result<TransactionalEventBus> {
    if let Some(events) = host.shared_get::<TransactionalEventBus>() {
        return Ok(events);
    }
    database_publisher(&db_clone(host))
        .await
        .map(|(_, events)| events)
}

#[cfg(test)]
mod tests {
    use super::*;
    use sea_orm::Database;

    #[tokio::test]
    async fn registry_refuses_uninstalled_connector_before_database_access() {
        let db = DatabaseConnection::default();
        let error = registry_database_transport(
            &db,
            EventDeliveryProfile::Iggy,
            &EventModuleSelection::default(),
        )
        .await
        .err()
        .expect("missing connector must be rejected");
        assert!(
            error
                .to_string()
                .contains("Iggy Connector is not installed")
        );
    }

    #[cfg(feature = "outbox-publisher")]
    #[tokio::test]
    async fn registry_iggy_selection_never_falls_back_to_outbox() {
        let db = Database::connect("sqlite::memory:").await.unwrap();
        let error = registry_database_transport(
            &db,
            EventDeliveryProfile::Iggy,
            &EventModuleSelection::from_slugs(["iggy_connector"]),
        )
        .await
        .err()
        .expect("Iggy must require a bound journal");
        assert!(error.to_string().contains("bind its broker"));
        let transport = registry_database_transport(
            &db,
            EventDeliveryProfile::Outbox,
            &EventModuleSelection::default(),
        )
        .await
        .unwrap();
        assert_eq!(transport.reliability_level(), ReliabilityLevel::Outbox);
        assert_eq!(
            outbox_database_transport(&db)
                .await
                .unwrap()
                .reliability_level(),
            ReliabilityLevel::Outbox,
        );
    }

    #[cfg(feature = "outbox-publisher")]
    #[tokio::test]
    async fn installer_profile_does_not_fall_back_on_sqlite() {
        let db = Database::connect("sqlite::memory:").await.unwrap();
        verify_installation_publisher_profile(&db, EventDeliveryProfile::Outbox)
            .await
            .unwrap();
        assert!(
            verify_installation_publisher_profile(&db, EventDeliveryProfile::Iggy)
                .await
                .is_err()
        );
        assert!(
            verify_installation_publisher_profile(&db, EventDeliveryProfile::OutboxIggy)
                .await
                .is_err()
        );
    }

    #[cfg(feature = "outbox-publisher")]
    #[tokio::test]
    async fn selected_database_publishers_preserve_commit_and_rollback() {
        use rustok_core::{events::DomainEvent, generate_id};
        use rustok_outbox_storage::SysEventsMigration;
        use sea_orm::{ConnectOptions, TransactionTrait};
        use sea_orm_migration::{MigrationTrait, SchemaManager};

        let mut options = ConnectOptions::new("sqlite::memory:");
        options.max_connections(1).min_connections(1);
        let db = Database::connect(options).await.unwrap();
        SysEventsMigration
            .up(&SchemaManager::new(&db))
            .await
            .unwrap();
        let (delivery, publisher) = database_publisher(&db).await.unwrap();
        let host = HostRuntimeContext::new(db.clone());
        let runtime = runtime_publisher(&host).await.unwrap();
        assert_eq!(delivery, ReliabilityLevel::Outbox);
        assert_eq!(publisher.reliability_level(), Some(delivery));
        assert_eq!(runtime.reliability_level(), Some(delivery));

        let tenant_id = generate_id();
        let txn = db.begin().await.unwrap();
        let rolled_back = runtime
            .publish_in_tx_with_envelope_id(
                &txn,
                tenant_id,
                None,
                DomainEvent::TenantUpdated { tenant_id },
            )
            .await
            .unwrap();
        txn.rollback().await.unwrap();
        assert!(
            SysEvents::find_by_id(rolled_back)
                .one(&db)
                .await
                .unwrap()
                .is_none()
        );

        let txn = db.begin().await.unwrap();
        let committed = publisher
            .publish_in_tx_with_envelope_id(
                &txn,
                tenant_id,
                None,
                DomainEvent::TenantUpdated { tenant_id },
            )
            .await
            .unwrap();
        txn.commit().await.unwrap();
        let stored = SysEvents::find_by_id(committed)
            .one(&db)
            .await
            .unwrap()
            .expect("committed event");
        assert_eq!(stored.event_type, "tenant.updated");
        assert_eq!(stored.payload["tenant_id"], tenant_id.to_string());
        assert_eq!(SysEvents::find().all(&db).await.unwrap().len(), 1);
    }

    #[tokio::test]
    async fn sqlite_never_selects_an_uncompiled_publisher() {
        let db = Database::connect("sqlite::memory:").await.unwrap();
        let result = database_transport(&db).await;

        #[cfg(feature = "outbox-publisher")]
        assert_eq!(
            result.unwrap().reliability_level(),
            ReliabilityLevel::Outbox
        );

        #[cfg(not(feature = "outbox-publisher"))]
        assert!(
            result
                .err()
                .unwrap()
                .to_string()
                .contains("requires an admitted Iggy journal")
        );
    }
}
