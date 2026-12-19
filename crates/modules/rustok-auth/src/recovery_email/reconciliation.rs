//! Trusted offline operator settlement of one quarantined attempt.
//! No SMTP, new authorization, attempt reset or arbitrary evidence text.
use chrono::{DateTime, Utc};
use sea_orm::{
    ConnectionTrait, DatabaseConnection, DatabaseTransaction, DbBackend, TransactionTrait, Value,
};
use uuid::Uuid;

use super::{RecoveryEmailAdmissionError as Failure, application_clock, statement};

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum RecoveryEmailReconciliationDecision {
    /// External evidence establishes acceptance by SMTP, not mailbox delivery.
    SmtpAccepted,
    /// External evidence establishes no acceptance and the prior sender is
    /// quiesced. Allowed only after the original deadline; never reissues.
    SmtpNotAccepted,
}

impl RecoveryEmailReconciliationDecision {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::SmtpAccepted => "smtp_accepted",
            Self::SmtpNotAccepted => "smtp_not_accepted",
        }
    }

    fn status(self) -> &'static str {
        match self {
            Self::SmtpAccepted => "accepted",
            Self::SmtpNotAccepted => "terminal_refusal",
        }
    }
}

/// Only a deployment-authorized operator adapter may supply this attestation.
/// The UUIDs identify the operator and a separately controlled evidence record;
/// they are not authentication credentials or proof by themselves.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct RecoveryEmailReconciliation {
    pub tenant_id: Uuid,
    pub intent_id: Uuid,
    pub ordinal: i32,
    pub operator_id: Uuid,
    pub evidence_id: Uuid,
    pub decision: RecoveryEmailReconciliationDecision,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct RecoveryEmailReconciliationReceipt {
    pub request: RecoveryEmailReconciliation,
    pub quarantined_at: DateTime<Utc>,
    pub reconciled_at: DateTime<Utc>,
}

fn checked_request(
    db: &DatabaseConnection,
    request: RecoveryEmailReconciliation,
) -> Result<(), Failure> {
    if !matches!(
        db.get_database_backend(),
        DbBackend::Postgres | DbBackend::Sqlite
    ) || [
        request.tenant_id,
        request.intent_id,
        request.operator_id,
        request.evidence_id,
    ]
    .iter()
    .any(Uuid::is_nil)
        || !(1..=5).contains(&request.ordinal)
    {
        return Err(Failure::Invalid);
    }
    Ok(())
}

/// Terminalize a quarantined fence only. A matching repeated command returns
/// its retained receipt, including after an ambiguous commit. A conflicting
/// request, wrong scope or stale ordinal returns None. No worker or public
/// credential endpoint may call this trusted operator service.
pub async fn reconcile_recovery_email_attempt(
    db: &DatabaseConnection,
    request: RecoveryEmailReconciliation,
) -> Result<Option<RecoveryEmailReconciliationReceipt>, Failure> {
    checked_request(db, request)?;
    application_clock::admit_now(db)
        .await
        .map_err(|_| Failure::Unavailable)?;
    let tx = db.begin().await.map_err(|_| Failure::Unavailable)?;
    match reconcile_on(&tx, request).await {
        Ok(value) => {
            tx.commit().await.map_err(|_| Failure::CommitUnconfirmed)?;
            Ok(value)
        }
        Err(error) => {
            tx.rollback().await.map_err(|_| Failure::Unavailable)?;
            Err(error)
        }
    }
}

async fn read(
    tx: &DatabaseTransaction,
    request: RecoveryEmailReconciliation,
    lock: bool,
) -> Result<Option<sea_orm::QueryResult>, Failure> {
    let backend = tx.get_database_backend();
    let suffix = if lock && backend == DbBackend::Postgres {
        " FOR UPDATE"
    } else {
        ""
    };
    tx.query_one_raw(statement(
        backend,
        &format!(
            "SELECT status, attempt_started_at, settled_at, expires_at, reconciled_at,
                reconciliation_operator_id, reconciliation_evidence_id, reconciliation_decision
         FROM auth_recovery_email_intents
         WHERE tenant_id = $1 AND id = $2 AND attempt = $3{suffix}"
        ),
        [
            request.tenant_id.into(),
            request.intent_id.into(),
            request.ordinal.into(),
        ],
    ))
    .await
    .map_err(|_| Failure::Unavailable)
}

fn receipt(
    row: &sea_orm::QueryResult,
    request: RecoveryEmailReconciliation,
) -> Result<Option<RecoveryEmailReconciliationReceipt>, Failure> {
    macro_rules! get {
        ($name:literal, $ty:ty) => {
            row.try_get::<$ty>("", $name)
                .map_err(|_| Failure::Unavailable)?
        };
    }
    if get!("status", String) != request.decision.status()
        || get!("reconciliation_operator_id", Option<Uuid>) != Some(request.operator_id)
        || get!("reconciliation_evidence_id", Option<Uuid>) != Some(request.evidence_id)
        || get!("reconciliation_decision", Option<String>).as_deref()
            != Some(request.decision.as_str())
    {
        return Ok(None);
    }
    let quarantined = get!("settled_at", i64);
    let reconciled = get!("reconciled_at", i64);
    if reconciled < quarantined {
        return Err(Failure::Unavailable);
    }
    Ok(Some(RecoveryEmailReconciliationReceipt {
        request,
        quarantined_at: DateTime::from_timestamp(quarantined, 0).ok_or(Failure::Unavailable)?,
        reconciled_at: DateTime::from_timestamp(reconciled, 0).ok_or(Failure::Unavailable)?,
    }))
}

async fn reconcile_on(
    tx: &DatabaseTransaction,
    request: RecoveryEmailReconciliation,
) -> Result<Option<RecoveryEmailReconciliationReceipt>, Failure> {
    // Evidence settlement owns only the intent; do not take tenant/user
    // locks after this fence. Deactivation and expiry do not erase evidence.
    let Some(row) = read(tx, request, true).await? else {
        return Ok(None);
    };
    let status: String = row
        .try_get("", "status")
        .map_err(|_| Failure::Unavailable)?;
    if status != "reconciliation_required" {
        return receipt(&row, request);
    }
    let quarantine: i64 = row
        .try_get("", "settled_at")
        .map_err(|_| Failure::Unavailable)?;
    let started: i64 = row
        .try_get("", "attempt_started_at")
        .map_err(|_| Failure::Unavailable)?;
    let expiry: i64 = row
        .try_get("", "expires_at")
        .map_err(|_| Failure::Unavailable)?;
    let now = application_clock::verified_now(tx)
        .await
        .map_err(|_| Failure::Unavailable)?
        .timestamp();
    if now < quarantine || quarantine < started {
        return Err(Failure::Unavailable);
    }
    if request.decision == RecoveryEmailReconciliationDecision::SmtpNotAccepted && now < expiry {
        return Ok(None);
    }
    let changed = tx
        .execute_raw(statement(
            tx.get_database_backend(),
            "UPDATE auth_recovery_email_intents
         SET status = $1, reconciled_at = $2, reconciliation_operator_id = $3,
             reconciliation_evidence_id = $4, reconciliation_decision = $5
         WHERE tenant_id = $6 AND id = $7 AND attempt = $8
           AND status = 'reconciliation_required' AND settled_at = $9
           AND attempt_started_at = $10 AND expires_at = $11",
            [
                Value::from(request.decision.status()),
                now.into(),
                request.operator_id.into(),
                request.evidence_id.into(),
                request.decision.as_str().into(),
                request.tenant_id.into(),
                request.intent_id.into(),
                request.ordinal.into(),
                quarantine.into(),
                started.into(),
                expiry.into(),
            ],
        ))
        .await
        .map_err(|_| Failure::Unavailable)?;
    if changed.rows_affected() != 1 {
        return Err(Failure::Unavailable);
    }
    let retained = read(tx, request, false)
        .await?
        .ok_or(Failure::Unavailable)?;
    let retained_receipt = receipt(&retained, request)?.ok_or(Failure::Unavailable)?;
    if retained_receipt.quarantined_at.timestamp() != quarantine
        || retained_receipt.reconciled_at.timestamp() != now
        || retained
            .try_get::<i64>("", "attempt_started_at")
            .map_err(|_| Failure::Unavailable)?
            != started
        || retained
            .try_get::<i64>("", "expires_at")
            .map_err(|_| Failure::Unavailable)?
            != expiry
    {
        return Err(Failure::Unavailable);
    }
    Ok(Some(retained_receipt))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::recovery_email::{
        RecoveryEmailClaim, RecoveryEmailOutcome, RecoveryEmailStatus, admit_recovery_email_intent,
        claim_recovery_email_attempt, settle_recovery_email_attempt,
        tests::{TestPublisher, fixture},
    };
    use rustok_core::events::TransactionalEventBus;
    use std::sync::Arc;

    #[tokio::test]
    async fn reconciliation_is_scoped_idempotent_and_never_reopens_attempt() {
        let (db, input) = fixture().await;
        let tenant_id = input.tenant_id;
        let events = TransactionalEventBus::new(Arc::new(TestPublisher {
            refuse_after_write: false,
        }));
        let intent_id = admit_recovery_email_intent(&db, &events, input)
            .await
            .unwrap()
            .unwrap();
        let RecoveryEmailClaim::Claimed(attempt) =
            claim_recovery_email_attempt(&db, tenant_id, intent_id)
                .await
                .unwrap()
        else {
            panic!("attempt not claimed")
        };
        assert!(
            settle_recovery_email_attempt(&db, attempt, RecoveryEmailOutcome::Unknown)
                .await
                .unwrap()
        );
        let request = RecoveryEmailReconciliation {
            tenant_id,
            intent_id,
            ordinal: 1,
            operator_id: Uuid::new_v4(),
            evidence_id: Uuid::new_v4(),
            decision: RecoveryEmailReconciliationDecision::SmtpAccepted,
        };
        for wrong in [
            RecoveryEmailReconciliation {
                tenant_id: Uuid::new_v4(),
                ..request
            },
            RecoveryEmailReconciliation {
                ordinal: 2,
                ..request
            },
            RecoveryEmailReconciliation {
                decision: RecoveryEmailReconciliationDecision::SmtpNotAccepted,
                ..request
            },
        ] {
            assert_eq!(
                reconcile_recovery_email_attempt(&db, wrong).await.unwrap(),
                None
            );
        }
        assert!(
            db.execute_unprepared("UPDATE auth_recovery_email_intents SET status = 'accepted'")
                .await
                .is_err()
        );
        let receipt = reconcile_recovery_email_attempt(&db, request)
            .await
            .unwrap()
            .unwrap();
        assert_eq!(
            reconcile_recovery_email_attempt(&db, request)
                .await
                .unwrap(),
            Some(receipt)
        );
        assert_eq!(
            reconcile_recovery_email_attempt(
                &db,
                RecoveryEmailReconciliation {
                    evidence_id: Uuid::new_v4(),
                    ..request
                }
            )
            .await
            .unwrap(),
            None
        );
        assert!(
            db.execute_unprepared(
                "UPDATE auth_recovery_email_intents SET reconciliation_evidence_id = NULL"
            )
            .await
            .is_err()
        );
        assert!(matches!(
            claim_recovery_email_attempt(&db, tenant_id, intent_id)
                .await
                .unwrap(),
            RecoveryEmailClaim::Closed(RecoveryEmailStatus::Accepted)
        ));
    }
}
