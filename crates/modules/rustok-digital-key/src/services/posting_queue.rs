use std::{sync::Arc, time::Duration};

use async_trait::async_trait;
use chrono::Utc;
use rustok_accounting_ports::AccountingDocumentPostingPort;
use rustok_api::{
    ModuleWorkError, ModuleWorkHandler, ModuleWorkItem, ModuleWorkOutcome, ModuleWorkSource,
    PortErrorKind, SharedStaticModuleSettingsReader, StaticModuleSettingsSnapshot,
    module_policy::SharedModuleEffectivePolicyReader,
};
use rustok_runtime::{HostRuntimeContext, ModuleWorkRegistration, ModuleWorkScheduler};
use sea_orm::{ConnectionTrait, DatabaseConnection, DatabaseTransaction, DbErr};
use uuid::Uuid;

use crate::{error::DigitalKeyError, integrations::DocumentPostingProvider, ports::StockOperation};

use super::{AccountingPostingError, Vault, statement};

const WORKER: &str = "digital_key_stock_posting";
const SETTING: &str = "auto_post_stock";
const LEASE_MS: i64 = 60_000;
const RETRY_MS: i64 = 60_000;

fn opted_in(snapshot: StaticModuleSettingsSnapshot) -> bool {
    snapshot.enabled != Some(false)
        && snapshot
            .settings
            .get(SETTING)
            .and_then(|value| value.as_bool())
            == Some(true)
}

#[derive(serde::Serialize)]
pub(crate) struct AutoPostingStatus {
    pub state: &'static str,
    pub journal_id: Option<Uuid>,
    pub reason: Option<String>,
}

impl Vault {
    pub(crate) async fn auto_posting_status(
        &self,
        tenant: Uuid,
        operation: StockOperation,
        document_id: Uuid,
    ) -> Result<AutoPostingStatus, DigitalKeyError> {
        let row = self
            .db
            .query_one_raw(statement(
                &self.db,
                "SELECT journal_id,last_outcome,terminal,lease_until FROM digital_key_posting_queue
             WHERE tenant_id=$1 AND operation=$2 AND document_id=$3",
                [
                    tenant.into(),
                    operation.operation_type().into(),
                    document_id.into(),
                ],
            ))
            .await?
            .ok_or(DigitalKeyError::NotFound)?;
        let journal_id: Option<Uuid> = row.try_get_by("journal_id")?;
        let reason: Option<String> = row.try_get_by("last_outcome")?;
        let terminal: bool = row.try_get_by("terminal")?;
        let lease_until: Option<i64> = row.try_get_by("lease_until")?;
        let state = if journal_id.is_some() {
            "posted"
        } else if terminal && reason.as_deref() == Some("no_accounting_amount") {
            "skipped"
        } else if terminal {
            "needs_attention"
        } else if lease_until.is_some_and(|until| until > Utc::now().timestamp_millis()) {
            "processing"
        } else if reason.is_some() {
            "waiting"
        } else {
            "queued"
        };
        Ok(AutoPostingStatus {
            state,
            journal_id,
            reason,
        })
    }

    /// PostgreSQL takes the inter-owner admission lock before stock row locks.
    /// SQLite verifies opt-in after the mutation has acquired its write lock,
    /// avoiding a deferred read transaction that would then need to upgrade.
    pub(crate) async fn auto_post_before_stock_write(
        &self,
        tx: &DatabaseTransaction,
        tenant: Uuid,
    ) -> Result<Option<bool>, DigitalKeyError> {
        if tx.get_database_backend() == sea_orm::DbBackend::Sqlite {
            Ok(None)
        } else {
            self.auto_post_enabled(tx, tenant).await.map(Some)
        }
    }

    pub(crate) async fn auto_post_for_movement(
        &self,
        tx: &DatabaseTransaction,
        tenant: Uuid,
        before_write: Option<bool>,
    ) -> Result<bool, DigitalKeyError> {
        match before_write {
            Some(allowed) => Ok(allowed),
            None => self.auto_post_enabled(tx, tenant).await,
        }
    }

    async fn auto_post_enabled(
        &self,
        tx: &DatabaseTransaction,
        tenant: Uuid,
    ) -> Result<bool, DigitalKeyError> {
        let Some(settings) = &self.posting_settings else {
            return Ok(false);
        };
        settings
            .settings_in_tx(tx, tenant, "digital_key")
            .await
            .map(|value| value.is_some_and(opted_in))
            .map_err(|_| DigitalKeyError::Storage)
    }
}

pub(crate) async fn enqueue(
    tx: &DatabaseTransaction,
    tenant: Uuid,
    operation: StockOperation,
    document_id: Uuid,
    initiated_by: Option<Uuid>,
) -> Result<(), DigitalKeyError> {
    tx.execute_raw(statement(tx,
        "INSERT INTO digital_key_posting_queue (id,tenant_id,operation,document_id,initiated_by,due_at)
         VALUES ($1,$2,$3,$4,$5,$6) ON CONFLICT (tenant_id,operation,document_id) DO NOTHING",
        [Uuid::new_v4().into(),tenant.into(),operation.operation_type().into(),
         document_id.into(),initiated_by.into(),Utc::now().timestamp_millis().into()],
    )).await?;
    Ok(())
}

pub(crate) struct PostingWorkRegistration;

#[async_trait]
impl ModuleWorkRegistration for PostingWorkRegistration {
    async fn register(
        &self,
        host: &HostRuntimeContext,
        scheduler: &ModuleWorkScheduler,
    ) -> Result<(), ModuleWorkError> {
        let provider = host
            .shared_get::<DocumentPostingProvider>()
            .ok_or_else(|| {
                ModuleWorkError::Handler("Digital Keys posting provider is unavailable".into())
            })?;
        let settings = host
            .shared_get::<SharedStaticModuleSettingsReader>()
            .ok_or_else(|| {
                ModuleWorkError::Handler("Digital Keys posting settings are unavailable".into())
            })?;
        let policy = host
            .shared_get::<SharedModuleEffectivePolicyReader>()
            .ok_or_else(|| {
                ModuleWorkError::Handler("Digital Keys posting policy is unavailable".into())
            })?;
        let adapter = Arc::new(PostingWorker {
            db: host.db_clone(),
            settings,
            policy,
            provider: (provider.0)(host.db_clone()),
        });
        scheduler.register(adapter.clone(), adapter).await
    }
}

struct PostingWorker {
    db: DatabaseConnection,
    settings: SharedStaticModuleSettingsReader,
    policy: SharedModuleEffectivePolicyReader,
    provider: Arc<dyn AccountingDocumentPostingPort>,
}

fn source_error(_: DbErr) -> ModuleWorkError {
    ModuleWorkError::Source("Digital Keys posting queue is unavailable".into())
}

fn retry(message: &str) -> ModuleWorkOutcome {
    ModuleWorkOutcome::Retryable {
        message: message.into(),
    }
}

#[async_trait]
impl ModuleWorkSource for PostingWorker {
    async fn claim(&self, worker_slug: &str) -> Result<Option<ModuleWorkItem>, ModuleWorkError> {
        if worker_slug != WORKER {
            return Ok(None);
        }
        let now = Utc::now().timestamp_millis();
        let token = Uuid::new_v4();
        let row = self
            .db
            .query_one_raw(statement(
                &self.db,
                "UPDATE digital_key_posting_queue SET lease_token=$1,lease_until=$2
             WHERE id=(SELECT id FROM digital_key_posting_queue
                 WHERE terminal=FALSE AND due_at<=$3 AND (lease_until IS NULL OR lease_until<=$3)
                 ORDER BY due_at,id LIMIT 1)
               AND terminal=FALSE AND due_at<=$3 AND (lease_until IS NULL OR lease_until<=$3)
             RETURNING id,tenant_id",
                [token.into(), (now + LEASE_MS).into(), now.into()],
            ))
            .await
            .map_err(source_error)?;
        row.map(|row| {
            Ok(ModuleWorkItem {
                id: row.try_get_by("id")?,
                tenant_id: row.try_get_by("tenant_id")?,
                worker_slug: WORKER.into(),
                lease_token: token.to_string(),
                payload: serde_json::Value::Null,
            })
        })
        .transpose()
        .map_err(source_error)
    }

    async fn complete(
        &self,
        item: &ModuleWorkItem,
        outcome: ModuleWorkOutcome,
    ) -> Result<(), ModuleWorkError> {
        let (terminal, code) = match outcome {
            ModuleWorkOutcome::Completed => return Ok(()), // Completion includes the journal UUID and is written by the handler.
            ModuleWorkOutcome::Held { ref message } => (
                false,
                if message == "receipt_pending" {
                    "receipt_pending"
                } else {
                    "held_by_policy"
                },
            ),
            ModuleWorkOutcome::Retryable { message } => (false, retry_code(&message)),
            ModuleWorkOutcome::Rejected { ref message } => (
                true,
                if message == "no_accounting_amount" {
                    "no_accounting_amount"
                } else {
                    "posting_conflict"
                },
            ),
            ModuleWorkOutcome::Cancelled => (false, "lease_lost"),
        };
        let token = lease_token(item)?;
        self.db
            .execute_raw(statement(
                &self.db,
                "UPDATE digital_key_posting_queue
             SET terminal=$1,last_outcome=$2,due_at=$3,lease_token=NULL,lease_until=NULL
             WHERE tenant_id=$4 AND id=$5 AND lease_token=$6 AND terminal=FALSE",
                [
                    terminal.into(),
                    code.into(),
                    (Utc::now().timestamp_millis() + RETRY_MS).into(),
                    item.tenant_id.into(),
                    item.id.into(),
                    token.into(),
                ],
            ))
            .await
            .map_err(source_error)?;
        Ok(())
    }
}

fn retry_code(message: &str) -> &'static str {
    match message {
        "rule_unavailable" => "rule_unavailable",
        "posting_timeout" => "posting_timeout",
        "stock_unavailable" => "stock_unavailable",
        _ => "posting_unavailable",
    }
}

fn lease_token(item: &ModuleWorkItem) -> Result<Uuid, ModuleWorkError> {
    if item.worker_slug != WORKER || item.id.is_nil() || item.tenant_id.is_nil() {
        return Err(ModuleWorkError::Handler(
            "Invalid Digital Keys posting work".into(),
        ));
    }
    Uuid::parse_str(&item.lease_token)
        .ok()
        .filter(|id| !id.is_nil())
        .ok_or_else(|| ModuleWorkError::Handler("Invalid Digital Keys posting lease".into()))
}

#[async_trait]
impl ModuleWorkHandler for PostingWorker {
    fn worker_slug(&self) -> &'static str {
        WORKER
    }

    async fn execute(&self, item: ModuleWorkItem) -> Result<ModuleWorkOutcome, ModuleWorkError> {
        let token = lease_token(&item)?;
        match tokio::time::timeout(Duration::from_secs(25), self.run(&item, token)).await {
            Ok(outcome) => outcome,
            Err(_) => Ok(retry("posting_timeout")),
        }
    }
}

impl PostingWorker {
    async fn receipt_pending(&self, tenant: Uuid, invoice: Uuid) -> Result<bool, ModuleWorkError> {
        // Only previously admitted receipt jobs can block an issue. Historical
        // batches without a job are not enrolled or implicitly backfilled.
        self.db.query_one_raw(statement(&self.db,
            "SELECT 1 FROM digital_key_units u
             JOIN digital_key_posting_queue q ON q.tenant_id=u.tenant_id AND q.document_id=u.batch_id
             WHERE u.tenant_id=$1 AND u.invoice_id=$2 AND q.operation='receive' AND q.journal_id IS NULL LIMIT 1",
             [tenant.into(),invoice.into()],
        )).await.map(|row| row.is_some()).map_err(source_error)
    }

    async fn run(
        &self,
        item: &ModuleWorkItem,
        token: Uuid,
    ) -> Result<ModuleWorkOutcome, ModuleWorkError> {
        let tenant = item.tenant_id;
        let row = self
            .db
            .query_one_raw(statement(
                &self.db,
                "SELECT operation,document_id,initiated_by FROM digital_key_posting_queue
             WHERE tenant_id=$1 AND id=$2 AND lease_token=$3 AND terminal=FALSE AND lease_until>$4",
                [
                    tenant.into(),
                    item.id.into(),
                    token.into(),
                    Utc::now().timestamp_millis().into(),
                ],
            ))
            .await
            .map_err(source_error)?;
        let Some(row) = row else {
            return Ok(ModuleWorkOutcome::Cancelled);
        };
        let (Ok(policy), Ok(settings)) = (
            self.policy.0.resolve(tenant).await,
            self.settings.settings(tenant, "digital_key").await,
        ) else {
            return Ok(retry("posting_unavailable"));
        };
        if !["digital_key", "accounting"].iter().all(|slug| {
            policy
                .decisions
                .iter()
                .any(|entry| entry.module_slug == *slug && entry.enabled)
        }) || !settings.is_some_and(opted_in)
        {
            return Ok(ModuleWorkOutcome::Held {
                message: "Stock auto-posting is not enabled".into(),
            });
        }
        let operation = match row
            .try_get_by::<String, _>("operation")
            .map_err(source_error)?
            .as_str()
        {
            "receive" => StockOperation::Receive,
            "issue" => StockOperation::Issue,
            _ => {
                return Err(ModuleWorkError::Handler(
                    "Unknown Digital Keys posting operation".into(),
                ));
            }
        };
        let document_id: Uuid = row.try_get_by("document_id").map_err(source_error)?;
        if matches!(operation, StockOperation::Issue)
            && self.receipt_pending(tenant, document_id).await?
        {
            return Ok(ModuleWorkOutcome::Held {
                message: "receipt_pending".into(),
            });
        }
        let initiated_by = row.try_get_by("initiated_by").map_err(source_error)?;
        let journal = match Vault::new(self.db.clone(), None)
            .post_stock_document(
                self.provider.as_ref(),
                tenant,
                operation,
                document_id,
                initiated_by,
                "en",
            )
            .await
        {
            Ok(journal) => journal,
            Err(AccountingPostingError::Source(DigitalKeyError::Invalid(
                "this stock movement has no accounting amount",
            ))) => {
                return Ok(ModuleWorkOutcome::Rejected {
                    message: "no_accounting_amount".into(),
                });
            }
            Err(AccountingPostingError::Source(_)) => return Ok(retry("stock_unavailable")),
            Err(AccountingPostingError::Owner(error)) => {
                return Ok(match error.kind {
                    PortErrorKind::Conflict => ModuleWorkOutcome::Rejected {
                        message: "posting_conflict".into(),
                    },
                    PortErrorKind::NotFound | PortErrorKind::Validation => {
                        retry("rule_unavailable")
                    }
                    PortErrorKind::Timeout => retry("posting_timeout"),
                    _ => retry("posting_unavailable"),
                });
            }
        };
        let result = self
            .db
            .execute_raw(statement(
                &self.db,
                "UPDATE digital_key_posting_queue
             SET journal_id=$1,terminal=TRUE,last_outcome=NULL,lease_token=NULL,lease_until=NULL
             WHERE tenant_id=$2 AND id=$3 AND lease_token=$4 AND terminal=FALSE",
                [journal.into(), tenant.into(), item.id.into(), token.into()],
            ))
            .await
            .map_err(source_error)?;
        Ok(if result.rows_affected() == 1 {
            ModuleWorkOutcome::Completed
        } else {
            ModuleWorkOutcome::Cancelled
        })
    }
}
