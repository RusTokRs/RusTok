use async_trait::async_trait;
use uuid::Uuid;

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct ModuleWorkItem {
    pub id: Uuid,
    pub tenant_id: Uuid,
    pub worker_slug: String,
    pub lease_token: String,
    pub payload: serde_json::Value,
}

impl ModuleWorkItem {
    /// Discovery-only work, one item per binding. The token is ephemeral.
    /// Handlers must support concurrent duplicate delivery.
    pub fn for_partition(worker: &str, binding: Uuid) -> Result<Self, ModuleWorkError> {
        let scope = crate::StorageScope::try_from(binding)
            .map_err(|_| ModuleWorkError::Source("Invalid work binding".into()))?;
        Ok(Self {
            id: scope.for_adapter(),
            tenant_id: binding,
            worker_slug: worker.into(),
            lease_token: Uuid::new_v4().to_string(),
            payload: serde_json::json!({"tenant_id":binding}),
        })
    }

    /// Only for the partition-wide discovery envelope above. Ordinary work
    /// items may carry a different entity ID and payload.
    pub fn partition_scope(&self, worker: &str) -> Result<crate::StorageScope, ModuleWorkError> {
        let invalid = || ModuleWorkError::Handler("Work item binding mismatch".into());
        let scope = crate::StorageScope::try_from(self.tenant_id).map_err(|_| invalid())?;
        let receipt = self
            .payload
            .get("tenant_id")
            .and_then(serde_json::Value::as_str)
            .and_then(|v| Uuid::parse_str(v).ok())
            .ok_or_else(invalid)?;
        if self.worker_slug != worker || !scope.matches(self.id) || !scope.matches(receipt) {
            return Err(invalid());
        }
        Ok(scope)
    }
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub enum ModuleWorkOutcome {
    Completed,
    Retryable {
        message: String,
    },
    Rejected {
        message: String,
    },
    Cancelled,
    /// The handler could not attempt the work because a policy or state
    /// gate denied it before any execution. The item made zero progress
    /// and must not consume its failure-attempt budget: the source parks
    /// it in an eligible state so it can proceed once the gate opens.
    /// This is not a failure and must never be recorded as completed.
    Held {
        message: String,
    },
}

#[derive(Clone, Debug, thiserror::Error, Eq, PartialEq)]
pub enum ModuleWorkError {
    #[error("module work source failed: {0}")]
    Source(String),
    #[error("module work handler failed: {0}")]
    Handler(String),
    #[error("duplicate module work handler `{0}`")]
    DuplicateHandler(String),
}

/// Durable, owner-provided work queue boundary. The scheduler does not know a
/// module's tables or task types; it only claims a tenant-scoped leased item.
#[async_trait]
pub trait ModuleWorkSource: Send + Sync {
    async fn claim(&self, worker_slug: &str) -> Result<Option<ModuleWorkItem>, ModuleWorkError>;
    async fn complete(
        &self,
        item: &ModuleWorkItem,
        outcome: ModuleWorkOutcome,
    ) -> Result<(), ModuleWorkError>;
}

/// Module-owned handler for one durable work kind.
#[async_trait]
pub trait ModuleWorkHandler: Send + Sync {
    fn worker_slug(&self) -> &'static str;
    async fn execute(&self, item: ModuleWorkItem) -> Result<ModuleWorkOutcome, ModuleWorkError>;
}
