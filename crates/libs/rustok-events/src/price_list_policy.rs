//! Pricing operational policy changes. Consumers re-read current owner state.
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};
use uuid::Uuid;

use crate::contract::{ContractEventPayload, EventContract, sealed};
use crate::{
    EventSchema, EventValidationError, FieldSchema, ValidateEvent, validation::validators,
};

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(tag = "type", content = "data", deny_unknown_fields)]
pub enum PriceListPolicyEvent {
    ScopeChanged { price_list_id: Uuid },
    RuleChanged { price_list_id: Uuid },
}

const LIST_FIELDS: &[FieldSchema] = &[FieldSchema {
    name: "price_list_id",
    data_type: "uuid",
    optional: false,
}];
pub const PRICE_LIST_POLICY_EVENT_SCHEMAS: &[EventSchema] = &[
    EventSchema {
        event_type: "pricing.price_list.scope_changed",
        version: 1,
        description: "The operational scope of a Price List changed; re-read the selected Pricing owner.",
        fields: LIST_FIELDS,
    },
    EventSchema {
        event_type: "pricing.price_list.rule_changed",
        version: 1,
        description: "The operational rule of a Price List changed; re-read the selected Pricing owner.",
        fields: LIST_FIELDS,
    },
];
impl sealed::Sealed for PriceListPolicyEvent {}
impl EventContract for PriceListPolicyEvent {
    fn event_type(&self) -> &'static str {
        match self {
            Self::ScopeChanged { .. } => "pricing.price_list.scope_changed",
            Self::RuleChanged { .. } => "pricing.price_list.rule_changed",
        }
    }
    fn schema_version(&self) -> u16 {
        1
    }
    fn into_contract_payload(self) -> ContractEventPayload {
        ContractEventPayload::PriceListPolicy(self)
    }
}
impl ValidateEvent for PriceListPolicyEvent {
    fn validate(&self) -> Result<(), EventValidationError> {
        match self {
            Self::ScopeChanged { price_list_id } | Self::RuleChanged { price_list_id } => {
                validators::validate_not_nil_uuid("price_list_id", price_list_id)
            }
        }
    }
}
pub fn price_list_policy_event_schema(event_type: &str) -> Option<&'static EventSchema> {
    PRICE_LIST_POLICY_EVENT_SCHEMAS
        .iter()
        .find(|schema| schema.event_type == event_type)
}
