//! Native processes use the same journal and continuation worker as Automation.
//! Only Rust code can build an activity plan. The worker resolves the exact
//! owner, operation and revision stored at admission, including compensators.
//!
//! ```
//! use rustok_workflow_ports::process::{Activity, ActivityContext, ActivityError,
//!     Process, ProcessPlan};
//! use std::time::Duration;
//!
//! struct Inspect;
//! #[async_trait::async_trait]
//! impl Activity for Inspect {
//!     const MODULE: &'static str = "order";
//!     const KEY: &'static str = "inspect";
//!     const REVISION: u32 = 1;
//!     type Input = String;
//!     type Output = usize;
//!
//!     async fn execute(&self, _ctx: ActivityContext<'_>, input: String)
//!         -> Result<usize, ActivityError> {
//!         Ok(input.len())
//!     }
//! }
//!
//! struct Review;
//! impl Process for Review {
//!     const KEY: &'static str = "order.review";
//!     const REVISION: u32 = 1;
//!     type Input = String;
//!     type Output = usize;
//!
//!     fn plan(start: ProcessPlan<String>) -> ProcessPlan<usize> {
//!         start.wait_for_signal("approved", Some(Duration::from_secs(300)))
//!             .activity::<Inspect>()
//!     }
//! }
//! ```

use async_trait::async_trait;
use rustok_api::{AuthContext, PortActor};
use rustok_core::ModuleRuntimeExtensions;
use sea_orm::DatabaseConnection;
use serde::{Deserialize, Serialize, de::DeserializeOwned};
use serde_json::Value;
use std::{any::TypeId, collections::HashMap, marker::PhantomData, sync::Arc, time::Duration};
use uuid::Uuid;

use crate::{WorkflowError, WorkflowResult};

/// Increment REVISION when the ordered plan or its input/output contract changes.
pub trait Process {
    const KEY: &'static str;
    const REVISION: u32;
    type Input: Serialize + DeserializeOwned;
    type Output: Serialize + DeserializeOwned;

    fn plan(start: ProcessPlan<Self::Input>) -> ProcessPlan<Self::Output>;
}

/// The provider must reauthorize its operation and use the supplied effect key
/// when issuing an idempotent external command. Persist references, never secrets.
#[async_trait]
pub trait Activity: Send + Sync + 'static {
    const MODULE: &'static str;
    const KEY: &'static str;
    const REVISION: u32;
    const TIMEOUT_MS: i64 = 30_000;
    type Input: DeserializeOwned + Send;
    type Output: Serialize + DeserializeOwned + Send;

    async fn execute(
        &self,
        context: ActivityContext<'_>,
        input: Self::Input,
    ) -> Result<Self::Output, ActivityError>;
}

/// The actor comes from admission. Signal payloads and process inputs grant no authority.
pub struct ActivityContext<'a> {
    pub tenant_id: Uuid,
    pub actor: PortActor,
    pub execution_id: Uuid,
    pub effect_key: &'a str,
    pub signal: Option<&'a Value>,
}

#[derive(Debug, thiserror::Error)]
pub enum ActivityError {
    /// Only return this if the owner can prove no effect was applied.
    #[error("Activity rejected: {0}")]
    Rejected(String),
    /// An external effect may have happened. No automatic retry or undo.
    #[error("Activity outcome uncertain: {0}")]
    Uncertain(String),
}

#[derive(Clone, Debug, Hash, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ActivityId {
    pub module: String,
    key: String,
    revision: u32,
}

impl ActivityId {
    fn of<A: Activity>() -> Self {
        Self {
            module: A::MODULE.to_owned(),
            key: A::KEY.to_owned(),
            revision: A::REVISION,
        }
    }
}

#[async_trait]
trait Handler: Send + Sync {
    fn activity_type(&self) -> TypeId;
    async fn run(&self, context: ActivityContext<'_>, input: Value) -> WorkflowResult<Value>;
}

#[async_trait]
impl<A: Activity> Handler for A {
    fn activity_type(&self) -> TypeId {
        TypeId::of::<A>()
    }

    async fn run(&self, context: ActivityContext<'_>, input: Value) -> WorkflowResult<Value> {
        let input = serde_json::from_value(input).map_err(|_| {
            WorkflowError::InvalidStepConfig("Input does not match the activity revision".into())
        })?;
        let execution_id = context.execution_id;
        match self.execute(context, input).await {
            Ok(output) => serde_json::to_value(output)
                .map_err(|_| WorkflowError::ExecutionOutcomeUncertain(execution_id)),
            Err(ActivityError::Rejected(reason)) => Err(WorkflowError::StepFailed(reason)),
            Err(ActivityError::Uncertain(reason)) => {
                tracing::warn!(%execution_id, %reason, "Activity requires reconciliation");
                Err(WorkflowError::ExecutionOutcomeUncertain(execution_id))
            }
        }
    }
}

/// Clone the completed registry into both request and recovery engines.
/// Adding a provider to a clone does not replace a binding in a running engine.
#[derive(Clone, Default)]
pub struct ActivityRegistry {
    handlers: Arc<HashMap<ActivityId, Arc<dyn Handler>>>,
}

impl ActivityRegistry {
    /// Register during a trusted module hook. The host supplies the owner slug.
    pub fn contribute<A: Activity>(
        extensions: &mut ModuleRuntimeExtensions,
        activity: A,
    ) -> rustok_core::Result<()> {
        if extensions.registering_module_slug() != Some(A::MODULE) {
            return Err(rustok_core::Error::Internal(
                "Activity owner differs from the registering module".into(),
            ));
        }
        if !extensions.contains::<Self>() {
            extensions.insert(Self::default());
        }
        extensions
            .get_mut::<Self>()
            .ok_or_else(|| rustok_core::Error::Internal("Activity registry already shared".into()))?
            .register(activity)
            .map_err(|e| rustok_core::Error::Internal(e.to_string()))
    }

    /// For explicit embedded composition. Module hooks should use contribute.
    pub fn register<A: Activity>(&mut self, activity: A) -> WorkflowResult<()> {
        validate_identity(A::KEY, A::REVISION)?;
        validate_identity(A::MODULE, A::REVISION)?;
        let id = ActivityId::of::<A>();
        if self.handlers.contains_key(&id) {
            return Err(WorkflowError::InvalidStepConfig(format!(
                "Duplicate activity binding {id:?}"
            )));
        }
        Arc::make_mut(&mut self.handlers).insert(id, Arc::new(activity));
        Ok(())
    }

    #[doc(hidden)]
    pub fn check(&self, binding: &Binding) -> WorkflowResult<()> {
        if self.resolve(&binding.id)?.activity_type() != binding.rust_type {
            return Err(WorkflowError::InvalidStepConfig(
                "Activity key bound to a different Rust type".into(),
            ));
        }
        Ok(())
    }

    #[doc(hidden)]
    pub async fn dispatch(
        &self,
        id: &ActivityId,
        context: ActivityContext<'_>,
        input: Value,
    ) -> WorkflowResult<Value> {
        self.resolve(id)?.run(context, input).await
    }

    fn resolve(&self, id: &ActivityId) -> WorkflowResult<&dyn Handler> {
        self.handlers.get(id).map(Arc::as_ref).ok_or_else(|| {
            WorkflowError::UnknownStepType(format!("Missing activity binding {id:?}"))
        })
    }
}

fn validate_identity(key: &str, revision: u32) -> WorkflowResult<()> {
    if revision == 0
        || key.is_empty()
        || key.len() > 128
        || !key
            .bytes()
            .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b"._-".contains(&b))
    {
        return Err(WorkflowError::InvalidStepConfig(
            "A process or activity requires a stable key and a positive revision".into(),
        ));
    }
    Ok(())
}

#[doc(hidden)]
pub struct Binding {
    pub id: ActivityId,
    pub timeout_ms: i64,
    rust_type: TypeId,
}

impl Binding {
    fn of<A: Activity>() -> Self {
        Self {
            id: ActivityId::of::<A>(),
            timeout_ms: A::TIMEOUT_MS,
            rust_type: TypeId::of::<A>(),
        }
    }
}

#[doc(hidden)]
pub enum Operation {
    Activity(Binding, Option<Binding>),
    Delay(Duration),
    WaitForSignal(String, Option<Duration>),
}

/// Each next activity must accept the last confirmed output. Timers and waits
/// preserve it. A compensator consumes the original activity's receipt.
#[must_use]
pub struct ProcessPlan<T> {
    operations: Vec<Operation>,
    output: PhantomData<fn(T) -> T>,
}

impl<T> ProcessPlan<T> {
    pub fn activity<A: Activity<Input = T>>(self) -> ProcessPlan<A::Output> {
        self.push(Operation::Activity(Binding::of::<A>(), None))
    }

    pub fn compensated<A, C>(self) -> ProcessPlan<A::Output>
    where
        A: Activity<Input = T>,
        C: Activity<Input = A::Output>,
    {
        self.push(Operation::Activity(
            Binding::of::<A>(),
            Some(Binding::of::<C>()),
        ))
    }

    pub fn delay(self, duration: Duration) -> Self {
        self.push(Operation::Delay(duration))
    }

    pub fn wait_for_signal(self, name: impl Into<String>, timeout: Option<Duration>) -> Self {
        self.push(Operation::WaitForSignal(name.into(), timeout))
    }

    fn push<U>(mut self, operation: Operation) -> ProcessPlan<U> {
        self.operations.push(operation);
        ProcessPlan {
            operations: self.operations,
            output: PhantomData,
        }
    }
}

/// Type-erased request crossing the host binding. Only a typed Process builds
/// it, so raw scenario data cannot supply authority or an activity instruction.
pub struct ProcessRequest {
    key: &'static str,
    revision: u32,
    operations: Vec<Operation>,
    value: Value,
}

impl ProcessRequest {
    pub fn new<P: Process>(input: P::Input) -> WorkflowResult<Self> {
        validate_identity(P::KEY, P::REVISION)?;
        let plan = P::plan(ProcessPlan {
            operations: Vec::new(),
            output: PhantomData,
        });
        let value = serde_json::to_value(input)?;
        serde_json::from_value::<P::Input>(value.clone())?;
        Ok(Self {
            key: P::KEY,
            revision: P::REVISION,
            operations: plan.operations,
            value,
        })
    }

    #[doc(hidden)]
    pub fn into_parts(self) -> (&'static str, u32, Vec<Operation>, Value) {
        (self.key, self.revision, self.operations, self.value)
    }
}

/// Native admission through an embedded owner port, independent of Automation.
#[async_trait]
pub trait ProcessPort: Send + Sync {
    async fn admit_process(
        &self,
        auth: &AuthContext,
        command_id: Uuid,
        request: ProcessRequest,
    ) -> WorkflowResult<Uuid>;
}

impl dyn ProcessPort + '_ {
    pub async fn start_process<P: Process>(
        &self,
        auth: &AuthContext,
        command_id: Uuid,
        input: P::Input,
    ) -> WorkflowResult<Uuid> {
        self.admit_process(auth, command_id, ProcessRequest::new::<P>(input)?)
            .await
    }
}

#[derive(Clone, Copy)]
pub struct ProcessFactory(
    pub fn(DatabaseConnection, &ModuleRuntimeExtensions) -> Arc<dyn ProcessPort>,
);
