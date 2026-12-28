//! # rustok-cli-registry
//!
//! Selected-distribution command registry for the RusToK platform CLI. It
//! aggregates command providers at runtime and answers provider, command, and
//! emptiness queries without owning any command's execution semantics.

use rustok_cli_core::{CommandDescriptor, CommandProvider};
use rustok_runtime::RuntimeComposition;

mod generated;

#[derive(Default)]
pub struct SelectedDistributionRegistry {
    providers: Vec<Box<dyn CommandProvider>>,
}

impl std::fmt::Debug for SelectedDistributionRegistry {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter
            .debug_struct("SelectedDistributionRegistry")
            .field("providers_len", &self.providers.len())
            .finish()
    }
}

impl SelectedDistributionRegistry {
    pub fn empty() -> Self {
        Self::default()
    }

    pub fn from_providers(providers: Vec<Box<dyn CommandProvider>>) -> Self {
        Self { providers }
    }

    pub fn len(&self) -> usize {
        self.providers.len()
    }

    pub fn providers(&self) -> Vec<&dyn CommandProvider> {
        self.providers
            .iter()
            .map(|provider| provider.as_ref())
            .collect()
    }

    pub fn commands(&self) -> Vec<CommandDescriptor> {
        let mut commands = self
            .providers
            .iter()
            .flat_map(|provider| provider.commands())
            .collect::<Vec<_>>();
        commands.sort_by(|left, right| {
            left.namespace
                .cmp(&right.namespace)
                .then(left.name.cmp(&right.name))
        });
        commands
    }

    pub fn is_empty(&self) -> bool {
        self.providers.is_empty()
    }
}

/// Offline compiler-selected owner identity shared with the native server.
pub fn selected_composition_identity() -> rustok_distribution::CompositionIdentity {
    rustok_distribution::composition_identity()
}

pub fn selected_distribution_registry(
    runtime: &RuntimeComposition,
) -> SelectedDistributionRegistry {
    #[cfg(any(feature = "full-distribution", feature = "content"))]
    let blog_runtime = runtime
        .clone()
        .map_host(rustok_distribution::attach_standalone_tenant_reader)
        .map_host(rustok_distribution::attach_standalone_blog_admission)
        .map_host(rustok_distribution::attach_standalone_profiles_taxonomy);
    // The full distribution explicitly selects Customer. Content must not
    // construct its provider, while a supplied host handle keeps precedence.
    #[cfg(feature = "full-distribution")]
    let blog_runtime = blog_runtime.map_host(|host| {
        use rustok_customer_ports::CustomerReadPort;
        use std::sync::Arc;
        if host.shared_get::<Arc<dyn CustomerReadPort>>().is_some() {
            host
        } else {
            let customer = rustok_customer::in_process_customer_read_port(host.db_clone());
            host.with_shared_value(customer)
        }
    });
    #[cfg(any(feature = "full-distribution", feature = "content"))]
    let runtime = &blog_runtime;
    SelectedDistributionRegistry::from_providers(
        generated::generated_providers(runtime)
            .into_iter()
            .map(|provider| rustok_cli_platform::bind_command_workspace(runtime, provider))
            .collect(),
    )
}

#[cfg(test)]
mod tests {
    use super::SelectedDistributionRegistry;
    #[cfg(any(feature = "full-distribution", feature = "content"))]
    use super::{RuntimeComposition, selected_distribution_registry};
    use rustok_cli_core::{CommandDescriptor, CommandProvider};

    struct ModuleProvider;

    #[async_trait::async_trait]
    impl CommandProvider for ModuleProvider {
        fn commands(&self) -> Vec<CommandDescriptor> {
            vec![CommandDescriptor::new(
                "module",
                "inspect",
                "Inspect module state",
            )]
        }
    }

    #[cfg(any(feature = "full-distribution", feature = "content"))]
    #[test]
    fn selected_distribution_includes_registered_owner_providers() {
        let runtime = RuntimeComposition::without_database(serde_json::Value::Null);
        let registry = selected_distribution_registry(&runtime);
        let commands = registry.commands();

        assert!(!registry.is_empty());
        assert_eq!(registry.providers().len(), 10);
        assert!(
            commands
                .iter()
                .any(|command| command.namespace == "blog" && command.name == "publish-scheduled")
        );
        assert!(
            commands
                .iter()
                .any(|command| command.namespace == "core" && command.name == "version")
        );
        assert!(
            commands
                .iter()
                .any(|command| command.namespace == "media" && command.name == "reconcile")
        );
        assert!(
            commands
                .iter()
                .any(|command| { command.namespace == "module" && command.name == "validate" })
        );
        assert!(commands.iter().any(|command| {
            command.namespace == "social_graph" && command.name == "receipt-cleanup"
        }));
    }

    #[test]
    fn registry_exposes_provider_references() {
        let registry = SelectedDistributionRegistry::from_providers(vec![Box::new(ModuleProvider)]);
        assert_eq!(registry.providers().len(), 1);
        assert_eq!(registry.commands()[0].namespace, "module");
        assert_eq!(registry.commands()[0].name, "inspect");
    }
}

#[cfg(test)]
mod contract_tests;
