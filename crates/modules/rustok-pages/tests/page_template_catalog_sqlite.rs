//! Pages layout catalog: tenant/locale isolation, CAS, symbol references and safe deletion.
#[path = "support/builder.rs"]
mod support;

use std::error::Error;

use chrono::Utc;
use rustok_core::{MigrationSource, SecurityContext};
use rustok_pages::entities::{page, site_symbol};
use rustok_pages::{PageTemplateService, PagesModule, error::PagesError};
use sea_orm::{
    ActiveModelTrait, ConnectOptions, ConnectionTrait, Database, DatabaseConnection, EntityTrait,
    Set,
};
use sea_orm_migration::SchemaManager;
use serde_json::json;
use uuid::Uuid;

type TestResult<T> = Result<T, Box<dyn Error + Send + Sync>>;

async fn fixture() -> TestResult<DatabaseConnection> {
    catalog_fixture(true).await
}

async fn catalog_fixture(upgrade_revisions: bool) -> TestResult<DatabaseConnection> {
    let mut options = ConnectOptions::new(format!(
        "sqlite:file:page_templates_{}?mode=memory&cache=shared",
        Uuid::new_v4()
    ));
    options
        .max_connections(1)
        .min_connections(1)
        .sqlx_logging(false);
    let db = Database::connect(options).await?;
    db.execute_unprepared("CREATE TABLE pages (id TEXT PRIMARY KEY, tenant_id TEXT NOT NULL, author_id TEXT, status TEXT NOT NULL, template TEXT NOT NULL, metadata TEXT NOT NULL, created_at TEXT NOT NULL, updated_at TEXT NOT NULL, published_at TEXT, archived_at TEXT, version INTEGER NOT NULL)").await?;
    let manager = SchemaManager::new(&db);
    // The catalog is an additive migration; create only its two owner tables.
    for migration in PagesModule.migrations() {
        let name = migration.name();
        if name.ends_with("create_site_symbols")
            || name.ends_with("create_page_templates")
            || (upgrade_revisions && name.ends_with("replace_page_template_revision"))
        {
            migration.up(&manager).await?;
        }
    }
    Ok(db)
}

async fn symbol(
    db: &DatabaseConnection,
    tenant_id: Uuid,
    locale: &str,
    id: &str,
) -> TestResult<()> {
    let now = Utc::now();
    site_symbol::ActiveModel {
        tenant_id: Set(tenant_id), locale: Set(locale.into()), symbol_id: Set(id.into()),
        name: Set(Some(id.into())),
        content: Set(json!({"id": id, "components": [{"id": "section", "type": "text", "content": "Shared"}]})),
        created_at: Set(now.into()), updated_at: Set(now.into()),
    }.insert(db).await?;
    Ok(())
}

#[tokio::test]
async fn revision_migration_preserves_existing_layouts_and_allows_cas() -> TestResult<()> {
    let db = catalog_fixture(false).await?;
    let tenant = Uuid::new_v4();
    for locale in ["en", "fr"] {
        db.execute_raw(sea_orm::Statement::from_sql_and_values(
            sea_orm::DatabaseBackend::Sqlite,
            "INSERT INTO page_templates
             (tenant_id, locale, template_key, header_symbol_ids, footer_symbol_ids, revision)
             VALUES (?, ?, 'site', '[\"Header:Fixture\"]', '[]', 3)",
            [tenant.into(), locale.into()],
        ))
        .await?;
    }
    let manager = SchemaManager::new(&db);
    let migration = PagesModule
        .migrations()
        .into_iter()
        .find(|migration| migration.name().ends_with("replace_page_template_revision"))
        .expect("layout revision migration is registered");
    migration.up(&manager).await?;
    let owner = PageTemplateService::new(db.clone())
        .with_builder_computations_host(Some(&support::builder_host(db)));
    let actor = SecurityContext::system();
    let english = owner.get(tenant, &actor, "site", "en").await?.unwrap();
    let french = owner.get(tenant, &actor, "site", "fr").await?.unwrap();
    assert_eq!(english.header_symbol_ids, ["Header:Fixture"]);
    assert_eq!(french.header_symbol_ids, english.header_symbol_ids);
    assert!(!english.revision.is_nil());
    assert!(!french.revision.is_nil());
    assert_ne!(english.revision, french.revision);
    owner
        .delete(tenant, &actor, "site", "en", english.revision)
        .await?;
    assert_eq!(owner.get(tenant, &actor, "site", "fr").await?, Some(french));
    Ok(())
}

#[tokio::test]
async fn saving_a_draft_as_a_new_layout_inserts_only_the_new_exact_locale_key() -> TestResult<()> {
    let db = fixture().await?;
    let tenant = Uuid::new_v4();
    let service = PageTemplateService::new(db.clone())
        .with_builder_computations_host(Some(&support::builder_host(db.clone())));
    let actor = SecurityContext::system();
    for id in ["Header:Main", "Header:Extra", "Footer:Main"] {
        symbol(&db, tenant, "fr-CA", id).await?;
    }
    let source = service
        .save(
            tenant,
            &actor,
            "Original:Layout",
            "fr-CA",
            vec!["Header:Main".into()],
            vec![],
            None,
        )
        .await?;
    let original_slots = vec!["Header:Main".to_owned()];
    let draft_header = vec!["Header:Extra".to_owned(), "Header:Main".to_owned()];
    let draft_footer = vec!["Footer:Main".to_owned()];
    let occupied = service
        .save(tenant, &actor, "variant", "fr", vec![], vec![], None)
        .await?;
    let copy = service
        .save(
            tenant,
            &actor,
            "variant",
            "fr-CA",
            draft_header.clone(),
            draft_footer.clone(),
            None,
        )
        .await?;

    assert_eq!(copy.header_symbol_ids, draft_header);
    assert_eq!(copy.footer_symbol_ids, draft_footer);
    assert_ne!(copy.revision, source.revision);
    assert_eq!(source.header_symbol_ids, original_slots);

    let collision = service
        .save(
            tenant,
            &actor,
            "variant",
            "fr-CA",
            original_slots,
            vec![],
            None,
        )
        .await
        .expect_err("creating a copy may never replace an existing target");
    assert!(matches!(collision, PagesError::Rich(error)
        if error.error_code.as_deref() == Some("PAGE_LAYOUT_REVISION_CONFLICT")));
    assert_eq!(
        service.list(tenant, &actor, "fr-CA").await?,
        vec![source, copy]
    );
    assert_eq!(service.list(tenant, &actor, "fr").await?, vec![occupied]);
    Ok(())
}

#[tokio::test]
async fn catalog_is_tenant_and_exact_locale_scoped_with_revision_cas() -> TestResult<()> {
    let db = fixture().await?;
    let tenant = Uuid::new_v4();
    let other = Uuid::new_v4();
    let service = PageTemplateService::new(db.clone())
        .with_builder_computations_host(Some(&support::builder_host(db.clone())));
    let actor = SecurityContext::system();
    symbol(&db, tenant, "en", "header").await?;
    symbol(&db, tenant, "en", "unused").await?;
    assert!(
        service
            .save(
                tenant,
                &actor,
                "site",
                "ru",
                vec!["header".into()],
                vec![],
                None
            )
            .await
            .is_err()
    );
    assert!(
        service
            .save(
                other,
                &actor,
                "site",
                "en",
                vec!["header".into()],
                vec![],
                None
            )
            .await
            .is_err()
    );
    let created = service
        .save(
            tenant,
            &actor,
            "site",
            "en",
            vec!["header".into()],
            vec![],
            None,
        )
        .await?;
    assert!(!created.revision.is_nil());
    assert!(
        service
            .save(tenant, &actor, "site", "en", vec![], vec![], None)
            .await
            .is_err()
    );
    let updated = service
        .save(
            tenant,
            &actor,
            "site",
            "en",
            vec![],
            vec!["header".into()],
            Some(created.revision),
        )
        .await?;
    assert_ne!(updated.revision, created.revision);
    assert!(
        service
            .save(
                tenant,
                &actor,
                "site",
                "en",
                vec![],
                vec![],
                Some(created.revision)
            )
            .await
            .is_err()
    );
    assert_eq!(
        service.list(tenant, &actor, "en").await?,
        vec![updated.clone()]
    );
    assert_eq!(
        service.list_keys(tenant, &actor, "en").await?,
        vec!["default".to_string(), "site".to_string()]
    );
    assert_eq!(
        service.list_keys(other, &actor, "en").await?,
        vec!["default".to_string()]
    );
    // Non-default composition currently requires manage, so creators see only default.
    let creator = SecurityContext::from_permissions(
        rustok_core::UserRole::Manager,
        Some(Uuid::new_v4()),
        [rustok_api::Permission::PAGES_CREATE],
    );
    let reader = SecurityContext::from_permissions(
        rustok_core::UserRole::Manager,
        Some(Uuid::new_v4()),
        [rustok_api::Permission::PAGES_READ],
    );
    assert_eq!(
        service.list_keys(tenant, &creator, "en").await?,
        vec!["default"]
    );
    assert_eq!(
        service.list_keys(tenant, &creator, "ru").await?,
        vec!["default"]
    );
    assert_eq!(
        service.list_keys(other, &creator, "en").await?,
        vec!["default"]
    );
    assert!(service.list(tenant, &creator, "en").await.is_err());
    assert!(service.get(tenant, &creator, "site", "en").await.is_err());
    assert!(service.list_keys(tenant, &reader, "en").await.is_err());
    assert!(
        service
            .list_keys(tenant, &SecurityContext::public_read(), "en")
            .await
            .is_err()
    );
    assert!(service.list_keys(tenant, &creator, "und").await.is_err());

    let default_tpl = service
        .get(tenant, &actor, "default", "en")
        .await?
        .expect("default template must exist");
    assert_eq!(default_tpl.key, "default");
    assert!(default_tpl.header_symbol_ids.is_empty());

    let site_tpl = service
        .get(tenant, &actor, "site", "en")
        .await?
        .expect("site template must exist");
    assert_eq!(site_tpl, updated);

    assert!(
        service
            .get(tenant, &actor, "missing", "en")
            .await?
            .is_none()
    );

    assert!(service.list(other, &actor, "en").await?.is_empty());
    assert!(service.list(tenant, &actor, "ru").await?.is_empty());
    assert!(
        service
            .delete(tenant, &actor, "site", "en", created.revision)
            .await
            .is_err()
    );
    page::ActiveModel {
        id: Set(Uuid::new_v4()),
        tenant_id: Set(tenant),
        author_id: Set(None),
        status: Set("draft".into()),
        template: Set("site".into()),
        metadata: Set(json!({})),
        created_at: Set(Utc::now().into()),
        updated_at: Set(Utc::now().into()),
        published_at: Set(None),
        archived_at: Set(None),
        version: Set(1),
    }
    .insert(&db)
    .await?;
    let error = service
        .delete(tenant, &actor, "site", "en", updated.revision)
        .await
        .expect_err("even an assigned draft prevents layout deletion");
    assert!(matches!(error, rustok_pages::PagesError::Rich(rich)
        if rich.error_code.as_deref() == Some("PAGE_LAYOUT_IN_USE")));
    db.execute_unprepared("DELETE FROM pages").await?;
    service
        .delete(tenant, &actor, "site", "en", updated.revision)
        .await?;
    assert!(service.list(tenant, &actor, "en").await?.is_empty());
    assert_eq!(
        service.list_keys(tenant, &actor, "en").await?,
        vec!["default".to_string()]
    );

    let recreated = service
        .save(tenant, &actor, "site", "en", vec![], vec![], None)
        .await?;
    assert_ne!(recreated.revision, created.revision);
    assert_ne!(recreated.revision, updated.revision);
    for stale in [created.revision, updated.revision] {
        assert!(
            service
                .save(tenant, &actor, "site", "en", vec![], vec![], Some(stale))
                .await
                .is_err()
        );
        let error = service
            .delete(tenant, &actor, "site", "en", stale)
            .await
            .expect_err("stale revision must not delete the replacement");
        assert!(matches!(error, rustok_pages::PagesError::Rich(rich)
            if rich.error_code.as_deref() == Some("PAGE_LAYOUT_REVISION_CONFLICT")));
    }
    assert_eq!(
        service.get(tenant, &actor, "site", "en").await?,
        Some(recreated)
    );
    Ok(())
}

#[tokio::test]
async fn preview_resolves_layout_without_writing_the_source() -> TestResult<()> {
    let db = fixture().await?;
    let tenant = Uuid::new_v4();
    let service = PageTemplateService::new(db.clone())
        .with_builder_computations_host(Some(&support::builder_host(db.clone())));
    let actor = SecurityContext::system();
    symbol(&db, tenant, "en", "header").await?;
    service
        .save(
            tenant,
            &actor,
            "site",
            "en",
            vec!["header".into()],
            vec![],
            None,
        )
        .await?;
    let source = json!({"pages":[{"id":"home","flyPageMeta":{"title":"Home","description":"Preview","slug":"home"},"component":{"id":"root","type":"wrapper","components":[{"id":"body","type":"text","content":"Body"}]}}]}).to_string();
    let host = support::builder_host(db.clone());
    type StaticEngine =
        std::sync::Arc<dyn rustok_page_builder_ports::static_landing::PageBuilderStaticLandingPort>;
    assert!(host.shared_get::<StaticEngine>().is_some());
    let withheld = host.with_shared_value::<Option<StaticEngine>>(None);
    let unavailable = PageTemplateService::new(db.clone())
        .with_builder_computations_host(Some(&withheld))
        .preview_document(tenant, &actor, "site", "en", &source)
        .await
        .unwrap_err();
    assert!(matches!(unavailable, PagesError::Rich(ref rich)
        if rich.error_code.as_deref() == Some(rustok_pages::error::PAGE_BUILDER_STATIC_ENGINE_UNAVAILABLE)));
    let project = service
        .preview_document(tenant, &actor, "site", "en", &source)
        .await?;
    assert_eq!(
        project["pages"][0]["component"]["components"][0]["tagName"],
        "header"
    );
    assert_eq!(
        project["pages"][0]["component"]["components"][1]["content"],
        "Body"
    );
    assert!(project.get("flySymbols").is_none());
    assert!(
        service
            .preview_document(tenant, &actor, "site", "ru", &source)
            .await
            .is_err()
    );
    let unsafe_source = source.replace("\"type\":\"text\"", "\"type\":\"iframe\"");
    assert!(
        service
            .preview_document(tenant, &actor, "site", "en", &unsafe_source)
            .await
            .is_err()
    );
    assert_eq!(source, json!({"pages":[{"id":"home","flyPageMeta":{"title":"Home","description":"Preview","slug":"home"},"component":{"id":"root","type":"wrapper","components":[{"id":"body","type":"text","content":"Body"}]}}]}).to_string());
    Ok(())
}

#[tokio::test]
async fn preview_rejects_site_symbols_whose_stored_identity_does_not_match_content()
-> TestResult<()> {
    let db = fixture().await?;
    let tenant = Uuid::new_v4();
    let service = PageTemplateService::new(db.clone())
        .with_builder_computations_host(Some(&support::builder_host(db.clone())));
    let actor = SecurityContext::system();
    symbol(&db, tenant, "en", "header").await?;

    let row = site_symbol::Entity::find_by_id((tenant, "en".to_string(), "header".to_string()))
        .one(&db)
        .await?
        .ok_or_else(|| {
            std::io::Error::new(
                std::io::ErrorKind::NotFound,
                "site symbol fixture was not inserted",
            )
        })?;
    let mut active: site_symbol::ActiveModel = row.into();
    active.content = Set(json!({
        "id": "different-symbol",
        "components": [{
            "id": "section",
            "type": "text",
            "content": "Corrupt identity"
        }]
    }));
    active.update(&db).await?;

    let save_error = service
        .save(
            tenant,
            &actor,
            "site",
            "en",
            vec!["header".into()],
            vec![],
            None,
        )
        .await
        .expect_err("layout save must reject a mismatched stored symbol identity");
    assert!(save_error.to_string().contains("identity mismatch"));

    let source = json!({
        "pages": [{
            "id": "home",
            "component": { "id": "root", "type": "wrapper", "components": [] }
        }]
    })
    .to_string();
    let error = service
        .preview_document(tenant, &actor, "default", "en", &source)
        .await
        .expect_err("preview must reject a catalog row whose content id disagrees with its key");

    assert!(error.to_string().contains("identity mismatch"));
    Ok(())
}

#[tokio::test]
async fn preview_ignores_corrupt_symbol_rows_from_other_locales() -> TestResult<()> {
    let db = fixture().await?;
    let tenant = Uuid::new_v4();
    let service = PageTemplateService::new(db.clone())
        .with_builder_computations_host(Some(&support::builder_host(db.clone())));
    let actor = SecurityContext::system();
    symbol(&db, tenant, "en", "header").await?;
    symbol(&db, tenant, "ru", "header").await?;

    let row = site_symbol::Entity::find_by_id((tenant, "ru".to_string(), "header".to_string()))
        .one(&db)
        .await?
        .ok_or_else(|| {
            std::io::Error::new(
                std::io::ErrorKind::NotFound,
                "Russian site symbol fixture was not inserted",
            )
        })?;
    let mut active: site_symbol::ActiveModel = row.into();
    active.content = Set(json!({
        "id": "different-symbol",
        "components": [{
            "id": "section",
            "type": "text",
            "content": "Corrupt Russian identity"
        }]
    }));
    active.update(&db).await?;

    let source = json!({
        "pages": [{
            "id": "home",
            "flyPageMeta": {
                "title": "Home",
                "description": "Preview",
                "slug": "home"
            },
            "component": { "id": "root", "type": "wrapper", "components": [] }
        }]
    })
    .to_string();

    service
        .preview_document(tenant, &actor, "default", "en", &source)
        .await
        .expect("English preview must not read the Russian catalog");
    let error = service
        .preview_document(tenant, &actor, "default", "ru", &source)
        .await
        .expect_err("Russian preview must reject its own mismatched symbol identity");
    assert!(error.to_string().contains("identity mismatch"));
    Ok(())
}

#[tokio::test]
async fn authoring_requires_tenant_wide_authority() -> TestResult<()> {
    let db = fixture().await?;
    let tenant = Uuid::new_v4();
    let service = PageTemplateService::new(db.clone())
        .with_builder_computations_host(Some(&support::builder_host(db)));
    let public = SecurityContext::public_read();
    assert!(service.list(tenant, &public, "en").await.is_err());
    assert!(
        service
            .save(tenant, &public, "site", "en", vec![], vec![], None)
            .await
            .is_err()
    );
    Ok(())
}
