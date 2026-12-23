use std::sync::Arc;

use sea_orm::DatabaseConnection;
use uuid::Uuid;

use crate::storage::{SeaOrmScriptAuthoringStore, SeaOrmScriptPresentationStore};
use crate::{
    AlloyDraftRuntime, ScriptEngine, ScriptOrchestrator, SeaOrmExecutionLog, SeaOrmStorage,
    create_default_engine,
};

#[derive(Clone)]
pub struct AlloyRuntime {
    pub engine: Arc<ScriptEngine>,
    pub sandbox: AlloyDraftRuntime,
    pub storage: Arc<SeaOrmStorage>,
    pub presentation_store: Arc<SeaOrmScriptPresentationStore>,
    pub execution_log: Arc<SeaOrmExecutionLog>,
}

#[derive(Clone)]
pub struct ScopedAlloyRuntime {
    pub engine: Arc<ScriptEngine>,
    pub sandbox: AlloyDraftRuntime,
    pub storage: Arc<SeaOrmStorage>,
    pub authoring_store: Arc<SeaOrmScriptAuthoringStore>,
    pub presentation_store: Arc<SeaOrmScriptPresentationStore>,
    pub orchestrator: Arc<ScriptOrchestrator<SeaOrmStorage>>,
    pub execution_log: Arc<SeaOrmExecutionLog>,
    pub tenant_id: Uuid,
}

#[derive(Clone)]
pub struct SharedAlloyRuntime(pub Arc<AlloyRuntime>);

impl AlloyRuntime {
    pub fn scoped(&self, tenant_id: Uuid) -> ScopedAlloyRuntime {
        let storage = Arc::new(self.storage.for_tenant(tenant_id));
        let authoring_store = Arc::new(SeaOrmScriptAuthoringStore::new(
            self.presentation_store.connection().clone(),
            tenant_id,
        ));
        let orchestrator = Arc::new(ScriptOrchestrator::with_execution_log(
            self.sandbox.clone(),
            storage.clone(),
            self.execution_log.clone(),
        ));

        ScopedAlloyRuntime {
            engine: self.engine.clone(),
            sandbox: self.sandbox.clone(),
            storage,
            authoring_store,
            presentation_store: self.presentation_store.clone(),
            orchestrator,
            execution_log: self.execution_log.clone(),
            tenant_id,
        }
    }
}

pub fn build_alloy_runtime(
    db: DatabaseConnection,
    sandbox: AlloyDraftRuntime,
) -> Arc<AlloyRuntime> {
    let engine = Arc::new(create_default_engine());
    let storage = Arc::new(SeaOrmStorage::new(db.clone()));
    let presentation_store = Arc::new(SeaOrmScriptPresentationStore::new(db.clone()));
    let execution_log = Arc::new(SeaOrmExecutionLog::new(db));

    Arc::new(AlloyRuntime {
        engine,
        sandbox,
        storage,
        presentation_store,
        execution_log,
    })
}
