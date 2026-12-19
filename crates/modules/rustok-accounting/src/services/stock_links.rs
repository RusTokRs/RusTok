use std::collections::{BTreeMap, BTreeSet};

use rustok_api::{PortContext, PortError};
use sea_orm::{ConnectionTrait, DbBackend, Value};
use uuid::Uuid;

use super::{
    journal::{AccountingJournalService, admit, with_deadline},
    storage::statement,
};

const MAX_REFERENCES: usize = 200;
const MAX_LINKS: usize = 8;

#[derive(Debug, Default)]
pub(crate) struct StockJournalLinks {
    pub entries: Vec<StockJournalEntry>,
    pub incomplete: bool,
}

#[derive(Debug)]
pub(crate) struct StockJournalEntry {
    pub id: Uuid,
    pub transaction_number: String,
    pub is_storno: bool,
}

#[derive(Debug, Default)]
pub(crate) struct StockJournalBatch {
    pub receives: BTreeMap<Uuid, StockJournalLinks>,
    pub issues: BTreeMap<Uuid, StockJournalLinks>,
}

impl AccountingJournalService {
    pub(crate) async fn digital_key_journal_links(
        &self,
        context: PortContext,
        receive_ids: Vec<Uuid>,
        issue_ids: Vec<Uuid>,
    ) -> Result<StockJournalBatch, PortError> {
        let tenant_id = admit(&context, false)?;
        if receive_ids.len().saturating_add(issue_ids.len()) > MAX_REFERENCES
            || receive_ids.iter().chain(&issue_ids).any(Uuid::is_nil)
        {
            return Err(PortError::validation(
                "accounting.invalid_stock_references",
                "Expected at most 200 non-nil stock references",
            ));
        }
        let ids: BTreeSet<_> = receive_ids.iter().chain(&issue_ids).copied().collect();
        let mut batch = StockJournalBatch {
            receives: receive_ids
                .into_iter()
                .map(|id| (id, StockJournalLinks::default()))
                .collect(),
            issues: issue_ids
                .into_iter()
                .map(|id| (id, StockJournalLinks::default()))
                .collect(),
        };
        if ids.is_empty() {
            return Ok(batch);
        }
        let mut values: Vec<Value> = vec![tenant_id.into()];
        let mut tuples = Vec::with_capacity(ids.len());
        let postgres = self.db.get_database_backend() == DbBackend::Postgres;
        for id in ids {
            let at = values.len() + 1;
            let source = if postgres {
                format!("CAST(${at} AS UUID)")
            } else {
                format!("${at}")
            };
            tuples.push(format!("({source},${},${})", at + 1, at + 2));
            values.extend([
                id.into(),
                format!("digital_key:receive:{id}").into(),
                format!("digital_key:issue:{id}").into(),
            ]);
        }
        // A reversal gets the source of the original journal. For records
        // written before document_operation_type existed, only an exact
        // receipt from the original Digital Keys service identifies a source.
        let query = format!(
            "WITH requested(id, receive_key, issue_key) AS (VALUES {}),
             matched AS (
                SELECT j.document_id, j.id, j.transaction_number, j.posted_at, j.reverses_id,
                    CASE
                      WHEN original.document_operation_type IN ('receive', 'issue')
                        THEN original.document_operation_type
                      WHEN original.document_operation_type IS NULL
                        AND r.operation = 'document' AND r.actor_kind = 'service'
                        AND r.actor_id = 'digital_key'
                        THEN CASE WHEN r.operation_key = q.receive_key THEN 'receive'
                                  WHEN r.operation_key = q.issue_key THEN 'issue' END
                    END AS movement
                FROM requested q
                JOIN accounting_journal_transactions j ON j.tenant_id = $1
                  AND j.document_type = 'digital_key' AND j.document_id = q.id
                JOIN accounting_journal_transactions original ON original.tenant_id = j.tenant_id
                  AND original.id = COALESCE(j.reverses_id, j.id)
                LEFT JOIN accounting_journal_receipts r ON r.tenant_id = original.tenant_id
                  AND r.journal_id = original.id
             ), ranked AS (
                SELECT *, ROW_NUMBER() OVER (
                    PARTITION BY document_id, movement ORDER BY posted_at DESC, id DESC
                ) AS position
                FROM matched
             )
             SELECT document_id, id, transaction_number, reverses_id, movement, position
             FROM ranked WHERE position <= {} ORDER BY document_id, position",
            tuples.join(","),
            MAX_LINKS + 1
        );
        with_deadline(&context, async {
            for row in self
                .db
                .query_all_raw(statement(&self.db, &query, values))
                .await?
            {
                let id = row.try_get_by::<Uuid, _>("document_id")?;
                let movement = row.try_get_by::<Option<String>, _>("movement")?;
                let links = match movement.as_deref() {
                    Some("receive") => batch.receives.get_mut(&id),
                    Some("issue") => batch.issues.get_mut(&id),
                    _ => {
                        for links in [batch.receives.get_mut(&id), batch.issues.get_mut(&id)]
                            .into_iter()
                            .flatten()
                        {
                            links.incomplete = true;
                        }
                        continue;
                    }
                };
                if let Some(links) = links {
                    if links.entries.len() == MAX_LINKS {
                        links.incomplete = true;
                    } else {
                        links.entries.push(StockJournalEntry {
                            id: row.try_get_by("id")?,
                            transaction_number: row.try_get_by("transaction_number")?,
                            is_storno: row.try_get_by::<Option<Uuid>, _>("reverses_id")?.is_some(),
                        });
                    }
                }
            }
            Ok(batch)
        })
        .await
    }
}
