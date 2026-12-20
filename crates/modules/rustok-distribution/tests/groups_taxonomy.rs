#![cfg(all(feature = "mod-groups", feature = "mod-taxonomy"))]

use std::time::Duration;

use rustok_api::{HostRuntimeContext, PortActor, PortContext, PortErrorKind};
use rustok_core::{MigrationSource, ModuleRegistry};
use rustok_distribution::{build_registry, build_runtime_extensions};
use rustok_groups::{
    CreateGroupInput, GroupCommandPort, GroupJoinPolicy, GroupSummaryReadPort, GroupVisibility,
    GroupsModule, GroupsService, ListGroupsRequest, ports::GroupTaxonomyPortFactory,
};
use rustok_outbox::OutboxModule;
use rustok_taxonomy::{SyncModuleCategoryInput, TaxonomyModule, sync_module_category_in_tx};
use sea_orm::{ConnectionTrait, Database, DatabaseConnection, TransactionTrait};
use sea_orm_migration::SchemaManager;
use uuid::Uuid;

#[tokio::test]
async fn selected_groups_uses_taxonomy_from_the_host_runtime() {
    let db = Database::connect("sqlite::memory:").await.unwrap();
    migrate(&db).await;

    let tenant_id = Uuid::new_v4();
    let actor_id = Uuid::new_v4();
    let context = PortContext::new(
        tenant_id.to_string(),
        PortActor::user(actor_id.to_string()),
        "en",
        "groups-taxonomy-test",
    )
    .with_deadline(Duration::from_secs(30));
    let input = CreateGroupInput {
        handle: "neighborhood".into(),
        locale: "en".into(),
        title: "Neighborhood".into(),
        summary: None,
        body: None,
        visibility: GroupVisibility::Public,
        join_policy: GroupJoinPolicy::Open,
        category_id: Some(Uuid::new_v4()),
        avatar_media_id: None,
        cover_media_id: None,
        metadata: serde_json::json!({}),
    };

    let groups_only = ModuleRegistry::new().register(GroupsModule);
    let host = HostRuntimeContext::new(db.clone());
    let without_taxonomy = build_runtime_extensions(&groups_only)
        .unwrap()
        .apply_to_host_runtime(host.clone());
    let error = GroupsService::from_host_runtime(&without_taxonomy)
        .create_group(context.clone().with_idempotency_key("group"), input.clone())
        .await
        .unwrap_err();
    assert_eq!(error.kind, PortErrorKind::Unavailable);
    assert_eq!(error.code, "groups.taxonomy_unavailable");

    let registry = build_registry();
    assert!(registry.contains("groups") && registry.contains("taxonomy"));
    let host = build_runtime_extensions(&registry)
        .unwrap()
        .apply_to_host_runtime(host);
    let groups = GroupsService::from_host_runtime(&host);
    let error = groups
        .create_group(context.clone().with_idempotency_key("group"), input.clone())
        .await
        .unwrap_err();
    assert_eq!(error.kind, PortErrorKind::Validation);

    let category_id = input.category_id.unwrap();
    let product_category = Uuid::new_v4();
    seed_category(&db, tenant_id, product_category, "product", "Retail").await;
    let wrong_module = groups
        .create_group(
            context.clone().with_idempotency_key("group"),
            CreateGroupInput {
                category_id: Some(product_category),
                ..input.clone()
            },
        )
        .await
        .unwrap_err();
    assert_eq!(wrong_module.kind, PortErrorKind::Validation);
    seed_category(&db, tenant_id, category_id, "groups", "Local groups").await;

    let foreign_context = PortContext::new(
        Uuid::new_v4().to_string(),
        PortActor::user(actor_id.to_string()),
        "en",
        "groups-taxonomy-foreign-tenant",
    )
    .with_deadline(Duration::from_secs(30))
    .with_idempotency_key("group");
    let error = groups
        .create_group(foreign_context, input.clone())
        .await
        .unwrap_err();
    assert_eq!(error.kind, PortErrorKind::Validation);

    let command = context.clone().with_idempotency_key("group");
    let created = groups
        .create_group(command.clone(), input.clone())
        .await
        .unwrap();
    let category = created.summary.category.as_ref().unwrap();
    assert_eq!(category.id, category_id);
    assert_eq!(category.name, "Local groups");
    let directory = ListGroupsRequest {
        page: 1,
        per_page: 10,
        search: None,
        include_non_public: false,
        category_id: Some(category_id),
    };
    let listed = groups
        .list_groups(context.clone(), directory.clone())
        .await
        .unwrap();
    assert_eq!(listed.items[0].category.as_ref(), Some(category));

    db.execute_unprepared("DROP TABLE taxonomy_term_translations")
        .await
        .unwrap();
    let error = groups.list_groups(context, directory).await.unwrap_err();
    assert_eq!(error.kind, PortErrorKind::Unavailable);
    let replay = groups.create_group(command, input).await.unwrap();
    assert_eq!(replay, created);
}

async fn migrate(db: &DatabaseConnection) {
    let schema = SchemaManager::new(db);
    for migration in OutboxModule
        .migrations()
        .into_iter()
        .chain(GroupsModule.migrations())
        .chain(TaxonomyModule.migrations())
    {
        migration.up(&schema).await.unwrap();
    }
}

async fn seed_category(db: &DatabaseConnection, tenant: Uuid, id: Uuid, module: &str, name: &str) {
    let tx = db.begin().await.unwrap();
    let slug = name.to_ascii_lowercase().replace(' ', "-");
    sync_module_category_in_tx(
        &tx,
        tenant,
        SyncModuleCategoryInput {
            category_id: id,
            module_scope: module.into(),
            canonical_key: slug.clone(),
            locale: "en".into(),
            name: name.into(),
            slug,
            aliases: vec![],
            description: None,
            parent_id: None,
            position: 0,
            icon_key: None,
            color: None,
        },
    )
    .await
    .unwrap();
    tx.commit().await.unwrap();
}

#[tokio::test]
async fn embedded_groups_tags_reuse_owner_identity_and_share_the_caller_rollback() {
    let db = Database::connect("sqlite::memory:").await.unwrap();
    migrate(&db).await;
    let tenant = Uuid::new_v4();
    let registry = ModuleRegistry::new()
        .register(GroupsModule)
        .register(TaxonomyModule);
    let host = build_runtime_extensions(&registry)
        .unwrap()
        .apply_to_host_runtime(HostRuntimeContext::new(db.clone()));
    let factory = host.shared_get::<GroupTaxonomyPortFactory>().unwrap();
    let port = (factory.0)(db.clone());
    let committed = ["Neighborhood".into()];
    let tx = db.begin().await.unwrap();
    let first = port
        .ensure_group_tags_in_tx(&tx, tenant, "en", &committed)
        .await
        .unwrap();
    tx.commit().await.unwrap();
    assert_eq!(first.len(), 1);
    let tx = db.begin().await.unwrap();
    assert_eq!(
        port.ensure_group_tags_in_tx(&tx, tenant, "en", &committed)
            .await
            .unwrap(),
        first
    );
    let provisional = port
        .ensure_group_tags_in_tx(&tx, tenant, "en", &["Provisional".into()])
        .await
        .unwrap();
    assert_eq!(provisional.len(), 1);
    let ids = [first[0], provisional[0]];
    let during = port
        .resolve_term_names((&tx).into(), tenant, &ids, "en", None)
        .await
        .unwrap();
    assert_eq!(
        during.get(&provisional[0]).map(String::as_str),
        Some("Provisional")
    );
    tx.rollback().await.unwrap();
    let after = port
        .resolve_term_names((&db).into(), tenant, &ids, "en", None)
        .await
        .unwrap();
    assert_eq!(after.len(), 1);
    assert_eq!(
        after.get(&first[0]).map(String::as_str),
        Some("Neighborhood")
    );
    assert!(
        port.resolve_term_names((&db).into(), Uuid::new_v4(), &ids, "en", None)
            .await
            .unwrap()
            .is_empty()
    );
}
