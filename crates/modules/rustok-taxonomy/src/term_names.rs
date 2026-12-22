use std::{
    collections::BTreeMap,
    time::{Duration, Instant},
};

use async_trait::async_trait;
use rustok_api::{PortContext, PortError};
use rustok_taxonomy_ports::{
    MAX_TAXONOMY_TERM_NAMES_PER_CALL, ReadTaxonomyTermNamesRequest,
    TaxonomyAttachedTagNamesReadPort, TaxonomyOwnerTermNames, TaxonomyTermNamesReadPort,
    authorize_term_names_read,
};
use sea_orm::{
    AccessMode, ConnectionTrait, DbBackend, DbErr, IsolationLevel, RuntimeErr, Statement,
    TransactionTrait,
};
use uuid::Uuid;

use crate::{TaxonomyError, TaxonomyOwnerReader, TaxonomyService, TaxonomyTermKind};

#[async_trait]
impl TaxonomyAttachedTagNamesReadPort for TaxonomyService {
    async fn read_attached_tag_names(
        &self,
        context: PortContext,
        term_ids: Vec<Uuid>,
    ) -> Result<BTreeMap<Uuid, TaxonomyOwnerTermNames>, PortError> {
        authorize_term_names_read(&context)?;
        let tenant_id = Uuid::parse_str(&context.tenant_id)
            .ok()
            .filter(|id| !id.is_nil())
            .ok_or_else(|| {
                PortError::validation(
                    "taxonomy.tenant_id_invalid",
                    "Taxonomy tenant identity is invalid",
                )
            })?;
        if term_ids.len() > MAX_TAXONOMY_TERM_NAMES_PER_CALL || term_ids.iter().any(Uuid::is_nil) {
            return Err(PortError::validation(
                "taxonomy.term_name_ids_invalid",
                "Taxonomy term identities are invalid",
            ));
        }
        TaxonomyOwnerReader::new(self.database().clone())
            .load_term_names(tenant_id, TaxonomyTermKind::Tag, &term_ids)
            .await
            .map(|names| names.into_iter().collect())
            .map_err(|_| {
                PortError::unavailable(
                    "taxonomy.term_names_unavailable",
                    "Taxonomy term names are temporarily unavailable",
                )
            })
    }
}

#[async_trait]
impl TaxonomyTermNamesReadPort for TaxonomyService {
    async fn read_term_names(
        &self,
        context: PortContext,
        request: ReadTaxonomyTermNamesRequest,
    ) -> Result<BTreeMap<Uuid, String>, PortError> {
        authorize_term_names_read(&context)?;
        let tenant_id = Uuid::parse_str(&context.tenant_id)
            .ok()
            .filter(|tenant_id| !tenant_id.is_nil())
            .ok_or_else(|| {
                PortError::validation(
                    "taxonomy.tenant_id_invalid",
                    "Taxonomy tenant identity is invalid",
                )
            })?;
        if request.term_ids.len() > MAX_TAXONOMY_TERM_NAMES_PER_CALL
            || request.term_ids.iter().any(Uuid::is_nil)
        {
            return Err(PortError::validation(
                "taxonomy.term_name_ids_invalid",
                "Taxonomy term identities are invalid",
            ));
        }

        let result = if let (DbBackend::Postgres, Some(budget_ms)) =
            (self.database().get_database_backend(), context.deadline_ms)
            && !request.term_ids.is_empty()
        {
            // Leave time for rollback and a typed response before the gRPC
            // layer or caller drops the request.
            let now = Instant::now();
            let deadline = now
                .checked_add(Duration::from_millis(
                    budget_ms.saturating_sub((budget_ms / 4).clamp(1, 25)),
                ))
                .unwrap_or(now);
            let read = async {
                let txn = self
                    .database()
                    .begin_with_config(
                        Some(IsolationLevel::RepeatableRead),
                        Some(AccessMode::ReadOnly),
                    )
                    .await?;
                let result = self
                    .resolve_term_names_in_before(
                        &txn,
                        tenant_id,
                        &request.term_ids,
                        &context.locale,
                        request.fallback_locale.as_deref(),
                        Some(deadline),
                    )
                    .await;
                match result {
                    Ok(names) => {
                        txn.commit().await?;
                        Ok(names)
                    }
                    Err(error) => {
                        txn.rollback().await?;
                        Err(error)
                    }
                }
            };
            read.await
        } else {
            self.resolve_term_names(
                tenant_id,
                &request.term_ids,
                &context.locale,
                request.fallback_locale.as_deref(),
            )
            .await
        };
        result
            .map(|names| names.into_iter().collect())
            .map_err(|error| match error {
                TaxonomyError::Database(ref error) if is_lookup_timeout(error) => {
                    PortError::timeout(
                        "taxonomy.term_names_sql_deadline",
                        "Taxonomy term name SQL deadline elapsed",
                    )
                }
                TaxonomyError::Database(_) => PortError::unavailable(
                    "taxonomy.term_names_unavailable",
                    "Taxonomy term names are temporarily unavailable",
                ),
                TaxonomyError::Validation(_) => PortError::validation(
                    "taxonomy.term_names_context_invalid",
                    "Taxonomy term name locale is invalid",
                ),
                TaxonomyError::Forbidden(_) => PortError::forbidden(
                    "taxonomy.term_names_forbidden",
                    "Taxonomy term name access is denied",
                ),
                TaxonomyError::Internal(_)
                | TaxonomyError::TermNotFound(_)
                | TaxonomyError::DuplicateCanonicalKey(_)
                | TaxonomyError::DuplicateSlug(_)
                | TaxonomyError::DuplicateAlias(_)
                | TaxonomyError::Conflict(_)
                | TaxonomyError::TranslationRevisionExhausted { .. } => {
                    PortError::invariant_violation(
                        "taxonomy.term_names_invariant",
                        "Taxonomy term names could not be read safely",
                    )
                }
            })
    }
}

const LOOKUP_DEADLINE_ELAPSED: &str = "Taxonomy term name SQL deadline elapsed";

pub(crate) async fn set_lookup_timeout<C: ConnectionTrait>(
    connection: &C,
    deadline: Instant,
) -> Result<(), DbErr> {
    let remaining = || {
        deadline
            .saturating_duration_since(Instant::now())
            .as_millis()
    };
    let timeout_ms = remaining().min(30_000);
    if timeout_ms == 0 {
        return Err(DbErr::Custom(LOOKUP_DEADLINE_ELAPSED.into()));
    }
    connection
        .execute_raw(Statement::from_sql_and_values(
            DbBackend::Postgres,
            "SELECT set_config('statement_timeout', $1, true)",
            [format!("{timeout_ms}ms").into()],
        ))
        .await?;
    if remaining() == 0 {
        return Err(DbErr::Custom(LOOKUP_DEADLINE_ELAPSED.into()));
    }
    Ok(())
}

pub(crate) fn is_lookup_timeout(error: &DbErr) -> bool {
    match error {
        DbErr::Custom(message) => message == LOOKUP_DEADLINE_ELAPSED,
        DbErr::Query(RuntimeErr::SqlxError(driver))
        | DbErr::Exec(RuntimeErr::SqlxError(driver)) => {
            driver
                .as_database_error()
                .and_then(|error| error.code())
                .as_deref()
                == Some("57014")
        }
        _ => false,
    }
}
