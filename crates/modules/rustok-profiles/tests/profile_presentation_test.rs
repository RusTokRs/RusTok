use rustok_profiles::entities;
use rustok_profiles::{
    ProfileAccessAudience, ProfileError, ProfileMutationContext, ProfilePresentationService,
    ProfileService, ProfileStatus, ProfileVisibility, UpsertProfileInput,
};
use sea_orm::{ActiveModelTrait, ColumnTrait, EntityTrait, QueryFilter, Set};
use uuid::Uuid;

mod support;

fn profile_input(
    handle: &str,
    display_name: &str,
    visibility: ProfileVisibility,
) -> UpsertProfileInput {
    UpsertProfileInput {
        handle: handle.to_string(),
        display_name: display_name.to_string(),
        bio: Some(format!("{display_name} bio")),
        tags: Vec::new(),
        avatar_media_id: None,
        banner_media_id: None,
        preferred_locale: Some("en".to_string()),
        visibility,
    }
}

async fn create_profile(
    db: &sea_orm::DatabaseConnection,
    tenant_id: Uuid,
    user_id: Uuid,
    handle: &str,
    display_name: &str,
    visibility: ProfileVisibility,
) {
    let event_bus = rustok_core::events::TransactionalEventBus::new(std::sync::Arc::new(
        rustok_outbox::OutboxTransport::new(db.clone()),
    ));
    let mutations = rustok_profiles::ProfileMutationService::new(db, &event_bus);
    mutations
        .upsert_profile_with_event(
            ProfileMutationContext {
                tenant_id,
                actor_id: user_id,
                user_id,
                tenant_default_locale: Some("en"),
            },
            profile_input(handle, display_name, visibility),
        )
        .await
        .expect("profile should be created");
}

async fn hide_profile(db: &sea_orm::DatabaseConnection, tenant_id: Uuid, user_id: Uuid) {
    let profile = entities::profile::Entity::find_by_id(user_id)
        .filter(entities::profile::Column::TenantId.eq(tenant_id))
        .one(db)
        .await
        .expect("profile lookup should succeed")
        .expect("profile should exist");
    let mut active: entities::profile::ActiveModel = profile.into();
    active.status = Set(ProfileStatus::Hidden);
    active
        .update(db)
        .await
        .expect("profile status should update");
}

#[tokio::test]
async fn presentation_service_filters_summaries_for_every_audience_class() {
    let db = support::setup_profiles_test_db().await;
    let _service = ProfileService::new(db.clone());
    let tenant_id = Uuid::new_v4();
    let other_tenant_id = Uuid::new_v4();
    let public_id = Uuid::new_v4();
    let authenticated_id = Uuid::new_v4();
    let private_id = Uuid::new_v4();
    let hidden_id = Uuid::new_v4();
    let cross_tenant_id = Uuid::new_v4();

    create_profile(
        &db,
        tenant_id,
        public_id,
        "public-profile",
        "Public Profile",
        ProfileVisibility::Public,
    )
    .await;
    create_profile(
        &db,
        tenant_id,
        authenticated_id,
        "authenticated-profile",
        "Authenticated Profile",
        ProfileVisibility::Authenticated,
    )
    .await;
    create_profile(
        &db,
        tenant_id,
        private_id,
        "private-profile",
        "Private Profile",
        ProfileVisibility::Private,
    )
    .await;
    create_profile(
        &db,
        tenant_id,
        hidden_id,
        "hidden-profile",
        "Hidden Profile",
        ProfileVisibility::Public,
    )
    .await;
    hide_profile(&db, tenant_id, hidden_id).await;
    create_profile(
        &db,
        other_tenant_id,
        cross_tenant_id,
        "cross-tenant-profile",
        "Cross Tenant Profile",
        ProfileVisibility::Public,
    )
    .await;

    let requested = [
        public_id,
        authenticated_id,
        private_id,
        hidden_id,
        cross_tenant_id,
    ];

    let anonymous = ProfilePresentationService::new(db.clone())
        .find_profile_summaries(tenant_id, &requested, Some("en"), Some("en"))
        .await
        .expect("anonymous presentation should resolve");
    assert_eq!(anonymous.len(), 1);
    assert!(anonymous.contains_key(&public_id));

    let unrelated_actor_id = Uuid::new_v4();
    let authenticated = ProfilePresentationService::for_audience(
        db.clone(),
        ProfileAccessAudience::Authenticated {
            actor_id: unrelated_actor_id,
        },
    )
    .find_profile_summaries(tenant_id, &requested, Some("en"), Some("en"))
    .await
    .expect("authenticated presentation should resolve");
    assert_eq!(authenticated.len(), 2);
    assert!(authenticated.contains_key(&public_id));
    assert!(authenticated.contains_key(&authenticated_id));
    assert!(!authenticated.contains_key(&private_id));

    let owner = ProfilePresentationService::for_audience(
        db.clone(),
        ProfileAccessAudience::Authenticated {
            actor_id: private_id,
        },
    )
    .find_profile_summaries(tenant_id, &requested, Some("en"), Some("en"))
    .await
    .expect("owner presentation should resolve");
    assert_eq!(owner.len(), 3);
    assert!(owner.contains_key(&public_id));
    assert!(owner.contains_key(&authenticated_id));
    assert!(owner.contains_key(&private_id));
    assert!(!owner.contains_key(&hidden_id));
    assert!(!owner.contains_key(&cross_tenant_id));

    let trusted_service = ProfilePresentationService::for_audience(
        db,
        ProfileAccessAudience::TrustedService { actor_id: None },
    )
    .find_profile_summaries(tenant_id, &requested, Some("en"), Some("en"))
    .await
    .expect("trusted service presentation should resolve");
    assert_eq!(trusted_service.len(), 2);
    assert!(trusted_service.contains_key(&public_id));
    assert!(trusted_service.contains_key(&authenticated_id));
    assert!(!trusted_service.contains_key(&private_id));
    assert!(!trusted_service.contains_key(&hidden_id));
    assert!(!trusted_service.contains_key(&cross_tenant_id));
}

#[tokio::test]
async fn presentation_handle_lookup_hides_private_and_hidden_profiles() {
    let db = support::setup_profiles_test_db().await;
    let _service = ProfileService::new(db.clone());
    let tenant_id = Uuid::new_v4();
    let private_id = Uuid::new_v4();
    let hidden_id = Uuid::new_v4();

    create_profile(
        &db,
        tenant_id,
        private_id,
        "private-handle",
        "Private Handle",
        ProfileVisibility::Private,
    )
    .await;
    create_profile(
        &db,
        tenant_id,
        hidden_id,
        "hidden-handle",
        "Hidden Handle",
        ProfileVisibility::Public,
    )
    .await;
    hide_profile(&db, tenant_id, hidden_id).await;

    let unrelated = ProfilePresentationService::for_audience(
        db.clone(),
        ProfileAccessAudience::Authenticated {
            actor_id: Uuid::new_v4(),
        },
    );
    assert!(matches!(
        unrelated
            .get_profile_by_handle(tenant_id, "private-handle", Some("en"), Some("en"))
            .await,
        Err(ProfileError::ProfileByHandleNotFound(_))
    ));

    let owner = ProfilePresentationService::for_audience(
        db,
        ProfileAccessAudience::Authenticated {
            actor_id: private_id,
        },
    );
    let private_profile = owner
        .get_profile_by_handle(tenant_id, "private-handle", Some("en"), Some("en"))
        .await
        .expect("owner should see the private profile");
    assert_eq!(private_profile.user_id, private_id);
    assert!(matches!(
        owner
            .get_profile_by_handle(tenant_id, "hidden-handle", Some("en"), Some("en"))
            .await,
        Err(ProfileError::ProfileByHandleNotFound(_))
    ));
}

#[tokio::test]
async fn single_summary_uses_the_same_policy_as_the_batch_path() {
    let db = support::setup_profiles_test_db().await;
    let _service = ProfileService::new(db.clone());
    let tenant_id = Uuid::new_v4();
    let private_id = Uuid::new_v4();

    create_profile(
        &db,
        tenant_id,
        private_id,
        "single-private",
        "Single Private",
        ProfileVisibility::Private,
    )
    .await;

    let unrelated = ProfilePresentationService::for_audience(
        db.clone(),
        ProfileAccessAudience::Authenticated {
            actor_id: Uuid::new_v4(),
        },
    )
    .find_profile_summary(tenant_id, private_id, Some("en"), Some("en"))
    .await
    .expect("unrelated summary lookup should resolve");
    assert!(unrelated.is_none());

    let owner = ProfilePresentationService::for_audience(
        db,
        ProfileAccessAudience::Authenticated {
            actor_id: private_id,
        },
    )
    .find_profile_summary(tenant_id, private_id, Some("en"), Some("en"))
    .await
    .expect("owner summary lookup should resolve")
    .expect("owner should receive the private summary");
    assert_eq!(owner.user_id, private_id);
}

#[tokio::test]
async fn mention_port_returns_only_admitted_identities_in_the_requested_tenant() {
    use rustok_profiles_ports::ProfileMentionReader;

    let db = support::setup_profiles_test_db().await;
    let reader = ProfileService::new(db.clone());
    let tenant = Uuid::new_v4();
    let other = Uuid::new_v4();
    let public = Uuid::new_v4();
    let authenticated = Uuid::new_v4();
    let hidden = Uuid::new_v4();

    for (profile_tenant, id, handle, visibility) in [
        (tenant, public, "public-user", ProfileVisibility::Public),
        (
            tenant,
            authenticated,
            "members-only",
            ProfileVisibility::Authenticated,
        ),
        (
            tenant,
            Uuid::new_v4(),
            "private-user",
            ProfileVisibility::Private,
        ),
        (
            tenant,
            Uuid::new_v4(),
            "followers-user",
            ProfileVisibility::FollowersOnly,
        ),
        (tenant, hidden, "hidden-user", ProfileVisibility::Public),
        (
            other,
            Uuid::new_v4(),
            "different-tenant",
            ProfileVisibility::Public,
        ),
    ] {
        create_profile(&db, profile_tenant, id, handle, handle, visibility).await;
    }
    hide_profile(&db, tenant, hidden).await;
    let handles = [
        "public-user",
        "members-only",
        "private-user",
        "followers-user",
        "hidden-user",
        "different-tenant",
        "missing-user",
    ]
    .map(str::to_string);
    let targets = reader
        .find_mention_targets(tenant, &handles, Some("en"), Some("en"))
        .await
        .expect("mention identities");
    assert_eq!(targets.len(), 2);
    for (handle, user_id) in [("public-user", public), ("members-only", authenticated)] {
        let target = &targets[handle];
        assert_eq!((target.tenant_id, target.user_id), (tenant, user_id));
        assert_eq!(target.handle, handle);
    }
}

#[tokio::test]
async fn mention_lookup_does_not_depend_on_profile_presentation_storage() {
    use rustok_profiles_ports::ProfileMentionReader;
    use sea_orm::ConnectionTrait;

    let db = support::setup_profiles_test_db().await;
    let tenant = Uuid::new_v4();
    let user = Uuid::new_v4();
    create_profile(
        &db,
        tenant,
        user,
        "plain-profile",
        "Plain Profile",
        ProfileVisibility::Public,
    )
    .await;

    // Identity lookup should work even when its caller cannot load the localized
    // profile copy or taxonomy attachments.
    db.execute_unprepared("DROP TABLE profile_translations")
        .await
        .expect("remove copy storage from the isolated fixture");
    db.execute_unprepared("DROP TABLE profile_tags")
        .await
        .expect("remove tag storage from the isolated fixture");

    let reader = ProfileService::new(db);
    let handles = [" PLAIN-PROFILE ", "plain-profile"].map(str::to_string);
    let targets = reader
        .find_mention_targets(tenant, &handles, Some("fr"), Some("en"))
        .await
        .expect("identity should not load profile copy or tags");
    assert_eq!(targets.len(), 1);
    let target = &targets["plain-profile"];
    assert_eq!((target.tenant_id, target.user_id), (tenant, user));
    assert_eq!(target.handle, "plain-profile");
}

#[tokio::test]
async fn private_tagged_handle_is_hidden_without_taxonomy_provider() {
    let db = support::setup_profiles_test_db().await;
    let tenant = Uuid::new_v4();
    let user = Uuid::new_v4();
    let event_bus = rustok_core::events::TransactionalEventBus::new(std::sync::Arc::new(
        rustok_outbox::OutboxTransport::new(db.clone()),
    ));
    let mut input = profile_input(
        "private-tagged",
        "Private tagged",
        ProfileVisibility::Private,
    );
    input.tags = vec!["Rust".into()];
    rustok_profiles::ProfileMutationService::new(&db, &event_bus)
        .with_taxonomy_runtime(support::taxonomy_runtime(&db))
        .upsert_profile_with_event(
            ProfileMutationContext {
                tenant_id: tenant,
                actor_id: user,
                user_id: user,
                tenant_default_locale: Some("en"),
            },
            input,
        )
        .await
        .unwrap();
    let anonymous = ProfilePresentationService::new(db.clone());
    for handle in ["private-tagged", "missing-handle"] {
        assert!(matches!(
            anonymous
                .get_profile_by_handle(tenant, handle, None, Some("en"))
                .await,
            Err(ProfileError::ProfileByHandleNotFound(_))
        ));
    }
    // Exercise the mounted GraphQL resolver itself, not just the facade. This
    // detached schema uses explicit tenant intent and intentionally no Taxonomy.
    use sea_orm::ConnectionTrait;
    db.execute_unprepared("CREATE TABLE IF NOT EXISTS tenant_modules (allowed BOOLEAN NOT NULL DEFAULT TRUE, tenant_id TEXT, module_slug TEXT, enabled INTEGER)").await.unwrap();
    db.execute_unprepared(&format!(
        "INSERT INTO tenant_modules (tenant_id, module_slug, enabled) VALUES ('{tenant}', 'profiles', 1)"
    ))
    .await
    .unwrap();
    let schema = async_graphql::Schema::build(
        rustok_profiles::graphql::ProfilesQuery::default(),
        async_graphql::EmptyMutation,
        async_graphql::EmptySubscription,
    )
    .data(db.clone())
    .data(rustok_api::TenantContext {
        id: tenant,
        name: "Tenant".into(),
        slug: "tenant".into(),
        domain: None,
        settings: serde_json::json!({}),
        default_locale: "en".into(),
        is_active: true,
    })
    .finish();
    let response = schema.execute(r#"{ private: profileByHandle(handle: "private-tagged") { handle tags } missing: profileByHandle(handle: "missing-handle") { handle tags } }"#).await;
    assert!(response.errors.is_empty(), "{:?}", response.errors);
    assert_eq!(
        response.data.into_json().unwrap(),
        serde_json::json!({"private": null, "missing": null})
    );
    let owner = ProfilePresentationService::for_audience(
        db,
        ProfileAccessAudience::Authenticated { actor_id: user },
    );
    assert!(matches!(
        owner
            .get_profile_by_handle(tenant, "private-tagged", None, Some("en"))
            .await,
        Err(ProfileError::TaxonomyUnavailable(_))
    ));
}

#[tokio::test]
async fn mention_revalidation_uses_uncommitted_state_on_the_caller_transaction() {
    use rustok_profiles::ProfileMentionTransactionReader;
    use sea_orm::TransactionTrait;

    let db = support::setup_profiles_test_db().await;
    let reader: std::sync::Arc<dyn ProfileMentionTransactionReader> =
        std::sync::Arc::new(ProfileService::new(db.clone()));
    let tenant = Uuid::new_v4();
    let user = Uuid::new_v4();
    create_profile(
        &db,
        tenant,
        user,
        "alice",
        "Alice",
        ProfileVisibility::Public,
    )
    .await;
    let handles = ["alice".to_string(), " ALICE ".to_string()];
    let txn = db.begin().await.expect("Forum owner's transaction");
    let eligible = reader
        .find_mention_targets_in_tx(&txn, tenant, &handles)
        .await
        .expect("eligible mention");
    assert_eq!(eligible.len(), 1);
    assert_eq!(eligible["alice"].user_id, user);
    let profile = entities::profile::Entity::find_by_id(user)
        .one(&txn)
        .await
        .expect("profile lookup")
        .expect("profile exists");
    let mut profile: entities::profile::ActiveModel = profile.into();
    profile.status = Set(ProfileStatus::Hidden);
    profile.update(&txn).await.expect("uncommitted revocation");

    let rejected = tokio::time::timeout(
        std::time::Duration::from_secs(3),
        reader.find_mention_targets_in_tx(&txn, tenant, &handles),
    )
    .await
    .expect("recheck must not wait for a second connection")
    .expect("transactional mention recheck");
    assert!(rejected.is_empty());
    txn.rollback().await.expect("rollback");

    let txn = db.begin().await.expect("fresh transaction");
    assert_eq!(
        reader
            .find_mention_targets_in_tx(&txn, tenant, &handles)
            .await
            .expect("rolled-back profile stays eligible")["alice"]
            .user_id,
        user
    );
    txn.rollback().await.expect("close read transaction");
}

#[tokio::test]
async fn published_privacy_port_reads_selected_separate_owner_and_revocation() {
    use rustok_api::{PortActor, PortContext};
    use rustok_core::{MigrationSource, events::TransactionalEventBus};
    use rustok_outbox::{OutboxModule, OutboxTransport};
    use rustok_profiles_ports::ProfileSummaryReader;
    use rustok_social_graph::{
        SetSocialRelationCommand, SocialGraphCommandPort, SocialGraphModule, SocialGraphService,
        SocialRelationKind,
    };
    use rustok_social_graph_ports::SocialGraphPrivacyRuntime;
    use sea_orm::{ConnectionTrait, Database, DbBackend, Statement};
    use sea_orm_migration::SchemaManager;
    use std::{sync::Arc, time::Duration};

    let profiles_db = support::setup_profiles_test_db().await;
    // Separate authoritative store: a fallback to Profiles' local DB cannot
    // accidentally satisfy this test.
    let graph_db = Database::connect("sqlite::memory:").await.unwrap();
    graph_db.execute_unprepared("PRAGMA foreign_keys = ON; CREATE TABLE tenants (id TEXT PRIMARY KEY NOT NULL); CREATE TABLE users (id TEXT PRIMARY KEY NOT NULL, tenant_id TEXT NOT NULL, FOREIGN KEY (tenant_id) REFERENCES tenants(id) ON DELETE CASCADE);").await.unwrap();
    let manager = SchemaManager::new(&graph_db);
    for migration in OutboxModule
        .migrations()
        .into_iter()
        .chain(SocialGraphModule.migrations())
    {
        migration.up(&manager).await.unwrap();
    }
    let tenant = Uuid::new_v4();
    let actor = Uuid::new_v4();
    let follower = Uuid::new_v4();
    let private = Uuid::new_v4();
    let foreign = Uuid::new_v4();
    create_profile(
        &profiles_db,
        tenant,
        follower,
        "followers",
        "Followers",
        ProfileVisibility::FollowersOnly,
    )
    .await;
    create_profile(
        &profiles_db,
        tenant,
        private,
        "private",
        "Private",
        ProfileVisibility::Private,
    )
    .await;
    create_profile(
        &profiles_db,
        Uuid::new_v4(),
        foreign,
        "foreign",
        "Foreign",
        ProfileVisibility::Public,
    )
    .await;
    graph_db
        .execute_raw(Statement::from_sql_and_values(
            DbBackend::Sqlite,
            "INSERT INTO tenants (id) VALUES (?)",
            [tenant.into()],
        ))
        .await
        .unwrap();
    for id in [actor, follower, private] {
        graph_db
            .execute_raw(Statement::from_sql_and_values(
                DbBackend::Sqlite,
                "INSERT INTO users (id, tenant_id) VALUES (?, ?)",
                [id.into(), tenant.into()],
            ))
            .await
            .unwrap();
    }
    let graph = SocialGraphService::with_event_bus(
        graph_db.clone(),
        TransactionalEventBus::new(Arc::new(OutboxTransport::new(graph_db))),
    );
    let command_context = |key: &str| {
        PortContext::new(
            tenant.to_string(),
            PortActor::user(actor.to_string()),
            "en",
            Uuid::new_v4().to_string(),
        )
        .with_deadline(Duration::from_secs(1))
        .with_idempotency_key(key)
    };
    let follow = SetSocialRelationCommand {
        source_user_id: actor,
        target_user_id: follower,
        relation_kind: SocialRelationKind::Follow,
        active: true,
        expected_revision: None,
    };
    let receipt =
        SocialGraphCommandPort::set_relation(&graph, command_context("profiles-follow"), follow)
            .await
            .unwrap();
    let graph_runtime = SocialGraphPrivacyRuntime::new(Arc::new(graph.clone()));
    let reader = ProfilePresentationService::new(profiles_db.clone())
        .with_social_graph_runtime(Some(graph_runtime.clone()));
    let audience = ProfileAccessAudience::Authenticated { actor_id: actor };
    let ids = [follower, private, foreign];
    let loader = rustok_profiles::ProfileSummaryLoader::for_audience(profiles_db, audience)
        .with_social_graph_runtime(Some(graph_runtime));
    let keys = ids.map(|user_id| rustok_profiles::ProfileSummaryLoaderKey {
        tenant_id: tenant,
        user_id,
        requested_locale: Some("en".into()),
        tenant_default_locale: Some("en".into()),
    });
    use async_graphql::dataloader::Loader;
    let loaded = loader.load(&keys).await.unwrap();
    assert_eq!(
        loaded.keys().map(|key| key.user_id).collect::<Vec<_>>(),
        vec![follower]
    );
    let summary = ProfileSummaryReader::find_profile_summaries(
        &reader,
        tenant,
        &ids,
        Some("en"),
        Some("en"),
        audience,
    )
    .await
    .unwrap();
    assert_eq!(summary.keys().copied().collect::<Vec<_>>(), vec![follower]);
    SocialGraphCommandPort::set_relation(
        &graph,
        command_context("profiles-unfollow"),
        SetSocialRelationCommand {
            active: false,
            expected_revision: Some(receipt.revision),
            ..follow
        },
    )
    .await
    .unwrap();
    let revoked = ProfileSummaryReader::find_profile_summaries(
        &reader,
        tenant,
        &ids,
        Some("en"),
        Some("en"),
        audience,
    )
    .await
    .unwrap();
    assert!(revoked.is_empty());
    assert!(loader.load(&keys).await.unwrap().is_empty());
}
