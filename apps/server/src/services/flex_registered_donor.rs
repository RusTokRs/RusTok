//! Host composition of the generic native donor admission. No donor-specific SQL.
use std::{sync::Arc, time::Duration};

use async_trait::async_trait;
use flex_ports::{
    FlexDonorRegistry, FlexGenericDonorAdmissionPort, FlexGenericDonorTransaction,
    FlexGenericScope, SharedFlexGenericDonorAdmissionPort,
};
use rustok_api::{PortContext, PortError};
use rustok_core::ModuleRegistry;
use sea_orm::{DatabaseConnection, DatabaseTransaction};

struct RegisteredDonorAdmission {
    db: DatabaseConnection,
    registry: ModuleRegistry,
    donors: FlexDonorRegistry,
}

pub(super) fn shared(
    db: DatabaseConnection,
    registry: ModuleRegistry,
    donors: FlexDonorRegistry,
) -> SharedFlexGenericDonorAdmissionPort<DatabaseTransaction> {
    Arc::new(RegisteredDonorAdmission {
        db,
        registry,
        donors,
    })
}

#[async_trait]
impl FlexGenericDonorAdmissionPort<DatabaseTransaction> for RegisteredDonorAdmission {
    async fn begin(
        &self,
        context: PortContext,
        scope: &FlexGenericScope,
    ) -> Result<FlexGenericDonorTransaction<DatabaseTransaction>, PortError> {
        scope.validate()?;
        context.require_read_semantics()?;
        flex_ports::validate_exact_attached_locale(&context.locale)?;
        if context.tenant_id.parse::<uuid::Uuid>().ok() != Some(scope.tenant_id) {
            return Err(PortError::forbidden(
                "flex.donor_tenant_mismatch",
                "Donor tenant mismatch",
            ));
        }
        let descriptor = self
            .donors
            .get(scope.donor.entity_type())
            .filter(|descriptor| descriptor.storage == flex_ports::FlexDonorStorage::FlexValues)
            .ok_or_else(|| {
                PortError::forbidden("flex.donor_unregistered", "Donor is not registered")
            })?;
        let budget = Duration::from_millis(context.deadline_ms.unwrap_or_default());
        tokio::time::timeout(budget, async {
            // Independent attached translations need exact locale syntax,
            // donor authority, and the existing parent/Modules fence, not
            // a publication policy from an unrelated language owner.
            let tx = super::effective_module_policy::begin_governed_flex_write(
                &self.db,
                &self.registry,
                scope.tenant_id,
                Some(descriptor.owner),
                false,
            )
            .await
            .map_err(|error| {
                tracing::warn!(%error, "Flex donor transaction admission refused");
                PortError::unavailable(
                    "flex.donor_admission_unavailable",
                    "Donor admission unavailable",
                )
            })?;
            Ok(FlexGenericDonorTransaction {
                transaction: tx,
                tenant_id: scope.tenant_id,
                donor: scope.donor.clone(),
                // Generic snapshots may display the neutral platform fallback;
                // owner writes still use only the exact authored locale.
                fallback_locale: rustok_api::PLATFORM_FALLBACK_LOCALE.to_owned(),
                locale: context.locale,
            })
        })
        .await
        .map_err(|_| {
            PortError::timeout("flex.donor_admission_timeout", "Donor admission timed out")
        })?
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use flex_ports::FlexDonorId;
    use rustok_api::{PortActor, PortErrorKind};
    use sea_orm::Database;

    #[tokio::test]
    async fn unregistered_or_foreign_donor_is_denied_before_database_access() {
        let db = Database::connect("sqlite::memory:").await.unwrap();
        let mut donors = FlexDonorRegistry::default();
        donors
            .register("notes", "notes.note", rustok_api::Resource::Posts)
            .unwrap();
        let provider = shared(db, ModuleRegistry::new(), donors);
        let tenant = uuid::Uuid::new_v4();
        let context = PortContext::new(
            tenant.to_string(),
            PortActor::user(uuid::Uuid::new_v4().to_string()),
            "en",
            "test",
        )
        .with_deadline(Duration::from_secs(1));
        let mut scope = FlexGenericScope {
            tenant_id: tenant,
            donor: FlexDonorId("other.note".into()),
            entity_id: uuid::Uuid::new_v4(),
        };
        let err = provider.begin(context.clone(), &scope).await.err().unwrap();
        assert_eq!(err.kind, PortErrorKind::Forbidden);
        assert_eq!(err.code, "flex.donor_unregistered");
        scope.donor = FlexDonorId("notes.note".into());
        scope.tenant_id = uuid::Uuid::new_v4();
        let err = provider.begin(context, &scope).await.err().unwrap();
        assert_eq!(err.code, "flex.donor_tenant_mismatch");
    }
}
