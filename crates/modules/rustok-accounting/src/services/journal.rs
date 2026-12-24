use std::{
    collections::{BTreeMap, BTreeSet},
    sync::Arc,
    time::Duration,
};

use async_trait::async_trait;
use chrono::Utc;
use rustok_accounting_ports::{
    AccountingDocumentPostingPort, LINKED_CHARGEBACK_OPERATION, LINKED_REFUND_OPERATION,
    LinkedChargebackRequest, LinkedRefundRequest, LinkedSettlementRequest,
};
use rustok_accounting_ports::{
    AccountingJournalReadPort, AccountingJournalRuntime, normalize_journal_currency,
};
use rustok_api::{PortActorKind, PortContext, PortError, manifest_hash::hash_manifest};
use sea_orm::{ConnectionTrait, DatabaseConnection, DatabaseTransaction, TransactionTrait, Value};
use uuid::Uuid;

use crate::{
    AccountResponse, AccountingError, AccountingJournalPort, AccountingResult, CreateAccountInput,
    JournalListQuery, JournalPage, JournalPostingItem, JournalPostingResponse, JournalSummary,
    JournalTransactionResponse, PostJournalTransactionInput, PostingDirection, PostingRule,
    PostingRuleRequest, domain::MAX_TRANSACTION_LINES,
};

mod linked_capture;
mod linked_debit;
mod linked_settlement;

use super::storage::{
    account_type_from_row, account_type_name, direction_name, journal_from_row, journal_initiator,
    posting_from_row, statement,
};

#[derive(Clone)]
pub struct AccountingJournalService {
    pub(super) db: DatabaseConnection,
}

impl AccountingJournalService {
    pub fn new(db: DatabaseConnection) -> Self {
        Self { db }
    }

    /// List immutable journal headers by posting time and journal ID.
    pub async fn list_transactions(
        &self,
        context: PortContext,
        query: JournalListQuery,
    ) -> Result<JournalPage, PortError> {
        let tenant_id = admit(&context, false)?;
        let limit = query.limit.unwrap_or(50);
        let number = query.transaction_number.as_deref().map(str::trim);
        let document_type = query.document_type.as_deref().map(str::trim);
        if !(1..=100).contains(&limit)
            || number.is_some_and(|number| number.is_empty() || number.len() > 64)
            || document_type.is_some_and(|kind| kind.is_empty() || kind.len() > 64)
            || query.document_id.is_some_and(|id| id.is_nil())
            || query.before_id.is_some_and(|id| id.is_nil())
        {
            return Err(
                AccountingError::Validation("Invalid journal search parameters".into()).into(),
            );
        }
        with_deadline(&context, async {
            let mut sql = "SELECT j.id, j.transaction_number, j.document_type, j.document_id,
                                  j.posted_at, j.reverses_id, r.initiated_by_user_id, r.actor_kind, r.actor_id
                           FROM accounting_journal_transactions j
                           LEFT JOIN accounting_journal_receipts r ON r.tenant_id = j.tenant_id AND r.journal_id = j.id
                           WHERE j.tenant_id = $1"
                .to_owned();
            let mut parameters: Vec<Value> = vec![tenant_id.into()];
            for (column, value) in [
                ("j.transaction_number", number.map(Value::from)),
                ("j.document_type", document_type.map(Value::from)),
                ("j.document_id", query.document_id.map(Value::from)),
            ] {
                if let Some(value) = value {
                    parameters.push(value);
                    sql.push_str(&format!(" AND {column} = ${}", parameters.len()));
                }
            }
            if let Some(before) = query.before_id {
                parameters.push(before.into());
                sql.push_str(&format!(
                    " AND (j.posted_at, j.id) < (
                        SELECT c.posted_at, c.id FROM accounting_journal_transactions c
                        WHERE c.tenant_id = $1 AND c.id = ${}
                    )",
                    parameters.len()
                ));
            }
            parameters.push((i64::from(limit) + 1).into());
            sql.push_str(&format!(
                " ORDER BY j.posted_at DESC, j.id DESC LIMIT ${}",
                parameters.len()
            ));
            let rows = self
                .db
                .query_all_raw(statement(&self.db, &sql, parameters))
                .await?;
            let has_more = rows.len() > limit as usize;
            let entries: Vec<JournalSummary> = rows
                .into_iter()
                .take(limit as usize)
                .map(|row| {
                    Ok(JournalSummary {
                        id: row.try_get_by("id")?,
                        transaction_number: row.try_get_by("transaction_number")?,
                        document_type: row.try_get_by("document_type")?,
                        document_id: row.try_get_by("document_id")?,
                        posted_at: row.try_get_by("posted_at")?,
                        initiated_by_user_id: journal_initiator(&row)?,
                        is_storno: row.try_get_by::<Option<Uuid>, _>("reverses_id")?.is_some(),
                    })
                })
                .collect::<AccountingResult<_>>()?;
            let next_before_id = entries.last().filter(|_| has_more).map(|entry| entry.id);
            Ok(JournalPage {
                entries,
                next_before_id,
            })
        })
        .await
    }

    /// Create a tenant account or replay an equal natural identity.
    ///
    /// Call through an admitted accounting administration boundary.
    pub async fn create_account(
        &self,
        context: PortContext,
        mut input: CreateAccountInput,
    ) -> Result<AccountResponse, PortError> {
        let tenant_id = admit(&context, true)?;
        input.code = input.code.trim().to_owned();
        input.name = input.name.trim().to_owned();
        input.currency_code = input.currency_code.as_deref().map(currency).transpose()?;
        input.validate()?;
        with_deadline(&context, async {
            let tx = self.db.begin().await?;
            let wanted = AccountResponse {
                id: Uuid::new_v4(),
                tenant_id,
                code: input.code,
                name: input.name,
                account_type: input.account_type,
                currency_code: input.currency_code,
                is_active: true,
                track_party: input.track_party.unwrap_or_default(),
                track_contract: input.track_contract.unwrap_or_default(),
                track_item: input.track_item.unwrap_or_default(),
                track_warehouse: input.track_warehouse.unwrap_or_default(),
            };
            let inserted = tx
                .execute_raw(statement(
                    &tx,
                    "INSERT INTO accounting_accounts
                 (tenant_id, id, code, name, account_type, currency_code, is_active,
                  track_party, track_contract, track_item, track_warehouse)
                 VALUES ($1, $2, $3, $4, $5, $6, $7, $8, $9, $10, $11)
                 ON CONFLICT (tenant_id, code) DO NOTHING",
                    [
                        tenant_id.into(),
                        wanted.id.into(),
                        wanted.code.clone().into(),
                        wanted.name.clone().into(),
                        account_type_name(wanted.account_type).into(),
                        wanted.currency_code.clone().into(),
                        wanted.is_active.into(),
                        wanted.track_party.into(),
                        wanted.track_contract.into(),
                        wanted.track_item.into(),
                        wanted.track_warehouse.into(),
                    ],
                ))
                .await?;
            if inserted.rows_affected() != 0 {
                tx.commit().await?;
                return Ok(wanted);
            }
            let existing = load_accounts(&tx, tenant_id, [&wanted.code])
                .await?
                .into_values()
                .next()
                .ok_or_else(|| {
                    AccountingError::InvariantViolation("Account conflict with no account".into())
                })?;
            if existing
                != (AccountResponse {
                    id: existing.id,
                    ..wanted
                })
            {
                return Err(AccountingError::Conflict(
                    "Another account already uses this code".into(),
                ));
            }
            tx.commit().await?;
            Ok(existing)
        })
        .await
    }

    /// Create a posting rule or replay its exact tenant-local definition.
    pub async fn create_posting_rule(
        &self,
        context: PortContext,
        mut rule: PostingRule,
    ) -> Result<PostingRule, PortError> {
        let tenant_id = admit(&context, true)?;
        rule.document_type = rule.document_type.trim().to_owned();
        rule.operation_type = rule.operation_type.trim().to_owned();
        rule.debit_account_code = rule.debit_account_code.trim().to_owned();
        rule.credit_account_code = rule.credit_account_code.trim().to_owned();
        trim_optional(&mut rule.description_template);
        rule.validate()?;
        with_deadline(&context, async {
            let tx = self.db.begin().await?;
            let result = tx.execute_raw(statement(
                &tx,
                "INSERT INTO accounting_posting_rules
                 (tenant_id, document_type, operation_type, debit_account_code, credit_account_code, description_template)
                 VALUES ($1, $2, $3, $4, $5, $6)
                 ON CONFLICT (tenant_id, document_type, operation_type) DO NOTHING",
                [
                    tenant_id.into(), rule.document_type.clone().into(), rule.operation_type.clone().into(),
                    rule.debit_account_code.clone().into(), rule.credit_account_code.clone().into(),
                    rule.description_template.clone().into(),
                ],
            )).await;
            if let Err(error) = &result
                && matches!(error.sql_err(), Some(sea_orm::SqlErr::ForeignKeyConstraintViolation(_))) {
                    return Err(AccountingError::Validation("Posting rule accounts are outside the tenant chart".into()));
            }
            if result?.rows_affected() == 0
                && load_rule(&tx, tenant_id, &rule.document_type, &rule.operation_type).await? != rule
            {
                return Err(AccountingError::Conflict("Another posting rule already uses this identity".into()));
            }
            tx.commit().await?;
            Ok(rule)
        }).await
    }

    /// Post a document using the tenant's configured account mapping.
    /// A service may pass the authenticated operator that initiated the document.
    pub async fn post_document(
        &self,
        context: PortContext,
        mut request: PostingRuleRequest,
        initiated_by: Option<Uuid>,
    ) -> Result<JournalTransactionResponse, PortError> {
        let tenant_id = admit(&context, true)?;
        request.document_type = request.document_type.trim().to_owned();
        request.operation_type = request.operation_type.trim().to_owned();
        if initiated_by
            .is_some_and(|id| id.is_nil() || context.actor.kind != PortActorKind::Service)
            || request.document_type.is_empty()
            || request.document_type.len() > 64
            || request.operation_type.is_empty()
            || request.operation_type.len() > 64
            || matches!(
                request.operation_type.as_str(),
                LINKED_REFUND_OPERATION | LINKED_CHARGEBACK_OPERATION
            )
            || linked_settlement::reserved(&request.operation_type)
            || request.document_id.is_nil()
            || request.amounts.is_empty()
            || request.amounts.len() > MAX_TRANSACTION_LINES / 2
        {
            return Err(PortError::validation(
                "accounting.invalid_document",
                "Posting document or amount count is invalid",
            ));
        }
        for amount in &mut request.amounts {
            amount.currency_code = currency(&amount.currency_code)?;
        }
        let digest = request_digest(&request)?;
        with_deadline(&context, async {
            let tx = self.db.begin().await?;
            let id = match claim(&tx, &context, tenant_id, "document", digest, initiated_by).await?
            {
                JournalClaim::Replay(result) => {
                    tx.commit().await?;
                    return Ok(result);
                }
                JournalClaim::New(id) => id,
            };
            let rule = load_rule(
                &tx,
                tenant_id,
                &request.document_type,
                &request.operation_type,
            )
            .await?;
            let input = rule_input(
                request.document_type,
                request.document_id,
                request.amounts,
                &rule,
            );
            let result = write_journal(
                &tx,
                tenant_id,
                id,
                input,
                None,
                Some(request.operation_type),
            )
            .await?;
            tx.commit().await?;
            Ok(result)
        })
        .await
    }

    /// Read one immutable entry using an already authorized tenant context.
    pub async fn read_transaction(
        &self,
        context: PortContext,
        id: Uuid,
    ) -> Result<JournalTransactionResponse, PortError> {
        let tenant_id = admit(&context, false)?;
        with_deadline(&context, load_journal(&self.db, tenant_id, id)).await
    }
}

pub fn in_process_accounting_journal_runtime(db: DatabaseConnection) -> AccountingJournalRuntime {
    let service = Arc::new(AccountingJournalService::new(db));
    AccountingJournalRuntime::new(service.clone(), service)
}

#[async_trait]
impl AccountingJournalReadPort for AccountingJournalService {
    async fn read_transaction(
        &self,
        context: PortContext,
        id: Uuid,
    ) -> Result<JournalTransactionResponse, PortError> {
        AccountingJournalService::read_transaction(self, context, id).await
    }
}

pub fn in_process_document_posting_port(
    db: DatabaseConnection,
) -> Arc<dyn AccountingDocumentPostingPort> {
    Arc::new(AccountingJournalService::new(db))
}

#[async_trait]
impl AccountingDocumentPostingPort for AccountingJournalService {
    async fn post_document(
        &self,
        context: PortContext,
        request: PostingRuleRequest,
        initiated_by: Option<Uuid>,
    ) -> Result<Uuid, PortError> {
        let journal =
            AccountingJournalService::post_document(self, context, request, initiated_by).await?;
        Ok(journal.id)
    }

    async fn post_linked_refund(
        &self,
        context: PortContext,
        request: LinkedRefundRequest,
        initiated_by: Option<Uuid>,
    ) -> Result<Uuid, PortError> {
        linked_debit::post(self, context, request.into(), initiated_by).await
    }

    async fn post_linked_chargeback(
        &self,
        context: PortContext,
        request: LinkedChargebackRequest,
        initiated_by: Option<Uuid>,
    ) -> Result<Uuid, PortError> {
        linked_debit::post(self, context, request.into(), initiated_by).await
    }

    async fn post_linked_settlement(
        &self,
        context: PortContext,
        request: LinkedSettlementRequest,
        initiated_by: Option<Uuid>,
    ) -> Result<Uuid, PortError> {
        linked_settlement::post(self, context, request, initiated_by).await
    }
}

#[async_trait]
impl AccountingJournalPort for AccountingJournalService {
    async fn post_transaction(
        &self,
        context: PortContext,
        mut input: PostJournalTransactionInput,
    ) -> Result<JournalTransactionResponse, PortError> {
        let tenant_id = admit(&context, true)?;
        trim_optional(&mut input.transaction_number);
        if input
            .transaction_number
            .as_ref()
            .is_some_and(|number| number.starts_with("GL-"))
        {
            return Err(PortError::validation(
                "accounting.reserved_transaction_number",
                "The GL- prefix is reserved for owner-assigned journal numbers",
            ));
        }
        trim_optional(&mut input.description);
        input.document_type = input.document_type.trim().to_owned();
        for line in &mut input.lines {
            line.account_code = line.account_code.trim().to_owned();
            line.currency_code = currency(&line.currency_code)?;
            trim_optional(&mut line.description);
        }
        input.validate()?;
        let digest = request_digest(&input)?;
        with_deadline(&context, async {
            let tx = self.db.begin().await?;
            let id = match claim(&tx, &context, tenant_id, "post", digest, None).await? {
                JournalClaim::Replay(result) => {
                    tx.commit().await?;
                    return Ok(result);
                }
                JournalClaim::New(id) => id,
            };
            let result = write_journal(&tx, tenant_id, id, input, None, None).await?;
            tx.commit().await?;
            Ok(result)
        })
        .await
    }

    async fn post_storno_reversal(
        &self,
        context: PortContext,
        original_transaction_id: Uuid,
        mut reason: Option<String>,
    ) -> Result<JournalTransactionResponse, PortError> {
        let tenant_id = admit(&context, true)?;
        trim_optional(&mut reason);
        if original_transaction_id.is_nil() || reason.as_ref().is_some_and(|text| text.len() > 1024)
        {
            return Err(PortError::validation(
                "accounting.invalid_reversal",
                "Reversal identity or reason is invalid",
            ));
        }
        let digest = request_digest(&(original_transaction_id, &reason))?;
        with_deadline(&context, async {
            let tx = self.db.begin().await?;
            let id = match claim(&tx, &context, tenant_id, "reverse", digest, None).await? {
                JournalClaim::Replay(result) => {
                    tx.commit().await?;
                    return Ok(result);
                }
                JournalClaim::New(id) => id,
            };
            linked_capture::lock_original(&tx, tenant_id, original_transaction_id).await?;
            let original = load_journal(&tx, tenant_id, original_transaction_id).await?;
            if original.refunds_transaction_id.is_some()
                || original.chargeback_of_transaction_id.is_some()
                || linked_debit::has_debits(&tx, tenant_id, original_transaction_id).await?
            {
                return Err(AccountingError::Conflict(
                    "A linked refund, chargeback or its capture cannot be fully reversed".into(),
                ));
            }
            if original.settles_transaction_id.is_some()
                || linked_settlement::has_settlement(&tx, tenant_id, original_transaction_id)
                    .await?
            {
                return Err(AccountingError::Conflict(
                    "A linked settlement or its capture cannot be fully reversed".into(),
                ));
            }
            if original.is_storno {
                return Err(AccountingError::Conflict(
                    "A reversal cannot itself be reversed".into(),
                ));
            }
            let lines = original
                .postings
                .into_iter()
                .map(|line| JournalPostingItem {
                    account_code: line.account_code,
                    direction: line.direction.reverse(),
                    amount_minor: line.amount_minor,
                    currency_code: line.currency_code,
                    party_id: line.party_id,
                    contract_id: line.contract_id,
                    item_id: line.item_id,
                    warehouse_id: line.warehouse_id,
                    description: line.description,
                })
                .collect();
            let input = PostJournalTransactionInput {
                transaction_number: None,
                document_type: original.document_type,
                document_id: original.document_id,
                description: reason,
                posted_at: Some(Utc::now().max(original.posted_at)),
                lines,
            };
            let result = write_journal(
                &tx,
                tenant_id,
                id,
                input,
                Some(original_transaction_id),
                None,
            )
            .await?;
            tx.commit().await?;
            Ok(result)
        })
        .await
    }
}

pub(super) fn currency(value: &str) -> AccountingResult<String> {
    normalize_journal_currency(value).map_err(AccountingError::from)
}

fn trim_optional(value: &mut Option<String>) {
    if let Some(text) = value {
        *text = text.trim().to_owned();
    }
}

pub(super) fn admit(context: &PortContext, write: bool) -> Result<Uuid, PortError> {
    if write {
        context.require_write_semantics()?;
    } else {
        context.require_read_semantics()?;
    }
    let tenant_id = context
        .tenant_id
        .parse::<Uuid>()
        .ok()
        .filter(|id| !id.is_nil())
        .ok_or_else(|| {
            PortError::validation(
                "accounting.invalid_tenant",
                "Tenant ID must be a non-nil UUID",
            )
        })?;
    if context.actor.id.trim().is_empty()
        || context.actor.id.len() > 128
        || context
            .idempotency_key
            .as_ref()
            .is_some_and(|key| key.len() > 128)
    {
        return Err(PortError::validation(
            "accounting.invalid_context",
            "Invalid accounting actor or operation key",
        ));
    }
    Ok(tenant_id)
}

pub(super) async fn with_deadline<T>(
    context: &PortContext,
    future: impl Future<Output = AccountingResult<T>>,
) -> Result<T, PortError> {
    let deadline = context.deadline_ms.unwrap_or_default();
    tokio::time::timeout(Duration::from_millis(deadline.min(60_000)), future)
        .await
        .map_err(|_| {
            PortError::timeout(
                "accounting.deadline_elapsed",
                "Accounting operation deadline elapsed",
            )
        })?
        .map_err(Into::into)
}

fn request_digest(value: &impl serde::Serialize) -> AccountingResult<String> {
    hash_manifest(value).map_err(|_| {
        AccountingError::InvariantViolation("Accounting request cannot be hashed".into())
    })
}

enum JournalClaim {
    New(Uuid),
    Replay(JournalTransactionResponse),
}

async fn claim(
    tx: &DatabaseTransaction,
    context: &PortContext,
    tenant_id: Uuid,
    operation: &str,
    digest: String,
    initiated_by: Option<Uuid>,
) -> AccountingResult<JournalClaim> {
    let actor_kind = match context.actor.kind {
        PortActorKind::User => "user",
        PortActorKind::Service => "service",
        PortActorKind::System => "system",
    };
    let operation_key = context.idempotency_key.as_deref().ok_or_else(|| {
        AccountingError::InvariantViolation("Accounting operation key was not admitted".into())
    })?;
    let id = Uuid::new_v4();
    let result = tx
        .execute_raw(statement(
            tx,
            "INSERT INTO accounting_journal_receipts
         (tenant_id, actor_kind, actor_id, operation, operation_key, journal_id, request_digest, initiated_by_user_id)
         SELECT $1, $2, $3, $4, $5, $6, $7, $8 WHERE NOT EXISTS (
             SELECT 1 FROM accounting_journal_receipts
             WHERE tenant_id = $1 AND actor_kind = $2 AND actor_id = $3 AND operation = $4 AND operation_key = $5
         )
         ON CONFLICT (tenant_id, actor_kind, actor_id, operation, operation_key) DO NOTHING",
            [
                tenant_id.into(),
                actor_kind.into(),
                context.actor.id.clone().into(),
                operation.into(),
                operation_key.into(),
                id.into(),
                digest.clone().into(),
                initiated_by.into(),
            ],
        ))
        .await?;
    if result.rows_affected() != 0 {
        return Ok(JournalClaim::New(id));
    }
    let row = tx.query_one_raw(statement(tx,
        "SELECT journal_id, request_digest FROM accounting_journal_receipts
         WHERE tenant_id = $1 AND actor_kind = $2 AND actor_id = $3 AND operation = $4 AND operation_key = $5",
        [tenant_id.into(), actor_kind.into(), context.actor.id.clone().into(), operation.into(), operation_key.into()],
    )).await?.ok_or_else(|| AccountingError::InvariantViolation("Journal receipt is missing".into()))?;
    if row.try_get_by::<String, _>("request_digest")? != digest {
        return Err(AccountingError::Conflict(
            "Operation key already records a different request".into(),
        ));
    }
    let result = load_journal(tx, tenant_id, row.try_get_by("journal_id")?).await?;
    Ok(JournalClaim::Replay(result))
}

fn rule_input(
    document_type: String,
    document_id: Uuid,
    amounts: impl IntoIterator<Item = rustok_accounting_ports::PostingRuleAmount>,
    rule: &PostingRule,
) -> PostJournalTransactionInput {
    let lines = amounts
        .into_iter()
        .flat_map(|amount| {
            [
                (&rule.debit_account_code, PostingDirection::Debit),
                (&rule.credit_account_code, PostingDirection::Credit),
            ]
            .map(|(code, direction)| JournalPostingItem {
                account_code: code.clone(),
                direction,
                amount_minor: amount.amount_minor,
                currency_code: amount.currency_code.clone(),
                party_id: amount.party_id,
                contract_id: amount.contract_id,
                item_id: amount.item_id,
                warehouse_id: amount.warehouse_id,
                description: rule.description_template.clone(),
            })
        })
        .collect();
    PostJournalTransactionInput {
        transaction_number: None,
        document_type,
        document_id: Some(document_id),
        description: None,
        posted_at: None,
        lines,
    }
}

async fn load_rule(
    db: &impl ConnectionTrait,
    tenant_id: Uuid,
    document_type: &str,
    operation_type: &str,
) -> AccountingResult<PostingRule> {
    let row = db.query_one_raw(statement(db,
        "SELECT debit_account_code, credit_account_code, description_template
         FROM accounting_posting_rules WHERE tenant_id = $1 AND document_type = $2 AND operation_type = $3",
        [tenant_id.into(), document_type.into(), operation_type.into()],
    )).await?.ok_or(AccountingError::RuleNotFound)?;
    Ok(PostingRule {
        document_type: document_type.to_owned(),
        operation_type: operation_type.to_owned(),
        debit_account_code: row.try_get_by("debit_account_code")?,
        credit_account_code: row.try_get_by("credit_account_code")?,
        description_template: row.try_get_by("description_template")?,
    })
}

pub(super) async fn load_accounts<'a>(
    db: &impl ConnectionTrait,
    tenant_id: Uuid,
    codes: impl IntoIterator<Item = &'a String>,
) -> AccountingResult<BTreeMap<String, AccountResponse>> {
    let codes: Vec<_> = codes.into_iter().collect();
    let mut accounts = BTreeMap::new();
    for chunk in codes.chunks(500) {
        let placeholders = (2..=chunk.len() + 1)
            .map(|pos| format!("${pos}"))
            .collect::<Vec<_>>()
            .join(", ");
        let sql = format!(
            "SELECT id, code, name, account_type, currency_code, is_active,
                    track_party, track_contract, track_item, track_warehouse
             FROM accounting_accounts WHERE tenant_id = $1 AND code IN ({placeholders})"
        );
        let rows = db
            .query_all_raw(statement(
                db,
                &sql,
                std::iter::once(tenant_id.into())
                    .chain(chunk.iter().map(|code| code.as_str().into())),
            ))
            .await?;
        for row in rows {
            let code: String = row.try_get_by("code")?;
            accounts.insert(
                code.clone(),
                AccountResponse {
                    id: row.try_get_by("id")?,
                    tenant_id,
                    code,
                    name: row.try_get_by("name")?,
                    account_type: account_type_from_row(&row)?,
                    currency_code: row.try_get_by("currency_code")?,
                    is_active: row.try_get_by("is_active")?,
                    track_party: row.try_get_by("track_party")?,
                    track_contract: row.try_get_by("track_contract")?,
                    track_item: row.try_get_by("track_item")?,
                    track_warehouse: row.try_get_by("track_warehouse")?,
                },
            );
        }
    }
    Ok(accounts)
}

async fn load_journal(
    db: &impl ConnectionTrait,
    tenant_id: Uuid,
    id: Uuid,
) -> AccountingResult<JournalTransactionResponse> {
    let header = db.query_one_raw(statement(db,
        "SELECT j.id, j.tenant_id, j.transaction_number, j.document_type, j.document_id, j.description,
                j.posted_at, j.reverses_id, f.capture_journal_id, s.capture_journal_id AS settlement_capture_id, c.capture_journal_id AS chargeback_capture_id,
                r.initiated_by_user_id, r.actor_kind, r.actor_id
         FROM accounting_journal_transactions j
         LEFT JOIN accounting_journal_receipts r ON r.tenant_id = j.tenant_id AND r.journal_id = j.id
         LEFT JOIN accounting_refund_links f ON f.tenant_id = j.tenant_id AND f.journal_id = j.id
         LEFT JOIN accounting_settlement_links s ON s.tenant_id = j.tenant_id AND s.journal_id = j.id
         LEFT JOIN accounting_chargeback_links c ON c.tenant_id = j.tenant_id AND c.journal_id = j.id
         WHERE j.tenant_id = $1 AND j.id = $2",
        [tenant_id.into(), id.into()],
    )).await?.ok_or(AccountingError::TransactionNotFound(id))?;
    let postings = db.query_all_raw(statement(db,
        "SELECT id, line_number, account_code, direction, amount_minor, currency_code, party_id,
                contract_id, item_id, warehouse_id, description
         FROM accounting_journal_postings WHERE tenant_id = $1 AND journal_id = $2 ORDER BY line_number",
        [tenant_id.into(), id.into()],
    )).await?.into_iter().map(posting_from_row).collect::<AccountingResult<_>>()?;
    journal_from_row(header, postings)
}

async fn write_journal(
    tx: &DatabaseTransaction,
    tenant_id: Uuid,
    id: Uuid,
    input: PostJournalTransactionInput,
    reverses_id: Option<Uuid>,
    document_operation_type: Option<String>,
) -> AccountingResult<JournalTransactionResponse> {
    input.validate()?;
    let codes: BTreeSet<_> = input.lines.iter().map(|line| &line.account_code).collect();
    let accounts = load_accounts(tx, tenant_id, codes).await?;
    let mut postings = Vec::with_capacity(input.lines.len());
    for (index, line) in input.lines.into_iter().enumerate() {
        let account = accounts
            .get(&line.account_code)
            .ok_or_else(|| AccountingError::AccountNotFound(line.account_code.clone()))?;
        if reverses_id.is_none() {
            validate_account_posting(account, &line)?;
        }
        postings.push(JournalPostingResponse {
            id: Uuid::new_v4(),
            line_number: i32::try_from(index + 1).map_err(|_| {
                AccountingError::InvariantViolation("Posting line number overflow".into())
            })?,
            account_code: line.account_code,
            direction: line.direction,
            amount_minor: line.amount_minor,
            currency_code: line.currency_code,
            party_id: line.party_id,
            contract_id: line.contract_id,
            item_id: line.item_id,
            warehouse_id: line.warehouse_id,
            description: line.description,
        });
    }

    for chunk in postings.chunks(64) {
        insert_postings(tx, tenant_id, id, chunk).await?;
    }
    let transaction_number = match input.transaction_number {
        Some(number) => number,
        None => next_transaction_number(tx, tenant_id).await?,
    };
    let posted_at = input.posted_at.unwrap_or_else(Utc::now);
    let source_operation = document_operation_type.as_deref();
    let source_is_unique = matches!(
        source_operation,
        Some(LINKED_REFUND_OPERATION | LINKED_CHARGEBACK_OPERATION | linked_settlement::OPERATION)
    );
    let insert = tx.execute_raw(statement(tx,
        "INSERT INTO accounting_journal_transactions
         (tenant_id, id, transaction_number, document_type, document_id, description, posted_at, reverses_id, document_operation_type)
         SELECT $1, $2, $3, $4, $5, $6, $7, $8, $9 WHERE NOT EXISTS (
             SELECT 1 FROM accounting_journal_transactions
             WHERE tenant_id = $1 AND (id = $2 OR transaction_number = $3 OR reverses_id = $8)
         )
         ON CONFLICT DO NOTHING",
        [tenant_id.into(), id.into(), transaction_number.into(), input.document_type.into(),
            input.document_id.into(), input.description.into(), posted_at.into(), reverses_id.into(), document_operation_type.into()],
    )).await?;
    if insert.rows_affected() == 0 {
        return Err(AccountingError::Conflict(if reverses_id.is_some() {
            "The original journal entry already has a reversal".into()
        } else if source_is_unique {
            "The document source already has a journal entry for this operation".into()
        } else {
            "The journal transaction number already exists".into()
        }));
    }
    // Return the persisted values to ensure replay exactly matches the first reply.
    load_journal(tx, tenant_id, id).await
}

async fn next_transaction_number(
    tx: &DatabaseTransaction,
    tenant_id: Uuid,
) -> AccountingResult<String> {
    let row = tx.query_one_raw(statement(tx,
        "INSERT INTO accounting_journal_sequences (tenant_id, last_value) VALUES ($1, 1)
         ON CONFLICT (tenant_id) DO UPDATE SET last_value = accounting_journal_sequences.last_value + 1
         WHERE accounting_journal_sequences.last_value < 9223372036854775807 RETURNING last_value",
        [tenant_id.into()],
    )).await?.ok_or_else(|| {
        AccountingError::InvariantViolation("Journal numbering range exhausted".into())
    })?;
    let sequence: i64 = row.try_get_by("last_value")?;
    Ok(format!("GL-{sequence}"))
}

fn validate_account_posting(
    account: &AccountResponse,
    line: &JournalPostingItem,
) -> AccountingResult<()> {
    if !account.is_active {
        return Err(AccountingError::AccountInactive(account.code.clone()));
    }
    if account
        .currency_code
        .as_deref()
        .is_some_and(|code| code != line.currency_code)
    {
        return Err(AccountingError::Validation(format!(
            "Posting currency does not match account {}",
            account.code
        )));
    }
    for (tracked, value, dimension) in [
        (account.track_party, line.party_id, "party"),
        (account.track_contract, line.contract_id, "contract"),
        (account.track_item, line.item_id, "item"),
        (account.track_warehouse, line.warehouse_id, "warehouse"),
    ] {
        if tracked && value.is_none() {
            return Err(AccountingError::Validation(format!(
                "Account {} requires the {dimension} dimension",
                account.code
            )));
        }
    }
    Ok(())
}

async fn insert_postings(
    tx: &DatabaseTransaction,
    tenant_id: Uuid,
    journal_id: Uuid,
    lines: &[JournalPostingResponse],
) -> AccountingResult<()> {
    const FIELDS: usize = 13;
    let mut values: Vec<Value> = Vec::with_capacity(lines.len() * FIELDS);
    let mut groups = Vec::with_capacity(lines.len());
    for line in lines {
        let placeholders = (values.len() + 1..=values.len() + FIELDS)
            .map(|pos| format!("${pos}"))
            .collect::<Vec<_>>()
            .join(", ");
        groups.push(format!("({placeholders})"));
        values.extend([
            tenant_id.into(),
            journal_id.into(),
            line.line_number.into(),
            line.id.into(),
            line.account_code.clone().into(),
            direction_name(line.direction).into(),
            line.amount_minor.into(),
            line.currency_code.clone().into(),
            line.party_id.into(),
            line.contract_id.into(),
            line.item_id.into(),
            line.warehouse_id.into(),
            line.description.clone().into(),
        ]);
    }
    let sql = format!(
        "INSERT INTO accounting_journal_postings
         (tenant_id, journal_id, line_number, id, account_code, direction, amount_minor,
          currency_code, party_id, contract_id, item_id, warehouse_id, description) VALUES {}",
        groups.join(", ")
    );
    tx.execute_raw(statement(tx, &sql, values)).await?;
    Ok(())
}

#[cfg(test)]
#[path = "../tests/journal.rs"]
mod tests;
