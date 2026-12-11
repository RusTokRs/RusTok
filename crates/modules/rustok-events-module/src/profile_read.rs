//! Read-only deployment profile persistence, independent of delivery backends.
use sea_orm::{ConnectionTrait, EntityTrait};

use crate::EventDeliveryProfile;
use crate::event_delivery_settings::Entity;

pub(crate) const SINGLETON_ID: i32 = 1;

#[derive(Debug)]
pub enum EventDeliverySettingsError {
    InvalidProfile(String),
    IggyNotConfigured(String),
    JournalUnavailable,
    OutboxDrainRequired,
    ReverseCutoverRequired,
    Database(sea_orm::DbErr),
}

impl std::fmt::Display for EventDeliverySettingsError {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::InvalidProfile(value) => write!(
                formatter,
                "invalid event delivery profile `{value}`; select outbox or iggy"
            ),
            Self::IggyNotConfigured(reason) => write!(
                formatter,
                "Configure the Iggy connector before selecting this profile: {reason}"
            ),
            Self::JournalUnavailable => write!(
                formatter,
                "Configure the PostgreSQL journal and initialize its checkpoint before selecting Iggy"
            ),
            Self::OutboxDrainRequired => {
                write!(
                    formatter,
                    "Finish processing pending Outbox deliveries before selecting Iggy"
                )
            }
            Self::ReverseCutoverRequired => {
                write!(
                    formatter,
                    "Returning from Iggy to Outbox requires a reverse cutover"
                )
            }
            Self::Database(error) => {
                write!(formatter, "event delivery settings database error: {error}")
            }
        }
    }
}

impl From<sea_orm::DbErr> for EventDeliverySettingsError {
    fn from(value: sea_orm::DbErr) -> Self {
        Self::Database(value)
    }
}

/// Read the deployment's persisted profile, using the bootstrap default only
/// if the singleton has not yet been initialized.
pub async fn desired_profile(
    db: &impl ConnectionTrait,
    default_profile: EventDeliveryProfile,
) -> Result<EventDeliveryProfile, EventDeliverySettingsError> {
    match Entity::find_by_id(SINGLETON_ID).one(db).await? {
        Some(row) => EventDeliveryProfile::parse_persisted(&row.profile)
            .ok_or(EventDeliverySettingsError::InvalidProfile(row.profile)),
        None => Ok(default_profile),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use sea_orm::Database;

    #[tokio::test]
    async fn stored_profile_overrides_bootstrap_default_without_a_backend() {
        let db = Database::connect("sqlite::memory:").await.unwrap();
        db.execute_unprepared(
            "CREATE TABLE event_delivery_settings (id INTEGER PRIMARY KEY, profile TEXT NOT NULL, updated_by TEXT, created_at TEXT NOT NULL, updated_at TEXT NOT NULL)"
        ).await.unwrap();
        assert_eq!(
            desired_profile(&db, EventDeliveryProfile::Outbox)
                .await
                .unwrap(),
            EventDeliveryProfile::Outbox
        );
        db.execute_unprepared(
            "INSERT INTO event_delivery_settings (id, profile, created_at, updated_at) VALUES (1, 'iggy', '2026-01-01T00:00:00+00:00', '2026-01-01T00:00:00+00:00')"
        ).await.unwrap();
        assert_eq!(
            desired_profile(&db, EventDeliveryProfile::Outbox)
                .await
                .unwrap(),
            EventDeliveryProfile::Iggy
        );
        db.execute_unprepared(
            "UPDATE event_delivery_settings SET profile = 'unsupported' WHERE id = 1",
        )
        .await
        .unwrap();
        assert!(matches!(
            desired_profile(&db, EventDeliveryProfile::Outbox).await,
            Err(EventDeliverySettingsError::InvalidProfile(_))
        ));
    }
}
