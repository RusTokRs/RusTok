//! Immutable binding for admitted native operations, including batch keys.
//! Not a credential. Only host adapters may construct it from external state.
use crate::{PortActor, PortContext, PortError};
use uuid::Uuid;

#[derive(Clone, Copy, Debug, Eq, Hash, PartialEq)]
pub struct StorageScope(Uuid);

impl TryFrom<Uuid> for StorageScope {
    type Error = PortError;

    fn try_from(value: Uuid) -> Result<Self, Self::Error> {
        if value.is_nil() {
            return Err(PortError::validation(
                "storage.invalid_scope",
                "Missing storage binding",
            ));
        }
        Ok(Self(value))
    }
}

impl StorageScope {
    /// Use after verifying the incoming port policy and identity.
    pub fn from_port(context: &PortContext) -> Result<Self, PortError> {
        let id = Uuid::parse_str(&context.tenant_id).map_err(|_| {
            PortError::validation("storage.invalid_scope", "Invalid storage binding")
        })?;
        Self::try_from(id)
    }

    pub fn port_context(
        self,
        actor: PortActor,
        locale: impl Into<String>,
        correlation: impl Into<String>,
    ) -> PortContext {
        PortContext::new(self.0.to_string(), actor, locale, correlation)
    }

    pub fn matches(self, id: Uuid) -> bool {
        self.0 == id
    }

    /// For infrastructure bridging a pre-existing UUID-based wire or storage contract.
    pub fn for_adapter(self) -> Uuid {
        self.0
    }
}
