//! Owner-provided Events diagnostics. The host chooses the scope and
//! schedules checks; backend schema and live-evidence rules stay here.
use chrono::Utc;
use rustok_core::events::{EventTransport, ReliabilityLevel};
use sea_orm::{ConnectionTrait, DatabaseConnection, Statement};

use crate::{EventDeliveryProfile, EventRuntime, OutboxQueueObserver};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum EventSchemaScope {
    Serving,
    RegistryWriter,
}

/// A fixed, read-only schema contract determined by the Events owner.
/// Table identifiers are never supplied by an operator or the host.
pub struct EventStorageReadiness {
    tables: &'static [&'static str],
}

impl EventStorageReadiness {
    pub fn for_profile(profile: EventDeliveryProfile, scope: EventSchemaScope) -> Self {
        let tables: &'static [&'static str] = match (profile, scope) {
            (EventDeliveryProfile::Outbox | EventDeliveryProfile::OutboxIggy, _) => &["sys_events"],
            (EventDeliveryProfile::Iggy, EventSchemaScope::RegistryWriter) => {
                &["iggy_journal_checkpoint", "iggy_event_publications"]
            }
            (EventDeliveryProfile::Iggy, EventSchemaScope::Serving) => &[
                "iggy_journal_checkpoint",
                "iggy_event_publications",
                "iggy_module_completions",
            ],
        };
        Self { tables }
    }

    /// Registry-only readiness follows the admitted writer, never a stale
    /// deployment preference. A memory publisher is not a registry writer.
    pub fn for_registry_writer(writer: Option<&dyn EventTransport>) -> Result<Self, String> {
        let profile = match writer.map(|writer| writer.reliability_level()) {
            Some(ReliabilityLevel::Outbox) => EventDeliveryProfile::Outbox,
            Some(ReliabilityLevel::Streaming) => EventDeliveryProfile::Iggy,
            _ => return Err("registry Events writer is not initialized".into()),
        };
        Ok(Self::for_profile(profile, EventSchemaScope::RegistryWriter))
    }

    pub fn required_tables(&self) -> &'static [&'static str] {
        self.tables
    }

    pub async fn check(&self, db: &DatabaseConnection) -> Result<(), String> {
        let backend = db.get_database_backend();
        for table in self.tables {
            let statement =
                Statement::from_string(backend, format!("SELECT 1 FROM {table} LIMIT 1"));
            if db.execute_raw(statement).await.is_err() {
                return Err(format!("required table `{table}` is unavailable"));
            }
        }
        Ok(())
    }
}

/// The host evaluates generic check results by these stable diagnostic names.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum EventModuleReadiness {
    Evidence(&'static [&'static str]),
    Inactive(&'static str),
}

pub fn module_readiness_contract(
    slug: &str,
    active_profile: Option<EventDeliveryProfile>,
) -> Option<EventModuleReadiness> {
    match slug {
        "events" => Some(EventModuleReadiness::Evidence(&["event_transport"])),
        // Only an admitted live standalone route disables the historical
        // queue; a desired profile or missing runtime is insufficient.
        "outbox" if active_profile == Some(EventDeliveryProfile::Iggy) => Some(
            EventModuleReadiness::Inactive("outbox inactive on standalone Iggy delivery profile"),
        ),
        "outbox" => Some(EventModuleReadiness::Evidence(&[
            "event_transport",
            "outbox_pending_lag",
        ])),
        _ => None,
    }
}

/// An admitted delivery route may contribute a lag probe. The queue
/// implementation and the signed-time comparison are private to Events.
pub struct DeliveryLagProbe {
    observer: OutboxQueueObserver,
    threshold: u64,
}

impl DeliveryLagProbe {
    pub fn for_transport(
        db: &DatabaseConnection,
        transport: &dyn EventTransport,
        threshold: u64,
    ) -> Option<Self> {
        OutboxQueueObserver::for_transport(db, transport).map(|observer| Self {
            observer,
            threshold,
        })
    }

    pub fn name(&self) -> &'static str {
        "outbox_pending_lag"
    }

    pub async fn check(&self) -> Result<(), String> {
        match self.observer.oldest_pending_at().await {
            Ok(Some(created_at)) => {
                let lag_seconds = (Utc::now() - created_at).num_seconds().max(0) as u64;
                if lag_seconds > self.threshold {
                    Err(format!(
                        "oldest pending outbox event lag {lag_seconds}s exceeds threshold {}s",
                        self.threshold
                    ))
                } else {
                    Ok(())
                }
            }
            Ok(None) => Ok(()),
            Err(_) => Err("outbox lag check failed".into()),
        }
    }
}

impl EventRuntime {
    pub fn delivery_lag_probe(
        &self,
        db: &DatabaseConnection,
        threshold: u64,
    ) -> Option<DeliveryLagProbe> {
        DeliveryLagProbe::for_transport(db, self.transport.as_ref(), threshold)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use rustok_core::events::MemoryTransport;

    #[tokio::test]
    async fn schema_contract_checks_only_the_selected_backend() {
        let db = sea_orm::Database::connect("sqlite::memory:").await.unwrap();
        let outbox = EventStorageReadiness::for_profile(
            EventDeliveryProfile::Outbox,
            EventSchemaScope::Serving,
        );
        assert_eq!(
            outbox.check(&db).await.unwrap_err(),
            "required table `sys_events` is unavailable"
        );
        db.execute_unprepared("CREATE TABLE sys_events (id INTEGER PRIMARY KEY)")
            .await
            .unwrap();
        outbox.check(&db).await.unwrap();
        let journal = EventStorageReadiness::for_profile(
            EventDeliveryProfile::Iggy,
            EventSchemaScope::RegistryWriter,
        );
        assert_eq!(
            journal.required_tables(),
            &["iggy_journal_checkpoint", "iggy_event_publications"]
        );
        assert!(
            journal
                .check(&db)
                .await
                .unwrap_err()
                .contains("iggy_journal_checkpoint")
        );
        for table in journal.required_tables() {
            db.execute_unprepared(&format!("CREATE TABLE {table} (id INTEGER PRIMARY KEY)"))
                .await
                .unwrap();
        }
        journal.check(&db).await.unwrap();
        let serving = EventStorageReadiness::for_profile(
            EventDeliveryProfile::Iggy,
            EventSchemaScope::Serving,
        );
        assert_eq!(
            serving.check(&db).await.unwrap_err(),
            "required table `iggy_module_completions` is unavailable"
        );
    }

    #[test]
    fn registry_contract_rejects_missing_and_memory_writers() {
        assert!(EventStorageReadiness::for_registry_writer(None).is_err());
        assert!(EventStorageReadiness::for_registry_writer(Some(&MemoryTransport::new())).is_err());
        let db = DatabaseConnection::default();
        let writer = rustok_outbox_storage::OutboxTransport::new(db);
        let contract = EventStorageReadiness::for_registry_writer(Some(&writer)).unwrap();
        assert_eq!(contract.required_tables(), &["sys_events"]);
    }

    #[test]
    fn module_readiness_requires_live_evidence_until_route_is_inactive() {
        for profile in [
            None,
            Some(EventDeliveryProfile::Outbox),
            Some(EventDeliveryProfile::OutboxIggy),
        ] {
            assert_eq!(
                module_readiness_contract("outbox", profile),
                Some(EventModuleReadiness::Evidence(&[
                    "event_transport",
                    "outbox_pending_lag"
                ]))
            );
        }
        assert!(matches!(
            module_readiness_contract("outbox", Some(EventDeliveryProfile::Iggy)),
            Some(EventModuleReadiness::Inactive(_))
        ));
        assert_eq!(
            module_readiness_contract("events", Some(EventDeliveryProfile::Iggy)),
            Some(EventModuleReadiness::Evidence(&["event_transport"]))
        );
        assert!(module_readiness_contract("unrelated", None).is_none());
    }
}
