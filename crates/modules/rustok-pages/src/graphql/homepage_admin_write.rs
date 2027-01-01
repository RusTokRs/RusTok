//! Selected Channel homepage command consumer. No local owner fallback.
use async_graphql::{Context, FieldError, Result};
use rustok_api::{
    PortContext, PortError, PortErrorKind,
    graphql::{GraphQLError, GraphqlRuntimeInputs},
};
use rustok_channel_ports::{
    CHANNEL_HOMEPAGE_ADMIN_WRITE_CLAIM, ChannelHomepageAdminWritePort, ChannelHomepageCommand,
    ChannelHomepageCommandAdmission, ChannelHomepageCommandResult,
    validate_homepage_admin_write_context,
};
use std::{sync::Arc, time::Duration};
use uuid::Uuid;

type HomepageWrite = Arc<dyn ChannelHomepageAdminWritePort>;

fn unavailable() -> FieldError {
    <FieldError as GraphQLError>::internal_error(
        "Channel homepage command outcome is unavailable; retry the same operation",
    )
}
fn port_error(error: PortError) -> FieldError {
    match error.kind {
        PortErrorKind::NotFound => {
            <FieldError as GraphQLError>::not_found("Active channel or target not found")
        }
        PortErrorKind::Forbidden => <FieldError as GraphQLError>::permission_denied(
            "Homepage assignments require pages:manage",
        ),
        PortErrorKind::Validation => {
            <FieldError as GraphQLError>::bad_user_input("This homepage assignment is not allowed")
        }
        PortErrorKind::Conflict if !error.retryable => {
            <FieldError as GraphQLError>::bad_user_input(
                "Homepage assignments changed or operation identity conflicts. Reload before saving.",
            )
        }
        _ => unavailable(),
    }
}

pub(super) struct SelectedHomepageCommand {
    context: PortContext,
    tenant: Uuid,
    provider: HomepageWrite,
}

impl SelectedHomepageCommand {
    pub fn from_context(ctx: &Context<'_>, key: Option<Uuid>) -> Result<Self> {
        // Existing callers without a key retain one-shot behavior. Updated
        // clients supply a durable UUID and reuse it after an unknown outcome.
        if key.is_some_and(|id| id.is_nil()) {
            return Err(<FieldError as GraphQLError>::bad_user_input(
                "Invalid homepage operation identity",
            ));
        }
        let mut context = super::homepage_admin_read::admitted_context(ctx)?;
        context.claims = vec![CHANNEL_HOMEPAGE_ADMIN_WRITE_CLAIM.into()];
        context = context.with_idempotency_key(key.unwrap_or_else(Uuid::new_v4).to_string());
        let tenant = validate_homepage_admin_write_context(&context).map_err(port_error)?;
        let host = ctx
            .data_opt::<GraphqlRuntimeInputs>()
            .map(GraphqlRuntimeInputs::host);
        let provider = host
            .and_then(|host| {
                host.shared_get::<Option<HomepageWrite>>()
                    .unwrap_or_else(|| host.shared_get::<HomepageWrite>())
            })
            .ok_or_else(unavailable)?;
        Ok(Self {
            context,
            tenant,
            provider,
        })
    }

    pub async fn observe(
        &self,
        command: &ChannelHomepageCommand,
    ) -> Result<Option<ChannelHomepageCommandResult>> {
        command.validate().map_err(port_error)?;
        let response = tokio::time::timeout(
            Duration::from_millis(self.context.deadline_ms.unwrap_or_default()),
            self.provider
                .observe_homepage_command(self.context.clone(), command.clone()),
        )
        .await
        .map_err(|_| unavailable())?
        .map_err(port_error)?;
        if let Some(result) = &response {
            result.validate(self.tenant, command).map_err(port_error)?;
        }
        Ok(response)
    }

    pub async fn execute(
        &self,
        command: &ChannelHomepageCommand,
        admission: ChannelHomepageCommandAdmission,
    ) -> Result<ChannelHomepageCommandResult> {
        admission.validate(command).map_err(port_error)?;
        let result = tokio::time::timeout(
            Duration::from_millis(self.context.deadline_ms.unwrap_or_default()),
            self.provider.execute_homepage_command(
                self.context.clone(),
                command.clone(),
                admission,
            ),
        )
        .await
        .map_err(|_| unavailable())?
        .map_err(port_error)?;
        result.validate(self.tenant, command).map_err(port_error)?;
        Ok(result)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use async_graphql::{EmptySubscription, Schema, value};
    use rustok_api::{
        AuthContext, HostRuntimeContext, ModuleEffectivePolicyDecisionView,
        ModuleEffectivePolicySelectionSource, ModuleEffectivePolicyView, Permission, TenantContext,
        module_policy::{
            ModuleEffectivePolicyReader, ModuleEffectivePolicyReaderError,
            SharedModuleEffectivePolicyReader,
        },
    };
    use rustok_channel_ports::{
        ChannelHomepageAssignmentRow, ChannelHomepageWorkspaceReadRequest,
        ChannelHomepageWorkspaceSnapshot,
    };
    use std::sync::atomic::{AtomicUsize, Ordering};

    struct Policy(Uuid);
    #[async_trait::async_trait]
    impl ModuleEffectivePolicyReader for Policy {
        async fn resolve(
            &self,
            tenant: Uuid,
        ) -> std::result::Result<ModuleEffectivePolicyView, ModuleEffectivePolicyReaderError>
        {
            assert_eq!(tenant, self.0);
            Ok(ModuleEffectivePolicyView {
                policy_revision: "fixture".into(),
                decisions: vec![ModuleEffectivePolicyDecisionView {
                    module_slug: "pages".into(),
                    enabled: true,
                    selection_source: ModuleEffectivePolicySelectionSource::TenantOverride,
                    policy_revision: "fixture".into(),
                    denial_reasons: vec![],
                }],
            })
        }
    }

    struct HistoricalOwner {
        tenant: Uuid,
        user: Uuid,
        key: Uuid,
        expected: ChannelHomepageCommand,
        result: ChannelHomepageCommandResult,
        observations: AtomicUsize,
    }
    #[async_trait::async_trait]
    impl ChannelHomepageAdminWritePort for HistoricalOwner {
        async fn observe_homepage_command(
            &self,
            context: PortContext,
            command: ChannelHomepageCommand,
        ) -> std::result::Result<Option<ChannelHomepageCommandResult>, PortError> {
            assert_eq!(context.tenant_id, self.tenant.to_string());
            assert_eq!(context.actor.id, self.user.to_string());
            assert_eq!(context.idempotency_key, Some(self.key.to_string()));
            assert_eq!(context.claims, [CHANNEL_HOMEPAGE_ADMIN_WRITE_CLAIM]);
            assert_eq!(command, self.expected);
            self.observations.fetch_add(1, Ordering::SeqCst);
            Ok(Some(self.result.clone()))
        }
        async fn execute_homepage_command(
            &self,
            _: PortContext,
            _: ChannelHomepageCommand,
            _: ChannelHomepageCommandAdmission,
        ) -> std::result::Result<ChannelHomepageCommandResult, PortError> {
            panic!("historical result must not re-execute")
        }
    }

    #[tokio::test]
    async fn homepage_assignment_replay_precedes_live_publication_and_locale_admission() {
        let db = sea_orm::Database::connect("sqlite::memory:").await.unwrap();
        let (tenant, user, channel, key, page) = (
            Uuid::new_v4(),
            Uuid::new_v4(),
            Uuid::new_v4(),
            Uuid::new_v4(),
            Uuid::new_v4(),
        );
        let owner = Arc::new(HistoricalOwner {
            tenant,
            user,
            key,
            expected: ChannelHomepageCommand::Assign {
                channel_id: channel,
                target_id: None,
                expected_revision: 4,
                locale: "en".into(),
                section: "site".into(),
                page_id: Some(page),
            },
            result: ChannelHomepageCommandResult::Assign {
                scope: ChannelHomepageWorkspaceReadRequest {
                    channel_id: channel,
                    target_id: None,
                    locales: vec!["en".into()],
                    sections: vec!["site".into()],
                },
                snapshot: ChannelHomepageWorkspaceSnapshot {
                    tenant_id: tenant,
                    channel_id: channel,
                    target_id: None,
                    revision: 5,
                    assignments: vec![ChannelHomepageAssignmentRow {
                        locale: "en".into(),
                        section: "site".into(),
                        page_id: Some(page),
                        inherited_page_id: None,
                    }],
                },
            },
            observations: AtomicUsize::new(0),
        });
        let provider: HomepageWrite = owner.clone();
        let host = HostRuntimeContext::new(db.clone())
            .with_shared_value(Some(provider))
            .with_shared_value(SharedModuleEffectivePolicyReader(Arc::new(Policy(tenant))));
        let schema = Schema::build(
            super::super::homepage_assignments::HomepageAssignmentsQuery,
            super::super::homepage_assignments::HomepageAssignmentsMutation,
            EmptySubscription,
        )
        .data(db)
        .data(GraphqlRuntimeInputs::new(host))
        .data(AuthContext {
            user_id: user,
            session_id: Uuid::new_v4(),
            tenant_id: tenant,
            permissions: vec![Permission::PAGES_MANAGE],
            client_id: None,
            scopes: vec![],
            grant_type: "direct".into(),
        })
        .data(TenantContext {
            id: tenant,
            name: "Tenant".into(),
            slug: "tenant".into(),
            domain: None,
            settings: serde_json::Value::Null,
            default_locale: "en".into(),
            is_active: true,
        })
        .finish();
        // There are no Channel tables, published Pages artifacts or selected
        // locale provider. A completed exact receipt must remain authoritative.
        let response = schema.execute(format!(r#"mutation {{ setPagesHomepageAssignment(input: {{ idempotencyKey: "{key}", channelId: "{channel}", expectedRevision: 4, locale: "en", section: "site", pageId: "{page}" }}) {{ revision assignments {{ pageId }} }} }}"#)).await;
        assert!(response.errors.is_empty(), "{:?}", response.errors);
        assert_eq!(
            response.data,
            value!({"setPagesHomepageAssignment": {"revision": 5, "assignments": [{"pageId": page.to_string()}]}})
        );
        assert_eq!(owner.observations.load(Ordering::SeqCst), 1);
    }

    struct FreshOwner {
        tenant: Uuid,
        channel: Uuid,
        calls: AtomicUsize,
    }
    #[async_trait::async_trait]
    impl rustok_channel_ports::ActiveChannelSelectionPort for FreshOwner {
        async fn resolve_active_selection(
            &self,
            context: PortContext,
            selector: rustok_channel_ports::ChannelSelection,
        ) -> std::result::Result<rustok_channel_ports::ActiveChannelSelection, PortError> {
            assert_eq!(context.tenant_id, self.tenant.to_string());
            assert_eq!(
                selector,
                rustok_channel_ports::ChannelSelection::Id(self.channel)
            );
            Ok(rustok_channel_ports::ActiveChannelSelection {
                tenant_id: self.tenant,
                id: self.channel,
                slug: "web".into(),
            })
        }
    }
    #[async_trait::async_trait]
    impl rustok_channel_ports::ChannelLocalePolicyPort for FreshOwner {
        async fn read_locale_policy(
            &self,
            context: PortContext,
            channel_id: Uuid,
        ) -> std::result::Result<rustok_channel_ports::ChannelLocaleProjection, PortError> {
            assert_eq!(context.tenant_id, self.tenant.to_string());
            assert_eq!(channel_id, self.channel);
            Ok(rustok_channel_ports::ChannelLocaleProjection {
                tenant_id: self.tenant,
                channel_id,
                slug: "web".into(),
                is_active: true,
                configuration: rustok_channel_ports::ChannelLocaleConfiguration {
                    revision: 1,
                    policy: rustok_channel_ports::ChannelLocalePolicy::single(
                        rustok_api::RuntimeLocale::new("en").unwrap(),
                    ),
                },
            })
        }
        async fn replace_publication_locale_policy(
            &self,
            _: PortContext,
            _: Uuid,
            _: rustok_channel_ports::ReplaceChannelLocalePolicy,
        ) -> std::result::Result<rustok_channel_ports::ChannelLocaleProjection, PortError> {
            panic!("read-only fixture")
        }
    }
    #[async_trait::async_trait]
    impl rustok_api::StaticModuleSettingsReader for FreshOwner {
        async fn settings(
            &self,
            tenant: Uuid,
            slug: &str,
        ) -> std::result::Result<Option<rustok_api::StaticModuleSettingsSnapshot>, PortError>
        {
            assert_eq!(tenant, self.tenant);
            assert_eq!(slug, "channel");
            Ok(None)
        }
    }
    #[async_trait::async_trait]
    impl ChannelHomepageAdminWritePort for FreshOwner {
        async fn observe_homepage_command(
            &self,
            _: PortContext,
            _: ChannelHomepageCommand,
        ) -> std::result::Result<Option<ChannelHomepageCommandResult>, PortError> {
            Ok(None)
        }
        async fn execute_homepage_command(
            &self,
            context: PortContext,
            command: ChannelHomepageCommand,
            admission: ChannelHomepageCommandAdmission,
        ) -> std::result::Result<ChannelHomepageCommandResult, PortError> {
            assert_eq!(context.claims, [CHANNEL_HOMEPAGE_ADMIN_WRITE_CLAIM]);
            assert!(
                context
                    .idempotency_key
                    .as_ref()
                    .is_some_and(|key| key.parse::<Uuid>().is_ok())
            );
            assert_eq!(command.scope().0, self.channel);
            admission.validate(&command)?;
            self.calls.fetch_add(1, Ordering::SeqCst);
            match (command, admission) {
                (
                    ChannelHomepageCommand::Assign {
                        channel_id,
                        target_id,
                        expected_revision,
                        page_id,
                        ..
                    },
                    ChannelHomepageCommandAdmission::Assign {
                        locale_policy_revision,
                        locales,
                        sections,
                    },
                ) => {
                    assert_eq!(locale_policy_revision, 1);
                    assert_eq!(locales, ["en"]);
                    assert_eq!(sections, ["site"]);
                    assert!(page_id.is_none());
                    let scope = ChannelHomepageWorkspaceReadRequest {
                        channel_id,
                        target_id,
                        locales,
                        sections,
                    };
                    Ok(ChannelHomepageCommandResult::Assign {
                        scope,
                        snapshot: ChannelHomepageWorkspaceSnapshot {
                            tenant_id: self.tenant,
                            channel_id,
                            target_id,
                            revision: expected_revision + 1,
                            assignments: vec![ChannelHomepageAssignmentRow {
                                locale: "en".into(),
                                section: "site".into(),
                                page_id,
                                inherited_page_id: None,
                            }],
                        },
                    })
                }
                (
                    ChannelHomepageCommand::WebRouting {
                        channel_id,
                        target_id,
                        expected_revision,
                        hide_locale_prefix,
                        ..
                    },
                    ChannelHomepageCommandAdmission::WebRouting {
                        locale_policy_revision,
                        locales,
                        can_edit_shop_urls,
                        ..
                    },
                ) => {
                    assert_eq!(locales, ["en"]);
                    assert_eq!(locale_policy_revision, 1);
                    assert!(!can_edit_shop_urls);
                    let scope = rustok_channel_ports::ChannelHomepageWebWorkspaceReadRequest {
                        channel_id,
                        target_id,
                        locales,
                    };
                    let snapshot = rustok_channel_ports::ChannelHomepageWebWorkspaceSnapshot {
                        tenant_id: self.tenant,
                        channel_id,
                        target_id,
                        revision: expected_revision + 1,
                        hide_locale_prefix,
                        inherited_hide_locale_prefix: None,
                        routes: vec![rustok_channel_ports::ChannelHomepageWebRoute {
                            locale: "en".into(),
                            explicit_shop_segment: None,
                            inherited_shop_segment: "shop".into(),
                            explicit_blog_segment: None,
                            effective_blog_segment: "blog".into(),
                            explicit_forum_segment: None,
                            effective_forum_segment: "forum".into(),
                        }],
                    };
                    Ok(ChannelHomepageCommandResult::WebRouting {
                        scope,
                        snapshot,
                        shop_edit_admitted: can_edit_shop_urls,
                    })
                }
                _ => panic!("unexpected command admission"),
            }
        }
    }

    #[tokio::test]
    async fn both_fresh_homepage_mutations_execute_selected_provider_without_channel_storage() {
        let db = sea_orm::Database::connect("sqlite::memory:").await.unwrap();
        let (tenant, user, channel, assign_key, web_key) = (
            Uuid::new_v4(),
            Uuid::new_v4(),
            Uuid::new_v4(),
            Uuid::new_v4(),
            Uuid::new_v4(),
        );
        let owner = Arc::new(FreshOwner {
            tenant,
            channel,
            calls: AtomicUsize::new(0),
        });
        let write: HomepageWrite = owner.clone();
        let active: Arc<dyn rustok_channel_ports::ActiveChannelSelectionPort> = owner.clone();
        let locale: rustok_channel_ports::SharedChannelLocalePolicyPort = owner.clone();
        let host = HostRuntimeContext::new(db.clone())
            .with_shared_value(Some(write))
            .with_shared_value(active)
            .with_shared_value(locale)
            .with_shared_value(rustok_api::SharedStaticModuleSettingsReader(owner.clone()))
            .with_shared_value(SharedModuleEffectivePolicyReader(Arc::new(Policy(tenant))));
        let schema = Schema::build(
            super::super::homepage_assignments::HomepageAssignmentsQuery,
            super::super::homepage_assignments::HomepageAssignmentsMutation,
            EmptySubscription,
        )
        .data(db)
        .data(GraphqlRuntimeInputs::new(host))
        .data(AuthContext {
            user_id: user,
            session_id: Uuid::new_v4(),
            tenant_id: tenant,
            permissions: vec![Permission::PAGES_MANAGE, Permission::SETTINGS_MANAGE],
            client_id: None,
            scopes: vec![],
            grant_type: "direct".into(),
        })
        .data(TenantContext {
            id: tenant,
            name: "Tenant".into(),
            slug: "tenant".into(),
            domain: None,
            settings: serde_json::Value::Null,
            default_locale: "en".into(),
            is_active: true,
        })
        .finish();
        let response = schema.execute(format!(r#"mutation {{ setPagesHomepageAssignment(input: {{ idempotencyKey: "{assign_key}", channelId: "{channel}", expectedRevision: 0, locale: "en", section: "site" }}) {{ revision }} setPagesHomepageWebRouting(input: {{ idempotencyKey: "{web_key}", channelId: "{channel}", expectedRevision: 1, locale: "en", hideLocalePrefix: false }}) {{ revision hideLocalePrefix }} }}"#)).await;
        assert!(response.errors.is_empty(), "{:?}", response.errors);
        assert_eq!(
            response.data,
            value!({"setPagesHomepageAssignment": {"revision": 1}, "setPagesHomepageWebRouting": {"revision": 2, "hideLocalePrefix": false}})
        );
        assert_eq!(owner.calls.load(Ordering::SeqCst), 2);
    }
}
