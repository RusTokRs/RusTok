/*
 * Copyright (c) 2026 RusTokRs.
 *
 * This file is part of RusTok.
 * Licensed under the Business Source License 1.1 with RusTok Additional Use Grant.
 * See the LICENSE file in the project root for full license terms.
 *
 * You may not remove or alter this copyright notice or license header.
 */

//! SQLite proof for the lifecycle and invariant work landed with migration
//! `m20261126_000013`: one default channel per tenant, default promotion on
//! deactivation and deletion, one web-host claim per tenant, one primary target
//! per channel, one active policy set per tenant, closed `settings` shape and the
//! `404` (not `500`) answer for an already-removed resolution rule.
//!
//! The partial unique indexes are the subject of several tests: the owner repairs
//! legacy rows and orders its writes so those indexes are never violated by the
//! happy path, and a direct `UPDATE` here proves the index would reject the write
//! that the owner avoids.

use rustok_channel::{
    ChannelError, ChannelResolutionRuleDefinition, ChannelResponse, ChannelService,
    CreateChannelInput, CreateChannelResolutionPolicySetInput, CreateChannelResolutionRuleInput,
    CreateChannelTargetInput, ReorderChannelResolutionRulesInput, ResolutionAction,
    ResolutionPredicate, UpdateChannelInput, UpdateChannelTargetInput, migrations,
};
use rustok_test_utils::setup_test_db;
use sea_orm::{ConnectionTrait, DatabaseConnection, Statement};
use sea_orm_migration::SchemaManager;
use serde_json::json;
use uuid::Uuid;

async fn setup_channel_db() -> DatabaseConnection {
    let db = setup_test_db().await;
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
    .expect("tenants table should exist for channel foreign keys");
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
    .expect("oauth_apps table should exist for channel foreign keys");
    let manager = SchemaManager::new(&db);
    for migration in migrations::migrations() {
        migration
            .up(&manager)
            .await
            .expect("channel migration should apply");
    }
    db
}

async fn seed_tenant(db: &DatabaseConnection, tenant_id: Uuid, slug: &str) {
    db.execute_raw(Statement::from_sql_and_values(
        db.get_database_backend(),
        "INSERT INTO tenants (id, name, slug, settings, default_locale, is_active, created_at, updated_at) VALUES (?, ?, ?, ?, ?, ?, CURRENT_TIMESTAMP, CURRENT_TIMESTAMP)",
        [
            tenant_id.into(),
            format!("{slug} tenant").into(),
            slug.to_string().into(),
            "{}".to_string().into(),
            "en".to_string().into(),
            true.into(),
        ],
    ))
    .await
    .expect("tenant should be inserted");
}

async fn create_channel(db: &DatabaseConnection, tenant_id: Uuid, slug: &str) -> ChannelResponse {
    selected_channel_service(db.clone())
        .create_channel(CreateChannelInput {
            tenant_id,
            slug: slug.to_string(),
            name: slug.to_string(),
            settings: None,
        })
        .await
        .unwrap_or_else(|error| panic!("channel '{slug}' should be created: {error:?}"))
}

#[tokio::test]
async fn localized_channel_and_policy_names_keep_exact_translations_and_fallback_order() {
    let db = setup_channel_db().await;
    let tenant = Uuid::new_v4();
    seed_tenant(&db, tenant, "localized").await;
    // Independent names use the explicit authoring/presentation context, not
    // the former Tenant language default, even during native provisioning.
    db.execute_raw(Statement::from_sql_and_values(
        db.get_database_backend(),
        "UPDATE tenants SET default_locale = 'ru' WHERE id = ?",
        [tenant.into()],
    ))
    .await
    .unwrap();
    let base = selected_channel_service(db.clone());
    let channel = create_channel(&db, tenant, "web").await;
    let policy = base
        .create_resolution_policy_set(CreateChannelResolutionPolicySetInput {
            tenant_id: tenant,
            slug: "default".to_string(),
            name: "Default policy".to_string(),
            is_active: true,
        })
        .await
        .expect("create policy");
    let french = base
        .clone()
        .with_effective_locale(rustok_api::RuntimeLocale::new("fr-CA").expect("locale"));
    french
        .update_channel(
            tenant,
            channel.id,
            UpdateChannelInput {
                name: Some("Boutique".to_string()),
                settings: None,
            },
        )
        .await
        .expect("add French channel name");
    french
        .rename_resolution_policy_set(tenant, policy.id, "Règles")
        .await
        .expect("add French policy name");
    let french = french
        .read_admin_catalog(tenant, rustok_channel::ChannelBootstrapRequest::default())
        .await
        .expect("French admin catalog");
    assert_eq!(french.channels[0].channel.name, "Boutique");
    let french_source = Some(rustok_channel::ChannelNameDisplaySource::Translation {
        locale: "fr-CA".into(),
    });
    assert_eq!(french.channels[0].display_name_source, french_source);
    assert_eq!(french.policy_sets[0].display_name_source, french_source);
    assert_eq!(french.channel_options[0].name, "Boutique");
    assert_eq!(french.policy_sets[0].policy_set.name, "Règles");
    let german = base
        .clone()
        .with_effective_locale(rustok_api::RuntimeLocale::new("de").expect("locale"));
    assert_eq!(
        german
            .get_channel(channel.id)
            .await
            .expect("platform presentation fallback")
            .name,
        "web"
    );
    assert_eq!(
        german
            .get_resolution_policy_set(policy.id)
            .await
            .expect("platform presentation fallback")
            .name,
        "Default policy"
    );

    let english_fallback = german
        .read_admin_catalog(tenant, Default::default())
        .await
        .expect("English fallback catalog");
    let english_source = Some(rustok_channel::ChannelNameDisplaySource::Translation {
        locale: "en".into(),
    });
    assert_eq!(
        english_fallback.channels[0].display_name_source,
        english_source
    );
    assert_eq!(
        english_fallback.policy_sets[0].display_name_source,
        english_source
    );
    assert!(english_fallback.exact_names.channels.is_empty());
    assert!(english_fallback.exact_names.policy_sets.is_empty());

    // A request snapshot can outlive a site-default change. Admin display must
    // use that snapshot, not reread a different default from the database.
    let snapshot = german.clone().with_name_fallback_locale(
        rustok_api::TenantLocale::new("fr-CA").expect("host fallback locale"),
    );
    let catalog = snapshot
        .read_admin_catalog(tenant, Default::default())
        .await
        .expect("host snapshot");
    assert_eq!(catalog.channels[0].channel.name, "Boutique");
    assert_eq!(catalog.channels[0].display_name_source, french_source);
    assert_eq!(catalog.policy_sets[0].display_name_source, french_source);
    assert_eq!(catalog.channel_options[0].name, "Boutique");
    assert_eq!(catalog.policy_sets[0].policy_set.name, "Règles");
    assert_eq!(catalog.exact_names.locale, "de");
    assert!(catalog.exact_names.channels.is_empty());
    assert!(catalog.exact_names.policy_sets.is_empty());

    db.execute_raw(Statement::from_sql_and_values(
        db.get_database_backend(),
        "DELETE FROM channel_translations WHERE tenant_id = ? AND channel_id = ? AND locale = 'en'",
        [tenant.into(), channel.id.into()],
    ))
    .await
    .expect("remove user-authored presentation fallback");
    assert_eq!(
        german
            .get_channel(channel.id)
            .await
            .expect("available fallback")
            .name,
        "Boutique"
    );

    let other = Uuid::new_v4();
    seed_tenant(&db, other, "other-tenant").await;
    assert!(matches!(
        german
            .rename_resolution_policy_set(other, policy.id, "Rejected")
            .await,
        Err(ChannelError::NotFound(_))
    ));
}

#[tokio::test]
async fn legacy_channel_and_policy_names_are_preserved_but_not_runtime_fallbacks() {
    let db = setup_channel_db().await;
    let migration = migrations::migrations()
        .into_iter()
        .find(|migration| migration.name() == "m20261208_000014_localize_channel_names")
        .expect("localization migration");
    let journal = migrations::migrations()
        .into_iter()
        .find(|migration| migration.name() == "m20261209_000015_channel_translation_journal")
        .expect("Translation journal migration");
    let schema = SchemaManager::new(&db);
    journal
        .down(&schema)
        .await
        .expect("roll back journal first");
    migration
        .down(&schema)
        .await
        .expect("rollback before translations");
    let tenant = Uuid::new_v4();
    seed_tenant(&db, tenant, "legacy").await;
    let channel = Uuid::new_v4();
    let policy = Uuid::new_v4();
    db.execute_raw(Statement::from_sql_and_values(
        db.get_database_backend(),
        "INSERT INTO channels (id, tenant_id, slug, name) VALUES (?, ?, 'web', 'Legacy shop')",
        [channel.into(), tenant.into()],
    ))
    .await
    .expect("legacy channel");
    db.execute_raw(Statement::from_sql_and_values(
        db.get_database_backend(),
        "INSERT INTO channel_resolution_policy_sets (id, tenant_id, slug, name) VALUES (?, ?, 'rules', 'Legacy rules')",
        [policy.into(), tenant.into()],
    )).await.expect("legacy policy");
    migration.up(&schema).await.expect("migrate legacy names");
    journal
        .up(&schema)
        .await
        .expect("baseline legacy resources");
    let baseline = db.query_all_raw(Statement::from_sql_and_values(
        db.get_database_backend(),
        "SELECT resource_id, locale, deleted FROM channel_translation_changes WHERE tenant_id = ? ORDER BY position",
        [tenant.into()],
    )).await.expect("baseline changes");
    assert_eq!(baseline.len(), 2);
    assert_eq!(
        baseline[0]
            .try_get::<Uuid>("", "resource_id")
            .expect("channel id"),
        channel
    );
    assert_eq!(
        baseline[1]
            .try_get::<Uuid>("", "resource_id")
            .expect("policy id"),
        policy
    );
    for change in baseline {
        assert_eq!(
            change
                .try_get::<Option<String>>("", "locale")
                .expect("no source attribution"),
            None
        );
        assert!(
            !change
                .try_get::<bool>("", "deleted")
                .expect("live resource")
        );
    }

    for (table, owner, id, expected) in [
        ("channel_translations", "channel_id", channel, "Legacy shop"),
        (
            "channel_resolution_policy_set_translations",
            "policy_set_id",
            policy,
            "Legacy rules",
        ),
    ] {
        let row = db.query_one_raw(Statement::from_sql_and_values(
            db.get_database_backend(),
            format!("SELECT name FROM {table} WHERE tenant_id = ? AND {owner} = ? AND locale = 'und'"),
            [tenant.into(), id.into()],
        )).await.expect("translation storage read").expect("legacy provenance row");
        let name: String = row.try_get("", "name").expect("original name");
        assert_eq!(name, expected);
    }
    let service = selected_channel_service(db.clone());
    assert_eq!(
        service.get_channel(channel).await.expect("channel").name,
        "web"
    );
    assert_eq!(
        service
            .get_resolution_policy_set(policy)
            .await
            .expect("policy")
            .name,
        "rules"
    );
    let request = rustok_channel::ChannelBootstrapRequest {
        channel_id: Some(channel),
        policy_set_id: Some(policy),
        ..Default::default()
    };
    let review = service
        .read_admin_catalog(tenant, request)
        .await
        .expect("legacy review");
    assert_eq!(review.channels[0].channel.name, "web");
    assert_eq!(
        review.channels[0].display_name_source,
        Some(rustok_channel::ChannelNameDisplaySource::Slug)
    );
    assert_eq!(
        review.policy_sets[0].display_name_source,
        Some(rustok_channel::ChannelNameDisplaySource::Slug)
    );
    assert_eq!(review.policy_sets[0].policy_set.name, "rules");
    assert_eq!(
        review
            .legacy_names
            .channels
            .get(&channel.to_string())
            .map(String::as_str),
        Some("Legacy shop")
    );
    assert_eq!(
        review
            .legacy_names
            .policy_sets
            .get(&policy.to_string())
            .map(String::as_str),
        Some("Legacy rules")
    );

    let other = Uuid::new_v4();
    seed_tenant(&db, other, "foreign-legacy-review").await;
    let foreign = service
        .read_admin_catalog(other, request)
        .await
        .expect("foreign selection");
    assert!(foreign.legacy_names.channels.is_empty());
    assert!(foreign.legacy_names.policy_sets.is_empty());

    service
        .rename_resolution_policy_set(tenant, policy, "Localized policy")
        .await
        .expect("author translation");
    let edited = service
        .read_admin_catalog(tenant, request)
        .await
        .expect("review after writing translation");
    assert_eq!(edited.policy_sets[0].policy_set.name, "Localized policy");
    assert_eq!(
        edited.legacy_names, review.legacy_names,
        "saving a translation must not edit the imported text"
    );

    assert!(
        migration.down(&schema).await.is_err(),
        "rollback cannot discard authored translations"
    );
}

/// Pins `created_at` so the "oldest active channel is promoted" assertions do not
/// depend on how far apart two inserts happened to land. All values written by a
/// test share one literal format, so their text ordering is the intended one.
async fn pin_created_at(db: &DatabaseConnection, channel_id: Uuid, timestamp: &str) {
    db.execute_raw(Statement::from_sql_and_values(
        db.get_database_backend(),
        "UPDATE channels SET created_at = ? WHERE id = ?",
        [timestamp.to_string().into(), channel_id.into()],
    ))
    .await
    .expect("created_at should be pinned");
}

async fn add_web_target(db: &DatabaseConnection, channel_id: Uuid, host: &str, is_primary: bool) {
    selected_channel_service(db.clone())
        .add_target(
            channel_id,
            CreateChannelTargetInput {
                target_type: "web_domain".to_string(),
                value: host.to_string(),
                is_primary,
                settings: None,
            },
        )
        .await
        .unwrap_or_else(|error| panic!("target '{host}' should be created: {error:?}"));
}

/// Runs a statement that the schema is expected to reject and returns the error
/// message, so a test can assert *why* it was rejected.
async fn expect_rejected(
    db: &DatabaseConnection,
    sql: &str,
    values: Vec<sea_orm::Value>,
) -> String {
    let result = db
        .execute_raw(Statement::from_sql_and_values(
            db.get_database_backend(),
            sql,
            values,
        ))
        .await;
    match result {
        Ok(_) => panic!("statement should have been rejected by a unique index: {sql}"),
        Err(error) => error.to_string(),
    }
}

#[tokio::test]
async fn only_one_default_channel_per_tenant() {
    let db = setup_channel_db().await;
    let tenant_id = Uuid::new_v4();
    seed_tenant(&db, tenant_id, "tenant").await;

    let first = create_channel(&db, tenant_id, "first").await;
    let second = create_channel(&db, tenant_id, "second").await;
    assert!(
        first.is_default,
        "the first channel of a tenant is the default"
    );
    assert!(
        !second.is_default,
        "a second channel must not become the default"
    );

    let message = expect_rejected(
        &db,
        "UPDATE channels SET is_default = 1 WHERE id = ?",
        vec![second.id.into()],
    )
    .await;
    assert!(
        message.to_lowercase().contains("unique"),
        "uq_channels_tenant_default must reject a second default row, got: {message}"
    );
}

#[tokio::test]
async fn direct_writes_enforce_default_activity_and_target_tenant_scope() {
    let db = setup_channel_db().await;
    let tenant = Uuid::new_v4();
    let other = Uuid::new_v4();
    seed_tenant(&db, tenant, "tenant").await;
    seed_tenant(&db, other, "other").await;
    let first = create_channel(&db, tenant, "first").await;
    let foreign = create_channel(&db, other, "foreign").await;

    let error = expect_rejected(
        &db,
        "UPDATE channels SET is_active = 0 WHERE id = ?",
        vec![first.id.into()],
    )
    .await;
    assert!(error.contains("ck_channels_default_active"));
    let error = expect_rejected(&db,
        "INSERT INTO channels (id, tenant_id, slug, is_active, is_default) VALUES (?, ?, 'bad', 0, 1)",
        vec![Uuid::new_v4().into(), tenant.into()],
    ).await;
    assert!(error.contains("ck_channels_default_active"));

    for invalid_tenant in [None, Some(other)] {
        let error = expect_rejected(
            &db,
            "INSERT INTO channel_targets (id, channel_id, tenant_id, target_type, value)
             VALUES (?, ?, ?, 'web_domain', 'invalid.example.test')",
            vec![
                Uuid::new_v4().into(),
                first.id.into(),
                invalid_tenant.into(),
            ],
        )
        .await;
        assert!(error.contains("fk_channel_targets_tenant_channel"));
    }
    add_web_target(&db, first.id, "valid.example.test", true).await;
    for (sql, value) in [
        (
            "UPDATE channel_targets SET tenant_id = ? WHERE channel_id = ?",
            other,
        ),
        (
            "UPDATE channel_targets SET channel_id = ? WHERE channel_id = ?",
            foreign.id,
        ),
    ] {
        let error = expect_rejected(&db, sql, vec![value.into(), first.id.into()]).await;
        assert!(error.contains("fk_channel_targets_tenant_channel"));
    }
    let error = expect_rejected(
        &db,
        "UPDATE channels SET tenant_id = ? WHERE id = ?",
        vec![other.into(), first.id.into()],
    )
    .await;
    assert!(error.contains("fk_channel_targets_tenant_channel"));

    let service = selected_channel_service(db.clone());
    service.delete_channel(tenant, first.id).await.unwrap();
    let remaining = db
        .query_one_raw(Statement::from_sql_and_values(
            db.get_database_backend(),
            "SELECT 1 FROM channel_targets WHERE channel_id = ?",
            [first.id.into()],
        ))
        .await
        .unwrap();
    assert!(
        remaining.is_none(),
        "deletion must still cascade to targets"
    );
}

#[tokio::test]
async fn target_identity_migration_rejects_duplicates_without_deleting_data() {
    let db = setup_channel_db().await;
    let tenant = Uuid::new_v4();
    seed_tenant(&db, tenant, "target-identity-migration").await;
    let first = create_channel(&db, tenant, "first").await;
    let second = create_channel(&db, tenant, "second").await;
    let service = selected_channel_service(db.clone());
    let input = || CreateChannelTargetInput {
        target_type: "mobile_app".into(),
        value: "App.Example".into(),
        is_primary: false,
        settings: None,
    };
    let original = service.add_target(first.id, input()).await.unwrap();
    service.add_target(second.id, input()).await.unwrap();
    assert!(matches!(
        service.add_target(first.id, input()).await,
        Err(ChannelError::TargetAlreadyExists(_, _))
    ));
    let duplicate_id = Uuid::new_v4();
    let insert = || {
        Statement::from_sql_and_values(
        db.get_database_backend(),
        "INSERT INTO channel_targets (id, channel_id, tenant_id, target_type, value, is_primary)
         VALUES (?, ?, ?, 'mobile_app', 'App.Example', FALSE)",
        [duplicate_id.into(), first.id.into(), tenant.into()],
    )
    };
    assert!(db.execute_raw(insert()).await.is_err());
    let manager = SchemaManager::new(&db);
    let migration = rustok_channel::migrations::migrations()
        .into_iter()
        .find(|migration| migration.name() == "m20261213_000018_unique_channel_target_identity")
        .expect("target identity migration exists");
    migration.down(&manager).await.unwrap();
    db.execute_raw(insert()).await.unwrap();
    assert!(migration.up(&manager).await.is_err());
    assert_eq!(
        service
            .get_channel_detail(first.id)
            .await
            .unwrap()
            .targets
            .len(),
        2
    );
    service.delete_target(first.id, duplicate_id).await.unwrap();
    migration.up(&manager).await.unwrap();
    assert!(db.execute_raw(insert()).await.is_err());
    assert_eq!(
        service.get_channel_detail(first.id).await.unwrap().targets[0].id,
        original.id
    );
}

#[tokio::test]
async fn rule_tenant_scope_migration_round_trip() {
    let db = setup_channel_db().await;
    let tenant = Uuid::new_v4();
    let other = Uuid::new_v4();
    seed_tenant(&db, tenant, "rule-scope").await;
    seed_tenant(&db, other, "rule-scope-other").await;
    let service = selected_channel_service(db.clone());
    let mut channels = Vec::new();
    for (tenant_id, slug) in [
        (tenant, "default"),
        (tenant, "target"),
        (other, "foreign-default"),
        (other, "foreign-target"),
    ] {
        channels.push(
            service
                .create_channel(CreateChannelInput {
                    tenant_id,
                    slug: slug.into(),
                    name: slug.into(),
                    settings: None,
                })
                .await
                .unwrap(),
        );
    }
    let target = channels[1].id;
    let foreign = channels[3].id;
    let policy = service
        .create_resolution_policy_set(CreateChannelResolutionPolicySetInput {
            tenant_id: tenant,
            slug: "policy".into(),
            name: "Policy".into(),
            is_active: false,
        })
        .await
        .unwrap();
    let foreign_policy = service
        .create_resolution_policy_set(CreateChannelResolutionPolicySetInput {
            tenant_id: other,
            slug: "foreign-policy".into(),
            name: "Policy".into(),
            is_active: false,
        })
        .await
        .unwrap();
    let rule = service
        .create_resolution_rule(
            policy.id,
            CreateChannelResolutionRuleInput {
                priority: 10,
                is_active: true,
                definition: ChannelResolutionRuleDefinition {
                    predicates: vec![ResolutionPredicate::HostEquals("rule.example.test".into())],
                    action: ResolutionAction::ResolveToChannel { channel_id: target },
                },
            },
        )
        .await
        .unwrap();
    for (sql, value, id) in [
        (
            "UPDATE channel_resolution_policy_rules SET action_channel_id = ? WHERE id = ?",
            foreign,
            rule.id,
        ),
        (
            "UPDATE channel_resolution_policy_rules SET policy_set_id = ? WHERE id = ?",
            foreign_policy.id,
            rule.id,
        ),
        (
            "UPDATE channel_resolution_policy_rules SET tenant_id = ? WHERE id = ?",
            other,
            rule.id,
        ),
        (
            "UPDATE channels SET tenant_id = ? WHERE id = ?",
            other,
            target,
        ),
        (
            "UPDATE channel_resolution_policy_sets SET tenant_id = ? WHERE id = ?",
            other,
            policy.id,
        ),
    ] {
        let error = expect_rejected(&db, sql, vec![value.into(), id.into()]).await;
        assert!(error.contains("fk_channel_rules_tenant_scope"), "{error}");
    }
    // A direct INSERT cannot bypass the shared scope either.
    let error = expect_rejected(
        &db,
        "INSERT INTO channel_resolution_policy_rules
         (id, policy_set_id, tenant_id, priority, action_channel_id, definition)
         SELECT ?, policy_set_id, tenant_id, priority, ?, definition
         FROM channel_resolution_policy_rules WHERE id = ?",
        vec![Uuid::new_v4().into(), foreign.into(), rule.id.into()],
    )
    .await;
    assert!(error.contains("fk_channel_rules_tenant_scope"), "{error}");

    let manager = SchemaManager::new(&db);
    let migration = rustok_channel::migrations::migrations()
        .into_iter()
        .find(|migration| migration.name() == "m20261213_000017_enforce_channel_rule_tenant_scope")
        .expect("rule scope migration exists");
    migration.down(&manager).await.unwrap();
    // The former schema accepts a cross-tenant reference. Up must reject it
    // transactionally, without deleting the rule or partially installing DDL.
    let update = |channel_id: Uuid| {
        Statement::from_sql_and_values(
            db.get_database_backend(),
            "UPDATE channel_resolution_policy_rules SET action_channel_id = ? WHERE id = ?",
            [channel_id.into(), rule.id.into()],
        )
    };
    db.execute_raw(update(foreign)).await.unwrap();
    assert!(migration.up(&manager).await.is_err());
    db.execute_raw(update(target)).await.unwrap();
    migration.up(&manager).await.unwrap();
    let error = expect_rejected(
        &db,
        "UPDATE channel_resolution_policy_rules SET action_channel_id = ? WHERE id = ?",
        vec![foreign.into(), rule.id.into()],
    )
    .await;
    assert!(error.contains("fk_channel_rules_tenant_scope"), "{error}");

    service.delete_channel(tenant, target).await.unwrap();
    assert!(
        db.query_one_raw(Statement::from_sql_and_values(
            db.get_database_backend(),
            "SELECT 1 FROM channel_resolution_policy_rules WHERE id = ?",
            [rule.id.into()],
        ))
        .await
        .unwrap()
        .is_none()
    );
}

#[tokio::test]
async fn oauth_binding_tenant_scope_is_enforced_and_migration_is_reversible() {
    let db = setup_channel_db().await;
    let tenant = Uuid::new_v4();
    let other = Uuid::new_v4();
    seed_tenant(&db, tenant, "oauth-scope").await;
    seed_tenant(&db, other, "oauth-scope-other").await;
    let channel = create_channel(&db, tenant, "oauth").await;
    let foreign_channel = create_channel(&db, other, "other").await;
    let app = Uuid::new_v4();
    let foreign_app = Uuid::new_v4();
    for (id, tenant_id) in [(app, tenant), (foreign_app, other)] {
        db.execute_raw(Statement::from_sql_and_values(
            db.get_database_backend(),
            "INSERT INTO oauth_apps (id, tenant_id, name, slug) VALUES (?, ?, 'App', 'app')",
            [id.into(), tenant_id.into()],
        ))
        .await
        .unwrap();
    }
    let service = selected_channel_service(db.clone());
    let binding = service
        .bind_oauth_app(
            channel.id,
            rustok_channel::BindChannelOauthAppInput {
                oauth_app_id: app,
                role: None,
            },
        )
        .await
        .unwrap();
    let baseline = rustok_channel::read_resolution_invalidation_generation(&db)
        .await
        .unwrap();
    for (sql, values) in [
        (
            "INSERT INTO channel_oauth_apps (id, channel_id, oauth_app_id) VALUES (?, ?, ?)",
            vec![Uuid::new_v4().into(), channel.id.into(), foreign_app.into()],
        ),
        (
            "UPDATE channel_oauth_apps SET oauth_app_id = ? WHERE id = ?",
            vec![foreign_app.into(), binding.id.into()],
        ),
        (
            "UPDATE channel_oauth_apps SET channel_id = ? WHERE id = ?",
            vec![foreign_channel.id.into(), binding.id.into()],
        ),
        (
            "UPDATE oauth_apps SET tenant_id = ? WHERE id = ?",
            vec![other.into(), app.into()],
        ),
    ] {
        let error = expect_rejected(&db, sql, values).await;
        assert!(
            error.contains("fk_channel_oauth_apps_tenant_scope"),
            "{error}"
        );
    }
    assert_eq!(
        rustok_channel::read_resolution_invalidation_generation(&db)
            .await
            .unwrap(),
        baseline
    );
    let manager = SchemaManager::new(&db);
    let migration = migrations::migrations()
        .into_iter()
        .find(|migration| migration.name() == "m20261213_000021_enforce_oauth_binding_tenant_scope")
        .expect("OAuth binding scope migration exists");
    migration.down(&manager).await.unwrap();
    let update = |id: Uuid| {
        Statement::from_sql_and_values(
            db.get_database_backend(),
            "UPDATE channel_oauth_apps SET oauth_app_id = ? WHERE id = ?",
            [id.into(), binding.id.into()],
        )
    };
    db.execute_raw(update(foreign_app)).await.unwrap();
    assert!(migration.up(&manager).await.is_err());
    db.execute_raw(update(app)).await.unwrap();
    migration.up(&manager).await.unwrap();
    assert_eq!(
        service
            .get_channel_detail(channel.id)
            .await
            .unwrap()
            .oauth_apps
            .len(),
        1
    );
    service.delete_channel(tenant, channel.id).await.unwrap();
    assert!(
        db.query_one_raw(Statement::from_sql_and_values(
            db.get_database_backend(),
            "SELECT id FROM channel_oauth_apps WHERE id = ?",
            [binding.id.into()]
        ))
        .await
        .unwrap()
        .is_none()
    );
    assert!(
        db.query_one_raw(Statement::from_sql_and_values(
            db.get_database_backend(),
            "SELECT id FROM oauth_apps WHERE id = ?",
            [app.into()]
        ))
        .await
        .unwrap()
        .is_some()
    );
}

#[tokio::test]
async fn only_one_active_policy_set_per_tenant() {
    let db = setup_channel_db().await;
    let tenant_id = Uuid::new_v4();
    seed_tenant(&db, tenant_id, "tenant").await;
    let service = selected_channel_service(db.clone());

    service
        .create_resolution_policy_set(CreateChannelResolutionPolicySetInput {
            tenant_id,
            slug: "active".to_string(),
            name: "Active".to_string(),
            is_active: true,
        })
        .await
        .expect("first policy set should be created");
    let second = service
        .create_resolution_policy_set(CreateChannelResolutionPolicySetInput {
            tenant_id,
            slug: "later".to_string(),
            name: "Later".to_string(),
            is_active: false,
        })
        .await
        .expect("second policy set should be created");

    let message = expect_rejected(
        &db,
        "UPDATE channel_resolution_policy_sets SET is_active = 1 WHERE id = ?",
        vec![second.id.into()],
    )
    .await;
    assert!(
        message.to_lowercase().contains("unique"),
        "uq_channel_resolution_policy_sets_tenant_active must reject a second active set, got: {message}"
    );
}

#[tokio::test]
async fn rejected_active_policy_creation_preserves_the_active_set_and_retry_is_a_noop() {
    let db = setup_channel_db().await;
    let tenant_id = Uuid::new_v4();
    seed_tenant(&db, tenant_id, "policy-rollback").await;
    let service = selected_channel_service(db.clone());
    let input = |slug: &str, name: &str, is_active| CreateChannelResolutionPolicySetInput {
        tenant_id,
        slug: slug.into(),
        name: name.into(),
        is_active,
    };
    let original = service
        .create_resolution_policy_set(input("active", "Original", true))
        .await
        .unwrap();
    let draft = service
        .create_resolution_policy_set(input("draft", "Draft", false))
        .await
        .unwrap();
    let before = rustok_channel::read_resolution_invalidation_generation(&db)
        .await
        .unwrap();
    let error = service
        .create_resolution_policy_set(input("draft", "Conflict", true))
        .await
        .unwrap_err();
    assert!(matches!(error, ChannelError::PolicySetSlugAlreadyExists(slug) if slug == "draft"));
    assert!(
        service
            .get_resolution_policy_set(original.id)
            .await
            .unwrap()
            .is_active
    );
    assert!(
        !service
            .get_resolution_policy_set(draft.id)
            .await
            .unwrap()
            .is_active
    );
    let unchanged = service
        .set_active_resolution_policy_set(original.id)
        .await
        .unwrap();
    assert_eq!(unchanged.updated_at, original.updated_at);
    assert_eq!(
        rustok_channel::read_resolution_invalidation_generation(&db)
            .await
            .unwrap(),
        before
    );

    let switched = service
        .set_active_resolution_policy_set(draft.id)
        .await
        .unwrap();
    assert!(switched.is_active);
    assert!(
        !service
            .get_resolution_policy_set(original.id)
            .await
            .unwrap()
            .is_active
    );
}

#[tokio::test]
async fn deactivating_the_default_promotes_the_oldest_active_channel() {
    let db = setup_channel_db().await;
    let tenant_id = Uuid::new_v4();
    seed_tenant(&db, tenant_id, "tenant").await;
    let service = selected_channel_service(db.clone());

    let default_channel = create_channel(&db, tenant_id, "default").await;
    let promoted = create_channel(&db, tenant_id, "promoted").await;
    let youngest = create_channel(&db, tenant_id, "youngest").await;
    pin_created_at(&db, default_channel.id, "2026-01-01 00:00:01").await;
    pin_created_at(&db, promoted.id, "2026-01-01 00:00:02").await;
    pin_created_at(&db, youngest.id, "2026-01-01 00:00:03").await;

    let deactivated = service
        .set_channel_active(tenant_id, default_channel.id, false)
        .await
        .expect("default channel should be deactivated");
    assert!(!deactivated.is_active);
    assert!(
        !deactivated.is_default,
        "an inactive channel must not stay the tenant default"
    );

    let current_default = service
        .get_default_channel(tenant_id)
        .await
        .expect("default lookup should succeed")
        .expect("the tenant must keep a default while an active channel exists");
    assert_eq!(
        current_default.channel.id, promoted.id,
        "the oldest remaining active channel is promoted"
    );
    assert_ne!(current_default.channel.id, youngest.id);
    assert!(current_default.channel.is_active);
}

#[tokio::test]
async fn deactivating_the_last_active_channel_clears_the_default() {
    let db = setup_channel_db().await;
    let tenant_id = Uuid::new_v4();
    seed_tenant(&db, tenant_id, "tenant").await;
    let service = selected_channel_service(db.clone());

    let only_channel = create_channel(&db, tenant_id, "only").await;
    assert!(only_channel.is_default);

    service
        .set_channel_active(tenant_id, only_channel.id, false)
        .await
        .expect("the only channel should be deactivated");

    assert!(
        service
            .get_default_channel(tenant_id)
            .await
            .expect("default lookup should succeed")
            .is_none(),
        "a tenant without active channels has no default"
    );
}

#[tokio::test]
async fn reactivation_restores_only_a_missing_default() {
    let db = setup_channel_db().await;
    let tenant_id = Uuid::new_v4();
    seed_tenant(&db, tenant_id, "tenant").await;
    let service = selected_channel_service(db.clone());
    let first = create_channel(&db, tenant_id, "first").await;
    let second = create_channel(&db, tenant_id, "second").await;

    service
        .set_channel_active(tenant_id, second.id, false)
        .await
        .unwrap();
    service
        .set_channel_active(tenant_id, first.id, false)
        .await
        .unwrap();
    assert!(
        service
            .get_default_channel(tenant_id)
            .await
            .unwrap()
            .is_none()
    );

    let restored = service
        .set_channel_active(tenant_id, second.id, true)
        .await
        .unwrap();
    assert!(restored.is_active && restored.is_default);
    let additional = service
        .set_channel_active(tenant_id, first.id, true)
        .await
        .unwrap();
    assert!(additional.is_active && !additional.is_default);
    assert_eq!(
        service
            .get_default_channel(tenant_id)
            .await
            .unwrap()
            .unwrap()
            .channel
            .id,
        second.id,
    );
}

#[tokio::test]
async fn deleting_the_default_promotes_the_oldest_active_channel() {
    let db = setup_channel_db().await;
    let tenant_id = Uuid::new_v4();
    seed_tenant(&db, tenant_id, "tenant").await;
    let service = selected_channel_service(db.clone());

    let default_channel = create_channel(&db, tenant_id, "default").await;
    let promoted = create_channel(&db, tenant_id, "promoted").await;
    pin_created_at(&db, default_channel.id, "2026-01-01 00:00:01").await;
    pin_created_at(&db, promoted.id, "2026-01-01 00:00:02").await;

    service
        .delete_channel(tenant_id, default_channel.id)
        .await
        .expect("the default channel should be deleted");

    let current_default = service
        .get_default_channel(tenant_id)
        .await
        .expect("default lookup should succeed")
        .expect("the surviving channel must become the default");
    assert_eq!(current_default.channel.id, promoted.id);
}

#[tokio::test]
async fn a_web_host_can_only_be_claimed_once_per_tenant() {
    let db = setup_channel_db().await;
    let tenant_id = Uuid::new_v4();
    seed_tenant(&db, tenant_id, "tenant").await;

    let first = create_channel(&db, tenant_id, "first").await;
    let second = create_channel(&db, tenant_id, "second").await;
    add_web_target(&db, first.id, "shop.example.test", true).await;

    let error = selected_channel_service(db.clone())
        .add_target(
            second.id,
            CreateChannelTargetInput {
                target_type: "web_domain".to_string(),
                value: "shop.example.test".to_string(),
                is_primary: false,
                settings: None,
            },
        )
        .await
        .expect_err("a host claimed by another channel must be rejected");

    match error {
        ChannelError::TargetAlreadyExists(kind, value) => {
            assert_eq!(kind, "web_domain");
            assert_eq!(value, "shop.example.test");
        }
        other => panic!("expected TargetAlreadyExists, got {other:?}"),
    }
}

#[tokio::test]
async fn the_same_web_host_is_allowed_in_another_tenant() {
    let db = setup_channel_db().await;
    let first_tenant = Uuid::new_v4();
    let second_tenant = Uuid::new_v4();
    seed_tenant(&db, first_tenant, "first").await;
    seed_tenant(&db, second_tenant, "second").await;

    let first = create_channel(&db, first_tenant, "first").await;
    let second = create_channel(&db, second_tenant, "second").await;
    add_web_target(&db, first.id, "shop.example.test", true).await;
    add_web_target(&db, second.id, "shop.example.test", true).await;
}

#[tokio::test]
async fn adding_a_second_primary_target_demotes_the_previous_one() {
    let db = setup_channel_db().await;
    let tenant_id = Uuid::new_v4();
    seed_tenant(&db, tenant_id, "tenant").await;
    let service = selected_channel_service(db.clone());

    let channel = create_channel(&db, tenant_id, "channel").await;
    add_web_target(&db, channel.id, "first.example.test", true).await;
    add_web_target(&db, channel.id, "second.example.test", true).await;

    let detail = service
        .get_channel_detail(channel.id)
        .await
        .expect("channel detail should be readable");
    let primaries = detail
        .targets
        .iter()
        .filter(|target| target.is_primary)
        .collect::<Vec<_>>();
    assert_eq!(
        primaries.len(),
        1,
        "uq_channel_targets_channel_primary allows one primary"
    );
    assert_eq!(primaries[0].value, "second.example.test");
}

#[tokio::test]
async fn rejected_primary_target_update_keeps_the_old_primary_and_host() {
    let db = setup_channel_db().await;
    let tenant_id = Uuid::new_v4();
    seed_tenant(&db, tenant_id, "target-update").await;
    let service = selected_channel_service(db.clone());
    let channel = create_channel(&db, tenant_id, "channel").await;
    let other = create_channel(&db, tenant_id, "other").await;
    add_web_target(&db, channel.id, "old.example.test", true).await;
    add_web_target(&db, channel.id, "candidate.example.test", false).await;
    add_web_target(&db, other.id, "claimed.example.test", true).await;

    let detail = service.get_channel_detail(channel.id).await.unwrap();
    let candidate = detail
        .targets
        .iter()
        .find(|target| target.value == "candidate.example.test")
        .unwrap();
    let error = service
        .update_target(
            channel.id,
            candidate.id,
            UpdateChannelTargetInput {
                target_type: "web_domain".into(),
                value: "claimed.example.test".into(),
                is_primary: true,
                settings: None,
            },
        )
        .await
        .unwrap_err();
    assert!(
        matches!(error, ChannelError::TargetAlreadyExists(_, value) if value == "claimed.example.test")
    );

    let detail = service.get_channel_detail(channel.id).await.unwrap();
    assert_eq!(detail.targets.len(), 2);
    assert!(
        detail
            .targets
            .iter()
            .any(|target| target.is_primary && target.value == "old.example.test")
    );
    assert!(detail.targets.iter().any(|target| target.id == candidate.id
        && !target.is_primary
        && target.value == "candidate.example.test"));
}

#[tokio::test]
async fn channel_settings_must_be_a_json_object() {
    let db = setup_channel_db().await;
    let tenant_id = Uuid::new_v4();
    seed_tenant(&db, tenant_id, "tenant").await;
    let service = selected_channel_service(db.clone());

    let created = service
        .create_channel(CreateChannelInput {
            tenant_id,
            slug: "invalid".to_string(),
            name: "Invalid".to_string(),
            settings: Some(json!([1, 2, 3])),
        })
        .await;
    assert!(
        matches!(created, Err(ChannelError::Validation(_))),
        "create_channel must reject settings that are not an object"
    );

    let channel = create_channel(&db, tenant_id, "valid").await;
    let updated = service
        .update_channel(
            tenant_id,
            channel.id,
            UpdateChannelInput {
                name: None,
                settings: Some(json!("scalar")),
            },
        )
        .await;
    assert!(
        matches!(updated, Err(ChannelError::Validation(_))),
        "update_channel must reject settings that are not an object"
    );

    let accepted = service
        .update_channel(
            tenant_id,
            channel.id,
            UpdateChannelInput {
                name: None,
                settings: Some(json!({ "theme": "dark" })),
            },
        )
        .await
        .expect("an object-shaped settings patch should be accepted");
    let mut expected = channel.settings.clone();
    expected["theme"] = json!("dark");
    assert_eq!(accepted.settings, expected);
}

#[tokio::test]
async fn removing_a_resolution_rule_twice_answers_not_found() {
    let db = setup_channel_db().await;
    let tenant_id = Uuid::new_v4();
    seed_tenant(&db, tenant_id, "tenant").await;
    let service = selected_channel_service(db.clone());

    let channel = create_channel(&db, tenant_id, "channel").await;
    let policy_set = service
        .create_resolution_policy_set(CreateChannelResolutionPolicySetInput {
            tenant_id,
            slug: "set".to_string(),
            name: "Set".to_string(),
            is_active: true,
        })
        .await
        .expect("policy set should be created");
    let rule = service
        .create_resolution_rule(
            policy_set.id,
            CreateChannelResolutionRuleInput {
                priority: 10,
                is_active: true,
                definition: ChannelResolutionRuleDefinition {
                    predicates: vec![ResolutionPredicate::HostEquals(
                        "shop.example.test".to_string(),
                    )],
                    action: ResolutionAction::ResolveToChannel {
                        channel_id: channel.id,
                    },
                },
            },
        )
        .await
        .expect("policy rule should be created");

    service
        .remove_resolution_rule(policy_set.id, rule.id)
        .await
        .expect("the first removal should succeed");

    let second = service.remove_resolution_rule(policy_set.id, rule.id).await;
    assert!(
        matches!(second, Err(ChannelError::NotFound(id)) if id == rule.id),
        "a rule that is already gone must answer NotFound, not a storage error"
    );

    let stale_reorder = service
        .reorder_resolution_rules(
            policy_set.id,
            ReorderChannelResolutionRulesInput {
                expected_rule_ids: vec![rule.id],
                rule_ids: vec![rule.id],
            },
        )
        .await;
    assert!(
        stale_reorder.unwrap_err().is_stale_rule_order(),
        "a stale permutation conflicts even when the policy set has no rules left"
    );
}

#[path = "support/translation.rs"]
mod translation;

#[tokio::test]
async fn channel_translation_provider_round_trip_on_sqlite()
-> Result<(), Box<dyn std::error::Error + Send + Sync>> {
    let db = setup_channel_db().await;
    let tenant = Uuid::new_v4();
    let other = Uuid::new_v4();
    seed_tenant(&db, tenant, "translation-owner").await;
    seed_tenant(&db, other, "translation-other").await;
    translation::round_trip(&db, tenant, other).await
}

fn selected_channel_service(db: sea_orm::DatabaseConnection) -> ChannelService {
    ChannelService::new(db).with_oauth_reference(Some(
        rustok_auth::in_process_oauth_application_reference_port(),
    ))
}
