//! Pages consumer of selected Channel homepage administration projections.
use std::{sync::Arc, time::Duration};

use async_graphql::{Context, FieldError, Result};
use rustok_api::{
    AuthContext, AuthPrincipalKind, HostRuntimeContext, Permission, PortActor, PortContext,
    PortError, PortErrorKind, RequestContext, RuntimeLocale, TenantContext,
    graphql::{GraphQLError, GraphqlRuntimeInputs},
    has_any_effective_permission,
};
use rustok_channel_ports::{
    CHANNEL_HOMEPAGE_ADMIN_READ_CLAIM, ChannelHomepageAdminReadPort, ChannelHomepageDirectory,
    ChannelHomepageWebWorkspaceReadRequest, ChannelHomepageWebWorkspaceSnapshot,
    ChannelHomepageWorkspaceReadRequest, ChannelHomepageWorkspaceSnapshot,
    validate_homepage_admin_read_context,
};
use uuid::Uuid;

type HomepageAdmin = Arc<dyn ChannelHomepageAdminReadPort>;

fn unavailable() -> FieldError {
    <FieldError as GraphQLError>::internal_error("Channel homepage assignments are unavailable")
}

fn port_error(error: PortError) -> FieldError {
    match error.kind {
        PortErrorKind::NotFound => {
            <FieldError as GraphQLError>::not_found("Active channel or target not found")
        }
        PortErrorKind::Validation => {
            <FieldError as GraphQLError>::bad_user_input("This homepage assignment is not allowed")
        }
        PortErrorKind::Forbidden => <FieldError as GraphQLError>::permission_denied(
            "Homepage assignments require pages:manage",
        ),
        _ => unavailable(),
    }
}

pub(super) fn admitted_context(ctx: &Context<'_>) -> Result<PortContext> {
    let auth = ctx.data::<AuthContext>()?;
    let tenant = ctx.data::<TenantContext>()?;
    let request = ctx.data_opt::<RequestContext>();
    let forbidden = || {
        <FieldError as GraphQLError>::permission_denied("Homepage assignments require pages:manage")
    };
    if !tenant.is_active
        || tenant.id.is_nil()
        || auth.user_id.is_nil()
        || auth.tenant_id != tenant.id
        || !has_any_effective_permission(&auth.permissions, &[Permission::PAGES_MANAGE])
        || request.is_some_and(|request| {
            request.tenant_id != tenant.id || request.user_id.is_some_and(|id| id != auth.user_id)
        })
    {
        return Err(forbidden());
    }
    let kind = AuthPrincipalKind::from_authenticated_facts(
        &auth.grant_type,
        auth.client_id,
        auth.session_id,
    )
    .ok_or_else(forbidden)?;
    let actor = if kind.is_service() {
        PortActor::service(auth.user_id.to_string())
    } else {
        PortActor::user(auth.user_id.to_string())
    };
    let locale = RuntimeLocale::new(
        request
            .map(|r| r.locale.as_str())
            .unwrap_or(rustok_api::PLATFORM_FALLBACK_LOCALE),
    )
    .map_err(|_| unavailable())?;
    // The workspace is tenant-scoped, not tied to the operator's route channel.
    // The dedicated claim is issued after the trusted Pages permission check.
    Ok(PortContext::new(
        tenant.id.to_string(),
        actor,
        locale.into_inner(),
        request
            .map(|r| r.correlation_id.clone())
            .filter(|id| !id.trim().is_empty())
            .unwrap_or_else(|| Uuid::new_v4().to_string()),
    )
    .with_claim(CHANNEL_HOMEPAGE_ADMIN_READ_CLAIM)
    .with_deadline(Duration::from_secs(2)))
}

fn selected(host: Option<&HostRuntimeContext>) -> Result<HomepageAdmin> {
    host.and_then(|host| {
        host.shared_get::<Option<HomepageAdmin>>()
            .unwrap_or_else(|| host.shared_get::<HomepageAdmin>())
    })
    .ok_or_else(unavailable)
}

async fn directory_from_selected(
    host: Option<&HostRuntimeContext>,
    context: PortContext,
) -> Result<ChannelHomepageDirectory> {
    let tenant = validate_homepage_admin_read_context(&context).map_err(port_error)?;
    let budget = Duration::from_millis(context.deadline_ms.unwrap_or_default());
    let provider = selected(host)?;
    let snapshot = tokio::time::timeout(budget, provider.list_homepage_directory(context))
        .await
        .map_err(|_| unavailable())?
        .map_err(port_error)?;
    snapshot.validate(tenant).map_err(port_error)?;
    Ok(snapshot)
}

async fn workspace_from_selected(
    host: Option<&HostRuntimeContext>,
    context: PortContext,
    request: ChannelHomepageWorkspaceReadRequest,
) -> Result<ChannelHomepageWorkspaceSnapshot> {
    let tenant = validate_homepage_admin_read_context(&context).map_err(port_error)?;
    request.validate().map_err(port_error)?;
    let budget = Duration::from_millis(context.deadline_ms.unwrap_or_default());
    let provider = selected(host)?;
    let snapshot = tokio::time::timeout(
        budget,
        provider.read_homepage_workspace(context, request.clone()),
    )
    .await
    .map_err(|_| unavailable())?
    .map_err(port_error)?;
    snapshot.validate(tenant, &request).map_err(port_error)?;
    Ok(snapshot)
}

async fn web_workspace_from_selected(
    host: Option<&HostRuntimeContext>,
    context: PortContext,
    request: ChannelHomepageWebWorkspaceReadRequest,
) -> Result<ChannelHomepageWebWorkspaceSnapshot> {
    let tenant = validate_homepage_admin_read_context(&context).map_err(port_error)?;
    request.validate().map_err(port_error)?;
    let budget = Duration::from_millis(context.deadline_ms.unwrap_or_default());
    let provider = selected(host)?;
    let snapshot = tokio::time::timeout(
        budget,
        provider.read_homepage_web_workspace(context, request.clone()),
    )
    .await
    .map_err(|_| unavailable())?
    .map_err(port_error)?;
    snapshot.validate(tenant, &request).map_err(port_error)?;
    Ok(snapshot)
}

pub(super) async fn web_workspace(
    ctx: &Context<'_>,
    request: ChannelHomepageWebWorkspaceReadRequest,
) -> Result<ChannelHomepageWebWorkspaceSnapshot> {
    let context = admitted_context(ctx)?;
    web_workspace_from_selected(
        ctx.data_opt::<GraphqlRuntimeInputs>()
            .map(GraphqlRuntimeInputs::host),
        context,
        request,
    )
    .await
}

pub(super) async fn directory(ctx: &Context<'_>) -> Result<ChannelHomepageDirectory> {
    let context = admitted_context(ctx)?;
    directory_from_selected(
        ctx.data_opt::<GraphqlRuntimeInputs>()
            .map(GraphqlRuntimeInputs::host),
        context,
    )
    .await
}

pub(super) async fn workspace(
    ctx: &Context<'_>,
    request: ChannelHomepageWorkspaceReadRequest,
) -> Result<ChannelHomepageWorkspaceSnapshot> {
    let context = admitted_context(ctx)?;
    workspace_from_selected(
        ctx.data_opt::<GraphqlRuntimeInputs>()
            .map(GraphqlRuntimeInputs::host),
        context,
        request,
    )
    .await
}

#[cfg(test)]
mod tests {
    use super::*;
    use async_graphql::{EmptyMutation, EmptySubscription, Schema, value};
    use rustok_api::{
        ModuleEffectivePolicyDecisionView, ModuleEffectivePolicySelectionSource,
        ModuleEffectivePolicyView, PortActorKind,
        module_policy::{
            ModuleEffectivePolicyReader, ModuleEffectivePolicyReaderError,
            SharedModuleEffectivePolicyReader,
        },
    };
    use rustok_channel_ports::{
        ChannelHomepageAssignmentRow, ChannelHomepageChannelOption, ChannelHomepageTargetOption,
    };
    use rustok_channel_ports::{
        ChannelLocaleConfiguration, ChannelLocalePolicy, ChannelLocalePolicyPort,
        ChannelLocaleProjection, ReplaceChannelLocalePolicy, SharedChannelLocalePolicyPort,
    };
    use std::sync::Mutex;

    struct SelectedOwner {
        directory: ChannelHomepageDirectory,
        workspace: ChannelHomepageWorkspaceSnapshot,
        web: ChannelHomepageWebWorkspaceSnapshot,
        calls: Mutex<Vec<PortContext>>,
        stalled: bool,
    }

    #[async_trait::async_trait]
    impl ChannelHomepageAdminReadPort for SelectedOwner {
        async fn list_homepage_directory(
            &self,
            context: PortContext,
        ) -> std::result::Result<ChannelHomepageDirectory, PortError> {
            self.calls.lock().unwrap().push(context);
            if self.stalled {
                return std::future::pending().await;
            }
            Ok(self.directory.clone())
        }
        async fn read_homepage_workspace(
            &self,
            context: PortContext,
            request: ChannelHomepageWorkspaceReadRequest,
        ) -> std::result::Result<ChannelHomepageWorkspaceSnapshot, PortError> {
            assert_eq!(request.locales, ["en"]);
            assert_eq!(request.sections, ["site"]);
            self.calls.lock().unwrap().push(context);
            Ok(self.workspace.clone())
        }
        async fn read_homepage_web_workspace(
            &self,
            context: PortContext,
            request: ChannelHomepageWebWorkspaceReadRequest,
        ) -> std::result::Result<ChannelHomepageWebWorkspaceSnapshot, PortError> {
            assert_eq!(request.locales, ["en"]);
            self.calls.lock().unwrap().push(context);
            Ok(self.web.clone())
        }
    }

    struct FixturePolicy(Uuid);
    #[async_trait::async_trait]
    impl ModuleEffectivePolicyReader for FixturePolicy {
        async fn resolve(
            &self,
            tenant: Uuid,
        ) -> std::result::Result<ModuleEffectivePolicyView, ModuleEffectivePolicyReaderError>
        {
            assert_eq!(tenant, self.0);
            Ok(ModuleEffectivePolicyView {
                policy_revision: "test".into(),
                decisions: vec![ModuleEffectivePolicyDecisionView {
                    module_slug: "pages".into(),
                    enabled: true,
                    selection_source: ModuleEffectivePolicySelectionSource::TenantOverride,
                    policy_revision: "test".into(),
                    denial_reasons: vec![],
                }],
            })
        }
    }
    #[async_trait::async_trait]
    impl ChannelLocalePolicyPort for FixturePolicy {
        async fn read_locale_policy(
            &self,
            context: PortContext,
            channel_id: Uuid,
        ) -> std::result::Result<ChannelLocaleProjection, PortError> {
            assert_eq!(context.tenant_id, self.0.to_string());
            Ok(ChannelLocaleProjection {
                tenant_id: self.0,
                channel_id,
                slug: "web".into(),
                is_active: true,
                configuration: ChannelLocaleConfiguration {
                    revision: 2,
                    policy: ChannelLocalePolicy::single(RuntimeLocale::new("en").unwrap()),
                },
            })
        }
        async fn replace_publication_locale_policy(
            &self,
            _: PortContext,
            _: Uuid,
            _: ReplaceChannelLocalePolicy,
        ) -> std::result::Result<ChannelLocaleProjection, PortError> {
            panic!("read-only fixture")
        }
    }

    #[async_trait::async_trait]
    impl rustok_api::StaticModuleSettingsReader for FixturePolicy {
        async fn settings(
            &self,
            tenant: Uuid,
            module_slug: &str,
        ) -> std::result::Result<Option<rustok_api::StaticModuleSettingsSnapshot>, PortError>
        {
            assert_eq!(tenant, self.0);
            assert_eq!(module_slug, "channel");
            Ok(Some(rustok_api::StaticModuleSettingsSnapshot {
                enabled: None,
                settings: serde_json::json!({"hide_storefront_locale_prefix": false}),
            }))
        }
    }

    fn fixture(tenant: Uuid, channel: Uuid, target: Uuid, page: Uuid) -> SelectedOwner {
        SelectedOwner {
            directory: ChannelHomepageDirectory {
                tenant_id: tenant,
                channels: vec![ChannelHomepageChannelOption {
                    id: channel,
                    slug: "web".into(),
                    name: "Web".into(),
                    targets: vec![ChannelHomepageTargetOption {
                        id: target,
                        target_type: "web_domain".into(),
                        label: "store.example.test".into(),
                    }],
                }],
            },
            workspace: ChannelHomepageWorkspaceSnapshot {
                tenant_id: tenant,
                channel_id: channel,
                target_id: Some(target),
                revision: 5,
                assignments: vec![ChannelHomepageAssignmentRow {
                    locale: "en".into(),
                    section: "site".into(),
                    page_id: Some(page),
                    inherited_page_id: None,
                }],
            },
            web: ChannelHomepageWebWorkspaceSnapshot {
                tenant_id: tenant,
                channel_id: channel,
                target_id: Some(target),
                revision: 5,
                hide_locale_prefix: Some(false),
                inherited_hide_locale_prefix: Some(true),
                routes: vec![rustok_channel_ports::ChannelHomepageWebRoute {
                    locale: "en".into(),
                    explicit_shop_segment: Some("catalog".into()),
                    inherited_shop_segment: "shop".into(),
                    explicit_blog_segment: None,
                    effective_blog_segment: "blog".into(),
                    explicit_forum_segment: None,
                    effective_forum_segment: "forum".into(),
                }],
            },
            calls: Mutex::new(Vec::new()),
            stalled: false,
        }
    }

    #[tokio::test]
    async fn mounted_homepage_queries_use_selected_projections_without_channel_storage() {
        let db = sea_orm::Database::connect("sqlite::memory:").await.unwrap();
        let (tenant, user, channel, target, page) = (
            Uuid::new_v4(),
            Uuid::new_v4(),
            Uuid::new_v4(),
            Uuid::new_v4(),
            Uuid::new_v4(),
        );
        let owner = Arc::new(fixture(tenant, channel, target, page));
        let selected: HomepageAdmin = owner.clone();
        let locales: SharedChannelLocalePolicyPort = Arc::new(FixturePolicy(tenant));
        let host = HostRuntimeContext::new(db.clone())
            .with_shared_value(Some(selected))
            .with_shared_value(locales)
            .with_shared_value(rustok_api::SharedStaticModuleSettingsReader(Arc::new(
                FixturePolicy(tenant),
            )))
            .with_shared_value(SharedModuleEffectivePolicyReader(Arc::new(FixturePolicy(
                tenant,
            ))));
        let schema = Schema::build(
            super::super::homepage_assignments::HomepageAssignmentsQuery,
            EmptyMutation,
            EmptySubscription,
        )
        .data(db)
        .data(GraphqlRuntimeInputs::new(host))
        .data(TenantContext {
            id: tenant,
            name: "Tenant".into(),
            slug: "tenant".into(),
            domain: None,
            settings: serde_json::Value::Null,
            default_locale: "en".into(),
            is_active: true,
        })
        .data(AuthContext {
            user_id: user,
            session_id: Uuid::new_v4(),
            tenant_id: tenant,
            permissions: vec![Permission::PAGES_MANAGE],
            client_id: None,
            scopes: vec!["untrusted_scope".into()],
            grant_type: "direct".into(),
        })
        .data(RequestContext {
            tenant_id: tenant,
            user_id: Some(user),
            channel_id: None,
            channel_slug: None,
            channel_resolution_source: None,
            locale: "en".into(),
            correlation_id: "homepage-test".into(),
        })
        .finish();
        let response = schema.execute(format!(r#"{{ pagesHomepageChannels {{ id slug targets {{ id isWeb supportsPages }} }} pagesHomepageWorkspace(channelId: "{channel}", targetId: "{target}") {{ channelId revision assignments {{ locale section pageId inheritedPageId }} }} pagesHomepageWebRouting(channelId: "{channel}", targetId: "{target}") {{ channelId revision hideLocalePrefix inheritedHideLocalePrefix canEditRouting routes {{ locale segment inheritedSegment effectiveBlogSegment effectiveForumSegment }} }} }}"#)).await;
        assert!(response.errors.is_empty(), "{:?}", response.errors);
        assert_eq!(
            response.data,
            value!({ "pagesHomepageChannels": [{"id": channel.to_string(), "slug": "web", "targets": [{"id": target.to_string(), "isWeb": true, "supportsPages": true}]}], "pagesHomepageWorkspace": {"channelId": channel.to_string(), "revision": 5, "assignments": [{"locale": "en", "section": "site", "pageId": page.to_string(), "inheritedPageId": null}]}, "pagesHomepageWebRouting": {"channelId": channel.to_string(), "revision": 5, "hideLocalePrefix": false, "inheritedHideLocalePrefix": true, "canEditRouting": false, "routes": [{"locale": "en", "segment": "catalog", "inheritedSegment": "shop", "effectiveBlogSegment": "blog", "effectiveForumSegment": "forum"}]} })
        );
        let calls = owner.calls.lock().unwrap();
        assert_eq!(calls.len(), 3);
        for context in calls.iter() {
            assert_eq!(context.tenant_id, tenant.to_string());
            assert_eq!(context.actor.kind, PortActorKind::User);
            assert_eq!(context.actor.id, user.to_string());
            assert_eq!(context.claims, [CHANNEL_HOMEPAGE_ADMIN_READ_CLAIM]);
            assert_eq!(context.deadline_ms, Some(2000));
            assert_eq!(context.correlation_id, "homepage-test");
        }
    }

    #[tokio::test]
    async fn selected_homepage_reads_reject_withdrawal_substitution_and_stall() {
        let db = sea_orm::Database::connect("sqlite::memory:").await.unwrap();
        let (tenant, channel, target, page) = (
            Uuid::new_v4(),
            Uuid::new_v4(),
            Uuid::new_v4(),
            Uuid::new_v4(),
        );
        let context = PortContext::new(
            tenant.to_string(),
            PortActor::user(Uuid::new_v4().to_string()),
            "en",
            "selection-test",
        )
        .with_claim(CHANNEL_HOMEPAGE_ADMIN_READ_CLAIM)
        .with_deadline(Duration::from_millis(25));
        let read = ChannelHomepageWorkspaceReadRequest {
            channel_id: channel,
            target_id: Some(target),
            locales: vec!["en".into()],
            sections: vec!["site".into()],
        };
        let mut bad = fixture(tenant, channel, target, page);
        bad.directory.tenant_id = Uuid::new_v4();
        bad.workspace.channel_id = Uuid::new_v4();
        bad.web.routes[0].effective_blog_segment = "../bad".into();
        let provider: HomepageAdmin = Arc::new(bad);
        let host = HostRuntimeContext::new(db.clone()).with_shared_value(provider);
        assert!(
            directory_from_selected(Some(&host), context.clone())
                .await
                .is_err()
        );
        assert!(
            workspace_from_selected(Some(&host), context.clone(), read.clone())
                .await
                .is_err()
        );
        let web_read = ChannelHomepageWebWorkspaceReadRequest {
            channel_id: channel,
            target_id: Some(target),
            locales: vec!["en".into()],
        };
        assert!(
            web_workspace_from_selected(Some(&host), context.clone(), web_read.clone())
                .await
                .is_err()
        );
        let withdrawn = host.with_shared_value(None::<HomepageAdmin>);
        assert!(
            web_workspace_from_selected(Some(&withdrawn), context.clone(), web_read)
                .await
                .is_err()
        );
        assert!(
            directory_from_selected(Some(&withdrawn), context.clone())
                .await
                .is_err()
        );
        assert!(
            workspace_from_selected(None, context.clone(), read)
                .await
                .is_err()
        );
        let mut stalled = fixture(tenant, channel, target, page);
        stalled.stalled = true;
        let provider: HomepageAdmin = Arc::new(stalled);
        let host = HostRuntimeContext::new(db).with_shared_value(provider);
        assert!(
            tokio::time::timeout(
                Duration::from_millis(500),
                directory_from_selected(Some(&host), context)
            )
            .await
            .unwrap()
            .is_err()
        );
    }
}
