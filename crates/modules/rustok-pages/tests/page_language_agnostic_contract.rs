mod support;

use std::sync::Arc;

use rustok_core::{MigrationSource, SecurityContext};
use rustok_outbox::{OutboxTransport, SysEventsMigration, TransactionalEventBus};
use rustok_pages::dto::{
    CreatePageInput, PageBodyInput, PageTranslationInput, PatchPageMetadataInput,
    SavePageDocumentInput,
};
use rustok_pages::services::PageService;
use rustok_pages::{PagesError, PagesModule};
use rustok_test_utils::db::setup_test_db;
use sea_orm::{ConnectionTrait, DatabaseConnection, DbBackend, Statement};
use sea_orm_migration::{MigrationTrait, SchemaManager};
use uuid::Uuid;

async fn setup() -> (DatabaseConnection, PageService, Uuid) {
    let db = setup_test_db().await;
    let schema = SchemaManager::new(&db);
    SysEventsMigration
        .up(&schema)
        .await
        .expect("outbox migration should apply");
    db.execute_raw(Statement::from_string(
        DbBackend::Sqlite,
        "CREATE TABLE IF NOT EXISTS tenant_modules (allowed BOOLEAN NOT NULL DEFAULT TRUE, \
            id TEXT PRIMARY KEY NOT NULL, \
            tenant_id TEXT NOT NULL, \
            module_slug TEXT NOT NULL, \
            enabled INTEGER NOT NULL, \
            settings TEXT NOT NULL, \
            created_at TEXT NOT NULL, \
            updated_at TEXT NOT NULL\
        )"
        .to_string(),
    ))
    .await
    .expect("tenant_modules schema");
    db.execute_unprepared("CREATE VIEW IF NOT EXISTS tenant_identity_keys AS SELECT DISTINCT tenant_id AS id FROM tenant_modules").await.expect("tenant identity view");
    for migration in PagesModule.migrations() {
        migration
            .up(&schema)
            .await
            .expect("Pages migration should apply");
    }
    let tenant_id = Uuid::new_v4();
    db.execute_raw(Statement::from_sql_and_values(
        DbBackend::Sqlite,
        "INSERT INTO tenant_modules (id, tenant_id, module_slug, enabled, settings, created_at, updated_at) VALUES (?, ?, 'pages', 1, '{}', CURRENT_TIMESTAMP, CURRENT_TIMESTAMP)",
        vec![Uuid::new_v4().into(), tenant_id.into()],
    ))
    .await
    .expect("tenant_modules seed");
    let event_bus = TransactionalEventBus::new(Arc::new(OutboxTransport::new(db.clone())));
    let service = support::page_service(db.clone(), event_bus);
    (db, service, tenant_id)
}

fn translation(locale: &str, title: &str, slug: Option<&str>) -> PageTranslationInput {
    PageTranslationInput {
        locale: locale.to_string(),
        title: title.to_string(),
        slug: slug.map(ToOwned::to_owned),
        meta_title: Some(format!("{title} SEO")),
        meta_description: Some(format!("{title} description")),
    }
}

fn builder_body(locale: &str) -> PageBodyInput {
    PageBodyInput {
        locale: locale.to_string(),
        document: serde_json::json!({
            "pages": [{
                "id": "main",
                "component": {"id": "root", "type": "wrapper", "components": []}
            }]
        }),
    }
}

#[tokio::test]
async fn unicode_slug_and_seo_storage_are_language_agnostic() {
    let (_db, service, tenant_id) = setup().await;
    let draft = service
        .create(
            tenant_id,
            SecurityContext::system(),
            CreatePageInput {
                translations: vec![translation("ru", "Дом", None)],
                template: Some("default".to_string()),
                body: None,
                channel_slugs: None,
                publish: false,
            },
        )
        .await
        .expect("unicode draft should be created");
    let page = service
        .publish_non_builder_if_current(
            tenant_id,
            SecurityContext::system(),
            draft.id,
            Some(draft.version),
        )
        .await
        .expect("unicode page should be published");

    let published_ru = service
        .get_with_locale_fallback(tenant_id, SecurityContext::system(), page.id, "ru", None)
        .await
        .expect("published page in ru");
    assert_eq!(
        published_ru
            .translation
            .as_ref()
            .and_then(|item| item.slug.as_deref()),
        Some("дом")
    );
    assert!(page.metadata.get("seo").is_none());
    let routed = service
        .get_by_slug(tenant_id, SecurityContext::system(), "ru", "дом")
        .await
        .expect("unicode route lookup should succeed")
        .expect("unicode route should resolve");
    assert_eq!(routed.id, page.id);
}

#[tokio::test]
async fn create_rejects_body_locale_without_translation() {
    let (_db, service, tenant_id) = setup().await;
    let error = service
        .create(
            tenant_id,
            SecurityContext::system(),
            CreatePageInput {
                translations: vec![translation("en", "Home", Some("home"))],
                template: None,
                body: Some(builder_body("de")),
                channel_slugs: None,
                publish: false,
            },
        )
        .await
        .expect_err("create must reject a body without same-locale metadata");
    assert!(
        error
            .to_string()
            .contains("requires a matching page translation")
    );
}

#[tokio::test]
async fn document_locale_requires_matching_translation() {
    let (_db, service, tenant_id) = setup().await;
    let page = service
        .create(
            tenant_id,
            SecurityContext::system(),
            CreatePageInput {
                translations: vec![translation("en", "Home", Some("home"))],
                template: None,
                body: Some(builder_body("en")),
                channel_slugs: None,
                publish: false,
            },
        )
        .await
        .expect("page should be created");

    let fallback = service
        .get_with_locale_fallback(
            tenant_id,
            SecurityContext::system(),
            page.id,
            "de",
            Some("en"),
        )
        .await
        .expect("missing German translation should use the English read fallback");
    assert_eq!(fallback.requested_locale.as_deref(), Some("de"));
    assert_eq!(fallback.effective_locale.as_deref(), Some("en"));
    assert_eq!(fallback.available_locales, ["en"]);
    assert_eq!(fallback.translation.as_ref().unwrap().locale, "en");
    let english_body = fallback.body.expect("English fallback body");
    assert_eq!(english_body.locale, "en");

    let new_document = || {
        let mut body = builder_body(fallback.requested_locale.as_deref().unwrap());
        body.document["pages"][0]["component"]["id"] = serde_json::json!("root-de");
        SavePageDocumentInput {
            expected_revision: format!("page:{}:initial", page.id),
            body,
        }
    };
    let error = service
        .save_document(
            tenant_id,
            SecurityContext::system(),
            page.id,
            new_document(),
        )
        .await
        .expect_err("body without translation must fail");
    assert!(matches!(error, PagesError::Validation(message)
        if message == "Page document locale `de` requires a matching page translation"));

    let unchanged = service
        .get_with_locale_fallback(
            tenant_id,
            SecurityContext::system(),
            page.id,
            "de",
            Some("en"),
        )
        .await
        .expect("failed write must preserve the fallback response");
    assert_eq!(unchanged.version, fallback.version);
    assert_eq!(unchanged.effective_locale.as_deref(), Some("en"));
    assert_eq!(unchanged.available_locales, ["en"]);
    let unchanged_body = unchanged.body.unwrap();
    assert_eq!(unchanged_body.content, english_body.content);
    assert_eq!(unchanged_body.updated_at, english_body.updated_at);
    let german_history = service
        .body_revision_history(tenant_id, SecurityContext::system(), page.id, "de")
        .await
        .expect("German revision history should be readable");
    assert!(german_history.is_empty());

    service
        .patch_metadata(
            tenant_id,
            SecurityContext::system(),
            page.id,
            PatchPageMetadataInput {
                expected_version: unchanged.version,
                translations: Some(vec![translation("de", "Startseite", Some("startseite"))]),
                template: None,
                channel_slugs: None,
            },
        )
        .await
        .expect("German metadata should be authored explicitly");
    let german = service
        .save_document(
            tenant_id,
            SecurityContext::system(),
            page.id,
            new_document(),
        )
        .await
        .expect("German document should use its own metadata");
    assert_eq!(german.requested_locale.as_deref(), Some("de"));
    assert_eq!(german.effective_locale.as_deref(), Some("de"));
    assert_eq!(german.available_locales, ["de", "en"]);
    assert_eq!(
        german.translation.unwrap().title.as_deref(),
        Some("Startseite")
    );
    let german_body = german.body.unwrap();
    assert_eq!(german_body.locale, "de");
    assert_eq!(
        german_body.content_json.unwrap()["pages"][0]["component"]["id"],
        "root-de"
    );
    let german_history = service
        .body_revision_history(tenant_id, SecurityContext::system(), page.id, "de")
        .await
        .expect("saved German revision should be readable");
    assert_eq!(german_history.len(), 1);
    assert_eq!(german_history[0].body_revision, german_body.updated_at);

    let english = service
        .get_with_locale_fallback(tenant_id, SecurityContext::system(), page.id, "en", None)
        .await
        .expect("English source should remain intact");
    assert_eq!(english.translation.unwrap().title.as_deref(), Some("Home"));
    let body = english.body.unwrap();
    assert_eq!(body.content, english_body.content);
    assert_eq!(body.updated_at, english_body.updated_at);
}

#[tokio::test]
async fn response_never_mixes_translation_and_body_locales() {
    let (_db, service, tenant_id) = setup().await;
    let page = service
        .create(
            tenant_id,
            SecurityContext::system(),
            CreatePageInput {
                translations: vec![
                    translation("en", "Home", Some("home")),
                    translation("ru", "Дом", Some("dom")),
                ],
                template: None,
                body: Some(builder_body("en")),
                channel_slugs: None,
                publish: false,
            },
        )
        .await
        .expect("page should be created");

    let localized = service
        .get_with_locale_fallback(
            tenant_id,
            SecurityContext::system(),
            page.id,
            "ru",
            Some("en"),
        )
        .await
        .expect("localized page should resolve");
    assert_eq!(localized.effective_locale.as_deref(), Some("ru"));
    assert_eq!(
        localized
            .translation
            .as_ref()
            .and_then(|item| item.slug.as_deref()),
        Some("dom")
    );
    assert!(
        localized.body.is_none(),
        "English body must not be mixed into Russian metadata"
    );
}

#[tokio::test]
async fn sqlite_db_rejects_cross_locale_body_rows() {
    let (db, service, tenant_id) = setup().await;
    let page = service
        .create(
            tenant_id,
            SecurityContext::system(),
            CreatePageInput {
                translations: vec![translation("en", "Home", Some("home"))],
                template: None,
                body: None,
                channel_slugs: None,
                publish: false,
            },
        )
        .await
        .expect("page should be created");

    let result = db
        .execute_raw(Statement::from_sql_and_values(
            DbBackend::Sqlite,
            "INSERT INTO page_bodies (id, page_id, locale, content, format, updated_at, tenant_id) VALUES (?, ?, ?, ?, ?, CURRENT_TIMESTAMP, ?)",
            [
                Uuid::new_v4().into(),
                page.id.into(),
                "de".into(),
                "{}".into(),
                "grapesjs".into(),
                tenant_id.into(),
            ],
        ))
        .await;
    assert!(
        result.is_err(),
        "DB trigger must reject a body locale without translation"
    );
}
