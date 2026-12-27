use std::collections::BTreeMap;
use std::sync::Arc;

use rustok_api::HostRuntimeContext;
use rustok_core::ModuleRuntimeExtensions;
use rustok_notifications_ports::{
    NotificationProviderError, NotificationProviderResult, NotificationSourceProvider,
    NotificationSourceRegistryEntry, NotificationSourceSlug,
};
use thiserror::Error;

/// Deferred provider construction owned by the source module.
///
/// Module registration runs before database-backed host services exist. A source
/// registers this factory through `ModuleRuntimeExtensions`; the executable host
/// materializes it only after `HostRuntimeContext` is available.
pub trait NotificationSourceProviderFactory: Send + Sync {
    fn slug(&self) -> NotificationSourceSlug;

    fn build(
        &self,
        host: &HostRuntimeContext,
    ) -> NotificationProviderResult<Arc<dyn NotificationSourceProvider>>;
}

#[derive(Debug, Error, Clone, Eq, PartialEq)]
pub enum NotificationSourceRegistryError {
    #[error("notification source registration requires a selected module registration hook")]
    MissingRegistrationOwner,
    #[error("module `{owner}` cannot register notification source `{declared}`")]
    RegistrationOwnerMismatch {
        owner: String,
        declared: NotificationSourceSlug,
    },
    #[error("notification source `{0}` has both a direct provider and a deferred factory")]
    ConflictingRegistration(NotificationSourceSlug),
    #[error("notification source `{0}` is already registered")]
    DuplicateSource(NotificationSourceSlug),
    #[error("notification source factory `{0}` is already registered")]
    DuplicateFactory(NotificationSourceSlug),
    #[error("notification source factory `{declared}` built provider `{built}`")]
    FactorySourceMismatch {
        declared: NotificationSourceSlug,
        built: NotificationSourceSlug,
    },
    #[error("notification source factory `{source}` failed: {error}")]
    FactoryBuild {
        source: NotificationSourceSlug,
        #[source]
        error: NotificationProviderError,
    },
}

#[derive(Clone, Default)]
pub struct NotificationSourceRegistry {
    providers: BTreeMap<NotificationSourceSlug, Arc<dyn NotificationSourceProvider>>,
}

impl NotificationSourceRegistry {
    pub fn register<P>(&mut self, provider: P) -> Result<(), NotificationSourceRegistryError>
    where
        P: NotificationSourceProvider + 'static,
    {
        self.register_arc(Arc::new(provider))
    }

    pub fn register_arc(
        &mut self,
        provider: Arc<dyn NotificationSourceProvider>,
    ) -> Result<(), NotificationSourceRegistryError> {
        let slug = provider.slug();
        self.register_bound_arc(slug, provider)
    }

    fn register_bound_arc(
        &mut self,
        slug: NotificationSourceSlug,
        provider: Arc<dyn NotificationSourceProvider>,
    ) -> Result<(), NotificationSourceRegistryError> {
        if self.providers.contains_key(&slug) {
            return Err(NotificationSourceRegistryError::DuplicateSource(slug));
        }
        self.providers.insert(slug, provider);
        Ok(())
    }

    pub fn get(
        &self,
        slug: &NotificationSourceSlug,
    ) -> Option<Arc<dyn NotificationSourceProvider>> {
        self.providers.get(slug).cloned()
    }

    pub fn get_by_str(&self, slug: &str) -> Option<Arc<dyn NotificationSourceProvider>> {
        NotificationSourceSlug::new(slug)
            .ok()
            .and_then(|slug| self.get(&slug))
    }

    pub fn entries(&self) -> Vec<NotificationSourceRegistryEntry> {
        self.providers
            .iter()
            .map(|(slug, provider)| {
                let mut supported_types = provider.supported_types();
                supported_types.sort();
                supported_types.dedup();
                NotificationSourceRegistryEntry {
                    slug: slug.clone(),
                    display_name: provider.display_name().to_string(),
                    supported_types,
                }
            })
            .collect()
    }

    pub fn len(&self) -> usize {
        self.providers.len()
    }

    pub fn is_empty(&self) -> bool {
        self.providers.is_empty()
    }
}

#[derive(Clone, Default)]
pub struct NotificationSourceFactoryRegistry {
    factories: BTreeMap<NotificationSourceSlug, Arc<dyn NotificationSourceProviderFactory>>,
}

impl NotificationSourceFactoryRegistry {
    pub fn register<F>(&mut self, factory: F) -> Result<(), NotificationSourceRegistryError>
    where
        F: NotificationSourceProviderFactory + 'static,
    {
        self.register_arc(Arc::new(factory))
    }

    pub fn register_arc(
        &mut self,
        factory: Arc<dyn NotificationSourceProviderFactory>,
    ) -> Result<(), NotificationSourceRegistryError> {
        let slug = factory.slug();
        self.register_bound_arc(slug, factory)
    }

    fn register_bound_arc(
        &mut self,
        slug: NotificationSourceSlug,
        factory: Arc<dyn NotificationSourceProviderFactory>,
    ) -> Result<(), NotificationSourceRegistryError> {
        if self.factories.contains_key(&slug) {
            return Err(NotificationSourceRegistryError::DuplicateFactory(slug));
        }
        self.factories.insert(slug, factory);
        Ok(())
    }

    pub fn len(&self) -> usize {
        self.factories.len()
    }

    pub fn is_empty(&self) -> bool {
        self.factories.is_empty()
    }
}

pub fn ensure_notification_source_registry(
    extensions: &mut ModuleRuntimeExtensions,
) -> Arc<NotificationSourceRegistry> {
    extensions
        .get_or_insert_with::<Arc<NotificationSourceRegistry>, _>(|| {
            Arc::new(NotificationSourceRegistry::default())
        })
        .clone()
}

pub fn ensure_notification_source_factory_registry(
    extensions: &mut ModuleRuntimeExtensions,
) -> Arc<NotificationSourceFactoryRegistry> {
    extensions
        .get_or_insert_with::<Arc<NotificationSourceFactoryRegistry>, _>(|| {
            Arc::new(NotificationSourceFactoryRegistry::default())
        })
        .clone()
}

fn require_registration_owner(
    extensions: &ModuleRuntimeExtensions,
    declared: &NotificationSourceSlug,
) -> Result<(), NotificationSourceRegistryError> {
    let owner = extensions
        .registering_module_slug()
        .ok_or(NotificationSourceRegistryError::MissingRegistrationOwner)?;
    if owner != declared.as_str() {
        return Err(NotificationSourceRegistryError::RegistrationOwnerMismatch {
            owner: owner.to_owned(),
            declared: declared.clone(),
        });
    }
    Ok(())
}

/// Bind the published source identity to the selected module's actual
/// registration hook, not a caller-controlled slug. Detached tests or an
/// explicitly composed standalone host can use the standalone registry API.
pub fn register_notification_source_provider<P>(
    extensions: &mut ModuleRuntimeExtensions,
    provider: P,
) -> Result<(), NotificationSourceRegistryError>
where
    P: NotificationSourceProvider + 'static,
{
    let slug = provider.slug();
    require_registration_owner(extensions, &slug)?;
    if notification_source_factory_registry_from_extensions(extensions)
        .is_some_and(|factories| factories.factories.contains_key(&slug))
    {
        return Err(NotificationSourceRegistryError::ConflictingRegistration(
            slug,
        ));
    }
    let registry = extensions.get_or_insert_with::<Arc<NotificationSourceRegistry>, _>(|| {
        Arc::new(NotificationSourceRegistry::default())
    });
    Arc::make_mut(registry).register_bound_arc(slug, Arc::new(provider))
}

/// Register a deferred factory under the same module-bound source identity.
pub fn register_notification_source_provider_factory<F>(
    extensions: &mut ModuleRuntimeExtensions,
    factory: F,
) -> Result<(), NotificationSourceRegistryError>
where
    F: NotificationSourceProviderFactory + 'static,
{
    let slug = factory.slug();
    require_registration_owner(extensions, &slug)?;
    if notification_source_registry_from_extensions(extensions)
        .is_some_and(|providers| providers.providers.contains_key(&slug))
    {
        return Err(NotificationSourceRegistryError::ConflictingRegistration(
            slug,
        ));
    }
    let registry =
        extensions.get_or_insert_with::<Arc<NotificationSourceFactoryRegistry>, _>(|| {
            Arc::new(NotificationSourceFactoryRegistry::default())
        });
    Arc::make_mut(registry).register_bound_arc(slug, Arc::new(factory))
}

pub fn materialize_notification_source_registry(
    extensions: &mut ModuleRuntimeExtensions,
    host: &HostRuntimeContext,
) -> Result<Arc<NotificationSourceRegistry>, NotificationSourceRegistryError> {
    let mut providers = notification_source_registry_from_extensions(extensions)
        .map(|registry| registry.as_ref().clone())
        .unwrap_or_default();
    let factories = notification_source_factory_registry_from_extensions(extensions)
        .unwrap_or_else(|| Arc::new(NotificationSourceFactoryRegistry::default()));

    // Check every cross-kind collision before invoking any factory, even
    // when a detached host supplied standalone registries.
    if let Some(conflict) = factories
        .factories
        .keys()
        .find(|slug| providers.providers.contains_key(*slug))
    {
        return Err(NotificationSourceRegistryError::ConflictingRegistration(
            conflict.clone(),
        ));
    }
    for (declared, factory) in &factories.factories {
        let provider =
            factory
                .build(host)
                .map_err(|error| NotificationSourceRegistryError::FactoryBuild {
                    source: declared.clone(),
                    error,
                })?;
        let built = provider.slug();
        if &built != declared {
            return Err(NotificationSourceRegistryError::FactorySourceMismatch {
                declared: declared.clone(),
                built,
            });
        }
        // Use the checked identity instead of asking an implementation for
        // its slug a second time after validation.
        providers.register_bound_arc(built, provider)?;
    }

    let providers = Arc::new(providers);
    extensions.insert(providers.clone());
    Ok(providers)
}

pub fn notification_source_registry_from_extensions(
    extensions: &ModuleRuntimeExtensions,
) -> Option<Arc<NotificationSourceRegistry>> {
    extensions.get::<Arc<NotificationSourceRegistry>>().cloned()
}

pub fn notification_source_factory_registry_from_extensions(
    extensions: &ModuleRuntimeExtensions,
) -> Option<Arc<NotificationSourceFactoryRegistry>> {
    extensions
        .get::<Arc<NotificationSourceFactoryRegistry>>()
        .cloned()
}
