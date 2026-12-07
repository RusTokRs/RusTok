//! Committed Channel revision that the SalesChannel Index listener must observe.

use schemars::JsonSchema;
use serde::{Deserialize, Serialize};
use uuid::Uuid;

use crate::contract::{ContractEventPayload, EventContract, sealed};
use crate::{
    EventSchema, EventValidationError, FieldSchema, ValidateEvent, validation::validators,
};

pub const SALES_CHANNEL_INDEX_REFRESH_EVENT_TYPE: &str =
    "channel.index.sales_channel_refresh_requested";
const SCHEMA_VERSION: u16 = 1;

pub const SALES_CHANNEL_INDEX_EVENT_SCHEMA: EventSchema = EventSchema {
    event_type: SALES_CHANNEL_INDEX_REFRESH_EVENT_TYPE,
    version: SCHEMA_VERSION,
    description: "Refresh one SalesChannel from its authoritative live row or retained delete, at or above the committed owner revision.",
    fields: &[
        FieldSchema {
            name: "channel_id",
            data_type: "uuid",
            optional: false,
        },
        FieldSchema {
            name: "source_version",
            data_type: "uint64",
            optional: false,
        },
    ],
};

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct SalesChannelIndexRefreshEvent {
    pub channel_id: Uuid,
    pub source_version: u64,
}

impl sealed::Sealed for SalesChannelIndexRefreshEvent {}

impl EventContract for SalesChannelIndexRefreshEvent {
    fn event_type(&self) -> &'static str {
        SALES_CHANNEL_INDEX_REFRESH_EVENT_TYPE
    }
    fn schema_version(&self) -> u16 {
        SCHEMA_VERSION
    }
    fn into_contract_payload(self) -> ContractEventPayload {
        ContractEventPayload::SalesChannelIndexRefresh(self)
    }
}

impl ValidateEvent for SalesChannelIndexRefreshEvent {
    fn validate(&self) -> Result<(), EventValidationError> {
        validators::validate_not_nil_uuid("channel_id", &self.channel_id)?;
        if !(1..=i64::MAX as u64).contains(&self.source_version) {
            return Err(EventValidationError::InvalidValue(
                "source_version",
                "expected a positive Channel revision".into(),
            ));
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::ContractEventEnvelope;

    #[test]
    fn refresh_contract_is_validated_and_requires_module_acknowledgement() {
        let event = SalesChannelIndexRefreshEvent {
            channel_id: Uuid::new_v4(),
            source_version: 3,
        };
        let tenant = Uuid::new_v4();
        let envelope = ContractEventEnvelope::new(tenant, None, event.clone()).unwrap();
        let decoded: ContractEventEnvelope =
            serde_json::from_value(serde_json::to_value(envelope).unwrap()).unwrap();
        assert_eq!(decoded.tenant_id(), tenant);
        let payload = decoded.payload().unwrap();
        assert_eq!(
            payload,
            &ContractEventPayload::SalesChannelIndexRefresh(event.clone())
        );
        assert!(payload.requires_module_delivery());
        for source_version in [0, i64::MAX as u64 + 1] {
            assert!(
                SalesChannelIndexRefreshEvent {
                    source_version,
                    ..event.clone()
                }
                .validate()
                .is_err()
            );
        }
        assert!(
            SalesChannelIndexRefreshEvent {
                channel_id: Uuid::nil(),
                ..event
            }
            .validate()
            .is_err()
        );
    }
}
