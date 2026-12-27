#[cfg(feature = "mod-alloy")]
pub mod alloy_translation_target;
pub mod app_lifecycle;
pub mod app_router;
pub mod app_runtime;
pub(crate) mod artifact_binding;
pub mod artifact_delivery_tenants;
pub mod artifact_initial_admission;
#[cfg(feature = "mcp-host")]
pub mod artifact_mcp;
pub mod artifact_purge_recovery_host;
pub mod artifact_runtime;
pub mod artifact_security;
pub mod artifact_ui;
pub mod auth_admin_mutation_provider;
pub mod auth_email_change;
pub mod auth_email_verification;
pub mod auth_invite;
pub mod auth_lifecycle;
pub mod auth_lifecycle_provider;
pub mod auth_password_reset;
pub mod auth_retention;
#[cfg(feature = "mod-blog")]
mod blog_search_result_eligibility;
pub mod build_control;
pub mod build_event_hub;
pub mod cache_redis_status_monitor;
pub mod cache_runtime;
pub mod channel_cache_invalidation;
#[cfg(test)]
mod channel_cache_invalidation_resolved_value_tests;
#[cfg(test)]
mod channel_cache_invalidation_runtime_tests;
#[cfg(feature = "mod-comments")]
pub mod comments_provider_runtime;
pub mod commerce_provider_runtime;
pub mod dashboard_user_activity;
pub(crate) mod dev_jwt_activation;
#[cfg(feature = "mod-digiseller_connector")]
mod digiseller_supplier;
pub mod effective_module_policy;
pub mod email;
pub(crate) mod email_admin_settings;
pub mod event_bus;
pub mod event_delivery_control_adapter;
pub mod event_delivery_settings_service;
pub mod event_dlq_duplicate_alert_observability;
pub mod event_dlq_duplicate_alert_observer;
#[cfg(feature = "mod-forum")]
#[path = "forum_audience_facts.rs"]
mod forum_audience_facts_membership;
#[cfg(all(feature = "mod-forum", feature = "mod-social_graph"))]
pub mod journal_rebind_preflight;

#[cfg(feature = "mod-forum")]
pub mod forum_audience_facts {
    use super::forum_audience_facts_membership as membership;

    use rustok_forum::{ForumUserTrustAudienceFactsPort, SharedForumAudienceFactsPort};
    use sea_orm::DatabaseConnection;

    /// Stable server composition facade: historical Channel/Groups facts remain
    /// the membership provider and the Forum owner adds authoritative trust.
    pub(crate) struct ServerForumAudienceFactsPort;

    impl ServerForumAudienceFactsPort {
        pub(crate) fn shared(
            db: DatabaseConnection,
            groups: Option<SharedForumAudienceFactsPort>,
        ) -> SharedForumAudienceFactsPort {
            let membership_facts =
                membership::ServerForumAudienceFactsPort::shared(db.clone(), groups);
            ForumUserTrustAudienceFactsPort::shared(db, membership_facts)
        }
    }
}
#[cfg(all(feature = "mod-forum", feature = "mod-groups"))]
pub mod forum_audience_group_facts;
#[cfg(all(feature = "mod-forum", feature = "mod-moderation"))]
pub mod forum_moderation_report;
#[cfg(feature = "mod-forum")]
pub mod forum_notification_recipient_context;
#[cfg(feature = "mod-forum")]
pub mod forum_posting_policy_facts;
#[cfg(feature = "mod-forum")]
#[path = "forum_search_category_scope.rs"]
mod forum_search_category_scope;
#[cfg(feature = "mod-forum")]
pub mod forum_search_inbox_worker;
#[cfg(all(feature = "mod-forum", feature = "mod-taxonomy"))]
mod forum_taxonomy;
pub mod graphql_schema;
pub mod host_runtime;
pub mod iggy_connector_control_adapter;
pub mod iggy_connector_settings_service;
pub mod iggy_module_delivery_worker;
pub mod index_replay_runtime_composition;
pub mod marketplace_catalog;
pub mod marketplace_catalog_adapter;
pub mod marketplace_catalog_cache;
#[cfg(feature = "commerce-marketplace-financial")]
pub mod marketplace_financial_worker;
#[cfg(feature = "mcp-host")]
pub mod mcp_host;
#[cfg(feature = "mcp-host")]
pub mod mcp_scaffold_workspace;

#[cfg(feature = "mod-forum")]
#[path = "forum_search_owner_revision.rs"]
mod forum_search_owner_revision;

#[cfg(feature = "mod-forum")]
#[path = "forum_search_result_eligibility.rs"]
mod forum_search_result_eligibility;

#[path = "module_event_dispatcher.rs"]
mod module_event_dispatcher_base;
pub mod module_event_dispatcher {
    use std::sync::Arc;

    use rustok_auth::AuthConfig;
    use rustok_core::{ModuleRegistry, ModuleRuntimeExtensions};

    use crate::common::settings::RustokSettings;
    use crate::error::{Error, Result};
    use crate::services::server_runtime_context::ServerRuntimeContext;

    #[cfg(feature = "mod-forum")]
    use super::{
        forum_search_category_scope, forum_search_owner_revision, forum_search_result_eligibility,
    };

    #[cfg(test)]
    pub(super) use super::module_event_dispatcher_base::install_configured_recovery_email_binding;

    use super::module_event_dispatcher_base::PreparedModuleRuntimeExtensions;
    pub(crate) use super::module_event_dispatcher_base::prepare_module_runtime_extensions;

    // Core Auth recovery uses the same registration gate as optional workers.
    pub(crate) use super::module_event_dispatcher_base::take_dispatcher_started_worker_for_shutdown;
    pub(crate) use super::module_event_dispatcher_base::take_module_dispatcher_for_shutdown;
    pub use super::module_event_dispatcher_base::{
        ModuleEventDispatcherHandle, ModuleEventDispatcherRequirement,
        build_module_event_dispatcher, build_shared_runtime_extensions,
        spawn_module_event_dispatcher,
    };

    /// Detached host builder retained for callers that do not own bootstrap.
    /// Serving bootstrap prepares declarations before the event runtime opens.
    pub fn build_shared_runtime_extensions_with_host_providers(
        registry: &ModuleRegistry,
        settings: &RustokSettings,
        runtime_ctx: ServerRuntimeContext,
        auth_config: AuthConfig,
    ) -> Result<Arc<ModuleRuntimeExtensions>> {
        let prepared = prepare_module_runtime_extensions(registry)?;
        materialize_prepared_runtime_extensions_with_host_providers(
            prepared,
            settings,
            runtime_ctx,
            auth_config,
        )
    }

    /// Consumes the selected declaration generation, adds runtime-bound host
    /// adapters, materializes canonical Index query/replay runtimes and activates
    /// selected non-authoritative shadows. The Events writer must be selected
    /// before this phase in serving bootstrap.
    pub(crate) fn materialize_prepared_runtime_extensions_with_host_providers(
        prepared: PreparedModuleRuntimeExtensions,
        settings: &RustokSettings,
        runtime_ctx: ServerRuntimeContext,
        auth_config: AuthConfig,
    ) -> Result<Arc<ModuleRuntimeExtensions>> {
        let db = runtime_ctx.db_clone();
        let registry = prepared.registry().clone();
        let registry = &registry;
        let mut extensions = super::module_event_dispatcher_base::materialize_prepared_runtime_extensions_with_host_providers(
            prepared,
            settings,
            runtime_ctx.clone(),
            auth_config,
        )?;

        #[cfg(feature = "mod-forum")]
        if registry.contains("forum") {
            let selected = extensions
                .get::<rustok_forum::ForumTopicFlexRuntime>()
                .cloned()
                .or_else(|| runtime_ctx.shared_get::<rustok_forum::ForumTopicFlexRuntime>())
                .unwrap_or_else(|| {
                    let participant = extensions
                        .get::<flex_ports::SharedFlexAttachedValuesTransactionPort<
                            sea_orm::DatabaseTransaction,
                        >>()
                        .cloned()
                        .unwrap_or_else(|| {
                            runtime_ctx.shared_get_or_insert_with(|| {
                                flex::in_process_attached_values_transaction_port(
                                    extensions
                                        .get::<flex_ports::FlexDonorRegistry>()
                                        .cloned()
                                        .unwrap_or_default(),
                                )
                            })
                        });
                    rustok_forum::ForumTopicFlexRuntime::new(participant)
                });
            runtime_ctx.shared_insert(selected.clone());
            extensions.insert(selected);
        }

        if registry.contains("channel") {
            extensions.get_or_insert_with(|| {
                rustok_channel::ports::in_process_locale_prefix_read_port(db.clone())
            });
            extensions.get_or_insert_with(|| {
                rustok_channel::ports::in_process_section_routes_read_port(db.clone())
            });
            type ShopRoutes = Arc<dyn rustok_channel_ports::ChannelShopRoutesReadPort>;
            let shop_routes = runtime_ctx
                .shared_get::<Option<ShopRoutes>>()
                .or_else(|| runtime_ctx.shared_get::<ShopRoutes>().map(Some))
                .or_else(|| extensions.get::<Option<ShopRoutes>>().cloned())
                .or_else(|| extensions.get::<ShopRoutes>().cloned().map(Some))
                .unwrap_or_else(|| {
                    Some(rustok_channel::ports::in_process_shop_routes_read_port(
                        db.clone(),
                    ))
                });
            extensions.insert(shop_routes.clone());
            if let Some(port) = shop_routes {
                extensions.insert(port);
            }
            extensions.get_or_insert_with(|| {
                rustok_channel::homepage_assignments::in_process_homepage_read_port(db.clone())
            });
            extensions.get_or_insert_with(|| {
                rustok_channel::ports::in_process_active_identity_read_port(db.clone())
            });
            extensions.get_or_insert_with(|| {
                rustok_channel::ports::in_process_public_options_read_port(db.clone())
            });
            extensions.get_or_insert_with(|| {
                rustok_channel::ports::in_process_admin_options_read_port(db.clone())
            });
            type HomepageAdmin = Arc<dyn rustok_channel_ports::ChannelHomepageAdminReadPort>;
            let homepage_admin = runtime_ctx
                .shared_get::<Option<HomepageAdmin>>()
                .or_else(|| runtime_ctx.shared_get::<HomepageAdmin>().map(Some))
                .or_else(|| extensions.get::<Option<HomepageAdmin>>().cloned())
                .or_else(|| extensions.get::<HomepageAdmin>().cloned().map(Some))
                .unwrap_or_else(|| {
                    Some(rustok_channel::ports::in_process_homepage_admin_read_port(
                        db.clone(),
                    ))
                });
            extensions.insert(homepage_admin.clone());
            if let Some(port) = homepage_admin {
                extensions.insert(port);
            }

            type HomepageWrite = Arc<dyn rustok_channel_ports::ChannelHomepageAdminWritePort>;
            let homepage_write = runtime_ctx
                .shared_get::<Option<HomepageWrite>>()
                .or_else(|| runtime_ctx.shared_get::<HomepageWrite>().map(Some))
                .or_else(|| extensions.get::<Option<HomepageWrite>>().cloned())
                .or_else(|| extensions.get::<HomepageWrite>().cloned().map(Some))
                .unwrap_or_else(|| {
                    Some(
                        rustok_channel::homepage_commands::in_process_homepage_admin_write_port(
                            db.clone(),
                            runtime_ctx
                                .shared_get::<rustok_channel::SalesChannelIndexEventWriter>()
                                .or_else(|| {
                                    extensions
                                        .get::<rustok_channel::SalesChannelIndexEventWriter>()
                                        .cloned()
                                }),
                        ),
                    )
                });
            extensions.insert(homepage_write.clone());
            if let Some(port) = homepage_write {
                extensions.insert(port);
            }

            type Active = Arc<dyn rustok_channel_ports::ActiveChannelSelectionPort>;
            #[cfg(feature = "mod-pricing")]
            let pricing_active = extensions
                .get::<Option<rustok_pricing::PricingChannelRuntime>>()
                .cloned()
                .unwrap_or_else(|| {
                    extensions
                        .get::<rustok_pricing::PricingChannelRuntime>()
                        .cloned()
                })
                .and_then(|bundle| bundle.active_selection());
            let active = runtime_ctx
                .shared_get::<Option<Active>>()
                .or_else(|| runtime_ctx.shared_get::<Active>().map(Some))
                .or_else(|| extensions.get::<Option<Active>>().cloned())
                .or_else(|| extensions.get::<Active>().cloned().map(Some))
                .unwrap_or_else(|| {
                    let fallback =
                        || rustok_channel::ports::in_process_active_selection_port(db.clone());
                    #[cfg(feature = "mod-pricing")]
                    let selected = pricing_active.unwrap_or_else(fallback);
                    #[cfg(not(feature = "mod-pricing"))]
                    let selected = fallback();
                    Some(selected)
                });
            extensions.insert(active.clone());
            if let Some(port) = active {
                extensions.insert(port);
            }
        } else {
            extensions
                .insert::<Option<Arc<dyn rustok_channel_ports::ActiveChannelSelectionPort>>>(None);
            extensions
                .insert::<Option<Arc<dyn rustok_channel_ports::ChannelShopRoutesReadPort>>>(None);
        }
        #[cfg(feature = "mod-blog")]
        {
            use rustok_channel_ports::ChannelWriteReferencePort;
            let selected = runtime_ctx
                .shared_get::<Arc<dyn ChannelWriteReferencePort<sea_orm::DatabaseTransaction, sea_orm::DbErr>>>()
                .or_else(|| {
                    extensions
                        .get::<Arc<dyn ChannelWriteReferencePort<sea_orm::DatabaseTransaction, sea_orm::DbErr>>>()
                        .cloned()
                });
            if registry.contains("blog") && registry.contains("channel") {
                extensions.insert(selected.unwrap_or_else(
                    rustok_channel::ports::in_process_channel_write_reference_port,
                ));
            } else if selected.is_some() {
                return Err(Error::Message(
                    "Blog Channel write provider requires both selected owners".into(),
                ));
            }
        }
        #[cfg(feature = "mod-blog")]
        let blog_channels = extensions
            .get()
            .cloned()
            .map(rustok_blog::BlogChannelAvailability::from_port)
            .unwrap_or_default();

        #[cfg(all(feature = "mod-taxonomy", feature = "mod-blog"))]
        if registry.contains("taxonomy") && registry.contains("blog") {
            let cleanup = extensions
                .get::<rustok_taxonomy::SharedTaxonomyCategoryDeleteCleanupPort>()
                .cloned()
                .ok_or_else(|| {
                    Error::Message("Selected Category cleanup participant is unavailable".into())
                })?;
            extensions.insert(rustok_content_orchestration::in_process_blog_taxonomy_port(
                db.clone(),
            ));
            extensions.insert(rustok_content_orchestration::blog_category_delete_cleanup(
                cleanup,
            ));
        }

        #[cfg(feature = "mod-comments")]
        {
            super::comments_provider_runtime::register_comments_provider_runtime(&mut extensions)
                .map_err(|err| Error::BadRequest(err.to_string()))?;

            let selection = extensions
                .get::<super::comments_provider_runtime::CommentsProviderRuntimeSelection>()
                .cloned();

            // A compiled capability is not a selected owner. Only an explicitly
            // selected remote/preconfigured provider may exist without a local
            // Comments module; never invent a local storage fallback.
            if registry.contains("comments")
                && selection.is_some_and(|selection| {
                    selection.profile
                        == super::comments_provider_runtime::CommentsProviderProfile::InProcess
                })
                && extensions
                    .get::<Arc<dyn rustok_comments::CommentsThreadPort>>()
                    .is_none()
            {
                let provider = rustok_comments::in_process_comments_thread_port(
                    db.clone(),
                    crate::services::event_bus::transactional_event_bus_from_context(&runtime_ctx),
                );
                extensions.insert(provider);
            }
        }

        // Selected owners declare their public corpus via the Search ports contract.
        // An absent owner cannot expose leftover rows merely because its crate was compiled.
        // Duplicate public/gated declarations are a composition error.
        let mut audience_registry = extensions
            .get::<rustok_search::SearchAudienceRegistry>()
            .cloned()
            .unwrap_or_default();
        audience_registry
            .register_public_source_declarations(&extensions)
            .map_err(|error| {
                Error::BadRequest(format!(
                    "Search audience registry rejected a public source module declaration: {error}"
                ))
            })?;

        #[cfg(any(feature = "mod-blog", feature = "mod-forum"))]
        let search_policy = extensions
            .get::<rustok_api::module_policy::SharedModuleEffectivePolicyReader>()
            .cloned()
            .ok_or_else(|| {
                Error::Message("Search effective module policy reader is unavailable".into())
            })?;

        #[cfg(feature = "mod-blog")]
        if registry.contains("blog") {
            audience_registry
            .register(
                super::blog_search_result_eligibility::ServerBlogSearchResultEligibilityPort::new(
                    db.clone(),
                    blog_channels,
                    search_policy.clone(),
                ),
            )
            .map_err(|error| {
                Error::BadRequest(format!(
                    "Search audience registry rejected the Blog visibility owner policy: {error}"
                ))
            })?;
        }

        #[cfg(feature = "mod-forum")]
        if registry.contains("forum") {
            let audience_facts = extensions
                .get::<rustok_forum::SharedForumAudienceFactsPort>()
                .cloned();
            let category_scope =
                forum_search_category_scope::ServerForumSearchCategoryScopePort::shared(
                    db.clone(),
                    search_policy.clone(),
                    audience_facts.clone(),
                    extensions
                        .get::<rustok_api::SharedStaticModuleSettingsReader>()
                        .cloned(),
                    extensions
                        .get::<std::sync::Arc<dyn rustok_forum::ForumTaxonomyPort>>()
                        .cloned(),
                );
            let owner_revision =
                forum_search_owner_revision::ServerForumProjectionOwnerRevisionSourcePort::shared(
                    db.clone(),
                );
            let forum_eligibility =
                forum_search_result_eligibility::ServerForumSearchResultEligibilityPort::new(
                    db.clone(),
                    search_policy,
                    audience_facts,
                    extensions
                        .get::<rustok_api::SharedStaticModuleSettingsReader>()
                        .cloned(),
                    extensions
                        .get::<std::sync::Arc<dyn rustok_forum::ForumTaxonomyPort>>()
                        .cloned(),
                );
            audience_registry
                .register(forum_eligibility)
                .map_err(|error| {
                    Error::BadRequest(format!(
                        "Search audience registry rejected the Forum audience policy: {error}"
                    ))
                })?;
            extensions.insert(category_scope);
            extensions.insert(owner_revision);
        }

        audience_registry
            .register_publication_sources(&db, &extensions)
            .map_err(|error| {
                Error::BadRequest(format!(
                    "Search audience registry rejected a native publication source: {error}"
                ))
            })?;
        extensions.insert(
            rustok_search::public_ranked_search::in_process_public_ranked_search(
                db.clone(),
                audience_registry.clone(),
            ),
        );
        extensions.insert(audience_registry);
        super::search_product_catalog_pilot::configure(
            &runtime_ctx,
            registry,
            settings,
            &mut extensions,
        )?;

        #[cfg(all(feature = "mod-forum", feature = "mod-moderation"))]
        if registry.contains("forum") && registry.contains("moderation") {
            extensions.insert(
                crate::services::forum_moderation_report::ServerForumModerationReportPort::shared(
                    db.clone(),
                ),
            );
        }

        #[cfg(feature = "mod-flex")]
        if registry.contains("flex") {
            let event_bus =
                crate::services::event_bus::transactional_event_bus_from_context(&runtime_ctx);
            let owner = Arc::new(
                super::flex_schema_translation_owner::ServerFlexSchemaTranslationOwner::new(
                    db.clone(),
                    event_bus,
                ),
            );
            let progress = Arc::new(
                super::flex_schema_translation_progress_owner::ServerFlexSchemaTranslationProgressOwner::new(
                    db.clone(),
                ),
            );
            let provider = flex::FlexSchemaTranslationProgressTargetProvider::new(
                owner,
                progress.clone(),
                progress,
            );
            rustok_translation_targets::register_translation_target_provider(
                &mut extensions,
                provider,
            )
            .map_err(|error| {
                Error::Message(format!(
                    "Flex schema-copy translation target provider registration failed: {error}"
                ))
            })?;

            let event_bus =
                crate::services::event_bus::transactional_event_bus_from_context(&runtime_ctx);
            let standalone_owner = Arc::new(
                super::flex_standalone_translation_owner::ServerFlexStandaloneTranslationOwner::new(
                    db.clone(),
                    event_bus,
                ),
            );
            let standalone_changes =
                Arc::new(flex::FlexStandaloneTranslationChangeReader::new(db.clone()));
            let standalone_provider = flex::FlexStandaloneTranslationProgressTargetProvider::new(
                standalone_owner.clone(),
                standalone_owner,
                standalone_changes,
            )
            .map_err(|error| {
                Error::Message(format!(
                    "Flex standalone Translation provider composition failed: {error}"
                ))
            })?;
            let standalone_provider = flex::FlexStandaloneTranslationPolicyTargetProvider::new(
                standalone_provider,
                Arc::new(flex::FlexStandaloneFieldPolicyStore::new(db.clone())),
            );
            rustok_translation_targets::register_translation_target_provider(
                &mut extensions,
                standalone_provider,
            )
            .map_err(|error| {
                Error::Message(format!(
                    "Flex standalone Translation provider registration failed: {error}"
                ))
            })?;

            #[cfg(feature = "mod-taxonomy")]
            if registry.contains("taxonomy") {
                let event_bus =
                    crate::services::event_bus::transactional_event_bus_from_context(&runtime_ctx);
                let category_owner = extensions
                    .get::<rustok_taxonomy_ports::SharedTaxonomyCategoryRevisionPort<
                        sea_orm::DatabaseTransaction,
                    >>()
                    .cloned()
                    .ok_or_else(|| {
                        Error::Message(
                            "Selected Taxonomy Category revision participant unavailable".into(),
                        )
                    })?;
                let owner = Arc::new(
                    super::flex_attached_translation_owner::ServerFlexTaxonomyCategoryTranslationOwner::with_owner(
                        db.clone(), event_bus, category_owner.clone(),
                    ),
                );
                let progress = Arc::new(
                    super::flex_attached_translation_progress_owner::ServerFlexTaxonomyCategoryTranslationProgressOwner::with_owner(
                        db.clone(), category_owner,
                    ),
                );
                let changes = Arc::new(
                    flex::FlexAttachedTranslationChangeReader::new(
                        db.clone(),
                        rustok_taxonomy_ports::TAXONOMY_CATEGORY_ENTITY_TYPE,
                    )
                    .map_err(|error| {
                        Error::Message(format!(
                            "Flex attached Translation change reader composition failed: {error}"
                        ))
                    })?,
                );
                let provider = flex::FlexAttachedTranslationProgressTargetProvider::new(
                    owner,
                    progress,
                    changes,
                )
                .map_err(|error| {
                    Error::Message(format!(
                        "Flex taxonomy.category attached Translation provider composition failed: {error}"
                    ))
                })?;
                let provider = flex::FlexAttachedTranslationPolicyTargetProvider::new(
                    provider,
                    rustok_taxonomy_ports::TAXONOMY_CATEGORY_ENTITY_TYPE,
                    Arc::new(flex::FlexAttachedFieldPolicyStore::new(db.clone())),
                )
                .map_err(|error| {
                    Error::Message(format!(
                        "Flex taxonomy.category attached Translation policy composition failed: {error}"
                    ))
                })?;
                rustok_translation_targets::register_translation_target_provider(
                    &mut extensions,
                    provider,
                )
                .map_err(|error| {
                    Error::Message(format!(
                        "Flex taxonomy.category attached Translation provider registration failed: {error}"
                    ))
                })?;
            }
        }

        #[cfg(feature = "mod-alloy")]
        if registry.contains("alloy") {
            use super::alloy_translation_target::register_alloy_script_presentation_translation_target_provider;
            register_alloy_script_presentation_translation_target_provider(&mut extensions, db.clone())
                .map_err(|error| {
                    Error::Message(format!(
                        "Alloy Script presentation Translation target provider registration failed: {error}"
                    ))
                })?;
        }
        #[cfg(feature = "mod-translation")]
        if registry.contains("auth") {
            rustok_translation_targets::register_translation_target_provider(
                &mut extensions,
                super::oauth_app_translation_target::OAuthAppTranslationTargetProvider::new(
                    db.clone(),
                ),
            )
            .map_err(|error| {
                Error::Message(format!(
                    "OAuth application Translation target provider registration failed: {error}"
                ))
            })?;
        }

        rustok_index::materialize_postgres_index_query_runtime(&mut extensions, db.clone())
            .map_err(|error| {
                Error::Message(format!("Index query runtime composition failed: {error}"))
            })?;
        #[cfg(feature = "mod-product")]
        if let Some(port) =
            runtime_ctx.shared_get::<Arc<dyn rustok_product_ports::ProductVariantReplayPort>>()
        {
            extensions.insert(port);
        }
        #[cfg(feature = "mod-product")]
        if let Some(port) =
            runtime_ctx.shared_get::<Arc<dyn rustok_product_ports::ProductLocaleReplayPort>>()
        {
            extensions.insert(port);
        }
        super::index_replay_runtime_composition::materialize_index_replay_runtime(
            &mut extensions,
            db.clone(),
        )?;

        #[cfg(all(
            feature = "mod-notifications",
            feature = "mod-profiles",
            feature = "mod-social_graph"
        ))]
        if crate::services::notification_recipient_policy::social_graph_index_privacy_shadow_enabled()
            .map_err(Error::Message)?
        {
            if !registry.contains("notifications") || !registry.contains("profiles") {
                return Err(Error::Message(
                    "Notification privacy shadow requires selected Notifications and Profiles owners".into(),
                ));
            }
            rustok_telemetry::social_graph_index_privacy_shadow_metrics::ensure_registered()
                .map_err(|error| {
                    Error::Message(format!(
                        "Social Graph Index privacy shadow metrics registration failed: {error}"
                    ))
                })?;
            let index_runtime = extensions
                .get::<rustok_index::SharedIndexQueryRuntime>()
                .cloned()
                .ok_or_else(|| {
                    Error::Message(
                        "Index query runtime is required when Social Graph Index privacy shadow is enabled"
                            .to_string(),
                    )
                })?;
            let policy = crate::services::notification_recipient_policy::ServerNotificationRecipientPolicy::compose_with_index_shadow_runtime(
                db,
                &extensions,
                index_runtime,
            )?;
            extensions.insert(policy);
        }

        Ok(Arc::new(extensions))
    }

    #[cfg(all(
        test,
        feature = "mod-flex",
        feature = "mod-taxonomy",
        feature = "mod-blog",
        feature = "mod-media",
        feature = "mod-alloy",
        feature = "mod-translation"
    ))]
    mod host_translation_owner_selection_tests {
        use super::*;
        use std::collections::BTreeSet;

        #[tokio::test]
        async fn host_translation_adapters_follow_selected_owners_and_media_authority() {
            let settings = RustokSettings::default();
            let db = sea_orm::Database::connect("sqlite::memory:").await.unwrap();
            let directory = tempfile::tempdir().unwrap();
            let storage =
                rustok_storage::StorageRuntime::local(&rustok_storage::LocalStorageConfig {
                    base_dir: directory.path().display().to_string(),
                    base_url: "/media".into(),
                    fsync: false,
                })
                .unwrap();
            for (flex_selected, taxonomy_selected, other_selected, explicit_asset_owner) in [
                (false, false, false, false),
                (true, false, false, false),
                (false, true, false, false),
                (true, true, true, false),
                (true, true, true, true),
            ] {
                let mut registry = ModuleRegistry::new();
                if flex_selected {
                    registry = registry.register(flex::FlexModule);
                }
                if taxonomy_selected {
                    registry = registry.register(rustok_taxonomy::TaxonomyModule);
                }
                if other_selected {
                    registry = registry
                        .register(rustok_blog::BlogModule)
                        .register(rustok_media::MediaModule)
                        .register(alloy::AlloyModule)
                        .register(rustok_auth::AuthModule)
                        .register(rustok_modules::ModulesModule);
                }
                #[cfg(feature = "mod-reactions")]
                let registry = registry.register(rustok_reactions::ReactionsModule);
                #[cfg(feature = "mod-moderation")]
                let registry = registry.register(rustok_moderation::ModerationModule);
                let ctx = ServerRuntimeContext::new(db.clone(), settings.clone());
                ctx.shared_insert(storage.clone());
                if explicit_asset_owner {
                    ctx.shared_insert(rustok_media::MediaAssetPorts::new(Arc::new(
                        rustok_media::MediaService::new(db.clone(), storage.clone()),
                    )));
                }
                let extensions = build_shared_runtime_extensions_with_host_providers(
                    &registry,
                    &settings,
                    ctx.clone(),
                    crate::auth::test_auth_config("selected-host-translation-adapters".into()),
                )
                .expect("host composition must succeed");
                let descriptors =
                    rustok_translation_targets::translation_target_registry(&extensions)
                        .map(|registry| registry.descriptors())
                        .unwrap_or_default();
                let actual = descriptors
                    .iter()
                    .map(|descriptor| {
                        (
                            descriptor.owner_slug.as_str(),
                            descriptor.resource_kind.as_str(),
                        )
                    })
                    .collect::<BTreeSet<_>>();
                for (owner, kind, expected) in [
                    ("flex", "schema_copy", flex_selected),
                    ("flex", "standalone_localized_value", flex_selected),
                    (
                        "flex",
                        "attached_localized_value",
                        flex_selected && taxonomy_selected,
                    ),
                    ("taxonomy", "term", taxonomy_selected),
                    ("media", "asset", other_selected && !explicit_asset_owner),
                    ("alloy", "script_presentation", other_selected),
                    ("auth", "oauth_application_copy", other_selected),
                    ("modules", "static_settings", other_selected),
                ] {
                    assert_eq!(actual.contains(&(owner, kind)), expected, "{owner}/{kind}");
                }
                assert_eq!(
                    extensions.contains::<rustok_media::MediaPublicImageProvider>(),
                    other_selected
                );
                assert_eq!(
                    extensions.contains::<Arc<dyn rustok_blog::PublicCommentsSnapshotStore>>(),
                    other_selected
                );
                assert_eq!(
                    ctx.shared_contains::<Arc<dyn rustok_blog::PublicCommentsSnapshotStore>>(),
                    other_selected
                );
            }
        }
    }

    #[cfg(all(
        test,
        feature = "mod-navigation",
        feature = "mod-pages",
        feature = "mod-commerce",
        feature = "mod-marketplace_seller",
        feature = "mod-seo"
    ))]
    mod native_content_translation_selection_tests {
        use super::*;
        use std::collections::BTreeSet;

        #[tokio::test]
        async fn native_content_and_commerce_translation_providers_follow_owner_selection() {
            let settings = RustokSettings::default();
            let db = sea_orm::Database::connect("sqlite::memory:").await.unwrap();
            let bus = rustok_core::events::TransactionalEventBus::new(Arc::new(
                rustok_outbox::OutboxTransport::new(db.clone()),
            ));
            for selected in [false, true] {
                let registry = ModuleRegistry::new();
                let registry = if selected {
                    registry
                        .register(rustok_navigation::NavigationModule)
                        .register(rustok_pages::PagesModule)
                        .register(rustok_commerce::CommerceModule)
                        .register(rustok_marketplace_seller::MarketplaceSellerModule)
                        .register(rustok_seo::SeoModule)
                } else {
                    registry
                };
                #[cfg(feature = "mod-reactions")]
                let registry = registry.register(rustok_reactions::ReactionsModule);
                #[cfg(feature = "mod-moderation")]
                let registry = registry.register(rustok_moderation::ModerationModule);
                let runtime_ctx = ServerRuntimeContext::new(db.clone(), settings.clone());
                runtime_ctx.shared_insert(bus.clone());
                let extensions = build_shared_runtime_extensions_with_host_providers(
                    &registry,
                    &settings,
                    runtime_ctx,
                    crate::auth::test_auth_config("native-content-translation-selection".into()),
                )
                .expect("host composition must resolve exactly the selected factory declarations");
                let descriptors =
                    rustok_translation_targets::translation_target_registry(&extensions)
                        .map(|registry| registry.descriptors())
                        .unwrap_or_default();
                let actual = descriptors
                    .iter()
                    .filter_map(|descriptor| {
                        let owner = descriptor.owner_slug.as_str();
                        matches!(
                            owner,
                            "navigation" | "pages" | "commerce" | "marketplace_seller" | "seo"
                        )
                        .then_some((owner, descriptor.resource_kind.as_str()))
                    })
                    .collect::<BTreeSet<_>>();
                if selected {
                    assert_eq!(
                        actual,
                        BTreeSet::from([
                            ("navigation", "menu"),
                            ("pages", "page_metadata"),
                            ("commerce", "collection_copy"),
                            ("marketplace_seller", "seller_presentation"),
                            ("seo", "seo_copy"),
                        ])
                    );
                } else {
                    assert!(actual.is_empty());
                }
            }
        }
    }

    #[cfg(all(test, feature = "mod-product"))]
    mod product_translation_selection_tests {
        use super::*;
        use rustok_product::{ProductCatalogCommandRuntime, ProductCatalogReadRuntime};
        use std::collections::BTreeSet;

        #[tokio::test]
        async fn product_translation_requires_selected_embedded_read_and_command_owners() {
            let settings = RustokSettings::default();
            let db = sea_orm::Database::connect("sqlite::memory:").await.unwrap();
            let event_bus = rustok_core::events::TransactionalEventBus::new(Arc::new(
                rustok_outbox::OutboxTransport::new(db.clone()),
            ));
            let read = ProductCatalogReadRuntime::in_process(db.clone(), event_bus.clone());
            let command = ProductCatalogCommandRuntime::in_process(db.clone(), event_bus.clone());
            let expected = BTreeSet::from([
                "attribute",
                "attribute_schema",
                "attribute_value",
                "category_form",
                "category_seo",
                "image",
                "product",
                "variant",
                "variant_attribute_value",
            ]);
            // No explicit command, explicit embedded, external read only,
            // external command only, both external, or unselected Product.
            for (selected, remote_read, remote_command, explicit_command) in [
                (true, false, false, false),
                (true, false, false, true),
                (true, true, false, false),
                (true, false, true, true),
                (true, true, true, true),
                (false, false, false, true),
                (false, true, true, true),
            ] {
                // Channel is a Core owner and supplies the exact schema linked
                // by current Product Index. Product also depends on Taxonomy.
                // Vary only Product ownership; never invent a stand-in schema
                // or suppress Index registry validation in this host fixture.
                let registry = ModuleRegistry::new().register(rustok_channel::ChannelModule);
                let registry = if selected {
                    registry
                        .register(rustok_taxonomy::TaxonomyModule)
                        .register(rustok_product::ProductModule)
                } else {
                    registry
                };
                #[cfg(feature = "mod-reactions")]
                let registry = registry.register(rustok_reactions::ReactionsModule);
                #[cfg(feature = "mod-moderation")]
                let registry = registry.register(rustok_moderation::ModerationModule);
                let ctx = ServerRuntimeContext::new(db.clone(), settings.clone());
                ctx.shared_insert(event_bus.clone());
                if remote_read {
                    ctx.shared_insert(ProductCatalogReadRuntime::external(read.read_port()));
                }
                if explicit_command {
                    ctx.shared_insert(if remote_command {
                        ProductCatalogCommandRuntime::external(command.command_port())
                    } else {
                        command.clone()
                    });
                }
                let extensions = build_shared_runtime_extensions_with_host_providers(
                    &registry,
                    &settings,
                    ctx,
                    crate::auth::test_auth_config("product-translation-selection-test".into()),
                )
                .expect("host provider composition must succeed without duplicate targets");
                let descriptors =
                    rustok_translation_targets::translation_target_registry(&extensions)
                        .map(|targets| targets.descriptors())
                        .unwrap_or_default();
                let actual = descriptors
                    .iter()
                    .filter(|descriptor| descriptor.owner_slug.as_str() == "product")
                    .map(|descriptor| descriptor.resource_kind.as_str())
                    .collect::<BTreeSet<_>>();
                if selected && !remote_read && !remote_command {
                    assert_eq!(actual, expected);
                } else {
                    assert!(
                        actual.is_empty(),
                        "local Product translation targets leaked: {actual:?}"
                    );
                }
            }
        }
    }

    #[cfg(all(test, feature = "mod-blog", feature = "mod-comments"))]
    mod blog_comments_tests {
        use super::*;

        #[tokio::test]
        async fn blog_comments_public_package_receives_only_selected_local_owner() {
            let settings = RustokSettings::default();
            let db = sea_orm::Database::connect("sqlite::memory:").await.unwrap();
            for selected in [false, true] {
                let mut registry = ModuleRegistry::new().register(rustok_blog::BlogModule);
                if selected {
                    registry = registry.register(rustok_comments::CommentsModule);
                }
                let runtime = ServerRuntimeContext::new(db.clone(), settings.clone());
                let extensions = build_shared_runtime_extensions_with_host_providers(
                    &registry,
                    &settings,
                    runtime,
                    crate::auth::test_auth_config(
                        "test-secret-key-for-unit-tests-only-32bytes!".into(),
                    ),
                )
                .unwrap();
                // Native owner selection uses the compatibility re-export; Blog
                // now imports the independent package. The shared-value type ID
                // and actual selected Arc must remain identical across both.
                let owner = extensions
                    .get::<Arc<dyn rustok_comments::CommentsThreadPort>>()
                    .cloned();
                let host = extensions
                    .apply_to_host_runtime(rustok_api::HostRuntimeContext::new(db.clone()));
                let consumer = host.shared_get::<Arc<dyn rustok_blog::CommentsThreadPort>>();
                assert_eq!(owner.is_some(), selected);
                assert_eq!(consumer.is_some(), selected);
                if let (Some(owner), Some(consumer)) = (owner, consumer) {
                    assert!(Arc::ptr_eq(&owner, &consumer));
                }
            }
        }
    }

    #[cfg(test)]
    mod homepage_admin_provider_tests {
        use super::*;
        use rustok_channel_ports::ChannelHomepageAdminReadPort;

        #[tokio::test]
        async fn homepage_admin_provider_preserves_selected_and_withheld_bindings() {
            type Selected = Arc<dyn ChannelHomepageAdminReadPort>;
            type SelectedWrite = Arc<dyn rustok_channel_ports::ChannelHomepageAdminWritePort>;
            let settings = RustokSettings::default();
            let db = sea_orm::Database::connect("sqlite::memory:").await.unwrap();
            for (registered, explicit, withheld) in [
                (false, false, false),
                (true, false, false),
                (true, true, false),
                (true, true, true),
            ] {
                let registry = if registered {
                    ModuleRegistry::new().register(rustok_channel::ChannelModule)
                } else {
                    ModuleRegistry::new()
                };
                let runtime = ServerRuntimeContext::new(db.clone(), settings.clone());
                let supplied =
                    rustok_channel::ports::in_process_homepage_admin_read_port(db.clone());
                let supplied_write =
                    rustok_channel::homepage_commands::in_process_homepage_admin_write_port(
                        db.clone(),
                        None,
                    );
                if explicit {
                    runtime.shared_insert(supplied_write.clone());
                    runtime.shared_insert::<Option<SelectedWrite>>(
                        (!withheld).then(|| supplied_write.clone()),
                    );
                    // Even a retained bare value must not revive an explicitly withdrawn slot.
                    runtime.shared_insert(supplied.clone());
                    runtime
                        .shared_insert::<Option<Selected>>((!withheld).then(|| supplied.clone()));
                }
                let extensions = build_shared_runtime_extensions_with_host_providers(
                    &registry,
                    &settings,
                    runtime,
                    crate::auth::test_auth_config("homepage-admin-selection-test-fixture".into()),
                )
                .unwrap();
                let host = extensions
                    .apply_to_host_runtime(rustok_api::HostRuntimeContext::new(db.clone()));
                let actual = host.shared_get::<Option<Selected>>();
                let actual_write = host.shared_get::<Option<SelectedWrite>>();
                if registered {
                    let actual_write = actual_write
                        .expect("registered Channel publishes separate write selection slot");
                    assert_eq!(actual_write.is_some(), !withheld);
                    if explicit && !withheld {
                        assert!(Arc::ptr_eq(&actual_write.unwrap(), &supplied_write));
                    }
                } else {
                    assert!(actual_write.is_none());
                    assert!(host.shared_get::<SelectedWrite>().is_none());
                }

                if registered {
                    let actual =
                        actual.expect("registered Channel publishes explicit selection slot");
                    assert_eq!(actual.is_some(), !withheld);
                    if explicit && !withheld {
                        assert!(Arc::ptr_eq(&actual.unwrap(), &supplied));
                    }
                } else {
                    assert!(actual.is_none());
                    assert!(host.shared_get::<Selected>().is_none());
                }
            }
        }
    }

    #[cfg(all(test, feature = "mod-blog"))]
    mod blog_channel_tests {
        use super::*;
        use rustok_channel_ports::{ActiveChannelSelectionPort, ChannelWriteReferencePort};

        #[tokio::test]
        async fn blog_channel_provider_matches_selected_distribution() {
            let settings = RustokSettings::default();
            let db = sea_orm::Database::connect("sqlite::memory:").await.unwrap();
            for (blog, channel, explicit) in [
                (true, true, false),
                (true, true, true),
                (true, false, false),
                (false, true, false),
                (true, false, true),
                (false, true, true),
            ] {
                let mut registry = ModuleRegistry::new();
                if blog {
                    registry = registry.register(rustok_blog::BlogModule);
                }
                if channel {
                    registry = registry.register(rustok_channel::ChannelModule);
                }
                let runtime = ServerRuntimeContext::new(db.clone(), settings.clone());
                let supplied_read =
                    rustok_channel::ports::in_process_active_selection_port(db.clone());
                let supplied_write =
                    rustok_channel::ports::in_process_channel_write_reference_port();
                if explicit {
                    runtime.shared_insert(supplied_read.clone());
                    runtime.shared_insert(supplied_write.clone());
                }
                let result = build_shared_runtime_extensions_with_host_providers(
                    &registry,
                    &settings,
                    runtime,
                    crate::auth::test_auth_config(
                        "test-secret-key-for-unit-tests-only-32bytes!".into(),
                    ),
                );
                if explicit && !(blog && channel) {
                    assert!(
                        result
                            .err()
                            .unwrap()
                            .to_string()
                            .contains("Blog Channel write provider requires both selected owners")
                    );
                    continue;
                }
                let extensions = result.unwrap();
                let host = extensions
                    .apply_to_host_runtime(rustok_api::HostRuntimeContext::new(db.clone()));
                let reader = host.shared_get::<Arc<dyn ActiveChannelSelectionPort>>();
                let writer = host.shared_get::<Arc<
                    dyn ChannelWriteReferencePort<sea_orm::DatabaseTransaction, sea_orm::DbErr>,
                >>();
                assert_eq!(reader.is_some(), channel);
                assert_eq!(writer.is_some(), blog && channel);
                if explicit {
                    assert!(Arc::ptr_eq(reader.as_ref().unwrap(), &supplied_read));
                    assert!(Arc::ptr_eq(writer.as_ref().unwrap(), &supplied_write));
                }
            }
        }
    }

    #[cfg(test)]
    mod prepared_runtime_extensions_tests {
        use super::*;
        use rustok_core::{MigrationSource, RusToKModule};
        use std::sync::atomic::{AtomicUsize, Ordering};

        struct DeclarationGeneration(usize);

        struct CountingModule {
            registrations: Arc<AtomicUsize>,
            reject: bool,
        }

        impl MigrationSource for CountingModule {
            fn migrations(&self) -> Vec<Box<dyn sea_orm_migration::MigrationTrait>> {
                Vec::new()
            }
        }

        impl RusToKModule for CountingModule {
            fn slug(&self) -> &'static str {
                "prepared_generation_fixture"
            }
            fn name(&self) -> &'static str {
                "Prepared generation fixture"
            }
            fn description(&self) -> &'static str {
                "Tracks actual owner declaration registration"
            }
            fn version(&self) -> &'static str {
                "0.0.1"
            }
            fn register_runtime_extensions(
                &self,
                extensions: &mut ModuleRuntimeExtensions,
            ) -> rustok_core::Result<()> {
                let generation = self.registrations.fetch_add(1, Ordering::SeqCst) + 1;
                if self.reject {
                    return Err(rustok_core::Error::Validation(
                        "rejected declaration".into(),
                    ));
                }
                extensions.insert(DeclarationGeneration(generation));
                Ok(())
            }
        }

        #[tokio::test]
        async fn prepared_runtime_declarations_materialize_once_from_same_selection() {
            let registrations = Arc::new(AtomicUsize::new(0));
            let registry = ModuleRegistry::new()
                .register(rustok_search::SearchModule)
                .register(CountingModule {
                    registrations: registrations.clone(),
                    reject: false,
                });
            #[cfg(feature = "mod-reactions")]
            let registry = registry.register(rustok_reactions::ReactionsModule);
            #[cfg(feature = "mod-moderation")]
            let registry = registry.register(rustok_moderation::ModerationModule);

            let prepared = prepare_module_runtime_extensions(&registry).unwrap();
            assert_eq!(registrations.load(Ordering::SeqCst), 1);
            assert!(std::ptr::eq(
                prepared
                    .registry()
                    .get("prepared_generation_fixture")
                    .unwrap(),
                registry.get("prepared_generation_fixture").unwrap(),
            ));

            // Create a new selection after preparation. The consumed generation
            // must retain its original owner snapshot, not rebuild from this one.
            let changed = registry.clone().register(rustok_index::IndexModule);
            assert!(changed.contains("index"));
            assert!(!prepared.registry().contains("index"));
            let db = sea_orm::Database::connect("sqlite::memory:").await.unwrap();
            let settings = RustokSettings::default();
            let ctx = ServerRuntimeContext::new(db, settings.clone());
            let writer = crate::services::event_bus::transactional_event_bus_from_context(&ctx);
            ctx.shared_insert(writer);
            let extensions = materialize_prepared_runtime_extensions_with_host_providers(
                prepared,
                &settings,
                ctx,
                crate::auth::test_auth_config(
                    "test-secret-key-for-unit-tests-only-32bytes!".into(),
                ),
            )
            .unwrap();
            assert_eq!(registrations.load(Ordering::SeqCst), 1);
            assert_eq!(extensions.get::<DeclarationGeneration>().unwrap().0, 1);
            assert!(extensions.contains::<rustok_search::SearchAudienceRegistry>());
        }

        #[test]
        fn rejected_owner_declaration_fails_pure_preparation() {
            let registrations = Arc::new(AtomicUsize::new(0));
            let registry = ModuleRegistry::new().register(CountingModule {
                registrations: registrations.clone(),
                reject: true,
            });
            let error = prepare_module_runtime_extensions(&registry)
                .err()
                .expect("invalid owner declaration must reject preparation");
            assert_eq!(registrations.load(Ordering::SeqCst), 1);
            assert!(error.to_string().contains("prepared_generation_fixture"));
            assert!(error.to_string().contains("rejected declaration"));
        }
    }

    #[cfg(test)]
    mod search_corpus_tests {
        use super::*;
        #[cfg(feature = "mod-content")]
        use rustok_search::SearchAudienceClass;
        use rustok_search::SearchAudienceRegistry;

        async fn compose(registry: &ModuleRegistry) -> Arc<ModuleRuntimeExtensions> {
            let registry = registry.clone();
            #[cfg(feature = "mod-reactions")]
            let registry = registry.register(rustok_reactions::ReactionsModule);
            #[cfg(feature = "mod-moderation")]
            let registry = registry.register(rustok_moderation::ModerationModule);
            let db = sea_orm::Database::connect("sqlite::memory:").await.unwrap();
            let settings = RustokSettings::default();
            let runtime = ServerRuntimeContext::new(db, settings.clone());
            build_shared_runtime_extensions_with_host_providers(
                &registry,
                &settings,
                runtime,
                crate::auth::test_auth_config(
                    "test-secret-key-for-unit-tests-only-32bytes!".into(),
                ),
            )
            .unwrap()
        }

        #[tokio::test]
        async fn unselected_owners_do_not_declare_search_corpus() {
            let registry = ModuleRegistry::new().register(rustok_search::SearchModule);
            let extensions = compose(&registry).await;
            let audience = extensions.get::<SearchAudienceRegistry>().unwrap();
            assert!(audience.declared_source_modules().is_empty());
        }

        #[cfg(feature = "mod-content")]
        #[tokio::test]
        async fn selected_content_contributes_its_own_search_corpus() {
            let registry = ModuleRegistry::new()
                .register(rustok_search::SearchModule)
                .register(rustok_content::ContentModule);
            let extensions = compose(&registry).await;
            let audience = extensions.get::<SearchAudienceRegistry>().unwrap();
            assert_eq!(
                audience.audience_class("content"),
                Some(SearchAudienceClass::Public)
            );
            for source in rustok_content::CONTENT_NODE_KINDS {
                assert_eq!(
                    audience.audience_class(source),
                    Some(SearchAudienceClass::Public)
                );
            }
            for source in ["blog", "forum", "commerce", "docs", "pages", "unknown"] {
                assert_eq!(audience.audience_class(source), None);
            }
        }
    }

    #[cfg(all(test, feature = "mod-social_graph"))]
    mod tests {
        use rustok_core::{ModuleRegistry, ModuleRuntimeExtensions};
        use rustok_index::{
            IndexModule, SharedIndexMutationEventRegistry, SharedIndexQueryRuntime,
            SharedIndexReplayRuntime, SharedIndexSchemaRegistry,
        };
        use sea_orm::Database;

        use super::build_shared_runtime_extensions_with_host_providers;
        use crate::common::settings::RustokSettings;
        use crate::services::server_runtime_context::ServerRuntimeContext;

        #[tokio::test]
        async fn host_materializes_social_graph_index_query_replay_and_event_runtimes() {
            let registry = ModuleRegistry::new()
                .register(IndexModule)
                .register(rustok_social_graph::SocialGraphModule);
            #[cfg(feature = "mod-reactions")]
            let registry = registry.register(rustok_reactions::ReactionsModule);
            #[cfg(feature = "mod-moderation")]
            let registry = registry.register(rustok_moderation::ModerationModule);
            let settings = RustokSettings::default();
            let db = Database::connect("sqlite::memory:")
                .await
                .expect("in-memory sqlite should connect");
            let runtime_ctx = ServerRuntimeContext::new(db.clone(), settings.clone());

            let extensions = build_shared_runtime_extensions_with_host_providers(
                &registry,
                &settings,
                runtime_ctx,
                crate::auth::test_auth_config(
                    "test-secret-key-for-unit-tests-only-32bytes!".to_string(),
                ),
            )
            .expect("host Index runtime should compose");

            assert!(extensions.contains::<SharedIndexSchemaRegistry>());
            assert!(extensions.contains::<SharedIndexQueryRuntime>());
            assert!(extensions.contains::<SharedIndexReplayRuntime>());
            let event_registry = extensions
                .get::<SharedIndexMutationEventRegistry>()
                .expect("Social Graph event registry should be materialized");
            assert!(
                event_registry
                    .get(
                        rustok_social_graph::index_source::SOCIAL_GRAPH_RELATION_INDEX_EVENT_DOMAIN
                    )
                    .is_some()
            );
            #[cfg(feature = "mod-forum")]
            assert!(
                !extensions.contains::<rustok_search::SharedStorefrontSearchCategoryScopePort>()
            );
            #[cfg(feature = "mod-forum")]
            assert!(
                !extensions
                    .contains::<rustok_search::SharedForumProjectionOwnerRevisionSourcePort>()
            );
            let audience_registry = extensions
                .get::<rustok_search::SearchAudienceRegistry>()
                .expect("Search audience registry should be composed");
            // This composition selected only Index and Social Graph (plus
            // optional Reactions/Moderation), not any Search publication owner.
            for source in [
                "blog", "forum", "post", "content", "commerce", "docs", "pages",
            ] {
                assert_eq!(audience_registry.audience_class(source), None);
            }
            #[cfg(all(feature = "mod-notifications", feature = "mod-profiles"))]
            assert!(
                !extensions.contains::<rustok_notifications::NotificationRecipientPolicyRuntime>()
            );
            let host = extensions.apply_to_host_runtime(rustok_api::HostRuntimeContext::new(db));
            assert!(host.shared_get::<SharedIndexQueryRuntime>().is_some());
            assert!(host.shared_get::<SharedIndexReplayRuntime>().is_some());
            assert!(
                host.shared_get::<SharedIndexMutationEventRegistry>()
                    .is_some()
            );
            #[cfg(feature = "mod-forum")]
            assert!(
                host.shared_get::<rustok_search::SharedStorefrontSearchCategoryScopePort>()
                    .is_none()
            );
            #[cfg(feature = "mod-forum")]
            assert!(
                host.shared_get::<rustok_search::SharedForumProjectionOwnerRevisionSourcePort>()
                    .is_none()
            );
            assert!(
                host.shared_get::<rustok_search::SearchAudienceRegistry>()
                    .is_some(),
                "host runtime must expose the Search audience registry"
            );
        }

        #[test]
        fn facade_keeps_module_extensions_type_visible() {
            fn accepts(_: &ModuleRuntimeExtensions) {}
            let extensions = ModuleRuntimeExtensions::default();
            accepts(&extensions);
        }
    }
}
pub mod module_artifact_maintenance;
pub mod module_lifecycle;
pub mod module_rollout_promotion_settings;
pub mod module_transition_watchdog;
#[cfg(feature = "mod-notifications")]
pub mod notification_candidate_worker;
#[cfg(feature = "mod-notifications")]
pub mod notification_fanout_worker;
#[cfg(feature = "mod-notifications")]
pub mod notification_outbox_intake_worker;
#[cfg(all(feature = "mod-notifications", feature = "mod-profiles"))]
pub mod notification_recipient_policy;
pub mod oauth_admin_guard;
pub mod oauth_app;
#[cfg(feature = "mod-translation")]
pub mod oauth_app_translation;
#[cfg(feature = "mod-translation")]
pub mod oauth_app_translation_target;
pub mod oauth_consent_service;
pub mod oauth_token_service;
#[cfg(feature = "mod-pages")]
pub mod pages_cache_invalidation;
#[cfg(feature = "mod-commerce")]
pub mod paid_order_label_worker;
#[cfg(feature = "mod-payment")]
pub mod payment_provider_event_worker;
#[cfg(feature = "mod-payment")]
pub mod payment_provider_runtime;
pub mod platform_build_access;
pub mod platform_composition;
pub mod product_catalog_deployment;
#[cfg(feature = "mod-product")]
pub mod product_index_refresh_worker;
#[cfg(all(feature = "mod-product", feature = "mod-media"))]
pub mod product_media_reference;
#[cfg(feature = "mod-product")]
pub mod product_media_release_worker;
pub mod profile_media_public_image_deployment;
pub mod profile_media_public_image_runtime;

pub mod event_transport_factory;
pub mod order_field_service;
pub mod outbox_retention_worker;
pub mod product_field_service;
pub mod rbac_authoritative;
pub mod rbac_cache_invalidation;
pub mod rbac_committed_mutations;
pub mod rbac_consistency;
pub mod rbac_invalidation_generation;
pub mod rbac_module_availability;
mod rbac_native_permission;
pub mod rbac_persistence;
pub mod rbac_repair;
pub mod rbac_request_scope;
pub mod rbac_runtime;
pub mod rbac_service;
pub(crate) mod read_snapshot;
pub mod redis_runtime;
pub mod registry_governance;
pub mod registry_principal;
pub mod registry_remote_runner;
pub mod registry_remote_transitions;
pub mod runtime_guardrails;
mod search_product_catalog_pilot;
pub mod search_product_channel_reconciliation;
#[cfg(feature = "mod-seo")]
pub mod seo_redirect_cache_reconciliation;
pub mod server_bootstrap;
pub mod server_runtime_context;
pub mod settings_service;
#[cfg(feature = "mod-social_graph")]
pub mod social_graph_index_poison_observer;
#[cfg(feature = "mod-social_graph")]
pub mod social_graph_index_position_observer;
#[cfg(feature = "mod-social_graph")]
pub mod social_graph_index_worker;
pub mod static_module_registry;
pub(crate) mod static_module_settings_admin;
pub mod stop_handle;
pub mod storage_health_probe;
pub mod tenant_cache_generation;
pub mod tenant_cache_generation_status;
pub mod tenant_generation_delivery_gate;
pub mod tenant_locale_generation;
pub mod topic_field_service;
pub mod user_admin_guard;
pub(crate) mod user_directory;
pub mod user_field_service;
mod worker_service_context;
#[cfg(test)]
pub(crate) use worker_service_context::worker_service_context_fixture;
#[cfg(feature = "mod-pricing")]
mod pricing_index_sweep;

pub mod field_definition_cache;
pub mod field_definition_event;
pub mod field_definition_registry_bootstrap;
#[cfg(all(feature = "mod-flex", feature = "mod-taxonomy"))]
pub mod flex_attached_translation_owner;
#[cfg(all(feature = "mod-flex", feature = "mod-taxonomy"))]
pub mod flex_attached_translation_progress_owner;
pub mod flex_attached_values;
#[cfg(feature = "mod-flex")]
mod flex_registered_donor;
#[cfg(feature = "mod-flex")]
pub mod flex_schema_translation_owner;
#[cfg(feature = "mod-flex")]
pub mod flex_schema_translation_progress_owner;
#[cfg(feature = "mod-flex")]
pub mod flex_standalone_service;
#[cfg(feature = "mod-flex")]
pub mod flex_standalone_translation_owner;
mod historical_field_service;
