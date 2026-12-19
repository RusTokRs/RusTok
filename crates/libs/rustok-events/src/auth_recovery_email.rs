//! Auth-owned recovery admission: opaque identity only, no contact or credential data.
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};
use uuid::Uuid;

use crate::contract::{ContractEventPayload, EventContract, sealed};
use crate::{
    EventSchema, EventValidationError, FieldSchema, ValidateEvent, validation::validators,
};

pub const AUTH_RECOVERY_EMAIL_REQUESTED_EVENT_TYPE: &str = "auth.recovery_email.requested";

pub const AUTH_RECOVERY_EMAIL_EVENT_SCHEMA: EventSchema = EventSchema {
    event_type: AUTH_RECOVERY_EMAIL_REQUESTED_EVENT_TYPE,
    version: 1,
    description: "An Auth recovery email intent was admitted.",
    fields: &[FieldSchema {
        name: "intent_id",
        data_type: "uuid",
        optional: false,
    }],
};

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct AuthRecoveryEmailEvent {
    pub intent_id: Uuid,
}

impl sealed::Sealed for AuthRecoveryEmailEvent {}

impl EventContract for AuthRecoveryEmailEvent {
    fn event_type(&self) -> &'static str {
        AUTH_RECOVERY_EMAIL_REQUESTED_EVENT_TYPE
    }

    fn schema_version(&self) -> u16 {
        AUTH_RECOVERY_EMAIL_EVENT_SCHEMA.version
    }

    fn into_contract_payload(self) -> ContractEventPayload {
        ContractEventPayload::AuthRecoveryEmail(self)
    }
}

impl ValidateEvent for AuthRecoveryEmailEvent {
    fn validate(&self) -> Result<(), EventValidationError> {
        validators::validate_not_nil_uuid("intent_id", &self.intent_id)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::ContractEventEnvelope;

    #[test]
    fn exact_opaque_event_requires_module_acknowledgement() {
        let intent_id = Uuid::new_v4();
        let tenant_id = Uuid::new_v4();
        let event = AuthRecoveryEmailEvent { intent_id };
        let envelope =
            ContractEventEnvelope::new_with_envelope_id(intent_id, tenant_id, None, event.clone())
                .unwrap();
        assert_eq!(envelope.id(), intent_id);
        assert_eq!(envelope.correlation_id(), intent_id);
        assert_eq!(envelope.tenant_id(), tenant_id);
        assert_eq!(
            envelope.event_type(),
            AUTH_RECOVERY_EMAIL_REQUESTED_EVENT_TYPE
        );
        assert!(envelope.payload().unwrap().requires_module_delivery());
        let wire = serde_json::to_value(&envelope).unwrap();
        assert_eq!(
            wire["event"]["event"],
            serde_json::json!({"intent_id": intent_id})
        );
        let decoded: ContractEventEnvelope = serde_json::from_value(wire).unwrap();
        assert_eq!(
            decoded.payload().unwrap(),
            &ContractEventPayload::AuthRecoveryEmail(event)
        );
        assert_eq!(
            crate::event_schema(AUTH_RECOVERY_EMAIL_REQUESTED_EVENT_TYPE)
                .unwrap()
                .fields
                .len(),
            1
        );
    }

    #[test]
    fn rejects_nil_mismatched_identity_and_extra_payload_fields() {
        let tenant = Uuid::new_v4();
        let id = Uuid::new_v4();
        assert!(
            AuthRecoveryEmailEvent {
                intent_id: Uuid::nil()
            }
            .validate()
            .is_err()
        );
        assert!(
            ContractEventEnvelope::new_with_envelope_id(
                Uuid::new_v4(),
                tenant,
                None,
                AuthRecoveryEmailEvent { intent_id: id },
            )
            .is_err()
        );
        assert!(
            ContractEventEnvelope::new_with_envelope_id(
                id,
                tenant,
                Some(Uuid::new_v4()),
                AuthRecoveryEmailEvent { intent_id: id },
            )
            .is_err()
        );
        assert!(
            serde_json::from_value::<AuthRecoveryEmailEvent>(
                serde_json::json!({"intent_id": id, "recipient": "private@example.test"})
            )
            .is_err()
        );
    }
}
