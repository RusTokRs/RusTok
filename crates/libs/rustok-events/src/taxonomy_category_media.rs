//! Taxonomy-owned committed detachment fact. An assignment UUID is never reused.
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};
use uuid::Uuid;

use crate::contract::{ContractEventPayload, EventContract, sealed};
use crate::{
    EventSchema, EventValidationError, FieldSchema, ValidateEvent, validation::validators,
};

pub const TAXONOMY_CATEGORY_MEDIA_DETACHED_EVENT_TYPE: &str = "taxonomy.category_media.detached";

pub const TAXONOMY_CATEGORY_MEDIA_DETACHED_EVENT_SCHEMA: EventSchema = EventSchema {
    event_type: TAXONOMY_CATEGORY_MEDIA_DETACHED_EVENT_TYPE,
    version: 1,
    description: "A Taxonomy Category Media assignment was durably detached.",
    fields: &[
        FieldSchema {
            name: "assignment_id",
            data_type: "uuid",
            optional: false,
        },
        FieldSchema {
            name: "media_id",
            data_type: "uuid",
            optional: false,
        },
    ],
};

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct TaxonomyCategoryMediaDetachedEvent {
    pub assignment_id: Uuid,
    pub media_id: Uuid,
}

impl sealed::Sealed for TaxonomyCategoryMediaDetachedEvent {}

impl EventContract for TaxonomyCategoryMediaDetachedEvent {
    fn event_type(&self) -> &'static str {
        TAXONOMY_CATEGORY_MEDIA_DETACHED_EVENT_TYPE
    }

    fn schema_version(&self) -> u16 {
        TAXONOMY_CATEGORY_MEDIA_DETACHED_EVENT_SCHEMA.version
    }

    fn into_contract_payload(self) -> ContractEventPayload {
        ContractEventPayload::TaxonomyCategoryMediaDetached(self)
    }
}

impl ValidateEvent for TaxonomyCategoryMediaDetachedEvent {
    fn validate(&self) -> Result<(), EventValidationError> {
        validators::validate_not_nil_uuid("assignment_id", &self.assignment_id)?;
        validators::validate_not_nil_uuid("media_id", &self.media_id)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::ContractEventEnvelope;

    #[test]
    fn detachment_requires_exact_identity_and_acknowledged_delivery() {
        let tenant = Uuid::new_v4();
        let fact = TaxonomyCategoryMediaDetachedEvent {
            assignment_id: Uuid::new_v4(),
            media_id: Uuid::new_v4(),
        };
        let envelope = ContractEventEnvelope::new_with_envelope_id(
            fact.assignment_id,
            tenant,
            None,
            fact.clone(),
        )
        .unwrap();
        assert_eq!(envelope.id(), fact.assignment_id);
        assert_eq!(envelope.tenant_id(), tenant);
        assert_eq!(
            envelope.event_type(),
            TAXONOMY_CATEGORY_MEDIA_DETACHED_EVENT_TYPE
        );
        assert!(envelope.payload().unwrap().requires_module_delivery());
        let wire = serde_json::to_value(&envelope).unwrap();
        let decoded: ContractEventEnvelope = serde_json::from_value(wire).unwrap();
        assert_eq!(
            decoded.payload().unwrap(),
            &ContractEventPayload::TaxonomyCategoryMediaDetached(fact.clone())
        );
        assert!(ContractEventEnvelope::new_with_envelope_id(
            Uuid::new_v4(), tenant, None, fact.clone(),
        ).is_err());
        assert!(
            ContractEventEnvelope::new_with_envelope_id(
                fact.assignment_id,
                Uuid::nil(),
                None,
                fact.clone(),
            )
            .is_err()
        );
        assert!(
            TaxonomyCategoryMediaDetachedEvent {
                media_id: Uuid::nil(),
                ..fact.clone()
            }
            .validate()
            .is_err()
        );
        assert!(
            TaxonomyCategoryMediaDetachedEvent {
                assignment_id: Uuid::nil(),
                ..fact.clone()
            }
            .validate()
            .is_err()
        );
        assert!(serde_json::from_value::<TaxonomyCategoryMediaDetachedEvent>(serde_json::json!({
            "assignment_id": fact.assignment_id, "media_id": fact.media_id, "owner_module": "product"
        })).is_err());
        assert_eq!(
            crate::event_schema(TAXONOMY_CATEGORY_MEDIA_DETACHED_EVENT_TYPE)
                .unwrap()
                .fields
                .len(),
            2
        );
    }
}
