//! Storage-independent Alloy owner contracts.
mod status;
mod trigger;
pub use status::ScriptStatus;
pub use trigger::{EventType, HttpMethod, ScriptTrigger};

use async_trait::async_trait;
use chrono::{DateTime, Utc};
use rustok_api::{Permission, PortActorKind, PortContext, PortError, has_effective_permission};
use rustok_sandbox::RhaiWorkspace;
use serde::{Deserialize, Serialize};
use serde_json::{Map, Value};
use std::collections::HashSet;
use std::sync::Arc;
use uuid::Uuid;

pub const SCRIPT_ASSIST_PAGE_LIMIT: u64 = 100;

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ScriptSelector {
    pub id: Option<Uuid>,
    pub name: Option<String>,
}

impl ScriptSelector {
    pub fn new(id: Option<Uuid>, name: Option<String>) -> Result<Self, PortError> {
        let selector = Self {
            id,
            name: name.map(|s| s.trim().to_owned()).filter(|s| !s.is_empty()),
        };
        if selector.id.is_some_and(|id| id.is_nil())
            || (selector.id.is_none() && selector.name.is_none())
        {
            return Err(PortError::validation(
                "alloy.script_selector",
                "script_id or script_name is required",
            ));
        }
        Ok(selector)
    }
    pub fn matches(&self, script: &ScriptIdentity) -> bool {
        self.id.is_none_or(|id| id == script.id)
            && self.name.as_ref().is_none_or(|name| name == &script.name)
            && (self.id.is_some() || self.name.is_some())
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct ScriptIdentity {
    pub tenant_id: Uuid,
    pub id: Uuid,
    pub name: String,
    pub revision: u32,
}

impl ScriptIdentity {
    pub fn matches_tenant(&self, tenant: Uuid) -> bool {
        !tenant.is_nil()
            && self.tenant_id == tenant
            && !self.id.is_nil()
            && !self.name.trim().is_empty()
            && self.revision > 0
    }
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct ScriptSummary {
    pub identity: ScriptIdentity,
    pub status: ScriptStatus,
    pub description: Option<String>,
    pub updated_at: DateTime<Utc>,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct ScriptAssistPage {
    pub tenant_id: Uuid,
    pub items: Vec<ScriptSummary>,
    pub total: u64,
}
impl ScriptAssistPage {
    pub fn matches_tenant(&self, tenant: Uuid) -> bool {
        let mut ids = HashSet::new();
        !tenant.is_nil()
            && self.tenant_id == tenant
            && self.items.len() as u64 <= SCRIPT_ASSIST_PAGE_LIMIT
            && self.items.len() as u64 == self.total.min(SCRIPT_ASSIST_PAGE_LIMIT)
            && self
                .items
                .iter()
                .all(|s| s.identity.matches_tenant(tenant) && ids.insert(s.identity.id))
    }
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct ScriptAssistDetail {
    pub summary: ScriptSummary,
    pub workspace: RhaiWorkspace,
    pub trigger: ScriptTrigger,
}
impl ScriptAssistDetail {
    pub fn matches(&self, tenant: Uuid, selector: &ScriptSelector) -> bool {
        self.summary.identity.matches_tenant(tenant)
            && selector.matches(&self.summary.identity)
            && self.workspace.validate().is_ok()
    }
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct ScriptAssistValidation {
    pub tenant_id: Uuid,
    pub source_digest: String,
    pub valid: bool,
    pub message: String,
}

pub fn source_digest(source: &str) -> Result<String, PortError> {
    if source.trim().is_empty() {
        return Err(PortError::validation(
            "alloy.empty_source",
            "script_source is required for validate_script",
        ));
    }
    let workspace = RhaiWorkspace::single_source(source);
    workspace.digest().map_err(|_| {
        PortError::validation("alloy.invalid_source", "invalid or oversized script_source")
    })
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub enum ScriptAssistOutcome {
    Success {
        return_value: Option<Value>,
        changes: Map<String, Value>,
    },
    Aborted {
        reason: String,
    },
    Failed {
        error: String,
    },
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct ScriptAssistExecution {
    pub script: ScriptIdentity,
    pub actor_id: Uuid,
    pub execution_id: Uuid,
    pub duration_ms: i64,
    pub outcome: ScriptAssistOutcome,
}
impl ScriptAssistExecution {
    pub fn matches(&self, tenant: Uuid, actor: Uuid, selector: &ScriptSelector) -> bool {
        self.script.matches_tenant(tenant)
            && !actor.is_nil()
            && self.actor_id == actor
            && selector.matches(&self.script)
            && !self.execution_id.is_nil()
            && self.duration_ms >= 0
    }
}

/// Resolve the operator of a script-only capability. The owner and consumer
/// use the same permission vocabulary as the existing Alloy operator surfaces.
pub fn script_assist_actor(
    context: &PortContext,
    permissions: &[Permission],
) -> Result<Uuid, PortError> {
    context.require_deadline_semantics()?;
    let tenant = Uuid::parse_str(&context.tenant_id)
        .ok()
        .filter(|id| !id.is_nil())
        .ok_or_else(|| PortError::validation("alloy.invalid_tenant", "non-nil tenant required"))?;
    if context.actor.kind != PortActorKind::User
        || !Uuid::parse_str(&context.actor.id).is_ok_and(|id| !id.is_nil())
        || !has_effective_permission(permissions, &Permission::SCRIPTS_MANAGE)
    {
        return Err(PortError::forbidden(
            "alloy.script_authority",
            "scripts.manage permission required",
        ));
    }
    Ok(tenant)
}

/// The native owner selects the script and executes that exact snapshot.
/// A run is a single attempt, not an idempotent replay contract. Deadline
/// bounds admission reads; execution follows the sandbox's admitted limits.
#[async_trait]
pub trait AlloyScriptAssistPort: Send + Sync {
    async fn list_scripts(
        &self,
        context: PortContext,
        permissions: &[Permission],
    ) -> Result<ScriptAssistPage, PortError>;
    async fn get_script(
        &self,
        context: PortContext,
        permissions: &[Permission],
        selector: ScriptSelector,
    ) -> Result<ScriptAssistDetail, PortError>;
    async fn validate_script(
        &self,
        context: PortContext,
        permissions: &[Permission],
        source: String,
    ) -> Result<ScriptAssistValidation, PortError>;
    async fn run_script(
        &self,
        context: PortContext,
        permissions: &[Permission],
        selector: ScriptSelector,
        params: Map<String, Value>,
    ) -> Result<ScriptAssistExecution, PortError>;
}

#[derive(Clone)]
pub struct SharedAlloyScriptAssistPort(pub Arc<dyn AlloyScriptAssistPort>);

#[cfg(test)]
mod tests {
    use super::*;
    use rustok_api::PortActor;
    use std::time::Duration;

    #[test]
    fn selector_and_page_reject_foreign_or_duplicate_evidence() {
        let tenant_id = Uuid::new_v4();
        let identity = ScriptIdentity {
            tenant_id,
            id: Uuid::new_v4(),
            name: "sample".into(),
            revision: 1,
        };
        let selector = ScriptSelector::new(Some(identity.id), Some("sample".into())).unwrap();
        assert!(selector.matches(&identity));
        assert!(!selector.matches(&ScriptIdentity {
            name: "foreign".into(),
            ..identity.clone()
        }));
        assert!(ScriptSelector::new(Some(Uuid::nil()), None).is_err());
        let summary = ScriptSummary {
            identity,
            status: ScriptStatus::Draft,
            description: None,
            updated_at: Utc::now(),
        };
        let mut page = ScriptAssistPage {
            tenant_id,
            items: vec![summary.clone()],
            total: 1,
        };
        assert!(page.matches_tenant(tenant_id));
        assert!(!page.matches_tenant(Uuid::new_v4()));
        page.items.push(summary);
        page.total = 2;
        assert!(!page.matches_tenant(tenant_id));
    }

    #[test]
    fn script_port_requires_real_actor_current_permission_and_deadline() {
        let tenant = Uuid::new_v4();
        let context = PortContext::new(
            tenant.to_string(),
            PortActor::user(Uuid::new_v4().to_string()),
            "ru",
            "assist",
        );
        assert!(script_assist_actor(&context, &[Permission::SCRIPTS_MANAGE]).is_err());
        let context = context.with_deadline(Duration::from_secs(5));
        assert!(script_assist_actor(&context, &[Permission::AI_TASKS_ALLOY_RUN]).is_err());
        assert_eq!(
            script_assist_actor(&context, &[Permission::SCRIPTS_MANAGE]).unwrap(),
            tenant
        );
    }

    #[test]
    fn validation_digest_is_exact_and_source_is_bounded() {
        assert_ne!(source_digest("1").unwrap(), source_digest("2").unwrap());
        assert!(source_digest("").is_err());
        assert!(
            source_digest(&"x".repeat(rustok_sandbox::MAX_RHAI_WORKSPACE_FILE_BYTES + 1)).is_err()
        );
    }
}
