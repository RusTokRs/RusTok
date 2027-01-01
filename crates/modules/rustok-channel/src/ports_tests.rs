use super::*;
use std::sync::Mutex;

struct SelectedChannelProvider {
    projection: Option<ChannelReadProjection>,
    requests: Mutex<Vec<ChannelReadRequest>>,
    failure: bool,
    pending: bool,
}

#[async_trait]
impl ChannelReadPort for SelectedChannelProvider {
    async fn read_channel(
        &self,
        _context: PortContext,
        request: ChannelReadRequest,
    ) -> Result<Option<ChannelReadProjection>, PortError> {
        self.requests.lock().unwrap().push(request);
        if self.pending {
            return std::future::pending().await;
        }
        if self.failure {
            Err(PortError::unavailable(
                "channel.test_unavailable",
                "Selected owner is unavailable",
            ))
        } else {
            Ok(self.projection.clone())
        }
    }

    async fn list_channels_for_tenant(
        &self,
        _context: PortContext,
        _request: ChannelListRequest,
    ) -> Result<ChannelListProjectionPage, PortError> {
        Err(PortError::unavailable(
            "channel.test_no_list",
            "Pair resolution must not list or choose a default",
        ))
    }
}

fn fixture() -> (PortContext, SelectedChannelProvider, Uuid) {
    let tenant_id = Uuid::from_u128(1);
    let channel_id = Uuid::from_u128(2);
    let now = chrono::DateTime::parse_from_rfc3339("2026-10-30T12:00:00Z")
        .unwrap()
        .with_timezone(&chrono::Utc);
    let projection = ChannelReadProjection {
        detail: crate::ChannelDetailResponse {
            translation_resource: None,
            display_name_source: Some(crate::ChannelNameDisplaySource::Translation {
                locale: "en".into(),
            }),
            channel: crate::ChannelResponse {
                id: channel_id,
                tenant_id,
                slug: "web".to_string(),
                name: "Web".to_string(),
                is_active: true,
                is_default: false,
                status: crate::ChannelStatus::Active,
                settings: serde_json::json!({}),
                created_at: now,
                updated_at: now,
            },
            targets: Vec::new(),
            oauth_apps: Vec::new(),
        },
    };
    let context = PortContext::new(
        tenant_id.to_string(),
        PortActor::system(),
        "en",
        "selected-channel-test",
    )
    .with_deadline(std::time::Duration::from_secs(2));
    (
        context,
        SelectedChannelProvider {
            projection: Some(projection),
            requests: Mutex::new(Vec::new()),
            failure: false,
            pending: false,
        },
        channel_id,
    )
}

#[tokio::test]
async fn explicit_pair_completes_one_selector_without_context_or_default_borrowing() {
    let (context, provider, id) = fixture();
    let selected = provider
        .read_selected_channel(context.clone().with_channel("other-page"), Some(id), None)
        .await
        .unwrap()
        .unwrap();
    assert_eq!(selected.detail.channel.id, id);
    assert_eq!(selected.detail.channel.slug, "web");
    let selected = provider
        .read_selected_channel(context, None, Some(" WEB ".to_string()))
        .await
        .unwrap()
        .unwrap();
    assert_eq!(selected.detail.channel.id, id);
    let requests = provider.requests.lock().unwrap();
    assert_eq!(requests.len(), 2);
    assert_eq!(requests[0].selector, ChannelReadSelector::Id(id));
    assert_eq!(
        requests[1].selector,
        ChannelReadSelector::Slug("web".to_string())
    );
    assert!(requests.iter().all(|request| !request.include_inactive));
}

#[tokio::test]
async fn no_selectors_is_global_even_when_a_page_channel_exists() {
    let (context, provider, _) = fixture();
    assert!(
        provider
            .read_selected_channel(context.with_channel("page"), None, None)
            .await
            .unwrap()
            .is_none()
    );
    assert!(provider.requests.lock().unwrap().is_empty());
}

#[tokio::test]
async fn contradictory_pair_and_wrong_provider_identity_refuse() {
    let (context, provider, id) = fixture();
    let error = provider
        .read_selected_channel(context.clone(), Some(id), Some("mobile".to_string()))
        .await
        .unwrap_err();
    assert_eq!(error.code, "channel.selector_mismatch");
    let error = provider
        .read_selected_channel(context, Some(Uuid::from_u128(99)), None)
        .await
        .unwrap_err();
    assert_eq!(error.code, "channel.selector_mismatch");
    assert_eq!(provider.requests.lock().unwrap().len(), 2);
}

#[tokio::test]
async fn foreign_or_inactive_projection_never_becomes_a_global_scope() {
    let (context, mut provider, id) = fixture();
    provider
        .projection
        .as_mut()
        .unwrap()
        .detail
        .channel
        .tenant_id = Uuid::from_u128(99);
    assert_eq!(
        provider
            .read_selected_channel(context.clone(), Some(id), None)
            .await
            .unwrap_err()
            .kind,
        PortErrorKind::NotFound
    );
    provider
        .projection
        .as_mut()
        .unwrap()
        .detail
        .channel
        .tenant_id = Uuid::from_u128(1);
    provider
        .projection
        .as_mut()
        .unwrap()
        .detail
        .channel
        .is_active = false;
    assert_eq!(
        provider
            .read_selected_channel(context, Some(id), None)
            .await
            .unwrap_err()
            .kind,
        PortErrorKind::InvariantViolation
    );
}

#[tokio::test(start_paused = true)]
async fn selected_owner_cannot_outlive_the_read_budget() {
    let (context, mut provider, id) = fixture();
    provider.pending = true;
    let error = provider
        .read_selected_channel(
            context.with_deadline(std::time::Duration::from_millis(5)),
            Some(id),
            None,
        )
        .await
        .unwrap_err();
    assert_eq!(error.kind, PortErrorKind::Timeout);
    assert_eq!(error.code, "port.deadline_exceeded");
    assert_eq!(provider.requests.lock().unwrap().len(), 1);
}

#[tokio::test]
async fn selected_owner_rejects_unbounded_deadline_before_dispatch() {
    let (mut context, provider, id) = fixture();
    context.deadline_ms = Some(u64::MAX);
    let error = provider
        .read_selected_channel(context, Some(id), None)
        .await
        .unwrap_err();
    assert_eq!(error.kind, PortErrorKind::Validation);
    assert_eq!(error.code, "channel.projection_deadline_invalid");
    assert!(provider.requests.lock().unwrap().is_empty());
}

#[tokio::test]
async fn selected_owner_rejects_unrelated_child_and_translation_resource() {
    let (context, mut provider, id) = fixture();
    let projection = provider.projection.as_mut().unwrap();
    projection
        .detail
        .targets
        .push(crate::ChannelTargetResponse {
            id: Uuid::new_v4(),
            channel_id: Uuid::new_v4(),
            target_type: "web_domain".into(),
            value: "foreign.example.test".into(),
            is_primary: true,
            settings: serde_json::json!({}),
            created_at: projection.detail.channel.created_at,
            updated_at: projection.detail.channel.updated_at,
        });
    assert_eq!(
        provider
            .read_selected_channel(context.clone(), Some(id), None)
            .await
            .unwrap_err()
            .kind,
        PortErrorKind::InvariantViolation,
    );
    let detail = &mut provider.projection.as_mut().unwrap().detail;
    detail.targets.clear();
    detail.translation_resource = Some(
        crate::translation_target::name_translation_resource(
            crate::translation_journal::NameKind::Channel,
            Uuid::new_v4(),
        )
        .unwrap(),
    );
    assert_eq!(
        provider
            .read_selected_channel(context, Some(id), None)
            .await
            .unwrap_err()
            .kind,
        PortErrorKind::InvariantViolation,
    );
}

#[tokio::test]
async fn selected_owner_rejects_a_contradictory_publication_status() {
    let (context, mut provider, id) = fixture();
    provider.projection.as_mut().unwrap().detail.channel.status = crate::ChannelStatus::Inactive;
    let error = provider
        .read_selected_channel(context, Some(id), None)
        .await
        .unwrap_err();
    assert_eq!(error.kind, PortErrorKind::InvariantViolation);
}

#[tokio::test]
async fn selected_owner_rejects_malformed_projected_slugs() {
    for slug in [" ".to_string(), "web\0".to_string(), "x".repeat(101)] {
        let (context, mut provider, id) = fixture();
        provider.projection.as_mut().unwrap().detail.channel.slug = slug;
        let error = provider
            .read_selected_channel(context, Some(id), None)
            .await
            .unwrap_err();
        assert_eq!(error.kind, PortErrorKind::InvariantViolation);
        assert_eq!(error.code, "channel.projection_invalid");
        assert_eq!(provider.requests.lock().unwrap().len(), 1);
    }
}

#[tokio::test]
async fn overlong_slug_is_rejected_before_selected_provider_lookup() {
    let (context, provider, id) = fixture();
    for channel_id in [None, Some(id)] {
        let error = provider
            .read_selected_channel(context.clone(), channel_id, Some("x".repeat(101)))
            .await
            .unwrap_err();
        assert_eq!(error.kind, PortErrorKind::Validation);
        assert_eq!(error.code, "channel.slug_invalid");
    }
    assert!(provider.requests.lock().unwrap().is_empty());
    let request = ChannelReadRequest {
        selector: ChannelReadSelector::Slug("x".repeat(101)),
        include_inactive: false,
    };
    assert_eq!(
        validate_channel_read_request(&request).unwrap_err().code,
        "channel.slug_invalid"
    );
    // The storage bound is in characters, not UTF-8 bytes.
    assert!(validate_slug_selector(&"é".repeat(100)).is_ok());
}

#[tokio::test]
async fn missing_or_failed_selected_owner_never_tries_another_provider_or_default() {
    let (context, mut provider, id) = fixture();
    provider.failure = true;
    let error = provider
        .read_selected_channel(context.clone(), Some(id), None)
        .await
        .unwrap_err();
    assert_eq!(error.code, "channel.test_unavailable");
    assert!(error.retryable);
    assert_eq!(provider.requests.lock().unwrap().len(), 1);
    provider.failure = false;
    provider.projection = None;
    assert_eq!(
        provider
            .read_selected_channel(context, Some(id), None)
            .await
            .unwrap_err()
            .kind,
        PortErrorKind::NotFound
    );
    assert_eq!(provider.requests.lock().unwrap().len(), 2);
}

#[tokio::test]
async fn present_blank_and_nil_selectors_refuse_before_lookup() {
    let (context, provider, id) = fixture();
    assert!(
        provider
            .read_selected_channel(context.clone(), Some(id), Some(" ".to_string()))
            .await
            .is_err()
    );
    assert!(
        provider
            .read_selected_channel(context.clone(), Some(Uuid::nil()), None)
            .await
            .is_err()
    );
    assert_eq!(
        provider
            .read_selected_channel(context.clone(), Some(id), Some("web\0".into()))
            .await
            .unwrap_err()
            .code,
        "channel.slug_invalid"
    );
    let mut nil_tenant = context;
    nil_tenant.tenant_id = Uuid::nil().to_string();
    assert!(
        provider
            .read_selected_channel(nil_tenant, None, None)
            .await
            .is_err()
    );
    assert!(provider.requests.lock().unwrap().is_empty());
}

async fn setup_db_for_port_tests() -> sea_orm::DatabaseConnection {
    use sea_orm::{ConnectionTrait, Statement};
    use sea_orm_migration::SchemaManager;

    let db = rustok_test_utils::setup_test_db().await;
    db.execute_raw(Statement::from_string(
        db.get_database_backend(),
        r#"
        CREATE TABLE tenants (
            id TEXT PRIMARY KEY NOT NULL,
            name TEXT NOT NULL,
            slug TEXT NOT NULL UNIQUE,
            domain TEXT NULL UNIQUE,
            settings TEXT NOT NULL DEFAULT '{}',
            default_locale TEXT NOT NULL DEFAULT 'en',
            is_active BOOLEAN NOT NULL DEFAULT 1,
            created_at TEXT NOT NULL DEFAULT CURRENT_TIMESTAMP,
            updated_at TEXT NOT NULL DEFAULT CURRENT_TIMESTAMP
        )
        "#,
    ))
    .await
    .unwrap();
    db.execute_raw(Statement::from_string(
        db.get_database_backend(),
        r#"
        CREATE TABLE oauth_apps (
            id TEXT PRIMARY KEY NOT NULL,
            tenant_id TEXT NOT NULL,
            name TEXT NOT NULL,
            slug TEXT NOT NULL,
            app_type TEXT NOT NULL DEFAULT 'machine',
            is_active BOOLEAN NOT NULL DEFAULT 1,
            revoked_at TEXT NULL,
            created_at TEXT NOT NULL DEFAULT CURRENT_TIMESTAMP,
            updated_at TEXT NOT NULL DEFAULT CURRENT_TIMESTAMP
        )
        "#,
    ))
    .await
    .unwrap();
    let manager = SchemaManager::new(&db);
    for migration in crate::migrations::migrations().into_iter() {
        migration.up(&manager).await.unwrap();
    }
    db
}

#[tokio::test]
async fn channel_service_read_port_reads_channel_by_all_selectors() {
    use crate::dto::{CreateChannelInput, CreateChannelTargetInput};
    use sea_orm::{ConnectionTrait, Statement};

    let db = setup_db_for_port_tests().await;
    let tenant_id = Uuid::new_v4();
    let other_tenant_id = Uuid::new_v4();

    for (tid, slug) in [(tenant_id, "primary"), (other_tenant_id, "other")] {
        db.execute_raw(Statement::from_sql_and_values(
            db.get_database_backend(),
            "INSERT INTO tenants (id, name, slug, settings, default_locale, is_active, created_at, updated_at) VALUES (?, ?, ?, ?, ?, ?, CURRENT_TIMESTAMP, CURRENT_TIMESTAMP)",
            [
                tid.into(),
                format!("{slug} tenant").into(),
                slug.to_string().into(),
                "{}".to_string().into(),
                "en".to_string().into(),
                true.into(),
            ],
        ))
        .await
        .unwrap();
    }

    let service = crate::ChannelService::new(db.clone());
    let default_channel = service
        .create_channel(CreateChannelInput {
            tenant_id,
            slug: "main".to_string(),
            name: "Main Channel".to_string(),
            settings: None,
        })
        .await
        .unwrap();

    let web_channel = service
        .create_channel(CreateChannelInput {
            tenant_id,
            slug: "storefront".to_string(),
            name: "Storefront Channel".to_string(),
            settings: None,
        })
        .await
        .unwrap();

    let foreign_channel = service
        .create_channel(CreateChannelInput {
            tenant_id: other_tenant_id,
            slug: "foreign".to_string(),
            name: "Foreign Channel".to_string(),
            settings: None,
        })
        .await
        .unwrap();

    service
        .add_target(
            web_channel.id,
            CreateChannelTargetInput {
                target_type: "web_domain".to_string(),
                value: "store.example.test".to_string(),
                is_primary: true,
                settings: None,
            },
        )
        .await
        .unwrap();

    // Frontend admission proves the exact active identity, not module eligibility.
    let storefront_context = |channel: &crate::ChannelResponse| rustok_api::ChannelContext {
        id: channel.id,
        tenant_id: channel.tenant_id,
        slug: channel.slug.clone(),
        name: channel.name.clone(),
        is_active: channel.is_active,
        status: channel.status.as_str().to_owned(),
        target_type: None,
        target_value: None,
        settings: serde_json::Value::Null,
        resolution_source: rustok_api::ChannelResolutionSource::Host,
        resolution_trace: Vec::new(),
    };
    let request_for = |channel: &crate::ChannelResponse| rustok_api::RequestContext {
        tenant_id: channel.tenant_id,
        user_id: None,
        channel_id: Some(channel.id),
        channel_slug: Some(channel.slug.clone()),
        channel_resolution_source: Some(rustok_api::ChannelResolutionSource::Host),
        locale: "en".into(),
        correlation_id: "frontend-test".into(),
    };
    let identity = crate::ports::in_process_active_selection_port(db.clone());
    let ungranted = || {
        PortContext::new(
            tenant_id.to_string(),
            PortActor::service("frontend-reader"),
            "en",
            "frontend-test",
        )
        .with_deadline(std::time::Duration::from_secs(2))
    };
    let context = || ungranted().with_claim(rustok_channel_ports::CHANNEL_ACTIVE_SELECTION_CLAIM);
    let web = storefront_context(&web_channel);
    let request = request_for(&web_channel);
    use rustok_channel_ports::admit_frontend_channel;
    struct WrongFrontendOwner;
    #[async_trait]
    impl ActiveChannelSelectionPort for WrongFrontendOwner {
        async fn resolve_active_selection(
            &self,
            _context: PortContext,
            _selector: ChannelSelection,
        ) -> Result<ActiveChannelSelection, PortError> {
            Ok(ActiveChannelSelection {
                tenant_id: Uuid::new_v4(),
                id: Uuid::new_v4(),
                slug: "storefront".into(),
            })
        }
    }
    use rustok_channel_ports::resolve_verified_active_selection;
    let selector = ChannelSelection::IdAndSlug {
        id: web_channel.id,
        slug: web_channel.slug.clone(),
    };
    assert_eq!(
        resolve_verified_active_selection(
            &WrongFrontendOwner,
            context(),
            tenant_id,
            selector.clone()
        )
        .await
        .unwrap_err()
        .kind,
        PortErrorKind::InvariantViolation,
    );
    assert_eq!(
        resolve_verified_active_selection(
            identity.as_ref(),
            ungranted(),
            tenant_id,
            selector.clone()
        )
        .await
        .unwrap_err()
        .kind,
        PortErrorKind::Forbidden,
    );
    assert_eq!(
        resolve_verified_active_selection(identity.as_ref(), context(), tenant_id, selector)
            .await
            .unwrap()
            .id,
        web_channel.id,
    );
    assert_eq!(
        admit_frontend_channel(Some(&WrongFrontendOwner), context(), &request, Some(&web))
            .await
            .unwrap_err()
            .kind,
        PortErrorKind::InvariantViolation,
    );
    assert_eq!(
        admit_frontend_channel(Some(identity.as_ref()), ungranted(), &request, Some(&web))
            .await
            .unwrap_err()
            .kind,
        PortErrorKind::Forbidden,
    );
    admit_frontend_channel(Some(identity.as_ref()), context(), &request, Some(&web))
        .await
        .unwrap();
    admit_frontend_channel(
        Some(identity.as_ref()),
        context(),
        &request_for(&default_channel),
        Some(&storefront_context(&default_channel)),
    )
    .await
    .unwrap();
    assert!(
        admit_frontend_channel(
            Some(identity.as_ref()),
            context(),
            &request,
            Some(&storefront_context(&foreign_channel))
        )
        .await
        .is_err()
    );
    assert!(
        admit_frontend_channel(None, context(), &request, Some(&web))
            .await
            .is_err()
    );
    let unscoped = rustok_api::RequestContext {
        channel_id: None,
        channel_slug: None,
        channel_resolution_source: None,
        ..request.clone()
    };
    admit_frontend_channel(None, context(), &unscoped, None)
        .await
        .unwrap();
    assert!(
        admit_frontend_channel(None, context(), &unscoped, Some(&web))
            .await
            .is_err()
    );
    let partial = rustok_api::RequestContext {
        channel_slug: None,
        ..request.clone()
    };
    assert!(
        admit_frontend_channel(Some(identity.as_ref()), context(), &partial, Some(&web))
            .await
            .is_err()
    );
    let port = in_process_channel_read_port(db);
    let context = PortContext::new(
        tenant_id.to_string(),
        PortActor::system(),
        "en",
        "port-read-test",
    )
    .with_deadline(std::time::Duration::from_secs(5));

    let mut excessive = context.clone();
    excessive.deadline_ms = Some(u64::MAX);
    assert_eq!(
        port.read_channel(
            excessive.clone(),
            ChannelReadRequest {
                selector: ChannelReadSelector::Default,
                include_inactive: false,
            }
        )
        .await
        .unwrap_err()
        .kind,
        PortErrorKind::Validation,
    );
    assert_eq!(
        port.list_channels_for_tenant(
            excessive,
            ChannelListRequest {
                page: 1,
                per_page: 10,
                include_inactive: false,
            }
        )
        .await
        .unwrap_err()
        .kind,
        PortErrorKind::Validation,
    );

    // Read by Default
    let read_default = port
        .read_channel(
            context.clone(),
            ChannelReadRequest {
                selector: ChannelReadSelector::Default,
                include_inactive: false,
            },
        )
        .await
        .unwrap()
        .expect("default channel should be found");
    assert_eq!(read_default.detail.channel.id, default_channel.id);

    // Read by Id
    let read_by_id = port
        .read_channel(
            context.clone(),
            ChannelReadRequest {
                selector: ChannelReadSelector::Id(web_channel.id),
                include_inactive: false,
            },
        )
        .await
        .unwrap()
        .expect("channel by id should be found");
    assert_eq!(read_by_id.detail.channel.id, web_channel.id);

    // Read by Slug
    let read_by_slug = port
        .read_channel(
            context.clone(),
            ChannelReadRequest {
                selector: ChannelReadSelector::Slug("storefront".to_string()),
                include_inactive: false,
            },
        )
        .await
        .unwrap()
        .expect("channel by slug should be found");
    assert_eq!(read_by_slug.detail.channel.id, web_channel.id);

    // Read by HostTargetValue
    let read_by_host = port
        .read_channel(
            context.clone(),
            ChannelReadRequest {
                selector: ChannelReadSelector::HostTargetValue("store.example.test".to_string()),
                include_inactive: false,
            },
        )
        .await
        .unwrap()
        .expect("channel by host should be found");
    assert_eq!(read_by_host.detail.channel.id, web_channel.id);

    // Non-existent ID returns Ok(None)
    let non_existent_id = port
        .read_channel(
            context.clone(),
            ChannelReadRequest {
                selector: ChannelReadSelector::Id(Uuid::new_v4()),
                include_inactive: false,
            },
        )
        .await
        .unwrap();
    assert!(non_existent_id.is_none());

    // Foreign tenant ID returns Ok(None)
    let foreign_read = port
        .read_channel(
            context.clone(),
            ChannelReadRequest {
                selector: ChannelReadSelector::Id(foreign_channel.id),
                include_inactive: false,
            },
        )
        .await
        .unwrap();
    assert!(foreign_read.is_none());

    // Nil ID returns Validation error
    let nil_id_err = port
        .read_channel(
            context.clone(),
            ChannelReadRequest {
                selector: ChannelReadSelector::Id(Uuid::nil()),
                include_inactive: false,
            },
        )
        .await
        .unwrap_err();
    assert_eq!(nil_id_err.kind, PortErrorKind::Validation);

    // Pagination listing
    let list_page = port
        .list_channels_for_tenant(
            context.clone(),
            ChannelListRequest {
                page: 1,
                per_page: 10,
                include_inactive: true,
            },
        )
        .await
        .unwrap();
    assert_eq!(list_page.total, 2);
    assert_eq!(list_page.items.len(), 2);

    for (page, per_page) in [(0, 10), (1, 251), (u64::MAX, 2)] {
        let error = port
            .list_channels_for_tenant(
                context.clone(),
                ChannelListRequest {
                    page,
                    per_page,
                    include_inactive: true,
                },
            )
            .await
            .unwrap_err();
        assert_eq!(error.kind, PortErrorKind::Validation);
        assert_eq!(error.code, "channel.pagination_invalid");
    }

    // Nil tenant ID in context returns Validation error
    let nil_context = PortContext::new(
        Uuid::nil().to_string(),
        PortActor::system(),
        "en",
        "nil-tenant-test",
    )
    .with_deadline(std::time::Duration::from_secs(5));
    let nil_tenant_err = port
        .read_channel(
            nil_context,
            ChannelReadRequest {
                selector: ChannelReadSelector::Default,
                include_inactive: false,
            },
        )
        .await
        .unwrap_err();
    assert_eq!(nil_tenant_err.kind, PortErrorKind::Validation);
    assert_eq!(nil_tenant_err.code, "channel.tenant_id_nil");
}

/// The declared budget must also *stop* a lookup, not merely be validated for
/// presence: a hung owner read would otherwise outlive the caller's deadline.
#[tokio::test(start_paused = true)]
async fn a_lookup_that_exceeds_the_budget_fails_with_a_typed_timeout() {
    let error = super::within_deadline::<(), _>(
        std::time::Duration::from_millis(5),
        std::future::pending(),
    )
    .await
    .expect_err("a hung owner read must not outlive the caller's budget");

    assert_eq!(error.kind, rustok_api::PortErrorKind::Timeout);
    assert_eq!(error.code, "port.deadline_exceeded");
    assert!(error.retryable, "a timed-out read is retryable by contract");
}

#[tokio::test]
async fn a_lookup_inside_the_budget_keeps_the_owner_result() {
    let value =
        super::within_deadline::<u8, _>(std::time::Duration::from_secs(1), async { Ok(7_u8) })
            .await
            .expect("an in-budget read must keep the owner result");
    assert_eq!(value, 7);
}

#[tokio::test]
async fn active_identity_port_is_tenant_scoped_and_independent_of_public_module_policy() {
    use rustok_channel_ports::CHANNEL_ACTIVE_IDENTITY_READ_CLAIM;
    use sea_orm::{ConnectionTrait, Statement};
    use std::time::Duration;

    let db = setup_db_for_port_tests().await;
    let tenant = Uuid::new_v4();
    db.execute_raw(Statement::from_sql_and_values(
        db.get_database_backend(),
        "INSERT INTO tenants (id, name, slug) VALUES (?, 'Tenant', 'tenant')",
        [tenant.into()],
    ))
    .await
    .unwrap();
    let owner = crate::ChannelService::new(db.clone());
    let channel = owner
        .create_channel(crate::CreateChannelInput {
            tenant_id: tenant,
            slug: "web".into(),
            name: "Web".into(),
            settings: None,
        })
        .await
        .unwrap();
    let port = in_process_active_identity_read_port(db);
    let context = |tenant: Uuid| {
        PortContext::new(
            tenant.to_string(),
            PortActor::service("navigation"),
            "en",
            "active-identity-test",
        )
        .with_claim(CHANNEL_ACTIVE_IDENTITY_READ_CLAIM)
        .with_deadline(Duration::from_secs(2))
    };
    let trusted = context(tenant);
    let mut no_claim = trusted.clone();
    no_claim.claims.clear();
    assert_eq!(
        port.is_channel_active(no_claim, channel.id)
            .await
            .unwrap_err()
            .kind,
        PortErrorKind::Forbidden
    );
    let mut no_deadline = trusted.clone();
    no_deadline.deadline_ms = None;
    assert_eq!(
        port.is_channel_active(no_deadline, channel.id)
            .await
            .unwrap_err()
            .kind,
        PortErrorKind::Timeout
    );
    assert_eq!(
        port.is_channel_active(trusted.clone(), Uuid::nil())
            .await
            .unwrap_err()
            .kind,
        PortErrorKind::Validation
    );
    assert!(
        port.is_channel_active(trusted.clone(), channel.id)
            .await
            .unwrap()
    );
    assert!(
        !port
            .is_channel_active(context(Uuid::new_v4()), channel.id)
            .await
            .unwrap()
    );
    assert!(
        !port
            .is_channel_active(trusted.clone(), Uuid::new_v4())
            .await
            .unwrap()
    );
    owner
        .set_channel_active(tenant, channel.id, false)
        .await
        .unwrap();
    assert!(!port.is_channel_active(trusted, channel.id).await.unwrap());
}

#[tokio::test]
async fn public_and_admin_options_ports_enforce_distinct_tenant_directories() {
    use rustok_channel_ports::CHANNEL_PUBLIC_OPTIONS_READ_CLAIM;
    use sea_orm::{ConnectionTrait, Statement};
    use std::time::Duration;

    let db = setup_db_for_port_tests().await;
    let tenant = Uuid::new_v4();
    let foreign_tenant = Uuid::new_v4();
    for (id, slug) in [(tenant, "primary"), (foreign_tenant, "foreign")] {
        db.execute_raw(Statement::from_sql_and_values(
            db.get_database_backend(),
            "INSERT INTO tenants (id, name, slug) VALUES (?, ?, ?)",
            [id.into(), slug.into(), slug.into()],
        ))
        .await
        .unwrap();
    }
    let owner = crate::ChannelService::new(db.clone());
    let create = |tenant_id, slug: String, name: String| {
        owner.create_channel(crate::CreateChannelInput {
            tenant_id,
            slug,
            name,
            settings: None,
        })
    };
    let primary = create(tenant, "web".into(), "Web catalog".into())
        .await
        .unwrap();
    let inactive = create(tenant, "hidden".into(), "Hidden".into())
        .await
        .unwrap();
    let foreign = create(foreign_tenant, "web".into(), "Foreign catalog".into())
        .await
        .unwrap();
    owner
        .set_channel_active(tenant, inactive.id, false)
        .await
        .unwrap();
    for index in 0..250 {
        create(
            tenant,
            format!("channel-{index}"),
            format!("Channel {index}"),
        )
        .await
        .unwrap();
    }

    let port = in_process_public_options_read_port(db.clone());
    let admin = in_process_admin_options_read_port(db);
    let context = |tenant: Uuid| {
        PortContext::new(
            tenant.to_string(),
            PortActor::service("test-storefront"),
            "fr",
            "public-options-test",
        )
        .with_claim(CHANNEL_PUBLIC_OPTIONS_READ_CLAIM)
        .with_deadline(Duration::from_secs(5))
    };
    let mut untrusted = context(tenant);
    untrusted.actor = PortActor::user("browser");
    assert_eq!(
        port.list_active_channel_options(untrusted)
            .await
            .unwrap_err()
            .kind,
        PortErrorKind::Forbidden
    );
    let mut missing_claim = context(tenant);
    missing_claim.claims.clear();
    assert_eq!(
        port.list_active_channel_options(missing_claim)
            .await
            .unwrap_err()
            .kind,
        PortErrorKind::Forbidden
    );
    let mut missing_deadline = context(tenant);
    missing_deadline.deadline_ms = None;
    assert_eq!(
        port.list_active_channel_options(missing_deadline)
            .await
            .unwrap_err()
            .kind,
        PortErrorKind::Timeout
    );
    assert_eq!(
        port.list_active_channel_options(context(Uuid::nil()))
            .await
            .unwrap_err()
            .kind,
        PortErrorKind::Validation,
    );
    let options = port
        .list_active_channel_options(context(tenant))
        .await
        .unwrap();
    assert_eq!(options.len(), 251);
    assert_eq!(options[0].id, primary.id);
    assert!(options[0].is_default);
    assert_eq!(options[0].name, "Web catalog");
    assert!(
        options
            .iter()
            .all(|option| option.id != inactive.id && option.id != foreign.id)
    );
    assert_eq!(
        port.list_active_channel_options(context(foreign_tenant))
            .await
            .unwrap()[0]
            .id,
        foreign.id
    );

    let mut admin_context = context(tenant);
    admin_context.actor = PortActor::user(Uuid::new_v4().to_string());
    assert_eq!(
        admin
            .list_admin_channel_options(admin_context.clone())
            .await
            .unwrap_err()
            .kind,
        PortErrorKind::Forbidden,
    );
    admin_context.claims = vec![CHANNEL_ADMIN_OPTIONS_READ_CLAIM.into()];
    assert_eq!(
        port.list_active_channel_options(admin_context.clone())
            .await
            .unwrap_err()
            .kind,
        PortErrorKind::Forbidden,
    );
    for actor in [
        PortActor::service("pricing"),
        PortActor::user(Uuid::nil().to_string()),
    ] {
        let mut denied = admin_context.clone();
        denied.actor = actor;
        assert_eq!(
            admin
                .list_admin_channel_options(denied)
                .await
                .unwrap_err()
                .kind,
            PortErrorKind::Forbidden,
        );
    }
    let mut expired = admin_context.clone();
    expired.deadline_ms = Some(31_000);
    assert_eq!(
        admin
            .list_admin_channel_options(expired)
            .await
            .unwrap_err()
            .kind,
        PortErrorKind::Validation,
    );
    let all = admin
        .list_admin_channel_options(admin_context.clone())
        .await
        .unwrap();
    assert_eq!(all.len(), 252);
    assert_eq!(all[0].id, primary.id);
    assert_eq!(all[0].name, "Web catalog");
    assert!(all[0].is_default && all[0].is_active);
    assert!(
        all.iter()
            .any(|option| option.id == inactive.id && !option.is_active)
    );
    assert!(all.iter().all(|option| option.id != foreign.id));

    admin_context.tenant_id = foreign_tenant.to_string();
    let other = admin
        .list_admin_channel_options(admin_context)
        .await
        .unwrap();
    assert_eq!(other.len(), 1);
    assert_eq!(other[0].id, foreign.id);
}

#[tokio::test]
async fn active_selection_port_reads_only_active_identity_and_rejects_mismatched_pairs() {
    use sea_orm::{ConnectionTrait, Statement};
    use std::time::Duration;

    let db = sea_orm::Database::connect("sqlite::memory:").await.unwrap();
    // No translations, targets or bindings: selector admission reads identity only.
    db.execute_unprepared("CREATE TABLE channels (id TEXT PRIMARY KEY, tenant_id TEXT NOT NULL, slug TEXT NOT NULL, is_active BOOLEAN NOT NULL)")
        .await
        .unwrap();
    let tenant = Uuid::new_v4();
    let foreign = Uuid::new_v4();
    let web = Uuid::new_v4();
    let inactive = Uuid::new_v4();
    let foreign_id = Uuid::new_v4();
    for (id, tenant_id, slug, active) in [
        (web, tenant, "web", true),
        (inactive, tenant, "hidden", false),
        (foreign_id, foreign, "web", true),
    ] {
        db.execute_raw(Statement::from_sql_and_values(
            db.get_database_backend(),
            "INSERT INTO channels (id, tenant_id, slug, is_active) VALUES (?, ?, ?, ?)",
            [id.into(), tenant_id.into(), slug.into(), active.into()],
        ))
        .await
        .unwrap();
    }
    let port = in_process_active_selection_port(db);
    let context = PortContext::new(
        tenant.to_string(),
        PortActor::service("pricing"),
        "en",
        "test",
    )
    .with_deadline(Duration::from_secs(2))
    .with_claim(CHANNEL_ACTIVE_SELECTION_CLAIM);
    for selector in [
        ChannelSelection::Id(web),
        ChannelSelection::Slug(" WEB ".into()),
        ChannelSelection::IdAndSlug {
            id: web,
            slug: "web".into(),
        },
    ] {
        let selected = port
            .resolve_active_selection(context.clone(), selector)
            .await
            .unwrap();
        assert_eq!(
            selected,
            ActiveChannelSelection {
                tenant_id: tenant,
                id: web,
                slug: "web".into()
            }
        );
    }
    for id in [inactive, foreign_id, Uuid::new_v4()] {
        assert_eq!(
            port.resolve_active_selection(context.clone(), ChannelSelection::Id(id))
                .await
                .unwrap_err()
                .kind,
            PortErrorKind::NotFound,
        );
    }
    assert_eq!(
        port.resolve_active_selection(
            context.clone(),
            ChannelSelection::IdAndSlug {
                id: web,
                slug: "different".into()
            },
        )
        .await
        .unwrap_err()
        .code,
        "channel.selector_mismatch",
    );
    let mut denied = context;
    denied.actor = PortActor::user(Uuid::new_v4().to_string());
    assert_eq!(
        port.resolve_active_selection(denied, ChannelSelection::Id(web))
            .await
            .unwrap_err()
            .kind,
        PortErrorKind::Forbidden,
    );
}

#[tokio::test]
async fn embedded_reference_reader_uses_caller_snapshot_and_keeps_inactive_references() {
    use rustok_channel_ports::{ChannelReferenceConnection, ChannelReferenceReadError};
    use sea_orm::{ConnectionTrait, Statement, TransactionTrait};

    let db = sea_orm::Database::connect("sqlite::memory:").await.unwrap();
    db.execute_unprepared("CREATE TABLE channels (id TEXT PRIMARY KEY, tenant_id TEXT NOT NULL, slug TEXT NOT NULL, is_active BOOLEAN NOT NULL)")
        .await
        .unwrap();
    let tenant = Uuid::new_v4();
    let id = Uuid::new_v4();
    let txn = db.begin().await.unwrap();
    txn.execute_raw(Statement::from_sql_and_values(
        db.get_database_backend(),
        "INSERT INTO channels (id, tenant_id, slug, is_active) VALUES (?, ?, 'retired', false)",
        [id.into(), tenant.into()],
    ))
    .await
    .unwrap();
    let reader = in_process_channel_reference_read_port();
    let view = ChannelReferenceConnection::Transaction(&txn);
    for selector in [
        ChannelSelection::Id(id),
        ChannelSelection::Slug(" RETIRED ".into()),
        ChannelSelection::IdAndSlug {
            id,
            slug: "retired".into(),
        },
    ] {
        let row = reader
            .read_channel_reference(view, tenant, selector)
            .await
            .unwrap();
        assert_eq!(
            row,
            ChannelIdentity {
                id,
                slug: "retired".into()
            }
        );
    }
    for (tenant_id, selector) in [
        (Uuid::new_v4(), ChannelSelection::Id(id)),
        (
            tenant,
            ChannelSelection::IdAndSlug {
                id,
                slug: "other".into(),
            },
        ),
        (tenant, ChannelSelection::Slug(" ".into())),
    ] {
        assert!(matches!(
            reader
                .read_channel_reference(view, tenant_id, selector)
                .await,
            Err(ChannelReferenceReadError::InvalidReference(_))
        ));
    }
    txn.rollback().await.unwrap();
    assert!(matches!(
        reader
            .read_channel_reference(
                ChannelReferenceConnection::Connection(&db),
                tenant,
                ChannelSelection::Id(id)
            )
            .await,
        Err(ChannelReferenceReadError::InvalidReference(_))
    ));
}

#[tokio::test]
async fn web_routing_ports_read_verified_web_override_not_cached_settings() {
    use crate::homepage_web_routing::HomepageWebEdit;
    use rustok_api::{ChannelContext, ChannelResolutionSource};
    use rustok_channel_ports::{
        CHANNEL_LOCALE_PREFIX_READ_CLAIM, CHANNEL_SECTION_ROUTES_READ_CLAIM,
        CHANNEL_SHOP_ROUTES_READ_CLAIM, ChannelShopLocaleRoute, ChannelShopRoutes,
    };
    use sea_orm::{ConnectionTrait, Statement};

    let db = setup_db_for_port_tests().await;
    let tenant = Uuid::new_v4();
    db.execute_raw(Statement::from_sql_and_values(
        db.get_database_backend(),
        "INSERT INTO tenants (id, name, slug) VALUES (?, 'Tenant', 'tenant')",
        [tenant.into()],
    ))
    .await
    .unwrap();
    let shop = super::in_process_shop_routes_read_port(db.clone());
    let shop_context = || {
        PortContext::new(
            tenant.to_string(),
            PortActor::service("test-shop"),
            "en",
            "shop-routes",
        )
        .with_claim(CHANNEL_SHOP_ROUTES_READ_CLAIM)
        .with_deadline(std::time::Duration::from_secs(2))
    };
    let shop_locales = ["en".into(), "EN".into(), "ru".into()];
    assert_eq!(
        shop.read_shop_routes(shop_context(), None, &shop_locales)
            .await
            .unwrap(),
        ChannelShopRoutes::TenantWithoutChannels,
    );
    let owner = crate::ChannelService::new(db.clone());
    let channel = owner
        .create_channel(crate::CreateChannelInput {
            tenant_id: tenant,
            slug: "web".into(),
            name: "Web".into(),
            settings: None,
        })
        .await
        .unwrap();
    let target = owner
        .add_target(
            channel.id,
            crate::CreateChannelTargetInput {
                target_type: "web_domain".into(),
                value: "store.example.test".into(),
                is_primary: true,
                settings: None,
            },
        )
        .await
        .unwrap();

    let read = super::in_process_locale_prefix_read_port(db.clone());
    let section_routes = super::in_process_section_routes_read_port(db);
    let context = |tenant: Uuid| {
        PortContext::new(
            tenant.to_string(),
            PortActor::service("test-storefront"),
            "en",
            "locale-urls",
        )
        .with_claim(CHANNEL_LOCALE_PREFIX_READ_CLAIM)
        .with_deadline(std::time::Duration::from_secs(2))
    };
    let mut selected = ChannelContext {
        id: channel.id,
        tenant_id: tenant,
        slug: channel.slug,
        name: channel.name,
        is_active: true,
        status: "active".into(),
        target_type: Some("web_domain".into()),
        target_value: Some("store.example.test".into()),
        settings: serde_json::Value::Null,
        resolution_source: ChannelResolutionSource::Host,
        resolution_trace: Vec::new(),
    };
    assert_eq!(
        read.hide_locale_prefix(context(tenant), &selected)
            .await
            .unwrap(),
        None
    );
    let edit = |target_id: Option<Uuid>, expected_revision, hide_locale_prefix| HomepageWebEdit {
        target_id,
        expected_revision,
        locale: "en".into(),
        segment: Some(
            if target_id.is_some() {
                "store"
            } else {
                "catalog"
            }
            .into(),
        ),
        hide_locale_prefix,
        blog_segment: target_id.is_none().then(|| "stories".into()),
        forum_segment: target_id.is_some().then(|| "community".into()),
    };
    let updated = owner
        .set_homepage_web_routing(tenant, channel.id, edit(None, 0, Some(true)))
        .await
        .unwrap();
    owner
        .set_homepage_web_routing(
            tenant,
            channel.id,
            edit(Some(target.id), updated.revision, Some(false)),
        )
        .await
        .unwrap();
    assert_eq!(
        read.hide_locale_prefix(context(tenant), &selected)
            .await
            .unwrap(),
        Some(false)
    );
    let resolved = shop
        .read_shop_routes(shop_context(), Some(&selected), &shop_locales)
        .await
        .unwrap();
    assert_eq!(
        resolved,
        ChannelShopRoutes::Resolved(vec![
            ChannelShopLocaleRoute {
                locale: "en".into(),
                segment: "store".into()
            },
            ChannelShopLocaleRoute {
                locale: "ru".into(),
                segment: "shop".into()
            },
        ])
    );
    let locales = ["ru".into(), "en".into()];
    let aliases = section_routes
        .read_section_aliases(
            context(tenant).with_claim(CHANNEL_SECTION_ROUTES_READ_CLAIM),
            &selected,
            &locales,
        )
        .await
        .unwrap();
    assert_eq!(aliases[0].locale, "ru");
    assert_eq!(aliases[0].blog_segment, None);
    assert_eq!(aliases[1].blog_segment.as_deref(), Some("stories"));
    assert_eq!(aliases[1].forum_segment.as_deref(), Some("community"));
    selected.target_value = Some("not-attached.example.test".into());
    assert_eq!(
        section_routes
            .read_section_aliases(
                context(tenant).with_claim(CHANNEL_SECTION_ROUTES_READ_CLAIM),
                &selected,
                &locales,
            )
            .await
            .unwrap_err()
            .kind,
        PortErrorKind::NotFound,
    );
    assert_eq!(
        read.hide_locale_prefix(context(tenant), &selected)
            .await
            .unwrap_err()
            .kind,
        PortErrorKind::NotFound,
    );
    assert_eq!(
        read.hide_locale_prefix(context(Uuid::new_v4()), &selected)
            .await
            .unwrap_err()
            .kind,
        PortErrorKind::NotFound
    );
    let mut denied = context(tenant);
    denied.claims.clear();
    assert_eq!(
        read.hide_locale_prefix(denied, &selected)
            .await
            .unwrap_err()
            .kind,
        PortErrorKind::Forbidden
    );
    selected.target_value = Some(target.value.clone());
    owner.delete_target(channel.id, target.id).await.unwrap();
    let stale = shop
        .read_shop_routes(shop_context(), Some(&selected), &shop_locales)
        .await
        .unwrap_err();
    assert_eq!(stale.kind, PortErrorKind::NotFound);

    // A channel-only selection still inherits the live Channel settings.
    let mut channel_only = selected.clone();
    channel_only.target_type = None;
    channel_only.target_value = None;
    assert_eq!(
        read.hide_locale_prefix(context(tenant), &channel_only)
            .await
            .unwrap(),
        Some(true)
    );
    let aliases = section_routes
        .read_section_aliases(
            context(tenant).with_claim(CHANNEL_SECTION_ROUTES_READ_CLAIM),
            &channel_only,
            &locales,
        )
        .await
        .unwrap();
    assert_eq!(aliases[1].blog_segment.as_deref(), Some("stories"));
    assert_eq!(aliases[1].forum_segment, None);
    let inherited = ChannelShopRoutes::Resolved(vec![
        ChannelShopLocaleRoute {
            locale: "en".into(),
            segment: "catalog".into(),
        },
        ChannelShopLocaleRoute {
            locale: "ru".into(),
            segment: "shop".into(),
        },
    ]);
    assert_eq!(
        shop.read_shop_routes(shop_context(), Some(&channel_only), &shop_locales)
            .await
            .unwrap(),
        inherited,
    );
    let mobile = owner
        .add_target(
            channel.id,
            crate::CreateChannelTargetInput {
                target_type: "mobile_app".into(),
                value: "mobile-app".into(),
                is_primary: false,
                settings: None,
            },
        )
        .await
        .unwrap();
    let mut mobile_selected = channel_only.clone();
    mobile_selected.target_type = Some(mobile.target_type);
    mobile_selected.target_value = Some(mobile.value);
    assert_eq!(
        shop.read_shop_routes(shop_context(), Some(&mobile_selected), &shop_locales)
            .await
            .unwrap(),
        inherited,
    );
    mobile_selected.target_value = None;
    assert_eq!(
        shop.read_shop_routes(shop_context(), Some(&mobile_selected), &shop_locales)
            .await
            .unwrap_err()
            .kind,
        PortErrorKind::NotFound,
    );

    owner
        .set_channel_active(tenant, channel.id, false)
        .await
        .unwrap();
    assert_eq!(
        shop.read_shop_routes(shop_context(), None, &shop_locales[..1])
            .await
            .unwrap(),
        ChannelShopRoutes::Resolved(vec![ChannelShopLocaleRoute {
            locale: "en".into(),
            segment: "shop".into()
        },]),
    );
    assert_eq!(
        shop.read_shop_routes(shop_context(), Some(&selected), &shop_locales)
            .await
            .unwrap_err()
            .kind,
        PortErrorKind::NotFound,
    );
    assert_eq!(
        read.hide_locale_prefix(context(tenant), &selected)
            .await
            .unwrap_err()
            .kind,
        PortErrorKind::NotFound
    );
}

#[tokio::test]
async fn homepage_projection_keeps_target_locale_and_tenant_scopes() {
    use crate::homepage_assignments::{
        ChannelHomepages, HomepageEdit, in_process_homepage_read_port,
    };
    use rustok_channel_ports::{
        CHANNEL_HOMEPAGE_READ_CLAIM, ChannelHomepageAssignment as Assignment,
        ChannelHomepageSelection, ChannelHomepageSlot as Slot,
    };
    use sea_orm::{ConnectionTrait, Statement};

    let db = setup_db_for_port_tests().await;
    let tenant = Uuid::new_v4();
    db.execute_raw(Statement::from_sql_and_values(
        db.get_database_backend(),
        "INSERT INTO tenants (id, name, slug) VALUES (?, 'Tenant', 'homepage-tenant')",
        [tenant.into()],
    ))
    .await
    .unwrap();

    let port = in_process_homepage_read_port(db.clone());
    let context = |tenant: Uuid, locale: &str| {
        PortContext::new(
            tenant.to_string(),
            PortActor::service("pages"),
            locale,
            "homepage-test",
        )
        .with_claim(CHANNEL_HOMEPAGE_READ_CLAIM)
        .with_deadline(std::time::Duration::from_secs(2))
    };
    assert_eq!(
        port.read_homepage(context(tenant, "en"), None, Slot::Site)
            .await
            .unwrap(),
        Assignment::TenantWithoutChannels
    );
    let owner = crate::ChannelService::new(db.clone());
    let shared = Uuid::new_v4();
    let per_target = Uuid::new_v4();
    let legacy = Uuid::new_v4();
    let mut profile = ChannelHomepages::default();
    profile.legacy.insert("site".into(), legacy);
    let channel = owner
        .create_channel(crate::CreateChannelInput {
            tenant_id: tenant,
            slug: "web".into(),
            name: "Web".into(),
            settings: None,
        })
        .await
        .unwrap();
    // Model an assignment imported by the pre-channel settings migration.
    db.execute_raw(Statement::from_sql_and_values(
        db.get_database_backend(),
        "UPDATE channels SET settings = ? WHERE id = ?",
        [
            profile
                .into_settings(channel.settings.clone())
                .unwrap()
                .to_string()
                .into(),
            channel.id.into(),
        ],
    ))
    .await
    .unwrap();
    let target = owner
        .add_target(
            channel.id,
            crate::CreateChannelTargetInput {
                target_type: "web_domain".into(),
                value: "store.example.test".into(),
                is_primary: true,
                settings: None,
            },
        )
        .await
        .unwrap();
    let edit = |target_id, expected_revision, page_id| HomepageEdit {
        target_id,
        expected_revision,
        page_id,
        locale: "en".into(),
        section: "site".into(),
    };
    let profile = owner
        .set_homepage_assignment(tenant, channel.id, edit(None, 0, Some(shared)))
        .await
        .unwrap();
    owner
        .set_homepage_assignment(
            tenant,
            channel.id,
            edit(Some(target.id), profile.revision, Some(per_target)),
        )
        .await
        .unwrap();
    let mut selection = ChannelHomepageSelection {
        id: channel.id,
        slug: "web".into(),
        web_domain: Some("store.example.test".into()),
    };
    let exact = |page_id| Assignment::Assigned {
        page_id,
        allow_locale_fallback: false,
    };
    assert_eq!(
        port.read_homepage(context(tenant, "en"), Some(&selection), Slot::Site)
            .await
            .unwrap(),
        exact(per_target)
    );
    assert_eq!(
        port.read_homepage(context(tenant, "en"), Some(&selection), Slot::Category)
            .await
            .unwrap(),
        Assignment::Unassigned
    );
    assert_eq!(
        port.read_homepage(context(tenant, "fr"), Some(&selection), Slot::Site)
            .await
            .unwrap(),
        Assignment::Assigned {
            page_id: legacy,
            allow_locale_fallback: true
        }
    );
    assert_eq!(
        port.read_homepage(context(Uuid::new_v4(), "en"), Some(&selection), Slot::Site)
            .await
            .unwrap(),
        Assignment::Unassigned
    );
    let mut denied = context(tenant, "en");
    denied.claims.clear();
    assert_eq!(
        port.read_homepage(denied, Some(&selection), Slot::Site)
            .await
            .unwrap_err()
            .kind,
        rustok_api::PortErrorKind::Forbidden
    );
    selection.web_domain = Some("other.example.test".into());
    assert_eq!(
        port.read_homepage(context(tenant, "en"), Some(&selection), Slot::Site)
            .await
            .unwrap(),
        Assignment::Unassigned,
    );
    selection.web_domain = Some("invalid host".into());
    assert_eq!(
        port.read_homepage(context(tenant, "en"), Some(&selection), Slot::Site)
            .await
            .unwrap_err()
            .kind,
        PortErrorKind::Validation,
    );
    selection.web_domain = None;
    assert_eq!(
        port.read_homepage(context(tenant, "en"), Some(&selection), Slot::Site)
            .await
            .unwrap(),
        exact(shared)
    );
    selection.slug = "different".into();
    assert_eq!(
        port.read_homepage(context(tenant, "en"), Some(&selection), Slot::Site)
            .await
            .unwrap(),
        Assignment::Unassigned
    );

    db.execute_raw(Statement::from_sql_and_values(
        db.get_database_backend(),
        "UPDATE channels SET is_active = 0, is_default = 0 WHERE id = ?",
        [channel.id.into()],
    ))
    .await
    .unwrap();
    selection.slug = "web".into();
    assert_eq!(
        port.read_homepage(context(tenant, "en"), Some(&selection), Slot::Site)
            .await
            .unwrap(),
        Assignment::Unassigned
    );
    assert_eq!(
        port.read_homepage(context(tenant, "en"), None, Slot::Site)
            .await
            .unwrap(),
        Assignment::Unassigned
    );
}

#[tokio::test]
async fn target_lifecycle_retires_homepage_overrides_and_preserves_shared_profile() {
    use crate::homepage_assignments::{ChannelHomepages, HomepageEdit};
    use crate::homepage_web_routing::{HomepageWebEdit, HomepageWebRouting};
    use rustok_channel_ports::{
        CHANNEL_HOMEPAGE_READ_CLAIM, ChannelHomepageAssignment as Assignment,
        ChannelHomepageSelection, ChannelHomepageSlot as Slot,
    };
    use sea_orm::{ConnectionTrait, Statement};
    let db = setup_db_for_port_tests().await;
    let tenant = Uuid::new_v4();
    db.execute_raw(Statement::from_sql_and_values(
        db.get_database_backend(),
        "INSERT INTO tenants (id, name, slug) VALUES (?, 'Site', 'target-lifecycle')",
        [tenant.into()],
    ))
    .await
    .unwrap();
    let owner = crate::ChannelService::new(db.clone());
    let channel = owner
        .create_channel(crate::CreateChannelInput {
            tenant_id: tenant,
            slug: "web".into(),
            name: "Web".into(),
            settings: Some(serde_json::json!({"unrelated":"keep"})),
        })
        .await
        .unwrap();
    let target = owner
        .add_target(
            channel.id,
            crate::CreateChannelTargetInput {
                target_type: "web_domain".into(),
                value: "old.example.test".into(),
                is_primary: true,
                settings: None,
            },
        )
        .await
        .unwrap();
    let shared = Uuid::new_v4();
    let override_page = Uuid::new_v4();
    let assign = |target_id, expected_revision, page_id| HomepageEdit {
        target_id,
        expected_revision,
        locale: "en".into(),
        section: "site".into(),
        page_id,
    };
    let routing = |expected_revision| HomepageWebEdit {
        target_id: Some(target.id),
        expected_revision,
        locale: "en".into(),
        segment: Some("catalog".into()),
        hide_locale_prefix: Some(true),
        blog_segment: None,
        forum_segment: None,
    };
    let profile = owner
        .set_homepage_assignment(tenant, channel.id, assign(None, 0, Some(shared)))
        .await
        .unwrap();
    let profile = owner
        .set_homepage_assignment(
            tenant,
            channel.id,
            assign(Some(target.id), profile.revision, Some(override_page)),
        )
        .await
        .unwrap();
    let profile = owner
        .set_homepage_web_routing(tenant, channel.id, routing(profile.revision))
        .await
        .unwrap();
    let update = |kind: &str, value: &str| crate::UpdateChannelTargetInput {
        target_type: kind.into(),
        value: value.into(),
        is_primary: true,
        settings: None,
    };
    let port = crate::homepage_assignments::in_process_homepage_read_port(db.clone());
    let context = || {
        PortContext::new(
            tenant.to_string(),
            PortActor::service("pages"),
            "en",
            "target-retirement",
        )
        .with_claim(CHANNEL_HOMEPAGE_READ_CLAIM)
        .with_deadline(std::time::Duration::from_secs(2))
    };
    let selection = |domain: &str| ChannelHomepageSelection {
        id: channel.id,
        slug: channel.slug.clone(),
        web_domain: Some(domain.to_owned()),
    };
    // Changing the domain without replacing the Web target keeps its own
    // assignment, but the former domain cannot inherit the shared page.
    owner
        .update_target(
            channel.id,
            target.id,
            update("web_domain", "new.example.test"),
        )
        .await
        .unwrap();
    assert_eq!(
        port.read_homepage(context(), Some(&selection("old.example.test")), Slot::Site)
            .await
            .unwrap(),
        Assignment::Unassigned
    );
    assert_eq!(
        port.read_homepage(context(), Some(&selection("new.example.test")), Slot::Site)
            .await
            .unwrap(),
        Assignment::Assigned {
            page_id: override_page,
            allow_locale_fallback: false
        }
    );
    owner
        .update_target(channel.id, target.id, update("mobile_app", "mobile"))
        .await
        .unwrap();
    let row = owner
        .get_channel_for_tenant(tenant, channel.id)
        .await
        .unwrap();
    let cleaned = ChannelHomepages::from_channel_settings(&row.settings).unwrap();
    assert_eq!(cleaned.revision, profile.revision + 1);
    assert!(!cleaned.targets.contains_key(&target.id));
    assert!(!cleaned.web_targets.contains_key(&target.id));
    assert_eq!(cleaned.explicit(None, "en", "site"), Some(shared));
    assert_eq!(row.settings["unrelated"], "keep");
    owner
        .update_target(
            channel.id,
            target.id,
            update("web_domain", "new.example.test"),
        )
        .await
        .unwrap();
    assert_eq!(
        port.read_homepage(context(), Some(&selection("new.example.test")), Slot::Site)
            .await
            .unwrap(),
        Assignment::Assigned {
            page_id: shared,
            allow_locale_fallback: false
        }
    );

    // Simulate orphaned profile JSON left behind by the previous implementation.
    let orphan = Uuid::new_v4();
    let mut legacy = cleaned.clone();
    legacy
        .targets
        .entry(orphan)
        .or_default()
        .entry("en".into())
        .or_default()
        .insert("site".into(), Some(override_page));
    legacy.web_targets.insert(
        orphan,
        HomepageWebRouting {
            hide_locale_prefix: Some(true),
            ..Default::default()
        },
    );
    let old_settings = legacy.into_settings(row.settings).unwrap();
    db.execute_raw(Statement::from_sql_and_values(
        db.get_database_backend(),
        "UPDATE channels SET settings = ? WHERE id = ?",
        [old_settings.to_string().into(), channel.id.into()],
    ))
    .await
    .unwrap();
    let pruned = owner
        .set_homepage_assignment(
            tenant,
            channel.id,
            assign(None, cleaned.revision, Some(shared)),
        )
        .await
        .unwrap();
    assert_eq!(pruned.revision, cleaned.revision + 1);
    assert!(!pruned.targets.contains_key(&orphan));
    assert!(!pruned.web_targets.contains_key(&orphan));
    let assigned = owner
        .set_homepage_assignment(
            tenant,
            channel.id,
            assign(Some(target.id), pruned.revision, Some(override_page)),
        )
        .await
        .unwrap();
    let assigned = owner
        .set_homepage_web_routing(tenant, channel.id, routing(assigned.revision))
        .await
        .unwrap();
    // A cleanup conflict must roll back the target deletion and its generation.
    let row = owner
        .get_channel_for_tenant(tenant, channel.id)
        .await
        .unwrap();
    let saved = row.settings;
    let mut exhausted = assigned.clone();
    exhausted.revision = i32::MAX;
    db.execute_raw(Statement::from_sql_and_values(
        db.get_database_backend(),
        "UPDATE channels SET settings = ? WHERE id = ?",
        [
            exhausted
                .into_settings(saved.clone())
                .unwrap()
                .to_string()
                .into(),
            channel.id.into(),
        ],
    ))
    .await
    .unwrap();
    let generation = crate::read_resolution_invalidation_generation(&db)
        .await
        .unwrap();
    assert!(matches!(
        owner.delete_target(channel.id, target.id).await,
        Err(crate::ChannelError::Conflict(_))
    ));
    assert_eq!(
        crate::read_resolution_invalidation_generation(&db)
            .await
            .unwrap(),
        generation
    );
    assert_eq!(
        port.read_homepage(context(), Some(&selection("new.example.test")), Slot::Site)
            .await
            .unwrap(),
        Assignment::Assigned {
            page_id: override_page,
            allow_locale_fallback: false
        }
    );
    db.execute_raw(Statement::from_sql_and_values(
        db.get_database_backend(),
        "UPDATE channels SET settings = ? WHERE id = ?",
        [saved.to_string().into(), channel.id.into()],
    ))
    .await
    .unwrap();
    owner.delete_target(channel.id, target.id).await.unwrap();
    let row = owner
        .get_channel_for_tenant(tenant, channel.id)
        .await
        .unwrap();
    let cleaned = ChannelHomepages::from_channel_settings(&row.settings).unwrap();
    assert_eq!(cleaned.revision, assigned.revision + 1);
    assert!(!cleaned.targets.contains_key(&target.id));
    assert!(!cleaned.web_targets.contains_key(&target.id));
    assert_eq!(cleaned.explicit(None, "en", "site"), Some(shared));
    assert_eq!(row.settings["unrelated"], "keep");
    assert_eq!(
        port.read_homepage(context(), Some(&selection("new.example.test")), Slot::Site)
            .await
            .unwrap(),
        Assignment::Unassigned
    );
}

#[tokio::test]
async fn channel_language_policy_is_revisioned_and_independent_of_other_channels() {
    use crate::dto::{CreateChannelInput, UpdateChannelInput};
    use rustok_api::RuntimeLocale;
    use rustok_channel_ports::*;
    use sea_orm::{ConnectionTrait, Statement};
    fn locale(tag: &str) -> RuntimeLocale {
        RuntimeLocale::new(tag).unwrap()
    }
    let db = setup_db_for_port_tests().await;
    let tenant = Uuid::new_v4();
    let other = Uuid::new_v4();
    for (id, slug) in [(tenant, "languages"), (other, "other-languages")] {
        db.execute_raw(Statement::from_sql_and_values(db.get_database_backend(),
            "INSERT INTO tenants (id,name,slug,settings,default_locale,is_active,created_at,updated_at) VALUES (?,?,?,?,?,?,CURRENT_TIMESTAMP,CURRENT_TIMESTAMP)",
            [id.into(),slug.into(),slug.into(),"{}".into(),"en".into(),true.into()])).await.unwrap();
    }
    // This fixture has no Tenant language table or selected locale provider.
    let port = crate::locale_policy::in_process_channel_locale_policy_port(db.clone(), None);
    let service = crate::ChannelService::new(db);
    let read = |id: Uuid| {
        PortContext::new(id.to_string(), PortActor::service("test"), "en", "read")
            .with_deadline(std::time::Duration::from_secs(3))
            .with_claim(CHANNEL_LOCALE_POLICY_READ_CLAIM)
    };
    let write = || {
        PortContext::new(
            tenant.to_string(),
            PortActor::user(Uuid::new_v4().to_string()),
            "en",
            "write",
        )
        .with_deadline(std::time::Duration::from_secs(3))
        .with_claim(CHANNEL_LOCALE_POLICY_WRITE_CLAIM)
    };
    // Installer bootstrap materializes the same explicit policy in its
    // insert transaction and never modifies an existing Channel on replay.
    service.ensure_initial_default_channel(other).await.unwrap();
    let initial = service
        .get_channel_by_slug(other, "default")
        .await
        .unwrap()
        .unwrap();
    let initial_proof = port
        .read_locale_policy(read(other), initial.id)
        .await
        .unwrap();
    assert_eq!(
        initial_proof.configuration,
        ChannelLocaleConfiguration::initial(locale(rustok_api::PLATFORM_FALLBACK_LOCALE))
    );
    service.ensure_initial_default_channel(other).await.unwrap();
    assert_eq!(
        port.read_locale_policy(read(other), initial.id)
            .await
            .unwrap(),
        initial_proof
    );
    let mut channels = Vec::new();
    for (slug, tags, default) in [
        ("web", vec!["ru"], "ru"),
        ("shop", vec!["ru", "en"], "en"),
        ("mobile", vec!["en", "de", "sr-Latn-RS"], "sr-Latn-RS"),
    ] {
        let channel = service
            .create_channel(CreateChannelInput {
                tenant_id: tenant,
                slug: slug.into(),
                name: slug.into(),
                settings: Some(serde_json::json!({"keep":true})),
            })
            .await
            .unwrap();
        let policy = ChannelLocalePolicy {
            locales: tags.into_iter().map(locale).collect(),
            default_locale: locale(default),
            fallbacks: Default::default(),
        };
        let before = port
            .read_locale_policy(read(tenant), channel.id)
            .await
            .unwrap();
        assert_eq!(
            before.configuration,
            ChannelLocaleConfiguration::initial(locale(rustok_api::PLATFORM_FALLBACK_LOCALE))
        );
        let after = port
            .replace_publication_locale_policy(
                write(),
                channel.id,
                ReplaceChannelLocalePolicy {
                    expected_revision: 0,
                    policy: policy.clone(),
                },
            )
            .await
            .unwrap();
        after.verify_scope(tenant, channel.id, Some(slug)).unwrap();
        assert_eq!(after.configuration.revision, 1);
        assert_eq!(after.configuration.policy, policy.clone());
        // The admitted pre-edit snapshot still contains the explicit creation seed. Reading
        // the current row here would unexpectedly mix two resolution revisions.
        let mut admitted = rustok_api::ChannelContext {
            id: channel.id,
            tenant_id: tenant,
            slug: channel.slug.clone(),
            name: channel.name.clone(),
            is_active: true,
            status: "active".into(),
            target_type: None,
            target_value: None,
            settings: channel.settings.clone(),
            resolution_source: rustok_api::ChannelResolutionSource::Default,
            resolution_trace: vec![],
        };
        let snapshot = port
            .read_resolved_locale_policy(read(tenant), &admitted)
            .await
            .unwrap();
        assert_eq!(snapshot, before);
        assert!(
            port.read_resolved_locale_policy(read(other), &admitted)
                .await
                .is_err()
        );
        admitted.is_active = false;
        assert!(
            port.read_resolved_locale_policy(read(tenant), &admitted)
                .await
                .is_err()
        );
        admitted.is_active = true;
        admitted.settings[CHANNEL_LOCALE_POLICY_KEY] = serde_json::json!({"invalid":true});
        assert!(
            port.read_resolved_locale_policy(read(tenant), &admitted)
                .await
                .is_err()
        );
        assert!(
            port.replace_publication_locale_policy(
                write(),
                channel.id,
                ReplaceChannelLocalePolicy {
                    expected_revision: 0,
                    policy: policy.clone()
                }
            )
            .await
            .is_err()
        );
        assert!(
            port.read_locale_policy(read(other), channel.id)
                .await
                .is_err()
        );
        // Ordinary generic settings edits cannot remove or forge the reserved policy.
        service.update_channel(tenant,channel.id,UpdateChannelInput{name:None,settings:Some(serde_json::json!({"other":42,"channel_locale_policy":{"revision":999,"policy":null}}))}).await.unwrap();
        let after_settings = port
            .read_locale_policy(read(tenant), channel.id)
            .await
            .unwrap();
        assert_eq!(after_settings.configuration, after.configuration);
        channels.push((channel.id, after.configuration));
    }
    let next = ChannelLocalePolicy {
        locales: vec![locale("ga-IE"), locale("fr"), locale("sr-Latn-RS")],
        default_locale: locale("ga-IE"),
        fallbacks: [
            (locale("sr-Latn-RS"), locale("fr")),
            (locale("fr"), locale("ga-IE")),
        ]
        .into_iter()
        .collect(),
    };
    let response = port
        .replace_publication_locale_policy(
            write(),
            channels[0].0,
            ReplaceChannelLocalePolicy {
                expected_revision: 1,
                policy: next.clone(),
            },
        )
        .await
        .unwrap();
    assert_eq!(response.configuration.revision, 2);
    assert_eq!(response.configuration.policy, next);
    for (id, prior) in &channels[1..] {
        assert_eq!(
            &port
                .read_locale_policy(read(tenant), *id)
                .await
                .unwrap()
                .configuration,
            prior
        );
    }
    // Invalid fallback cycle, foreign destination and stale revision cannot modify the row.
    let mut cycle = next.clone();
    cycle
        .fallbacks
        .insert(locale("ga-IE"), locale("sr-Latn-RS"));
    let mut foreign = next.clone();
    foreign.fallbacks.insert(locale("fr"), locale("en"));
    for policy in [cycle, foreign] {
        assert!(
            port.replace_publication_locale_policy(
                write(),
                channels[0].0,
                ReplaceChannelLocalePolicy {
                    expected_revision: 2,
                    policy
                }
            )
            .await
            .is_err()
        );
    }
    assert_eq!(
        port.read_locale_policy(read(tenant), channels[0].0)
            .await
            .unwrap(),
        response
    );
}

#[tokio::test]
async fn homepage_admin_reads_exact_owner_directory_and_assignment_snapshot() {
    use crate::homepage_assignments::HomepageEdit;
    use rustok_channel_ports::{
        CHANNEL_HOMEPAGE_ADMIN_READ_CLAIM, ChannelHomepageWorkspaceReadRequest,
    };
    use sea_orm::{ConnectionTrait, Statement};
    use std::time::Duration;

    let db = setup_db_for_port_tests().await;
    let tenant = Uuid::new_v4();
    let foreign = Uuid::new_v4();
    for (id, slug) in [(tenant, "homepage-admin"), (foreign, "homepage-foreign")] {
        db.execute_raw(Statement::from_sql_and_values(
            db.get_database_backend(),
            "INSERT INTO tenants (id, name, slug) VALUES (?, ?, ?)",
            [id.into(), slug.into(), slug.into()],
        ))
        .await
        .unwrap();
    }
    let owner = crate::ChannelService::new(db.clone());
    let create = |tenant_id, slug: &str| {
        owner.create_channel(crate::CreateChannelInput {
            tenant_id,
            slug: slug.into(),
            name: slug.into(),
            settings: None,
        })
    };
    let web = create(tenant, "web").await.unwrap();
    let locale_port = crate::locale_policy::in_process_channel_locale_policy_port(db.clone(), None);
    locale_port
        .replace_publication_locale_policy(
            PortContext::new(
                tenant.to_string(),
                PortActor::user(Uuid::new_v4().to_string()),
                "en",
                "workspace-languages",
            )
            .with_claim(rustok_channel_ports::CHANNEL_LOCALE_POLICY_WRITE_CLAIM)
            .with_deadline(Duration::from_secs(2)),
            web.id,
            rustok_channel_ports::ReplaceChannelLocalePolicy {
                expected_revision: 0,
                policy: rustok_channel_ports::ChannelLocalePolicy {
                    default_locale: rustok_api::RuntimeLocale::new("en").unwrap(),
                    locales: vec![
                        rustok_api::RuntimeLocale::new("en").unwrap(),
                        rustok_api::RuntimeLocale::new("fr").unwrap(),
                    ],
                    fallbacks: Default::default(),
                },
            },
        )
        .await
        .unwrap();
    let inactive = create(tenant, "inactive").await.unwrap();
    let foreign_channel = create(foreign, "foreign").await.unwrap();
    owner
        .set_channel_active(tenant, inactive.id, false)
        .await
        .unwrap();
    let target = owner
        .add_target(
            web.id,
            crate::CreateChannelTargetInput {
                target_type: "web_domain".into(),
                value: "home.example.test".into(),
                is_primary: true,
                settings: None,
            },
        )
        .await
        .unwrap();
    let foreign_target = owner
        .add_target(
            foreign_channel.id,
            crate::CreateChannelTargetInput {
                target_type: "web_domain".into(),
                value: "foreign.example.test".into(),
                is_primary: true,
                settings: None,
            },
        )
        .await
        .unwrap();
    let shared = Uuid::new_v4();
    let assigned = Uuid::new_v4();
    let edit = |target_id, expected_revision, page_id| HomepageEdit {
        target_id,
        expected_revision,
        locale: "en".into(),
        section: "site".into(),
        page_id: Some(page_id),
    };
    let profile = owner
        .set_homepage_assignment(tenant, web.id, edit(None, 0, shared))
        .await
        .unwrap();
    let profile = owner
        .set_homepage_assignment(
            tenant,
            web.id,
            edit(Some(target.id), profile.revision, assigned),
        )
        .await
        .unwrap();
    let provider = in_process_homepage_admin_read_port(db);
    let context = |scope: Uuid| {
        PortContext::new(
            scope.to_string(),
            PortActor::user(Uuid::new_v4().to_string()),
            "en",
            "homepage-admin-fixture",
        )
        .with_claim(CHANNEL_HOMEPAGE_ADMIN_READ_CLAIM)
        .with_deadline(Duration::from_secs(2))
    };
    let snapshot = provider
        .list_homepage_directory(context(tenant))
        .await
        .unwrap();
    assert_eq!(snapshot.channels.len(), 1);
    assert_eq!(snapshot.channels[0].id, web.id);
    assert_eq!(snapshot.channels[0].targets[0].id, target.id);
    assert!(snapshot.channels[0].targets[0].is_web());
    let request = ChannelHomepageWorkspaceReadRequest {
        channel_id: web.id,
        target_id: Some(target.id),
        locales: vec!["en".into(), "fr".into()],
        sections: vec!["site".into(), "blog".into()],
    };
    let workspace = provider
        .read_homepage_workspace(context(tenant), request.clone())
        .await
        .unwrap();
    assert_eq!(workspace.revision, profile.revision);
    assert_eq!(workspace.assignments.len(), 4);
    assert_eq!(workspace.assignments[0].page_id, Some(assigned));
    assert_eq!(workspace.assignments[0].inherited_page_id, Some(shared));
    assert!(
        workspace.assignments[1..]
            .iter()
            .all(|row| row.page_id.is_none() && row.inherited_page_id.is_none())
    );
    let common = provider
        .read_homepage_workspace(
            context(tenant),
            ChannelHomepageWorkspaceReadRequest {
                target_id: None,
                ..request.clone()
            },
        )
        .await
        .unwrap();
    assert_eq!(common.assignments[0].page_id, Some(shared));
    assert_eq!(common.assignments[0].inherited_page_id, None);
    for invalid in [
        ChannelHomepageWorkspaceReadRequest {
            channel_id: inactive.id,
            target_id: None,
            ..request.clone()
        },
        ChannelHomepageWorkspaceReadRequest {
            target_id: Some(foreign_target.id),
            ..request.clone()
        },
        ChannelHomepageWorkspaceReadRequest {
            channel_id: foreign_channel.id,
            target_id: None,
            ..request.clone()
        },
    ] {
        assert_eq!(
            provider
                .read_homepage_workspace(context(tenant), invalid)
                .await
                .unwrap_err()
                .kind,
            PortErrorKind::NotFound
        );
    }
    use crate::homepage_web_routing::HomepageWebEdit;
    use rustok_channel_ports::ChannelHomepageWebWorkspaceReadRequest;
    let profile = owner
        .set_homepage_web_routing(
            tenant,
            web.id,
            HomepageWebEdit {
                target_id: None,
                expected_revision: profile.revision,
                locale: "en".into(),
                segment: Some("catalog".into()),
                hide_locale_prefix: Some(true),
                blog_segment: Some("stories".into()),
                forum_segment: None,
            },
        )
        .await
        .unwrap();
    let profile = owner
        .set_homepage_web_routing(
            tenant,
            web.id,
            HomepageWebEdit {
                target_id: Some(target.id),
                expected_revision: profile.revision,
                locale: "en".into(),
                segment: Some("store".into()),
                hide_locale_prefix: Some(false),
                blog_segment: None,
                forum_segment: None,
            },
        )
        .await
        .unwrap();
    let web_request = ChannelHomepageWebWorkspaceReadRequest {
        channel_id: web.id,
        target_id: Some(target.id),
        locales: vec!["en".into(), "fr".into()],
    };
    let routes = provider
        .read_homepage_web_workspace(context(tenant), web_request.clone())
        .await
        .unwrap();
    assert_eq!(routes.revision, profile.revision);
    assert_eq!(routes.hide_locale_prefix, Some(false));
    assert_eq!(routes.inherited_hide_locale_prefix, Some(true));
    assert_eq!(
        routes.routes[0].explicit_shop_segment.as_deref(),
        Some("store")
    );
    assert_eq!(routes.routes[0].inherited_shop_segment, "catalog");
    assert_eq!(routes.routes[0].effective_blog_segment, "stories");
    assert_eq!(routes.routes[1].effective_blog_segment, "blog");
    let mobile = owner
        .add_target(
            web.id,
            crate::CreateChannelTargetInput {
                target_type: "mobile_app".into(),
                value: "homepage.mobile".into(),
                is_primary: false,
                settings: None,
            },
        )
        .await
        .unwrap();
    for wrong in [mobile.id, foreign_target.id] {
        assert_eq!(
            provider
                .read_homepage_web_workspace(
                    context(tenant),
                    ChannelHomepageWebWorkspaceReadRequest {
                        target_id: Some(wrong),
                        ..web_request.clone()
                    }
                )
                .await
                .unwrap_err()
                .kind,
            PortErrorKind::NotFound
        );
    }
    let invalid_write = owner
        .set_homepage_web_routing(
            tenant,
            web.id,
            HomepageWebEdit {
                target_id: Some(mobile.id),
                expected_revision: profile.revision,
                locale: "en".into(),
                segment: Some("other".into()),
                hide_locale_prefix: None,
                blog_segment: None,
                forum_segment: None,
            },
        )
        .await;
    assert!(matches!(invalid_write, Err(crate::ChannelError::NotFound(id)) if id == mobile.id));
    let after = provider
        .read_homepage_web_workspace(context(tenant), web_request.clone())
        .await
        .unwrap();
    assert_eq!(after, routes);
    let mut denied = context(tenant);
    denied.claims.clear();
    assert_eq!(
        provider
            .list_homepage_directory(denied)
            .await
            .unwrap_err()
            .kind,
        PortErrorKind::Forbidden
    );
    assert_eq!(
        provider
            .read_homepage_workspace(
                context(tenant),
                ChannelHomepageWorkspaceReadRequest {
                    locales: vec!["en".into(), "en".into()],
                    ..request.clone()
                }
            )
            .await
            .unwrap_err()
            .kind,
        PortErrorKind::Validation
    );

    let current = locale_port
        .replace_publication_locale_policy(
            PortContext::new(
                tenant.to_string(),
                PortActor::user(Uuid::new_v4().to_string()),
                "fr",
                "workspace-language-replacement",
            )
            .with_claim(rustok_channel_ports::CHANNEL_LOCALE_POLICY_WRITE_CLAIM)
            .with_deadline(Duration::from_secs(2)),
            web.id,
            rustok_channel_ports::ReplaceChannelLocalePolicy {
                expected_revision: 1,
                policy: rustok_channel_ports::ChannelLocalePolicy::single(
                    rustok_api::RuntimeLocale::new("fr").unwrap(),
                ),
            },
        )
        .await
        .unwrap();
    assert_eq!(current.configuration.revision, 2);
    assert_eq!(
        provider
            .read_homepage_workspace(context(tenant), request.clone())
            .await
            .unwrap_err()
            .kind,
        PortErrorKind::Conflict
    );
    assert_eq!(
        provider
            .read_homepage_web_workspace(context(tenant), web_request.clone())
            .await
            .unwrap_err()
            .kind,
        PortErrorKind::Conflict
    );
    let updated = provider
        .read_homepage_workspace(
            context(tenant),
            ChannelHomepageWorkspaceReadRequest {
                locales: vec!["fr".into()],
                ..request
            },
        )
        .await
        .unwrap();
    assert!(updated.assignments.iter().all(|item| item.locale == "fr"));
    let updated = provider
        .read_homepage_web_workspace(
            context(tenant),
            ChannelHomepageWebWorkspaceReadRequest {
                locales: vec!["fr".into()],
                ..web_request
            },
        )
        .await
        .unwrap();
    assert_eq!(updated.routes.len(), 1);
    assert_eq!(updated.routes[0].locale, "fr");
}

#[tokio::test]
async fn homepage_commands_replay_exact_receipts_and_fence_actor_payload_and_revision() {
    use rustok_channel_ports::{
        CHANNEL_HOMEPAGE_ADMIN_WRITE_CLAIM, ChannelHomepageCommand as Command,
        ChannelHomepageCommandAdmission as Admitted, ChannelHomepageCommandResult as ResultView,
    };
    use sea_orm::{ConnectionTrait, Statement};
    use sea_orm_migration::{MigrationTrait, SchemaManager};
    use std::time::Duration;
    let db = setup_db_for_port_tests().await;
    rustok_outbox_storage::SysEventsMigration
        .up(&SchemaManager::new(&db))
        .await
        .unwrap();
    let tenant = Uuid::new_v4();
    db.execute_raw(Statement::from_sql_and_values(
        db.get_database_backend(),
        "INSERT INTO tenants (id, name, slug) VALUES (?, 'Tenant', 'homepage-commands')",
        [tenant.into()],
    ))
    .await
    .unwrap();
    let owner = crate::ChannelService::new(db.clone());
    let channel = owner
        .create_channel(crate::CreateChannelInput {
            tenant_id: tenant,
            slug: "web".into(),
            name: "Web".into(),
            settings: None,
        })
        .await
        .unwrap();
    let target = owner
        .add_target(
            channel.id,
            crate::CreateChannelTargetInput {
                target_type: "web_domain".into(),
                value: "commands.example.test".into(),
                is_primary: true,
                settings: None,
            },
        )
        .await
        .unwrap();
    let provider = crate::homepage_commands::in_process_homepage_admin_write_port(db.clone(), None);
    let actor = Uuid::new_v4();
    let context = |actor: Uuid, key: &str| {
        PortContext::new(
            tenant.to_string(),
            PortActor::user(actor.to_string()),
            "en",
            "homepage-command-test",
        )
        .with_claim(CHANNEL_HOMEPAGE_ADMIN_WRITE_CLAIM)
        .with_idempotency_key(key)
        .with_deadline(Duration::from_secs(2))
    };
    let first = Command::Assign {
        channel_id: channel.id,
        target_id: Some(target.id),
        expected_revision: 0,
        locale: "en".into(),
        section: "site".into(),
        page_id: Some(Uuid::new_v4()),
    };
    let admission = Admitted::Assign {
        locale_policy_revision: 0,
        locales: vec!["en".into()],
        sections: vec!["site".into()],
    };
    assert!(
        provider
            .observe_homepage_command(context(actor, "assign-1"), first.clone())
            .await
            .unwrap()
            .is_none()
    );
    let initial = provider
        .execute_homepage_command(context(actor, "assign-1"), first.clone(), admission.clone())
        .await
        .unwrap();
    let ResultView::Assign { snapshot, .. } = &initial else {
        panic!("expected assignment snapshot")
    };
    assert_eq!(snapshot.revision, 1);
    let next = Command::WebRouting {
        channel_id: channel.id,
        target_id: Some(target.id),
        expected_revision: 1,
        locale: "en".into(),
        segment: Some("catalog".into()),
        blog_segment: None,
        forum_segment: None,
        hide_locale_prefix: Some(false),
    };
    let web_admission = Admitted::WebRouting {
        locale_policy_revision: 0,
        locales: vec!["en".into()],
        can_edit_shop_urls: true,
        can_edit_blog_segment: false,
        can_edit_forum_segment: false,
    };
    let updated = provider
        .execute_homepage_command(context(actor, "web-1"), next.clone(), web_admission.clone())
        .await
        .unwrap();
    let ResultView::WebRouting { snapshot, .. } = &updated else {
        panic!("expected Web snapshot")
    };
    assert_eq!(snapshot.revision, 2);
    assert_eq!(
        snapshot.routes[0].explicit_shop_segment.as_deref(),
        Some("catalog")
    );
    assert_eq!(
        provider
            .observe_homepage_command(context(actor, "assign-1"), first.clone())
            .await
            .unwrap(),
        Some(initial.clone())
    );
    // Historical result must survive changed admission and later version.
    assert_eq!(
        provider
            .execute_homepage_command(
                context(actor, "assign-1"),
                first.clone(),
                Admitted::Assign {
                    locale_policy_revision: -1,
                    locales: vec![],
                    sections: vec![]
                }
            )
            .await
            .unwrap(),
        initial
    );
    assert_eq!(
        provider
            .execute_homepage_command(context(actor, "web-1"), next.clone(), web_admission.clone())
            .await
            .unwrap(),
        updated
    );
    assert_eq!(
        provider
            .observe_homepage_command(context(Uuid::new_v4(), "assign-1"), first.clone())
            .await
            .unwrap_err()
            .kind,
        PortErrorKind::Conflict
    );
    assert_eq!(
        provider
            .observe_homepage_command(context(actor, "assign-1"), next.clone())
            .await
            .unwrap_err()
            .kind,
        PortErrorKind::Conflict
    );
    assert_eq!(
        provider
            .execute_homepage_command(context(actor, "stale"), next.clone(), web_admission.clone())
            .await
            .unwrap_err()
            .kind,
        PortErrorKind::Conflict
    );
    assert_eq!(
        provider
            .observe_homepage_command(context(actor, "stale"), next)
            .await
            .unwrap_err()
            .kind,
        PortErrorKind::Conflict
    );
    let row = owner
        .get_channel_for_tenant(tenant, channel.id)
        .await
        .unwrap();
    assert_eq!(
        crate::homepage_assignments::ChannelHomepages::from_channel_settings(&row.settings)
            .unwrap()
            .revision,
        2
    );
    // Real owner mutation failure: profile and CAS stay unchanged, lease is
    // released only after rollback, then an exact retry can advance once.
    let clear = Command::Assign {
        channel_id: channel.id,
        target_id: Some(target.id),
        expected_revision: 2,
        locale: "en".into(),
        section: "site".into(),
        page_id: None,
    };
    db.execute_unprepared("CREATE TRIGGER homepage_test_rollback BEFORE UPDATE OF settings ON channels BEGIN SELECT RAISE(ABORT, 'fixture rollback'); END").await.unwrap();
    let error = provider
        .execute_homepage_command(context(actor, "rollback"), clear.clone(), admission.clone())
        .await
        .unwrap_err();
    assert!(error.retryable);
    assert!(
        provider
            .observe_homepage_command(context(actor, "rollback"), clear.clone())
            .await
            .unwrap()
            .is_none()
    );
    let row = owner
        .get_channel_for_tenant(tenant, channel.id)
        .await
        .unwrap();
    assert_eq!(
        crate::homepage_assignments::ChannelHomepages::from_channel_settings(&row.settings)
            .unwrap()
            .revision,
        2
    );
    db.execute_unprepared("DROP TRIGGER homepage_test_rollback")
        .await
        .unwrap();
    let recovered = provider
        .execute_homepage_command(context(actor, "rollback"), clear.clone(), admission)
        .await
        .unwrap();
    let ResultView::Assign { snapshot, .. } = &recovered else {
        panic!("expected recovered assignment")
    };
    assert_eq!(snapshot.revision, 3);
    assert_eq!(snapshot.assignments[0].page_id, None);
    assert_eq!(
        provider
            .observe_homepage_command(context(actor, "rollback"), clear)
            .await
            .unwrap(),
        Some(recovered)
    );

    // Change actual policy after preflight: keep en enabled, add fr.
    // Revision-only and directory-only substitutions must both fail.
    let languages = crate::locale_policy::in_process_channel_locale_policy_port(db.clone(), None);
    let locale_write = PortContext::new(
        tenant.to_string(),
        PortActor::user(actor.to_string()),
        "en",
        "homepage-locale-change",
    )
    .with_claim(rustok_channel_ports::CHANNEL_LOCALE_POLICY_WRITE_CLAIM)
    .with_deadline(Duration::from_secs(2));
    let en = rustok_api::RuntimeLocale::new("en").unwrap();
    let fr = rustok_api::RuntimeLocale::new("fr").unwrap();
    languages
        .replace_publication_locale_policy(
            locale_write.clone(),
            channel.id,
            rustok_channel_ports::ReplaceChannelLocalePolicy {
                expected_revision: 0,
                policy: rustok_channel_ports::ChannelLocalePolicy {
                    locales: vec![en.clone(), fr.clone()],
                    default_locale: en,
                    fallbacks: Default::default(),
                },
            },
        )
        .await
        .unwrap();
    let stale_language = Command::Assign {
        channel_id: channel.id,
        target_id: Some(target.id),
        expected_revision: 3,
        locale: "en".into(),
        section: "site".into(),
        page_id: Some(Uuid::new_v4()),
    };
    for (key, revision, locales) in [
        ("stale-language", 0, vec!["en".into(), "fr".into()]),
        ("substituted-directory", 1, vec!["en".into()]),
    ] {
        assert_eq!(
            provider
                .execute_homepage_command(
                    context(actor, key),
                    stale_language.clone(),
                    Admitted::Assign {
                        locale_policy_revision: revision,
                        locales,
                        sections: vec!["site".into()]
                    }
                )
                .await
                .unwrap_err()
                .kind,
            PortErrorKind::Conflict
        );
    }
    let stale_web = Command::WebRouting {
        channel_id: channel.id,
        target_id: Some(target.id),
        expected_revision: 3,
        locale: "en".into(),
        segment: Some("new-store".into()),
        blog_segment: None,
        forum_segment: None,
        hide_locale_prefix: None,
    };
    assert_eq!(
        provider
            .execute_homepage_command(
                context(actor, "stale-web-language"),
                stale_web,
                Admitted::WebRouting {
                    locale_policy_revision: 0,
                    locales: vec!["en".into(), "fr".into()],
                    can_edit_shop_urls: true,
                    can_edit_blog_segment: false,
                    can_edit_forum_segment: false
                }
            )
            .await
            .unwrap_err()
            .kind,
        PortErrorKind::Conflict
    );
    let row = owner
        .get_channel_for_tenant(tenant, channel.id)
        .await
        .unwrap();
    assert_eq!(
        crate::homepage_assignments::ChannelHomepages::from_channel_settings(&row.settings)
            .unwrap()
            .revision,
        3
    );

    // Disabled language cannot authorize a fresh mutation but completed replay
    // must return exactly the old result, not demand a new language grant.
    languages
        .replace_publication_locale_policy(
            locale_write,
            channel.id,
            rustok_channel_ports::ReplaceChannelLocalePolicy {
                expected_revision: 1,
                policy: rustok_channel_ports::ChannelLocalePolicy::single(fr),
            },
        )
        .await
        .unwrap();
    assert!(
        owner
            .set_homepage_assignment(
                tenant,
                channel.id,
                crate::homepage_assignments::HomepageEdit {
                    target_id: Some(target.id),
                    expected_revision: 3,
                    locale: "en".into(),
                    section: "site".into(),
                    page_id: Some(Uuid::new_v4()),
                }
            )
            .await
            .is_err()
    );
    assert_eq!(
        provider
            .observe_homepage_command(context(actor, "assign-1"), first.clone())
            .await
            .unwrap(),
        Some(initial.clone())
    );
    assert_eq!(
        provider
            .execute_homepage_command(
                context(actor, "assign-1"),
                first,
                Admitted::Assign {
                    locale_policy_revision: 2,
                    locales: vec!["fr".into()],
                    sections: vec!["site".into()]
                }
            )
            .await
            .unwrap(),
        initial
    );
}

#[tokio::test]
async fn channel_authoring_transaction_uses_exact_live_policy_and_original_transaction() {
    use crate::dto::CreateChannelInput;
    use rustok_api::RuntimeLocale;
    use rustok_channel_ports::*;
    use sea_orm::{ConnectionTrait, Statement, TransactionTrait};
    let db = setup_db_for_port_tests().await;
    let tenant = Uuid::new_v4();
    let other = Uuid::new_v4();
    for (id, slug) in [(tenant, "authoring"), (other, "foreign-authoring")] {
        db.execute_raw(Statement::from_sql_and_values(db.get_database_backend(),
            "INSERT INTO tenants (id,name,slug,settings,default_locale,is_active,created_at,updated_at) VALUES (?,?,?,?,?,?,CURRENT_TIMESTAMP,CURRENT_TIMESTAMP)",
            [id.into(),slug.into(),slug.into(),"{}".into(),"ru".into(),true.into()])).await.unwrap();
    }
    let service = crate::ChannelService::new(db.clone());
    let channel = service
        .create_channel(CreateChannelInput {
            tenant_id: tenant,
            slug: "shop".into(),
            name: "Shop".into(),
            settings: None,
        })
        .await
        .unwrap();
    let read = |id: Uuid| {
        PortContext::new(
            id.to_string(),
            PortActor::service("test-authoring"),
            "sr-Latn-RS",
            "tx",
        )
        .with_deadline(std::time::Duration::from_secs(2))
        .with_claim(CHANNEL_LOCALE_POLICY_READ_CLAIM)
    };
    let port = crate::locale_policy::in_process_channel_locale_policy_transaction_port();
    let sr = RuntimeLocale::new("sr-Latn-RS").unwrap();
    let ru = RuntimeLocale::new("ru").unwrap();
    let en = RuntimeLocale::new("en").unwrap();
    let tx = db.begin().await.unwrap();
    assert!(
        port.read_for_authoring_in(
            &tx,
            read(tenant).with_channel("foreign"),
            channel.id,
            Some("shop")
        )
        .await
        .is_err()
    );
    assert!(
        port.read_for_authoring_in(&tx, read(tenant).with_channel("foreign"), channel.id, None)
            .await
            .is_err()
    );
    let before = port
        .read_for_authoring_in(&tx, read(tenant), channel.id, Some("shop"))
        .await
        .unwrap();
    assert_eq!(
        before
            .authoring_locale_for(tenant, channel.id, Some("shop"), None)
            .unwrap(),
        en
    );
    assert!(
        before
            .authoring_locale_for(tenant, channel.id, Some("shop"), Some(&ru))
            .is_err()
    );
    assert!(
        before
            .authoring_locale_for(other, channel.id, Some("shop"), None)
            .is_err()
    );
    let mut settings = channel.settings.clone();
    settings[CHANNEL_LOCALE_POLICY_KEY] = serde_json::to_value(ChannelLocaleConfiguration {
        revision: 1,
        policy: ChannelLocalePolicy::single(sr.clone()),
    })
    .unwrap();
    // Change owner state only inside the borrowed transaction. A provider
    // opening its own connection could not see this uncommitted policy.
    tx.execute_raw(Statement::from_sql_and_values(
        db.get_database_backend(),
        "UPDATE channels SET settings = ? WHERE id = ? AND tenant_id = ?",
        [
            settings.to_string().into(),
            channel.id.into(),
            tenant.into(),
        ],
    ))
    .await
    .unwrap();
    let scoped = port
        .read_for_authoring_in(&tx, read(tenant), channel.id, Some("shop"))
        .await
        .unwrap();
    assert_eq!(scoped.configuration.revision, 1);
    assert_eq!(
        scoped
            .authoring_locale_for(tenant, channel.id, Some("shop"), Some(&sr))
            .unwrap(),
        sr
    );
    assert!(
        scoped
            .authoring_locale_for(tenant, channel.id, Some("shop"), Some(&en))
            .is_err()
    );
    assert!(
        port.read_for_authoring_in(&tx, read(tenant), channel.id, Some("wrong"))
            .await
            .is_err()
    );
    assert!(
        port.read_for_authoring_in(&tx, read(other), channel.id, None)
            .await
            .is_err()
    );
    tx.rollback().await.unwrap();
    let tx = db.begin().await.unwrap();
    assert_eq!(
        port.read_for_authoring_in(&tx, read(tenant), channel.id, Some("shop"))
            .await
            .unwrap(),
        before
    );
    tx.commit().await.unwrap();

    db.execute_raw(Statement::from_sql_and_values(
        db.get_database_backend(),
        "UPDATE tenants SET is_active = FALSE WHERE id = ?",
        [tenant.into()],
    ))
    .await
    .unwrap();
    let tx = db.begin().await.unwrap();
    assert_eq!(
        port.read_for_authoring_in(&tx, read(tenant), channel.id, None)
            .await
            .unwrap_err()
            .code,
        "channel.locale_namespace_unavailable"
    );
    tx.rollback().await.unwrap();
    db.execute_raw(Statement::from_sql_and_values(
        db.get_database_backend(),
        "UPDATE tenants SET is_active = TRUE WHERE id = ?",
        [tenant.into()],
    ))
    .await
    .unwrap();
    service
        .set_channel_active(tenant, channel.id, false)
        .await
        .unwrap();
    let tx = db.begin().await.unwrap();
    assert!(
        port.read_for_authoring_in(&tx, read(tenant), channel.id, None)
            .await
            .is_err()
    );
    let retained = port
        .read_in(&tx, read(tenant), channel.id, Some("shop"))
        .await
        .unwrap();
    assert!(!retained.is_active);
    assert!(
        retained
            .authoring_locale_for(tenant, channel.id, Some("shop"), None)
            .is_err()
    );
    tx.rollback().await.unwrap();
}
