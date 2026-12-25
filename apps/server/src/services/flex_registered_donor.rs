//! Host composition of the generic native donor admission. No donor-specific SQL.
use std::{sync::Arc, time::Duration};

use async_trait::async_trait;
use flex_ports::{
    FlexDonorRegistry, FlexGenericDonorAdmissionPort, FlexGenericDonorTransaction,
    FlexGenericScope, SharedFlexGenericDonorAdmissionPort,
};
use rustok_api::{PortContext, PortError};
use rustok_core::ModuleRegistry;
use rustok_tenant::SharedTenantLocalePolicyTransactionPort;
use sea_orm::{DatabaseConnection, DatabaseTransaction};

struct RegisteredDonorAdmission {
    db: DatabaseConnection,
    registry: ModuleRegistry,
    donors: FlexDonorRegistry,
    locales: SharedTenantLocalePolicyTransactionPort<DatabaseTransaction>,
}

pub(super) fn shared(
    db: DatabaseConnection,
    registry: ModuleRegistry,
    donors: FlexDonorRegistry,
    locales: SharedTenantLocalePolicyTransactionPort<DatabaseTransaction>,
) -> SharedFlexGenericDonorAdmissionPort<DatabaseTransaction> {
    Arc::new(RegisteredDonorAdmission {
        db,
        registry,
        donors,
        locales,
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
            // The shared parent fence excludes a concurrent write of the
            // Tenant language policy, not just a check against a cached locale.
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
            let projection = self.locales.read_on(&tx, scope.tenant_id).await?;
            let unique = projection
                .locales
                .iter()
                .map(|entry| entry.locale.as_str())
                .collect::<std::collections::BTreeSet<_>>();
            if projection.tenant_id != scope.tenant_id
                || projection.revision < 0
                || unique.len() != projection.locales.len()
                || projection
                    .locales
                    .iter()
                    .filter(|entry| entry.is_default)
                    .count()
                    != 1
                || !projection.locales.iter().any(|entry| {
                    entry.is_default
                        && entry.is_enabled
                        && entry.locale == projection.default_locale
                })
            {
                return Err(PortError::invariant_violation(
                    "flex.donor_locale_scope",
                    "Invalid locale policy",
                ));
            }
            let requested = projection
                .locales
                .iter()
                .find(|entry| entry.is_enabled && entry.locale.as_str() == context.locale)
                .ok_or_else(|| {
                    PortError::validation(
                        "flex.donor_locale_disabled",
                        "Locale is not enabled for this tenant",
                    )
                })?;
            let fallback = requested
                .fallback_locale
                .as_ref()
                .unwrap_or(&projection.default_locale);
            if !projection
                .locales
                .iter()
                .any(|entry| entry.is_enabled && &entry.locale == fallback)
                || requested.fallback_locale.as_ref() == Some(&requested.locale)
            {
                return Err(PortError::invariant_violation(
                    "flex.donor_locale_fallback",
                    "Invalid locale fallback",
                ));
            }
            Ok(FlexGenericDonorTransaction {
                transaction: tx,
                tenant_id: scope.tenant_id,
                donor: scope.donor.clone(),
                locale: context.locale,
                fallback_locale: fallback.as_str().to_owned(),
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
        let provider = shared(
            db,
            ModuleRegistry::new(),
            donors,
            rustok_tenant::in_process_tenant_locale_policy_transaction_port(),
        );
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
