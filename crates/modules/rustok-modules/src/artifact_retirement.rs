//! Shared, database-observable prerequisites for destructive artifact purge.
//!
//! This is not proof of physical traffic or worker quiescence. The caller's
//! independent retention/hold/secret/deployment policy remains mandatory.
//! Preview uses the same observation without write locks. Apply retains the
//! canonical slug and exclusive installation/admission fences through commit.

use sea_orm::{ConnectionTrait, DatabaseTransaction, Statement};
use thiserror::Error;
use uuid::Uuid;

use crate::{
    ModuleInstallationScope, TransitionCheckpointStore, backend::SupportedBackend,
    lifecycle_transition_fence::has_journal_claim,
};

#[derive(Clone, Copy, Debug, PartialEq, Eq, Error)]
pub(crate) enum ArtifactRetirementBlock {
    #[error("Installation has no durable retired work generation.")]
    WorkGeneration,
    #[error("Installation still has tenant lifecycle intent.")]
    TenantIntent,
    #[error("Installation still has nonterminal or claimed event deliveries.")]
    EventWork,
    #[error("Installation still has nonterminal or claimed schedule deliveries.")]
    ScheduleWork,
    #[error("An overlapping module transition is unresolved.")]
    Transition,
    #[error("An overlapping lifecycle journal claim remains.")]
    Journal,
    #[error("Complete artifact retirement visibility is not available.")]
    Visibility,
}

/// Return the first durable blocker for the exact retired installation and
/// affected tenant. Absence must be complete, not a filtered query result.
/// On apply, the caller retains the admission/installation row locks and
/// platform-then-tenant slug fence: cooperating enqueue/claim writers hold
/// the corresponding shared admission row fence until their queue commit,
/// and transition/journal writers serialize on the slug fence.
pub(crate) async fn artifact_retirement_block(
    tx: &DatabaseTransaction,
    tenant_id: Uuid,
    installation_id: Uuid,
    slug: &str,
) -> Result<Option<ArtifactRetirementBlock>, sea_orm::DbErr> {
    let backend = SupportedBackend::new(tx.get_database_backend())?;
    if backend == SupportedBackend::Postgres {
        // Reference all tables in the same statement to retain relation
        // locks against policy DDL through the enclosing transaction.
        let visibility = tx
            .query_one_raw(Statement::from_string(
                backend.db_backend(),
                "SELECT NOT (row_security_active('module_artifact_work_generations'::regclass)
                         OR row_security_active('module_artifact_tenant_lifecycle'::regclass)
                         OR row_security_active('module_artifact_event_deliveries'::regclass)
                         OR row_security_active('module_artifact_schedule_deliveries'::regclass))
             AS visible FROM
             (SELECT count(*) FROM module_artifact_work_generations WHERE FALSE) g,
             (SELECT count(*) FROM module_artifact_tenant_lifecycle WHERE FALSE) l,
             (SELECT count(*) FROM module_artifact_event_deliveries WHERE FALSE) e,
             (SELECT count(*) FROM module_artifact_schedule_deliveries WHERE FALSE) s"
                    .to_owned(),
            ))
            .await?
            .ok_or_else(|| {
                sea_orm::DbErr::Custom(
                    "artifact retirement visibility query returned no row".to_owned(),
                )
            })?;
        if !visibility.try_get::<bool>("", "visible")? {
            return Ok(Some(ArtifactRetirementBlock::Visibility));
        }
    }
    let id = backend.placeholder(1);
    let tenant = backend.placeholder(2);
    let retired = match backend {
        SupportedBackend::Postgres => "TRUE",
        SupportedBackend::Sqlite => "1",
    };
    let row = tx
        .query_one_raw(Statement::from_sql_and_values(
            backend.db_backend(),
            format!(
                "SELECT EXISTS (SELECT 1 FROM module_artifact_work_generations
                     WHERE installation_id={id} AND retired={retired}
                       AND work_generation>=2 AND retired_at IS NOT NULL) AS generation_retired,
                    EXISTS (SELECT 1 FROM module_artifact_tenant_lifecycle
                     WHERE installation_id={id}) AS lifecycle_present,
                    EXISTS (SELECT 1 FROM module_artifact_event_deliveries
                     WHERE installation_id={id} AND tenant_id={tenant}
                       AND (status NOT IN ('succeeded','dead_letter')
                            OR claimed_by IS NOT NULL OR claimed_until IS NOT NULL
                            OR claim_token IS NOT NULL)) AS event_work,
                    EXISTS (SELECT 1 FROM module_artifact_schedule_deliveries
                     WHERE installation_id={id} AND tenant_id={tenant}
                       AND (status NOT IN ('succeeded','dead_letter','cancelled')
                            OR claimed_by IS NOT NULL OR claimed_until IS NOT NULL
                            OR claim_token IS NOT NULL)) AS schedule_work"
            ),
            [
                backend.uuid_value(installation_id),
                backend.uuid_value(tenant_id),
            ],
        ))
        .await?
        .ok_or_else(|| {
            sea_orm::DbErr::Custom("artifact retirement query returned no row".to_owned())
        })?;
    if !backend.bool_from_row(&row, "generation_retired")? {
        return Ok(Some(ArtifactRetirementBlock::WorkGeneration));
    }
    for (field, block) in [
        ("lifecycle_present", ArtifactRetirementBlock::TenantIntent),
        ("event_work", ArtifactRetirementBlock::EventWork),
        ("schedule_work", ArtifactRetirementBlock::ScheduleWork),
    ] {
        if backend.bool_from_row(&row, field)? {
            return Ok(Some(block));
        }
    }
    if !TransitionCheckpointStore::list_active_checkpoints_for_slug_and_tenant_or_platform(
        tx, slug, tenant_id,
    )
    .await
    .map_err(|error| sea_orm::DbErr::Custom(error.to_string()))?
    .is_empty()
    {
        return Ok(Some(ArtifactRetirementBlock::Transition));
    }
    if has_journal_claim(tx, &ModuleInstallationScope::Tenant { tenant_id }, slug).await? {
        return Ok(Some(ArtifactRetirementBlock::Journal));
    }
    Ok(None)
}
