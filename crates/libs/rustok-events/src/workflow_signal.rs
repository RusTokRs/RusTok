use std::collections::HashSet;

use schemars::JsonSchema;
use serde::{Deserialize, Serialize};
use uuid::Uuid;

use crate::contract::{ContractEventPayload, EventContract, sealed};
use crate::validation::validators;
use crate::{EventSchema, EventValidationError, FieldSchema, ValidateEvent};

pub const WORKFLOW_SIGNAL_EVENT_TYPE: &str = "workflow.signal.emitted";
pub const MAX_WORKFLOW_SIGNAL_CHAIN: usize = 16;

pub const WORKFLOW_SIGNAL_EVENT_SCHEMA: EventSchema = EventSchema {
    event_type: WORKFLOW_SIGNAL_EVENT_TYPE,
    version: 1,
    description: "A named Workflow signal emitted by one committed step execution.",
    fields: &[
        FieldSchema {
            name: "execution_id",
            data_type: "uuid",
            optional: false,
        },
        FieldSchema {
            name: "step_id",
            data_type: "uuid",
            optional: false,
        },
        FieldSchema {
            name: "signal",
            data_type: "string",
            optional: false,
        },
        FieldSchema {
            name: "workflow_chain",
            data_type: "array<uuid>",
            optional: false,
        },
    ],
};

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct WorkflowSignalEvent {
    pub execution_id: Uuid,
    pub step_id: Uuid,
    pub signal: String,
    /// Ordered owner identities, ending with the Workflow that emitted this signal.
    pub workflow_chain: Vec<Uuid>,
}

impl WorkflowSignalEvent {
    pub fn validate_signal(signal: &str) -> Result<(), EventValidationError> {
        validators::validate_max_length("signal", signal, 128)?;
        if !signal.split('.').all(|segment| {
            segment
                .as_bytes()
                .first()
                .is_some_and(u8::is_ascii_lowercase)
                && segment
                    .bytes()
                    .all(|byte| byte.is_ascii_lowercase() || byte.is_ascii_digit() || byte == b'_')
        }) {
            return Err(EventValidationError::InvalidCharacters("signal"));
        }
        Ok(())
    }
}

impl sealed::Sealed for WorkflowSignalEvent {}

impl EventContract for WorkflowSignalEvent {
    fn event_type(&self) -> &'static str {
        WORKFLOW_SIGNAL_EVENT_TYPE
    }

    fn schema_version(&self) -> u16 {
        1
    }

    fn into_contract_payload(self) -> ContractEventPayload {
        ContractEventPayload::WorkflowSignal(self)
    }
}

impl ValidateEvent for WorkflowSignalEvent {
    fn validate(&self) -> Result<(), EventValidationError> {
        validators::validate_not_nil_uuid("execution_id", &self.execution_id)?;
        validators::validate_not_nil_uuid("step_id", &self.step_id)?;
        Self::validate_signal(&self.signal)?;
        if !(1..=MAX_WORKFLOW_SIGNAL_CHAIN).contains(&self.workflow_chain.len()) {
            return Err(EventValidationError::OutOfRange(
                "workflow_chain",
                self.workflow_chain.len() as i64,
                1,
                MAX_WORKFLOW_SIGNAL_CHAIN as i64,
            ));
        }
        let mut seen = HashSet::with_capacity(self.workflow_chain.len());
        for id in &self.workflow_chain {
            validators::validate_not_nil_uuid("workflow_chain", id)?;
            if !seen.insert(id) {
                return Err(EventValidationError::InvalidValue(
                    "workflow_chain",
                    "workflow identities must be unique".to_owned(),
                ));
            }
        }
        Ok(())
    }
}
