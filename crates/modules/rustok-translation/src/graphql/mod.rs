mod context;
mod mutation;
mod query;
mod types;

pub use mutation::TranslationMutation;
pub use query::TranslationQuery;

pub const TRANSLATION_GRAPHQL_CONTRIBUTION: rustok_api::graphql::GraphqlContributionDescriptor =
    rustok_api::graphql::GraphqlContributionDescriptor::new(
        Some("graphql::TranslationQuery"),
        Some("graphql::TranslationMutation"),
        None,
        Some("graphql_runtime::attach_schema_data"),
    );

#[cfg(test)]
mod tests {
    use std::sync::Arc;

    use async_graphql::{EmptySubscription, Schema};
    use rustok_core::events::MemoryTransport;
    use rustok_core::events::TransactionalEventBus;
    use sea_orm::Database;

    use rustok_api::{PortContext, PortError};
    use rustok_tenant_ports::{TenantLocalePolicyPort, TenantLocalePolicyProjection};

    use super::{TranslationMutation, TranslationQuery};

    struct SelectedLocaleProvider;

    #[async_trait::async_trait]
    impl TenantLocalePolicyPort for SelectedLocaleProvider {
        async fn read_locale_policy(
            &self,
            _: PortContext,
        ) -> Result<TenantLocalePolicyProjection, PortError> {
            Err(PortError::unavailable(
                "test.locale_policy",
                "not queried by schema construction",
            ))
        }
    }

    #[tokio::test]
    async fn schema_rejects_missing_selected_tenant_locale_provider() {
        let database = Database::connect("sqlite::memory:")
            .await
            .expect("sqlite database");
        let event_bus = TransactionalEventBus::new(Arc::new(MemoryTransport::new()));
        let host = rustok_api::HostRuntimeContext::new(database).with_shared_value(event_bus);
        let inputs = rustok_api::graphql::GraphqlRuntimeInputs::new(host);
        let error = match crate::graphql_runtime::attach_schema_data(&inputs) {
            Ok(_) => panic!("missing locale provider must fail"),
            Err(error) => error,
        };
        assert_eq!(
            String::from(error),
            "Tenant locale policy provider is unavailable"
        );
    }

    #[tokio::test]
    async fn schema_publishes_translation_control_plane() {
        let database = Database::connect("sqlite::memory:")
            .await
            .expect("sqlite database");
        let event_bus = TransactionalEventBus::new(Arc::new(MemoryTransport::new()));
        let locale_provider: Arc<dyn TenantLocalePolicyPort> = Arc::new(SelectedLocaleProvider);
        let host = rustok_api::HostRuntimeContext::new(database)
            .with_shared_value(event_bus)
            .with_shared_value(locale_provider);
        let inputs = rustok_api::graphql::GraphqlRuntimeInputs::new(host);
        let runtime =
            crate::graphql_runtime::attach_schema_data(&inputs).expect("translation runtime");
        let schema = Schema::build(TranslationQuery, TranslationMutation, EmptySubscription)
            .data(runtime)
            .finish();
        let sdl = schema.sdl();

        for field in [
            "translationPolicy",
            "translationTargets",
            "translationGlossaries",
            "translationGlossary",
            "translationMemoryEntries",
            "translationMemoryEntry",
            "translationMemorySuggestions",
            "machineTranslationOperationStatus",
            "translationJobProgress",
            "translationReviewerQueue",
            "translationReviewerWorkload",
            "translationWorkflowNotes",
            "exportTranslationJob",
            "translationInterchangeArtifacts",
            "translationInterchangeArtifact",
            "translationRequiredProviderProgress",
            "replaceTranslationPolicy",
            "createTranslationWorkflowNote",
            "resolveTranslationWorkflowNote",
            "createTranslationInterchangeExportArtifact",
            "storeTranslationInterchangeImportArtifact",
            "processTranslationInterchangeImportArtifact",
            "createTranslationGlossary",
            "updateTranslationGlossary",
            "replaceTranslationGlossaryTerms",
            "setTranslationGlossaryActive",
            "setTranslationMemoryRetention",
            "tombstoneTranslationMemoryEntry",
            "purgeTranslationMemoryEntry",
            "createTranslationJob",
            "saveTranslationProposal",
            "importTranslationItem",
            "generateMachineTranslationProposal",
            "cancelMachineTranslationOperation",
            "recoverMachineTranslationOperation",
            "applyTranslationProposal",
            "syncTranslationProviderInventory",
        ] {
            assert!(sdl.contains(field), "missing GraphQL field {field}");
        }
        assert!(
            sdl.contains("union MachineTranslationProposalOutcome"),
            "machine proposal mutation must expose a typed completion or polling outcome"
        );
    }
}
