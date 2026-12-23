use std::collections::BTreeMap;
use std::sync::Arc;

use async_trait::async_trait;
use rustok_api::HostRuntimeContext;
use rustok_core::ModuleRuntimeExtensions;
use serde::{Deserialize, Serialize};
use thiserror::Error;
use uuid::Uuid;

use crate::keys::{NotificationAudienceCursor, NotificationSourceSlug, NotificationTypeKey};
use crate::model::{
    MAX_NOTIFICATION_AUDIENCE_PAGE_SIZE, NotificationAudiencePage, NotificationOpenAuthorization,
    NotificationSemanticDescriptor, NotificationSourceEventRef, NotificationTargetRef,
};

pub type NotificationProviderResult<T> = Result<T, NotificationProviderError>;

#[derive(Debug, Error, Clone, Copy, Eq, PartialEq, Serialize, Deserialize)]
#[serde(tag = "code", rename_all = "snake_case")]
pub enum NotificationProviderError {
    #[error("notification source capability is unavailable")]
    CapabilityUnavailable { retryable: bool },
    #[error("notification source event is invalid")]
    InvalidEvent,
    #[error("notification source provider rejected the request")]
    Rejected,
    #[error("notification source provider failed")]
    Internal { retryable: bool },
}

impl NotificationProviderError {
    pub const fn is_retryable(self) -> bool {
        match self {
            Self::CapabilityUnavailable { retryable } | Self::Internal { retryable } => retryable,
            Self::InvalidEvent | Self::Rejected => false,
        }
    }
}

impl From<NotificationProviderError> for rustok_core::Error {
    fn from(err: NotificationProviderError) -> Self {
        match err {
            NotificationProviderError::InvalidEvent | NotificationProviderError::Rejected => {
                rustok_core::Error::Validation(err.to_string())
            }
            NotificationProviderError::CapabilityUnavailable { .. }
            | NotificationProviderError::Internal { .. } => {
                rustok_core::Error::Internal(err.to_string())
            }
        }
    }
}

impl From<crate::model::NotificationContractError> for NotificationProviderError {
    fn from(_: crate::model::NotificationContractError) -> Self {
        Self::InvalidEvent
    }
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub struct DescribeNotificationRequest {
    pub event: NotificationSourceEventRef,
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub struct ResolveNotificationAudienceRequest {
    pub event: NotificationSourceEventRef,
    pub descriptor: NotificationSemanticDescriptor,
    pub cursor: Option<NotificationAudienceCursor>,
    pub limit: u16,
}

impl ResolveNotificationAudienceRequest {
    pub fn bounded_limit(&self) -> usize {
        usize::from(self.limit).min(MAX_NOTIFICATION_AUDIENCE_PAGE_SIZE)
    }
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub struct AuthorizeNotificationTargetRequest {
    pub tenant_id: Uuid,
    pub recipient_id: Uuid,
    pub target: NotificationTargetRef,
}

impl AuthorizeNotificationTargetRequest {
    pub fn validate(&self) -> Result<(), crate::model::NotificationContractError> {
        if self.tenant_id.is_nil() {
            return Err(crate::model::NotificationContractError::NilTenantId);
        }
        if self.recipient_id.is_nil() {
            return Err(crate::model::NotificationContractError::NilRecipientId);
        }
        self.target.validate()?;
        Ok(())
    }
}

/// Exact queued candidate identity, separate from opening an already-created
/// notification. Notification type need not be the underlying journal type.
#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub struct AuthorizeNotificationCandidateRequest {
    pub tenant_id: Uuid,
    pub recipient_id: Uuid,
    pub source_event_id: Uuid,
    pub source_revision: u64,
    pub descriptor: NotificationSemanticDescriptor,
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub struct NotificationSourceRegistryEntry {
    pub slug: NotificationSourceSlug,
    pub display_name: String,
    pub supported_types: Vec<NotificationTypeKey>,
}

#[async_trait]
pub trait NotificationSourceProvider: Send + Sync {
    fn slug(&self) -> NotificationSourceSlug;

    fn display_name(&self) -> &'static str;

    fn supported_types(&self) -> Vec<NotificationTypeKey>;

    async fn describe_event(
        &self,
        request: DescribeNotificationRequest,
    ) -> NotificationProviderResult<Option<NotificationSemanticDescriptor>>;

    async fn resolve_audience(
        &self,
        request: ResolveNotificationAudienceRequest,
    ) -> NotificationProviderResult<NotificationAudiencePage>;

    async fn authorize_target_open(
        &self,
        request: AuthorizeNotificationTargetRequest,
    ) -> NotificationProviderResult<NotificationOpenAuthorization>;

    /// Source-owned final admission before creating an in-app notification.
    /// Existing providers retain target-open authorization as the default.
    async fn authorize_candidate(
        &self,
        request: AuthorizeNotificationCandidateRequest,
    ) -> NotificationProviderResult<bool> {
        if request.source_event_id.is_nil() || request.source_revision == 0 {
            return Err(NotificationProviderError::InvalidEvent);
        }
        let target = AuthorizeNotificationTargetRequest {
            tenant_id: request.tenant_id,
            recipient_id: request.recipient_id,
            target: request.descriptor.target,
        };
        target.validate()?;
        Ok(self.authorize_target_open(target).await? != NotificationOpenAuthorization::Unavailable)
    }

    /// Returns the persisted occurrence time in Unix microseconds for an exact
    /// mention that still exists and is visible to the specified recipient.
    async fn visible_mention_occurred_at(
        &self,
        _event: NotificationSourceEventRef,
        _recipient_id: Uuid,
    ) -> NotificationProviderResult<Option<i64>> {
        Ok(None)
    }
}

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

#[cfg(all(test, feature = "server"))]
mod registration_tests {
    use super::*;
    use rustok_core::{MigrationSource, ModuleRegistry, RusToKModule};
    use sea_orm_migration::MigrationTrait;
    use std::sync::atomic::{AtomicUsize, Ordering};

    struct DemoProvider(&'static str);

    #[async_trait]
    impl NotificationSourceProvider for DemoProvider {
        fn slug(&self) -> NotificationSourceSlug {
            NotificationSourceSlug::new(self.0).unwrap()
        }
        fn display_name(&self) -> &'static str {
            self.0
        }
        fn supported_types(&self) -> Vec<NotificationTypeKey> {
            Vec::new()
        }
        async fn describe_event(
            &self,
            _: DescribeNotificationRequest,
        ) -> NotificationProviderResult<Option<NotificationSemanticDescriptor>> {
            unreachable!()
        }
        async fn resolve_audience(
            &self,
            _: ResolveNotificationAudienceRequest,
        ) -> NotificationProviderResult<NotificationAudiencePage> {
            unreachable!()
        }
        async fn authorize_target_open(
            &self,
            _: AuthorizeNotificationTargetRequest,
        ) -> NotificationProviderResult<NotificationOpenAuthorization> {
            unreachable!()
        }
    }

    #[derive(Clone)]
    struct DemoFactory {
        declared: &'static str,
        built: &'static str,
        calls: Arc<AtomicUsize>,
    }
    impl NotificationSourceProviderFactory for DemoFactory {
        fn slug(&self) -> NotificationSourceSlug {
            NotificationSourceSlug::new(self.declared).unwrap()
        }
        fn build(
            &self,
            _: &HostRuntimeContext,
        ) -> NotificationProviderResult<Arc<dyn NotificationSourceProvider>> {
            self.calls.fetch_add(1, Ordering::SeqCst);
            Ok(Arc::new(DemoProvider(self.built)))
        }
    }

    struct DemoModule {
        owner: &'static str,
        factory: DemoFactory,
        direct: bool,
        both: bool,
    }
    impl MigrationSource for DemoModule {
        fn migrations(&self) -> Vec<Box<dyn MigrationTrait>> {
            Vec::new()
        }
    }
    impl RusToKModule for DemoModule {
        fn slug(&self) -> &'static str {
            self.owner
        }
        fn name(&self) -> &'static str {
            self.owner
        }
        fn description(&self) -> &'static str {
            "Notification source registration fixture"
        }
        fn version(&self) -> &'static str {
            "0.1.0"
        }
        fn register_runtime_extensions(
            &self,
            extensions: &mut ModuleRuntimeExtensions,
        ) -> rustok_core::Result<()> {
            let map = |error: NotificationSourceRegistryError| {
                rustok_core::Error::Validation(error.to_string())
            };
            if self.direct || self.both {
                register_notification_source_provider(
                    extensions,
                    DemoProvider(self.factory.declared),
                )
                .map_err(map)?;
            }
            if !self.direct || self.both {
                register_notification_source_provider_factory(extensions, self.factory.clone())
                    .map_err(map)?;
            }
            Ok(())
        }
    }

    #[test]
    fn source_registration_is_bound_to_the_selected_module_identity() {
        let calls = Arc::new(AtomicUsize::new(0));
        let factory = DemoFactory {
            declared: "partner_reports",
            built: "partner_reports",
            calls: calls.clone(),
        };
        let mut detached = ModuleRuntimeExtensions::default();
        assert_eq!(
            register_notification_source_provider_factory(&mut detached, factory.clone())
                .unwrap_err(),
            NotificationSourceRegistryError::MissingRegistrationOwner
        );
        assert_eq!(
            register_notification_source_provider(&mut detached, DemoProvider("partner_reports"))
                .unwrap_err(),
            NotificationSourceRegistryError::MissingRegistrationOwner
        );
        assert!(!detached.contains::<Arc<NotificationSourceFactoryRegistry>>());
        assert!(!detached.contains::<Arc<NotificationSourceRegistry>>());
        for direct in [false, true] {
            let foreign = ModuleRegistry::new()
                .register(DemoModule {
                    owner: "other",
                    factory: factory.clone(),
                    direct,
                    both: false,
                })
                .build_runtime_extensions();
            assert!(
                foreign
                    .err()
                    .unwrap()
                    .to_string()
                    .contains("cannot register notification source")
            );
            let mut extensions = ModuleRegistry::new()
                .register(DemoModule {
                    owner: "partner_reports",
                    factory: factory.clone(),
                    direct,
                    both: false,
                })
                .build_runtime_extensions()
                .unwrap();
            let host = HostRuntimeContext::new(sea_orm::DatabaseConnection::default());
            let providers =
                materialize_notification_source_registry(&mut extensions, &host).unwrap();
            assert!(providers.get_by_str("partner_reports").is_some());
            assert!(providers.get_by_str("other").is_none());
        }
        assert_eq!(calls.load(Ordering::SeqCst), 1);

        let conflict = ModuleRegistry::new()
            .register(DemoModule {
                owner: "partner_reports",
                factory: factory.clone(),
                direct: false,
                both: true,
            })
            .build_runtime_extensions();
        assert!(
            conflict
                .err()
                .unwrap()
                .to_string()
                .contains("both a direct provider and a deferred factory")
        );
        assert_eq!(calls.load(Ordering::SeqCst), 1);
    }

    #[test]
    fn materialization_rejects_cross_kind_collisions_before_build_and_foreign_result_identity() {
        let calls = Arc::new(AtomicUsize::new(0));
        let factory = DemoFactory {
            declared: "partner_reports",
            built: "other",
            calls: calls.clone(),
        };
        let mut factories = NotificationSourceFactoryRegistry::default();
        factories.register(factory).unwrap();
        let mut direct = NotificationSourceRegistry::default();
        direct.register(DemoProvider("partner_reports")).unwrap();
        let mut extensions = ModuleRuntimeExtensions::default();
        extensions.insert(Arc::new(factories.clone()));
        extensions.insert(Arc::new(direct));
        let host = HostRuntimeContext::new(sea_orm::DatabaseConnection::default());
        assert!(matches!(
            materialize_notification_source_registry(&mut extensions, &host),
            Err(NotificationSourceRegistryError::ConflictingRegistration(_))
        ));
        assert_eq!(calls.load(Ordering::SeqCst), 0);

        let mut extensions = ModuleRuntimeExtensions::default();
        extensions.insert(Arc::new(factories));
        assert!(matches!(
            materialize_notification_source_registry(&mut extensions, &host),
            Err(NotificationSourceRegistryError::FactorySourceMismatch { .. })
        ));
        assert_eq!(calls.load(Ordering::SeqCst), 1);
        assert!(notification_source_registry_from_extensions(&extensions).is_none());
    }
}
