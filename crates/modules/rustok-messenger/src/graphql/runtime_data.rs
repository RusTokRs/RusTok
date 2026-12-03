use rustok_api::graphql::GraphqlRuntimeInputs;
use rustok_core::events::TransactionalEventBus;
use std::sync::Arc;

use crate::controllers::realtime::MessengerRoomHub;
use crate::e2ee::DeviceKeyRegistry;
use crate::services::MessengerService;

/// Manifest-attached runtime capabilities for the Messenger GraphQL schema.
#[derive(Clone)]
pub struct MessengerGraphqlRuntimeData {
    pub device_keys: Arc<DeviceKeyRegistry>,
    pub room_hub: Arc<MessengerRoomHub>,
    pub(super) service: MessengerService,
}

/// Error returned when initializing Messenger GraphQL runtime data fails.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
#[error("{0}")]
pub struct MessengerGraphqlRuntimeError(pub String);

impl From<&str> for MessengerGraphqlRuntimeError {
    fn from(s: &str) -> Self {
        Self(s.to_string())
    }
}

/// Attach the shared owner service and real-time room hub to the GraphQL schema.
pub fn attach_schema_data(
    inputs: &GraphqlRuntimeInputs,
) -> Result<MessengerGraphqlRuntimeData, MessengerGraphqlRuntimeError> {
    let events = inputs
        .shared_get::<TransactionalEventBus>()
        .ok_or_else(|| {
            MessengerGraphqlRuntimeError::from(
                "Messenger GraphQL requires the host event publisher",
            )
        })?;
    let device_keys = inputs
        .shared_get::<Arc<DeviceKeyRegistry>>()
        .unwrap_or_else(|| Arc::new(DeviceKeyRegistry::new()));
    let room_hub = inputs
        .shared_get::<Arc<MessengerRoomHub>>()
        .unwrap_or_else(|| Arc::new(MessengerRoomHub::new()));

    Ok(MessengerGraphqlRuntimeData {
        service: MessengerService::with_event_bus(inputs.db_clone(), 1, events)
            .with_device_keys(Arc::clone(&device_keys)),
        device_keys,
        room_hub,
    })
}
