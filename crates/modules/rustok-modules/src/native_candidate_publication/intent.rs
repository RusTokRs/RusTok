//! Immutable owner-side signing reservation. Fresh local attempts may not
//! re-open the same candidate under another attempt UUID. A lost response
//! after external signing must be reconciled via the durable signed journal,
//! never by asking the owner for another permission.
use super::*;

#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) struct ReservedServerPublication {
    pub(super) intent: NativeServerPublicationIntent,
    pub(super) authority: NativeServerPublicationAuthority,
}

impl<A: NativeServerPublicationAuthorizer, V: NativeServerPublicationVerifier>
    NativeServerPublicationService<A, V>
{
    /// Reserve the exact inventory and publication intent before credentials
    /// or registry/KMS calls. Source verification runs outside owner locks,
    /// and the transaction rechecks all policy and source fences at commit.
    pub async fn reserve_publication(
        &self,
        intent: NativeServerPublicationIntent,
    ) -> Result<NativeServerPublicationConfirmation, NativeServerPublicationError> {
        intent.validate()?;
        let (tx, authority, source, _) = self.fenced_intent(&intent, false).await?;
        require_unsettled(&tx, &intent).await?;
        tx.commit().await?;
        verify_source_overlay(&self.source_cas, &source).await?;
        let (tx, current_authority, current_source, lease) =
            self.fenced_intent(&intent, true).await?;
        if authority != current_authority || current_source.admission() != source.admission() {
            return Err(NativeServerPublicationError::Unauthorized);
        }
        require_unsettled(&tx, &intent).await?;
        let reservation = ReservedServerPublication { intent, authority };
        store_reservation(&tx, &reservation).await?;
        self.finish_intent(tx, &reservation, &lease).await
    }

    /// No new reservations (and no mutable ticket cache) are created by this
    /// API. Recheck the same stored intent and current grant on every stage;
    /// a previous receipt or revoked/expired lease cannot sign again.
    pub async fn check_publication(
        &self,
        intent: NativeServerPublicationIntent,
    ) -> Result<NativeServerPublicationConfirmation, NativeServerPublicationError> {
        intent.validate()?;
        let (tx, authority, _, lease) = self.fenced_intent(&intent, true).await?;
        require_unsettled(&tx, &intent).await?;
        let reservation = ReservedServerPublication { intent, authority };
        let stored = read_reservation(&tx, reservation.intent.lease_request.build_id)
            .await?
            .ok_or(NativeServerPublicationError::IntentConflict)?;
        if stored != reservation {
            return Err(NativeServerPublicationError::IntentConflict);
        }
        self.finish_intent(tx, &reservation, &lease).await
    }

    async fn fenced_intent(
        &self,
        intent: &NativeServerPublicationIntent,
        reserve: bool,
    ) -> Result<
        (
            DatabaseTransaction,
            NativeServerPublicationAuthority,
            NativeCandidateSource,
            NativeCandidateLease,
        ),
        NativeServerPublicationError,
    > {
        let tx = begin_fenced_transaction(&self.db).await?;
        set_platform_scope(&tx).await?;
        let authority = self
            .authorizer
            .authorize_publication_intent(&tx, intent)
            .await?;
        let (source, lease) =
            fenced_source(&tx, &authority, PublicationFence::from(intent), reserve).await?;
        check_inventory(&authority, &source, &lease, &intent.inventory)?;
        Ok((tx, authority, source, lease))
    }

    async fn finish_intent(
        &self,
        tx: DatabaseTransaction,
        reservation: &ReservedServerPublication,
        lease: &NativeCandidateLease,
    ) -> Result<NativeServerPublicationConfirmation, NativeServerPublicationError> {
        let final_authority = self
            .authorizer
            .authorize_publication_intent(&tx, &reservation.intent)
            .await?;
        if final_authority != reservation.authority {
            return Err(NativeServerPublicationError::Unauthorized);
        }
        let backend =
            SupportedBackend::new(tx.get_database_backend()).map_err(sea_orm::DbErr::from)?;
        ensure_lease_live(&tx, backend, lease).await?;
        let confirmation = NativeServerPublicationConfirmation {
            attempt_id: reservation.intent.attempt_id,
            intent_digest: reservation.intent.digest()?,
        };
        tx.commit().await?;
        Ok(confirmation)
    }
}

async fn require_unsettled(
    tx: &DatabaseTransaction,
    intent: &NativeServerPublicationIntent,
) -> Result<(), NativeServerPublicationError> {
    let backend = SupportedBackend::new(tx.get_database_backend()).map_err(sea_orm::DbErr::from)?;
    if tx.query_one_raw(Statement::from_sql_and_values(backend.db_backend(),
        format!("SELECT 1 FROM module_native_server_publications WHERE build_id={} OR publication_id={}",backend.placeholder(1),backend.placeholder(2)),
        [intent.lease_request.build_id.to_string().into(),intent.publication_id.to_string().into()])).await?.is_some() {
        return Err(NativeServerPublicationError::IntentConflict);
    }
    Ok(())
}

pub(super) async fn read_reservation(
    tx: &DatabaseTransaction,
    build_id: Uuid,
) -> Result<Option<ReservedServerPublication>, NativeServerPublicationError> {
    let backend = SupportedBackend::new(tx.get_database_backend()).map_err(sea_orm::DbErr::from)?;
    let row=tx.query_one_raw(Statement::from_sql_and_values(backend.db_backend(),
        format!("SELECT lease_id,publication_id,attempt_id,intent_json,authority_json FROM module_native_server_publication_intents WHERE build_id={}",backend.placeholder(1)),
        [build_id.to_string().into()])).await?;
    row.map(|row| {
        let intent_json: String = row.try_get("", "intent_json")?;
        let authority_json: String = row.try_get("", "authority_json")?;
        if intent_json.len() > 64 * 1024 || authority_json.len() > 16 * 1024 {
            return Err(NativeServerPublicationError::IntentConflict);
        }
        let intent: NativeServerPublicationIntent = serde_json::from_str(&intent_json)
            .map_err(|_| NativeServerPublicationError::IntentConflict)?;
        let authority: NativeServerPublicationAuthority = serde_json::from_str(&authority_json)
            .map_err(|_| NativeServerPublicationError::IntentConflict)?;
        intent.validate()?;
        if intent.lease_request.build_id != build_id
            || intent.lease_id.to_string() != row.try_get::<String>("", "lease_id")?
            || intent.publication_id.to_string() != row.try_get::<String>("", "publication_id")?
            || intent.attempt_id.to_string() != row.try_get::<String>("", "attempt_id")?
        {
            return Err(NativeServerPublicationError::IntentConflict);
        }
        Ok(ReservedServerPublication { intent, authority })
    })
    .transpose()
}

async fn store_reservation(
    tx: &DatabaseTransaction,
    reserved: &ReservedServerPublication,
) -> Result<(), NativeServerPublicationError> {
    let intent = &reserved.intent;
    let build_id = intent.lease_request.build_id;
    if let Some(stored) = read_reservation(tx, build_id).await? {
        return if stored == *reserved {
            Ok(())
        } else {
            Err(NativeServerPublicationError::IntentConflict)
        };
    }
    let backend = SupportedBackend::new(tx.get_database_backend()).map_err(sea_orm::DbErr::from)?;
    let args = (1..=6)
        .map(|n| backend.placeholder(n))
        .collect::<Vec<_>>()
        .join(", ");
    let intent_json =
        serde_json::to_string(intent).map_err(|_| NativeServerPublicationError::InvalidCommand)?;
    let authority_json = serde_json::to_string(&reserved.authority)
        .map_err(|_| NativeServerPublicationError::InvalidCommand)?;
    tx.execute_raw(Statement::from_sql_and_values(backend.db_backend(),
        format!("INSERT INTO module_native_server_publication_intents (build_id,lease_id,publication_id,attempt_id,intent_json,authority_json) VALUES ({args}) ON CONFLICT DO NOTHING"),
        [build_id.to_string().into(),intent.lease_id.to_string().into(),intent.publication_id.to_string().into(),intent.attempt_id.to_string().into(),intent_json.into(),authority_json.into()])).await?;
    if read_reservation(tx, build_id).await?.as_ref() != Some(reserved) {
        return Err(NativeServerPublicationError::IntentConflict);
    }
    Ok(())
}
