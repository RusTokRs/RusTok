//! Owner integration regression for the selected native registration package.

#[cfg(test)]
mod registration_tests {
    use async_trait::async_trait;
    use rustok_api::HostRuntimeContext;
    use rustok_core::ModuleRuntimeExtensions;
    use rustok_core::{MigrationSource, ModuleRegistry, RusToKModule};
    use rustok_notifications_embedded::*;
    use rustok_notifications_ports::{
        AuthorizeNotificationTargetRequest, DescribeNotificationRequest, NotificationAudiencePage,
        NotificationOpenAuthorization, NotificationSemanticDescriptor, NotificationTypeKey,
        ResolveNotificationAudienceRequest,
    };
    use rustok_notifications_ports::{
        NotificationProviderResult, NotificationSourceProvider, NotificationSourceSlug,
    };
    use sea_orm_migration::MigrationTrait;
    use std::sync::Arc;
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
