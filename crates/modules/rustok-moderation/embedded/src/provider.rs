use std::collections::BTreeMap;
use std::sync::Arc;

use rustok_api::HostRuntimeContext;
use rustok_core::ModuleRuntimeExtensions;
use rustok_moderation_ports::{
    ModerationSubjectAdapterKey, ModerationSubjectCommandPort, ModerationSubjectKind,
};
use thiserror::Error;

#[cfg(test)]
use rustok_moderation_ports::ModerationSubjectAdapterKeyError;

pub trait ModerationSubjectAdapterFactory: Send + Sync {
    fn key(&self) -> ModerationSubjectAdapterKey;

    fn build(
        &self,
        host: &HostRuntimeContext,
    ) -> Result<Arc<dyn ModerationSubjectCommandPort>, ModerationSubjectAdapterBuildError>;
}

#[derive(Debug, Error, Clone, Eq, PartialEq)]
pub enum ModerationSubjectAdapterBuildError {
    #[error("moderation subject adapter capability is unavailable")]
    CapabilityUnavailable { retryable: bool },
    #[error("moderation subject adapter configuration is invalid")]
    InvalidConfiguration,
    #[error("moderation subject adapter failed to initialize")]
    Internal { retryable: bool },
}

impl ModerationSubjectAdapterBuildError {
    pub const fn is_retryable(&self) -> bool {
        match self {
            Self::CapabilityUnavailable { retryable } | Self::Internal { retryable } => *retryable,
            Self::InvalidConfiguration => false,
        }
    }
}

impl From<ModerationSubjectAdapterBuildError> for rustok_core::Error {
    fn from(err: ModerationSubjectAdapterBuildError) -> Self {
        match err {
            ModerationSubjectAdapterBuildError::InvalidConfiguration => {
                Self::Validation(err.to_string())
            }
            ModerationSubjectAdapterBuildError::CapabilityUnavailable { .. }
            | ModerationSubjectAdapterBuildError::Internal { .. } => {
                Self::Internal(err.to_string())
            }
        }
    }
}

#[derive(Debug, Error, Clone, Eq, PartialEq)]
pub enum ModerationSubjectAdapterRegistryError {
    #[error("moderation subject adapter registration requires a selected module hook")]
    MissingRegistrationOwner,
    #[error("module `{owner}` cannot register moderation subject adapter `{declared}`")]
    RegistrationOwnerMismatch { owner: String, declared: String },
    #[error(
        "moderation subject adapter `{module}/{kind}` has both direct and deferred registration"
    )]
    ConflictingRegistration { module: String, kind: &'static str },
    #[error("moderation subject adapter `{module}/{kind}` is already registered")]
    DuplicateAdapter { module: String, kind: &'static str },
    #[error("moderation subject adapter factory `{module}/{kind}` is already registered")]
    DuplicateFactory { module: String, kind: &'static str },
    #[error(
        "moderation subject adapter factory declared `{declared_module}/{declared_kind}` but built `{built_module}/{built_kind}`"
    )]
    FactoryKeyMismatch {
        declared_module: String,
        declared_kind: &'static str,
        built_module: String,
        built_kind: &'static str,
    },
    #[error("moderation subject adapter factory failed for `{module}/{kind}`: {error}")]
    FactoryBuild {
        module: String,
        kind: &'static str,
        error: ModerationSubjectAdapterBuildError,
    },
}

impl From<ModerationSubjectAdapterRegistryError> for rustok_core::Error {
    fn from(err: ModerationSubjectAdapterRegistryError) -> Self {
        match err {
            ModerationSubjectAdapterRegistryError::MissingRegistrationOwner
            | ModerationSubjectAdapterRegistryError::RegistrationOwnerMismatch { .. }
            | ModerationSubjectAdapterRegistryError::ConflictingRegistration { .. }
            | ModerationSubjectAdapterRegistryError::DuplicateAdapter { .. }
            | ModerationSubjectAdapterRegistryError::DuplicateFactory { .. }
            | ModerationSubjectAdapterRegistryError::FactoryKeyMismatch { .. } => {
                Self::Validation(err.to_string())
            }
            ModerationSubjectAdapterRegistryError::FactoryBuild { error, .. } => error.into(),
        }
    }
}

#[derive(Clone, Default)]
pub struct ModerationSubjectAdapterRegistry {
    adapters: BTreeMap<ModerationSubjectAdapterKey, Arc<dyn ModerationSubjectCommandPort>>,
}

impl ModerationSubjectAdapterRegistry {
    pub fn register<A>(&mut self, adapter: A) -> Result<(), ModerationSubjectAdapterRegistryError>
    where
        A: ModerationSubjectCommandPort + 'static,
    {
        self.register_arc(Arc::new(adapter))
    }

    pub fn register_arc(
        &mut self,
        adapter: Arc<dyn ModerationSubjectCommandPort>,
    ) -> Result<(), ModerationSubjectAdapterRegistryError> {
        self.register_bound_arc(adapter.key(), adapter)
    }

    fn register_bound_arc(
        &mut self,
        key: ModerationSubjectAdapterKey,
        adapter: Arc<dyn ModerationSubjectCommandPort>,
    ) -> Result<(), ModerationSubjectAdapterRegistryError> {
        if self.adapters.contains_key(&key) {
            return Err(ModerationSubjectAdapterRegistryError::DuplicateAdapter {
                module: key.module().to_string(),
                kind: key.kind().as_str(),
            });
        }
        self.adapters.insert(key, adapter);
        Ok(())
    }

    pub fn get(
        &self,
        module: &str,
        kind: ModerationSubjectKind,
    ) -> Option<Arc<dyn ModerationSubjectCommandPort>> {
        let key = ModerationSubjectAdapterKey::new(module, kind).ok()?;
        self.adapters.get(&key).cloned()
    }

    pub fn contains(&self, module: &str, kind: ModerationSubjectKind) -> bool {
        self.get(module, kind).is_some()
    }

    pub fn keys(&self) -> Vec<ModerationSubjectAdapterKey> {
        self.adapters.keys().cloned().collect()
    }

    pub fn len(&self) -> usize {
        self.adapters.len()
    }

    pub fn is_empty(&self) -> bool {
        self.adapters.is_empty()
    }
}

#[derive(Clone, Default)]
pub struct ModerationSubjectAdapterFactoryRegistry {
    factories: BTreeMap<ModerationSubjectAdapterKey, Arc<dyn ModerationSubjectAdapterFactory>>,
}

impl ModerationSubjectAdapterFactoryRegistry {
    pub fn register<F>(&mut self, factory: F) -> Result<(), ModerationSubjectAdapterRegistryError>
    where
        F: ModerationSubjectAdapterFactory + 'static,
    {
        self.register_bound_arc(factory.key(), Arc::new(factory))
    }

    fn register_bound_arc(
        &mut self,
        key: ModerationSubjectAdapterKey,
        factory: Arc<dyn ModerationSubjectAdapterFactory>,
    ) -> Result<(), ModerationSubjectAdapterRegistryError> {
        if self.factories.contains_key(&key) {
            return Err(ModerationSubjectAdapterRegistryError::DuplicateFactory {
                module: key.module().to_string(),
                kind: key.kind().as_str(),
            });
        }
        self.factories.insert(key, factory);
        Ok(())
    }

    pub fn get(
        &self,
        module: &str,
        kind: ModerationSubjectKind,
    ) -> Option<Arc<dyn ModerationSubjectAdapterFactory>> {
        let key = ModerationSubjectAdapterKey::new(module, kind).ok()?;
        self.factories.get(&key).cloned()
    }

    pub fn contains(&self, module: &str, kind: ModerationSubjectKind) -> bool {
        self.get(module, kind).is_some()
    }

    pub fn keys(&self) -> Vec<ModerationSubjectAdapterKey> {
        self.factories.keys().cloned().collect()
    }

    pub fn len(&self) -> usize {
        self.factories.len()
    }

    pub fn is_empty(&self) -> bool {
        self.factories.is_empty()
    }
}

fn require_registration_owner(
    extensions: &ModuleRuntimeExtensions,
    key: &ModerationSubjectAdapterKey,
) -> Result<(), ModerationSubjectAdapterRegistryError> {
    let owner = extensions
        .registering_module_slug()
        .ok_or(ModerationSubjectAdapterRegistryError::MissingRegistrationOwner)?;
    if owner != key.module() {
        return Err(
            ModerationSubjectAdapterRegistryError::RegistrationOwnerMismatch {
                owner: owner.to_owned(),
                declared: key.module().to_owned(),
            },
        );
    }
    Ok(())
}

fn conflicting_registration(
    key: &ModerationSubjectAdapterKey,
) -> ModerationSubjectAdapterRegistryError {
    ModerationSubjectAdapterRegistryError::ConflictingRegistration {
        module: key.module().to_owned(),
        kind: key.kind().as_str(),
    }
}

pub fn register_moderation_subject_adapter<A>(
    extensions: &mut ModuleRuntimeExtensions,
    adapter: A,
) -> Result<(), ModerationSubjectAdapterRegistryError>
where
    A: ModerationSubjectCommandPort + 'static,
{
    let key = adapter.key();
    require_registration_owner(extensions, &key)?;
    if extensions
        .get::<Arc<ModerationSubjectAdapterFactoryRegistry>>()
        .is_some_and(|registry| registry.factories.contains_key(&key))
    {
        return Err(conflicting_registration(&key));
    }
    let registry =
        extensions.get_or_insert_with::<Arc<ModerationSubjectAdapterRegistry>, _>(|| {
            Arc::new(ModerationSubjectAdapterRegistry::default())
        });
    Arc::make_mut(registry).register_bound_arc(key, Arc::new(adapter))
}

pub fn register_moderation_subject_adapter_factory<F>(
    extensions: &mut ModuleRuntimeExtensions,
    factory: F,
) -> Result<(), ModerationSubjectAdapterRegistryError>
where
    F: ModerationSubjectAdapterFactory + 'static,
{
    let key = factory.key();
    require_registration_owner(extensions, &key)?;
    if extensions
        .get::<Arc<ModerationSubjectAdapterRegistry>>()
        .is_some_and(|registry| registry.adapters.contains_key(&key))
    {
        return Err(conflicting_registration(&key));
    }
    let registry = extensions
        .get_or_insert_with::<Arc<ModerationSubjectAdapterFactoryRegistry>, _>(|| {
            Arc::new(ModerationSubjectAdapterFactoryRegistry::default())
        });
    Arc::make_mut(registry).register_bound_arc(key, Arc::new(factory))
}

pub fn materialize_moderation_subject_adapter_registry(
    extensions: &mut ModuleRuntimeExtensions,
    host: &HostRuntimeContext,
) -> Result<Arc<ModerationSubjectAdapterRegistry>, ModerationSubjectAdapterRegistryError> {
    let factories = extensions
        .get::<Arc<ModerationSubjectAdapterFactoryRegistry>>()
        .cloned()
        .unwrap_or_else(|| Arc::new(ModerationSubjectAdapterFactoryRegistry::default()));
    let mut adapters = extensions
        .get::<Arc<ModerationSubjectAdapterRegistry>>()
        .map(|registry| registry.as_ref().clone())
        .unwrap_or_default();
    // Reject direct/deferred collisions before running any factory.
    if let Some(conflict) = factories
        .factories
        .keys()
        .find(|key| adapters.adapters.contains_key(*key))
    {
        return Err(conflicting_registration(conflict));
    }
    for (declared, factory) in &factories.factories {
        let built = factory.build(host).map_err(|error| {
            ModerationSubjectAdapterRegistryError::FactoryBuild {
                module: declared.module().to_string(),
                kind: declared.kind().as_str(),
                error,
            }
        })?;
        let built_key = built.key();
        if built_key != *declared {
            return Err(ModerationSubjectAdapterRegistryError::FactoryKeyMismatch {
                declared_module: declared.module().to_string(),
                declared_kind: declared.kind().as_str(),
                built_module: built_key.module().to_string(),
                built_kind: built_key.kind().as_str(),
            });
        }
        adapters.register_bound_arc(built_key, built)?;
    }
    let adapters = Arc::new(adapters);
    extensions.insert(adapters.clone());
    Ok(adapters)
}

pub fn moderation_subject_adapter_registry_from_extensions(
    extensions: &ModuleRuntimeExtensions,
) -> Option<Arc<ModerationSubjectAdapterRegistry>> {
    extensions
        .get::<Arc<ModerationSubjectAdapterRegistry>>()
        .cloned()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn error_conversions_to_core_error() {
        let err1: rustok_core::Error =
            ModerationSubjectAdapterBuildError::InvalidConfiguration.into();
        assert!(matches!(err1, rustok_core::Error::Validation(_)));

        let err2: rustok_core::Error =
            ModerationSubjectAdapterBuildError::Internal { retryable: false }.into();
        assert!(matches!(err2, rustok_core::Error::Internal(_)));

        let err3: rustok_core::Error =
            ModerationSubjectAdapterRegistryError::MissingRegistrationOwner.into();
        assert!(matches!(err3, rustok_core::Error::Validation(_)));

        let err4: rustok_core::Error = ModerationSubjectAdapterRegistryError::FactoryBuild {
            module: "forum".into(),
            kind: "topic",
            error: ModerationSubjectAdapterBuildError::Internal { retryable: true },
        }
        .into();
        assert!(matches!(err4, rustok_core::Error::Internal(_)));
    }

    #[test]
    fn adapter_key_validation() {
        assert!(
            ModerationSubjectAdapterKey::new("forum", ModerationSubjectKind::ForumTopic).is_ok()
        );
        assert!(
            ModerationSubjectAdapterKey::new("my_module-1", ModerationSubjectKind::BlogPost)
                .is_ok()
        );

        assert_eq!(
            ModerationSubjectAdapterKey::new("", ModerationSubjectKind::ForumTopic),
            Err(ModerationSubjectAdapterKeyError::InvalidModule)
        );
        assert_eq!(
            ModerationSubjectAdapterKey::new("-bad", ModerationSubjectKind::ForumTopic),
            Err(ModerationSubjectAdapterKeyError::InvalidModule)
        );
        assert_eq!(
            ModerationSubjectAdapterKey::new("bad-", ModerationSubjectKind::ForumTopic),
            Err(ModerationSubjectAdapterKeyError::InvalidModule)
        );
        assert_eq!(
            ModerationSubjectAdapterKey::new("_bad", ModerationSubjectKind::ForumTopic),
            Err(ModerationSubjectAdapterKeyError::InvalidModule)
        );
        assert_eq!(
            ModerationSubjectAdapterKey::new("bad_", ModerationSubjectKind::ForumTopic),
            Err(ModerationSubjectAdapterKeyError::InvalidModule)
        );
        assert_eq!(
            ModerationSubjectAdapterKey::new("Upper", ModerationSubjectKind::ForumTopic),
            Err(ModerationSubjectAdapterKeyError::InvalidModule)
        );
        assert_eq!(
            ModerationSubjectAdapterKey::new("a".repeat(101), ModerationSubjectKind::ForumTopic),
            Err(ModerationSubjectAdapterKeyError::InvalidModule)
        );
    }

    struct DummyFactory {
        key: ModerationSubjectAdapterKey,
    }

    impl ModerationSubjectAdapterFactory for DummyFactory {
        fn key(&self) -> ModerationSubjectAdapterKey {
            self.key.clone()
        }

        fn build(
            &self,
            _host: &HostRuntimeContext,
        ) -> Result<Arc<dyn ModerationSubjectCommandPort>, ModerationSubjectAdapterBuildError>
        {
            Err(ModerationSubjectAdapterBuildError::InvalidConfiguration)
        }
    }

    #[test]
    fn factory_registry_methods() {
        let mut registry = ModerationSubjectAdapterFactoryRegistry::default();
        assert!(registry.is_empty());
        assert_eq!(registry.len(), 0);

        let key =
            ModerationSubjectAdapterKey::new("forum", ModerationSubjectKind::ForumTopic).unwrap();
        let factory = DummyFactory { key: key.clone() };

        assert!(registry.register(factory).is_ok());
        assert!(!registry.is_empty());
        assert_eq!(registry.len(), 1);
        assert!(registry.contains("forum", ModerationSubjectKind::ForumTopic));
        assert!(!registry.contains("blog", ModerationSubjectKind::BlogPost));
        assert!(
            registry
                .get("forum", ModerationSubjectKind::ForumTopic)
                .is_some()
        );
        assert_eq!(registry.keys(), vec![key.clone()]);

        let dup = DummyFactory { key };
        assert_eq!(
            registry.register(dup),
            Err(ModerationSubjectAdapterRegistryError::DuplicateFactory {
                module: "forum".to_string(),
                kind: ModerationSubjectKind::ForumTopic.as_str(),
            })
        );
    }
}

#[cfg(test)]
mod selection_tests {
    use super::*;
    use async_trait::async_trait;
    use rustok_api::{PortContext, PortError};
    use rustok_core::{MigrationSource, ModuleRegistry, RusToKModule};
    use rustok_moderation_ports::{ApplyModerationDecisionCommand, ModerationDecisionApplication};
    use std::sync::atomic::{AtomicUsize, Ordering};

    fn key(module: &str) -> ModerationSubjectAdapterKey {
        ModerationSubjectAdapterKey::new(module, ModerationSubjectKind::ForumTopic).unwrap()
    }

    struct Adapter(ModerationSubjectAdapterKey);

    #[async_trait]
    impl ModerationSubjectCommandPort for Adapter {
        fn key(&self) -> ModerationSubjectAdapterKey {
            self.0.clone()
        }

        async fn apply_moderation_decision(
            &self,
            _: PortContext,
            _: ApplyModerationDecisionCommand,
        ) -> Result<ModerationDecisionApplication, PortError> {
            unreachable!("registration fixture is not a serving adapter")
        }
    }

    #[derive(Clone)]
    struct Factory {
        declared: ModerationSubjectAdapterKey,
        built: ModerationSubjectAdapterKey,
        calls: Arc<AtomicUsize>,
    }
    impl ModerationSubjectAdapterFactory for Factory {
        fn key(&self) -> ModerationSubjectAdapterKey {
            self.declared.clone()
        }
        fn build(
            &self,
            _: &HostRuntimeContext,
        ) -> Result<Arc<dyn ModerationSubjectCommandPort>, ModerationSubjectAdapterBuildError>
        {
            self.calls.fetch_add(1, Ordering::SeqCst);
            Ok(Arc::new(Adapter(self.built.clone())))
        }
    }

    struct Producer {
        slug: &'static str,
        factory: Factory,
        both: bool,
    }
    impl MigrationSource for Producer {
        fn migrations(&self) -> Vec<Box<dyn sea_orm_migration::MigrationTrait>> {
            Vec::new()
        }
    }
    impl RusToKModule for Producer {
        fn slug(&self) -> &'static str {
            self.slug
        }
        fn name(&self) -> &'static str {
            self.slug
        }
        fn description(&self) -> &'static str {
            "Independent moderation producer fixture"
        }
        fn version(&self) -> &'static str {
            "0.1.0"
        }
        fn register_runtime_extensions(
            &self,
            ext: &mut ModuleRuntimeExtensions,
        ) -> rustok_core::Result<()> {
            if self.both {
                register_moderation_subject_adapter(ext, Adapter(self.factory.declared.clone()))?;
            }
            register_moderation_subject_adapter_factory(ext, self.factory.clone())?;
            Ok(())
        }
    }

    #[test]
    fn registration_requires_selected_owner_and_rejects_conflicting_keys() {
        let calls = Arc::new(AtomicUsize::new(0));
        let factory = Factory {
            declared: key("partner"),
            built: key("partner"),
            calls: calls.clone(),
        };
        let mut detached = ModuleRuntimeExtensions::default();
        assert_eq!(
            register_moderation_subject_adapter_factory(&mut detached, factory.clone())
                .unwrap_err(),
            ModerationSubjectAdapterRegistryError::MissingRegistrationOwner
        );
        assert!(
            ModuleRegistry::new()
                .register(Producer {
                    slug: "other",
                    factory: factory.clone(),
                    both: false
                })
                .build_runtime_extensions()
                .is_err()
        );
        assert!(
            ModuleRegistry::new()
                .register(Producer {
                    slug: "partner",
                    factory: factory.clone(),
                    both: true
                })
                .build_runtime_extensions()
                .is_err()
        );
        assert_eq!(calls.load(Ordering::SeqCst), 0);
        let host = HostRuntimeContext::new(sea_orm::DatabaseConnection::default());
        let empty = materialize_moderation_subject_adapter_registry(&mut detached, &host).unwrap();
        assert!(empty.is_empty());
        let mut selected = ModuleRegistry::new()
            .register(Producer {
                slug: "partner",
                factory,
                both: false,
            })
            .build_runtime_extensions()
            .unwrap();
        let adapters =
            materialize_moderation_subject_adapter_registry(&mut selected, &host).unwrap();
        assert_eq!(adapters.keys(), vec![key("partner")]);
        assert!(
            adapters
                .get("other", ModerationSubjectKind::ForumTopic)
                .is_none()
        );
        assert_eq!(calls.load(Ordering::SeqCst), 1);
    }

    #[test]
    fn materialization_checks_collisions_before_build_and_exact_returned_key() {
        let calls = Arc::new(AtomicUsize::new(0));
        let factory = Factory {
            declared: key("partner"),
            built: key("other"),
            calls: calls.clone(),
        };
        let mut factories = ModerationSubjectAdapterFactoryRegistry::default();
        factories.register(factory).unwrap();
        let mut direct = ModerationSubjectAdapterRegistry::default();
        direct.register(Adapter(key("partner"))).unwrap();
        let mut ext = ModuleRuntimeExtensions::default();
        ext.insert(Arc::new(direct));
        ext.insert(Arc::new(factories.clone()));
        let host = HostRuntimeContext::new(sea_orm::DatabaseConnection::default());
        assert!(matches!(
            materialize_moderation_subject_adapter_registry(&mut ext, &host),
            Err(ModerationSubjectAdapterRegistryError::ConflictingRegistration { .. })
        ));
        assert_eq!(calls.load(Ordering::SeqCst), 0);
        let mut ext = ModuleRuntimeExtensions::default();
        ext.insert(Arc::new(factories));
        assert!(matches!(
            materialize_moderation_subject_adapter_registry(&mut ext, &host),
            Err(ModerationSubjectAdapterRegistryError::FactoryKeyMismatch { .. })
        ));
        assert_eq!(calls.load(Ordering::SeqCst), 1);
        assert!(moderation_subject_adapter_registry_from_extensions(&ext).is_none());
    }
}
