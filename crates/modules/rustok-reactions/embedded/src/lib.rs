//! Native host bindings for the portable Reactions subject contract.

use std::collections::BTreeMap;
use std::sync::Arc;

use rustok_api::HostRuntimeContext;
use rustok_core::ModuleRuntimeExtensions;
use rustok_reactions_ports::{
    ReactionProviderResult, ReactionSourceSlug, ReactionSubjectProvider, ReactionSubjectRegistry,
    ReactionSubjectRegistryError,
};

pub trait ReactionSubjectProviderFactory: Send + Sync {
    fn source(&self) -> ReactionSourceSlug;

    fn build(
        &self,
        host: &HostRuntimeContext,
    ) -> ReactionProviderResult<Arc<dyn ReactionSubjectProvider>>;
}

#[derive(Clone, Default)]
pub struct ReactionSubjectFactoryRegistry {
    factories: BTreeMap<ReactionSourceSlug, Arc<dyn ReactionSubjectProviderFactory>>,
}

impl ReactionSubjectFactoryRegistry {
    pub fn register<F>(&mut self, factory: F) -> Result<(), ReactionSubjectRegistryError>
    where
        F: ReactionSubjectProviderFactory + 'static,
    {
        self.register_arc(Arc::new(factory))
    }

    pub fn register_arc(
        &mut self,
        factory: Arc<dyn ReactionSubjectProviderFactory>,
    ) -> Result<(), ReactionSubjectRegistryError> {
        let source = factory.source();
        if self.factories.contains_key(&source) {
            return Err(ReactionSubjectRegistryError::DuplicateFactory(source));
        }
        self.factories.insert(source, factory);
        Ok(())
    }

    pub fn len(&self) -> usize {
        self.factories.len()
    }

    pub fn is_empty(&self) -> bool {
        self.factories.is_empty()
    }
}

pub fn ensure_reaction_subject_registry(
    extensions: &mut ModuleRuntimeExtensions,
) -> Arc<ReactionSubjectRegistry> {
    extensions
        .get_or_insert_with::<Arc<ReactionSubjectRegistry>, _>(|| {
            Arc::new(ReactionSubjectRegistry::default())
        })
        .clone()
}

pub fn ensure_reaction_subject_factory_registry(
    extensions: &mut ModuleRuntimeExtensions,
) -> Arc<ReactionSubjectFactoryRegistry> {
    extensions
        .get_or_insert_with::<Arc<ReactionSubjectFactoryRegistry>, _>(|| {
            Arc::new(ReactionSubjectFactoryRegistry::default())
        })
        .clone()
}

pub fn register_reaction_subject_provider<P>(
    extensions: &mut ModuleRuntimeExtensions,
    provider: P,
) -> Result<(), ReactionSubjectRegistryError>
where
    P: ReactionSubjectProvider + 'static,
{
    let registry = extensions.get_or_insert_with::<Arc<ReactionSubjectRegistry>, _>(|| {
        Arc::new(ReactionSubjectRegistry::default())
    });
    Arc::make_mut(registry).register(provider)
}

pub fn register_reaction_subject_provider_factory<F>(
    extensions: &mut ModuleRuntimeExtensions,
    factory: F,
) -> Result<(), ReactionSubjectRegistryError>
where
    F: ReactionSubjectProviderFactory + 'static,
{
    let registry = extensions.get_or_insert_with::<Arc<ReactionSubjectFactoryRegistry>, _>(|| {
        Arc::new(ReactionSubjectFactoryRegistry::default())
    });
    Arc::make_mut(registry).register(factory)
}

pub fn materialize_reaction_subject_registry(
    extensions: &mut ModuleRuntimeExtensions,
    host: &HostRuntimeContext,
) -> Result<Arc<ReactionSubjectRegistry>, ReactionSubjectRegistryError> {
    let mut providers = reaction_subject_registry_from_extensions(extensions)
        .map(|registry| registry.as_ref().clone())
        .unwrap_or_default();
    let factories = reaction_subject_factory_registry_from_extensions(extensions)
        .unwrap_or_else(|| Arc::new(ReactionSubjectFactoryRegistry::default()));

    for (declared, factory) in &factories.factories {
        let provider =
            factory
                .build(host)
                .map_err(|error| ReactionSubjectRegistryError::FactoryBuild {
                    source: declared.clone(),
                    error,
                })?;
        let built = provider.source();
        if &built != declared {
            return Err(ReactionSubjectRegistryError::FactorySourceMismatch {
                declared: declared.clone(),
                built,
            });
        }
        providers.register_arc(provider)?;
    }

    let providers = Arc::new(providers);
    extensions.insert(providers.clone());
    Ok(providers)
}

pub fn reaction_subject_registry_from_extensions(
    extensions: &ModuleRuntimeExtensions,
) -> Option<Arc<ReactionSubjectRegistry>> {
    extensions.get::<Arc<ReactionSubjectRegistry>>().cloned()
}

pub fn reaction_subject_factory_registry_from_extensions(
    extensions: &ModuleRuntimeExtensions,
) -> Option<Arc<ReactionSubjectFactoryRegistry>> {
    extensions
        .get::<Arc<ReactionSubjectFactoryRegistry>>()
        .cloned()
}

#[cfg(test)]
mod tests {
    use super::*;
    use rustok_api::PortContext;
    use rustok_reactions_ports::{
        ReactionProviderError, ReactionSubjectAuthorization, ReactionSubjectKind,
        ReactionSubjectRequest,
    };
    use sea_orm::Database;

    struct Provider(&'static str);

    #[async_trait::async_trait]
    impl ReactionSubjectProvider for Provider {
        fn source(&self) -> ReactionSourceSlug {
            ReactionSourceSlug::new(self.0).unwrap()
        }
        fn display_name(&self) -> &'static str {
            "test"
        }
        fn supported_kinds(&self) -> Vec<ReactionSubjectKind> {
            vec![ReactionSubjectKind::new("post").unwrap()]
        }
        async fn authorize(
            &self,
            _: PortContext,
            _: ReactionSubjectRequest,
        ) -> ReactionProviderResult<ReactionSubjectAuthorization> {
            Ok(ReactionSubjectAuthorization::Unavailable)
        }
    }

    struct Factory(&'static str, &'static str);

    impl ReactionSubjectProviderFactory for Factory {
        fn source(&self) -> ReactionSourceSlug {
            ReactionSourceSlug::new(self.0).unwrap()
        }
        fn build(
            &self,
            _: &HostRuntimeContext,
        ) -> ReactionProviderResult<Arc<dyn ReactionSubjectProvider>> {
            if self.1 == "fail" {
                return Err(ReactionProviderError::CapabilityUnavailable { retryable: true });
            }
            Ok(Arc::new(Provider(self.1)))
        }
    }

    #[tokio::test]
    async fn materializes_registered_factories_with_canonical_registry_identity() {
        let host = HostRuntimeContext::new(Database::connect("sqlite::memory:").await.unwrap());
        let mut extensions = ModuleRuntimeExtensions::default();
        register_reaction_subject_provider_factory(&mut extensions, Factory("blog", "blog"))
            .unwrap();
        assert!(reaction_subject_registry_from_extensions(&extensions).is_none());
        let registry = materialize_reaction_subject_registry(&mut extensions, &host).unwrap();
        assert_eq!(registry.len(), 1);
        assert!(registry.get_by_str("blog").is_some());
        assert!(Arc::ptr_eq(
            &registry,
            &reaction_subject_registry_from_extensions(&extensions).unwrap()
        ));
    }

    #[tokio::test]
    async fn failed_or_mismatched_factory_never_replaces_the_published_registry() {
        let host = HostRuntimeContext::new(Database::connect("sqlite::memory:").await.unwrap());
        for built in ["forum", "fail"] {
            let mut extensions = ModuleRuntimeExtensions::default();
            let original = ensure_reaction_subject_registry(&mut extensions);
            register_reaction_subject_provider_factory(&mut extensions, Factory("blog", "blog"))
                .unwrap();
            register_reaction_subject_provider_factory(&mut extensions, Factory("z", built))
                .unwrap();
            let error = materialize_reaction_subject_registry(&mut extensions, &host)
                .err()
                .unwrap();
            if built == "fail" {
                assert!(matches!(
                    error,
                    ReactionSubjectRegistryError::FactoryBuild { .. }
                ));
            } else {
                assert!(matches!(
                    error,
                    ReactionSubjectRegistryError::FactorySourceMismatch { .. }
                ));
            }
            assert!(Arc::ptr_eq(
                &original,
                &reaction_subject_registry_from_extensions(&extensions).unwrap()
            ));
            assert!(original.is_empty());
        }
    }
}
