//! Brand-owned lifecycle facts. Brand identities are never reused.
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};
use uuid::Uuid;

use crate::contract::{ContractEventPayload, EventContract, sealed};
use crate::{
    EventSchema, EventValidationError, FieldSchema, ValidateEvent, validation::validators,
};

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(tag = "type", content = "data", deny_unknown_fields)]
pub enum BrandLifecycleEvent {
    BrandCreated { brand_id: Uuid, slug: String },
    BrandUpdated { brand_id: Uuid, slug: String },
    BrandDeleted { brand_id: Uuid },
}

const BRAND_FIELDS: &[FieldSchema] = &[
    FieldSchema {
        name: "brand_id",
        data_type: "uuid",
        optional: false,
    },
    FieldSchema {
        name: "slug",
        data_type: "string",
        optional: false,
    },
];
const DELETED_FIELDS: &[FieldSchema] = &[FieldSchema {
    name: "brand_id",
    data_type: "uuid",
    optional: false,
}];
pub const BRAND_LIFECYCLE_EVENT_SCHEMAS: &[EventSchema] = &[
    EventSchema {
        event_type: "brand.created",
        version: 1,
        description: "A Brand identity was created.",
        fields: BRAND_FIELDS,
    },
    EventSchema {
        event_type: "brand.updated",
        version: 1,
        description: "Brand master catalog data was updated.",
        fields: BRAND_FIELDS,
    },
    EventSchema {
        event_type: "brand.deleted",
        version: 1,
        description: "A Brand identity was durably deleted.",
        fields: DELETED_FIELDS,
    },
];

impl sealed::Sealed for BrandLifecycleEvent {}
impl EventContract for BrandLifecycleEvent {
    fn event_type(&self) -> &'static str {
        match self {
            Self::BrandCreated { .. } => "brand.created",
            Self::BrandUpdated { .. } => "brand.updated",
            Self::BrandDeleted { .. } => "brand.deleted",
        }
    }
    fn schema_version(&self) -> u16 {
        1
    }
    fn into_contract_payload(self) -> ContractEventPayload {
        ContractEventPayload::BrandLifecycle(self)
    }
}

impl ValidateEvent for BrandLifecycleEvent {
    fn validate(&self) -> Result<(), EventValidationError> {
        match self {
            Self::BrandCreated { brand_id, slug } | Self::BrandUpdated { brand_id, slug } => {
                validators::validate_not_nil_uuid("brand_id", brand_id)?;
                validators::validate_not_empty("slug", slug)?;
                validators::validate_max_length("slug", slug, 100)
            }
            Self::BrandDeleted { brand_id } => {
                validators::validate_not_nil_uuid("brand_id", brand_id)
            }
        }
    }
}
pub fn brand_lifecycle_event_schema(event_type: &str) -> Option<&'static EventSchema> {
    BRAND_LIFECYCLE_EVENT_SCHEMAS
        .iter()
        .find(|schema| schema.event_type == event_type)
}
