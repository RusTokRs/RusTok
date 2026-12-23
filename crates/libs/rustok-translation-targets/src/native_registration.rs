//! Registration of trusted native owner factories. The host materializes the
//! selected declarations as one immutable generation, not by matching slugs.

use super::*;
use rustok_api::HostRuntimeContext;

type NativeFactory = dyn Fn(
        &HostRuntimeContext,
    ) -> Result<Arc<dyn TranslationTargetProvider>, TranslationTargetRegistryError>
    + Send
    + Sync;

#[derive(Clone)]
struct NativeDeclaration {
    descriptor: TranslationTargetProviderDescriptor,
    factory: Arc<NativeFactory>,
}

#[derive(Clone, Default)]
struct NativeFactories(BTreeMap<(OwnerSlug, ResourceKind), NativeDeclaration>);

/// Must be called from the owning module's registration hook. The exact
/// descriptor is the declaration: a factory cannot mint another owner's
/// target or alter permissions/capabilities during materialization.
pub fn register_native_translation_target_factory(
    extensions: &mut ModuleRuntimeExtensions,
    descriptor: TranslationTargetProviderDescriptor,
    factory: impl Fn(
        &HostRuntimeContext,
    ) -> Result<Arc<dyn TranslationTargetProvider>, TranslationTargetRegistryError>
    + Send
    + Sync
    + 'static,
) -> Result<(), TranslationTargetRegistryError> {
    descriptor.validate()?;
    let registered = extensions
        .registering_module_slug()
        .ok_or(TranslationTargetRegistryError::MissingRegistrationOwner)?;
    if descriptor.owner_slug.as_str() != registered {
        return Err(TranslationTargetRegistryError::RegistrationOwnerMismatch {
            declared: descriptor.owner_slug,
            registered: registered.to_owned(),
        });
    }
    let key = (
        descriptor.owner_slug.clone(),
        descriptor.resource_kind.clone(),
    );
    if extensions
        .get::<Arc<TranslationTargetRegistry>>()
        .is_some_and(|registry| registry.providers.contains_key(&key))
    {
        return Err(duplicate(&key));
    }
    let factories = extensions.get_or_insert_with(NativeFactories::default);
    if factories.0.contains_key(&key) {
        return Err(duplicate(&key));
    }
    factories.0.insert(
        key,
        NativeDeclaration {
            descriptor,
            factory: Arc::new(factory),
        },
    );
    Ok(())
}

/// Event-writing owner factories must capture the host-selected transactional
/// writer. A detached host without that capability is not allowed to silently
/// construct a substitute writer.
pub fn register_native_event_translation_target_factory(
    extensions: &mut ModuleRuntimeExtensions,
    descriptor: TranslationTargetProviderDescriptor,
    factory: impl Fn(
        &HostRuntimeContext,
        rustok_core::events::TransactionalEventBus,
    ) -> Arc<dyn TranslationTargetProvider>
    + Send
    + Sync
    + 'static,
) -> Result<(), TranslationTargetRegistryError> {
    let owner_slug = descriptor.owner_slug.clone();
    let resource_kind = descriptor.resource_kind.clone();
    register_native_translation_target_factory(extensions, descriptor, move |host| {
        let events = host
            .shared_get::<rustok_core::events::TransactionalEventBus>()
            .ok_or_else(|| TranslationTargetRegistryError::FactoryUnavailable {
                owner_slug: owner_slug.clone(),
                resource_kind: resource_kind.clone(),
            })?;
        Ok(factory(host, events))
    })
}

fn duplicate(key: &(OwnerSlug, ResourceKind)) -> TranslationTargetRegistryError {
    TranslationTargetRegistryError::DuplicateProvider {
        owner_slug: key.0.clone(),
        resource_kind: key.1.clone(),
    }
}

/// Resolve only declared providers; validate the whole set before publishing.
/// Existing explicitly bound providers are preserved. Conflicts are rejected
/// before invoking any factory, and failed builds cannot publish a partial registry.
pub fn materialize_native_translation_target_factories(
    extensions: &mut ModuleRuntimeExtensions,
    host: &HostRuntimeContext,
) -> Result<(), TranslationTargetRegistryError> {
    let Some(factories) = extensions.get::<NativeFactories>() else {
        return Ok(());
    };
    let mut registry = translation_target_registry(extensions)
        .map(|registry| (*registry).clone())
        .unwrap_or_default();
    for key in factories.0.keys() {
        if registry.providers.contains_key(key) {
            return Err(duplicate(key));
        }
    }
    for (key, declaration) in &factories.0 {
        let provider = (declaration.factory)(host)?;
        if provider.descriptor() != declaration.descriptor {
            return Err(TranslationTargetRegistryError::FactoryDescriptorMismatch {
                owner_slug: key.0.clone(),
                resource_kind: key.1.clone(),
            });
        }
        registry.providers.insert(key.clone(), provider);
    }
    extensions.insert(Arc::new(registry));
    Ok(())
}
