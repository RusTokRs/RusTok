//! Page starter presets catalog and instantiation tests.
mod support;

use std::error::Error;
use std::sync::Arc;

use rustok_core::{MigrationSource, SecurityContext};
use rustok_outbox::{OutboxTransport, TransactionalEventBus};
use rustok_pages::dto::{CreatePageInput, PageBodyInput, PageTranslationInput};
use rustok_pages::error::PagesError;
use rustok_pages::services::page_starter::{
    CopyPageStarterInput, StarterPreview, UpdatePageStarterMetadataInput,
};
use rustok_pages::{PageStarterService, PagesModule, SavePageStarterInput};
use sea_orm::{
    ConnectOptions, ConnectionTrait, Database, DatabaseConnection, DbBackend, Statement,
};
use sea_orm_migration::{MigrationTrait, SchemaManager};
use serde_json::json;
use uuid::Uuid;

fn starter_service(db: DatabaseConnection) -> PageStarterService {
    let host = support::builder_host(db.clone());
    PageStarterService::new(db).with_builder_computations_host(Some(&host))
}

type TestResult<T> = Result<T, Box<dyn Error + Send + Sync>>;

async fn setup_db(tenant_id: Uuid) -> TestResult<DatabaseConnection> {
    setup_db_with_connections(tenant_id, 1).await
}

async fn setup_db_with_connections(
    tenant_id: Uuid,
    connections: u32,
) -> TestResult<DatabaseConnection> {
    let mut options = ConnectOptions::new(format!(
        "sqlite:file:page_starters_{}?mode=memory&cache=shared",
        Uuid::new_v4()
    ));
    options
        .max_connections(connections)
        .min_connections(1)
        .sqlx_logging(false);
    let db = Database::connect(options).await?;

    db.execute_unprepared("CREATE TABLE tenants (id TEXT PRIMARY KEY NOT NULL)")
        .await?;
    db.execute_unprepared(&format!("INSERT INTO tenants (id) VALUES ('{tenant_id}')"))
        .await?;

    db.execute_unprepared(
        "CREATE TABLE tenant_modules (
            allowed BOOLEAN NOT NULL DEFAULT TRUE, id TEXT PRIMARY KEY NOT NULL,
            tenant_id TEXT NOT NULL,
            module_slug TEXT NOT NULL,
            enabled INTEGER NOT NULL,
            settings TEXT NOT NULL,
            created_at TEXT NOT NULL,
            updated_at TEXT NOT NULL
        )",
    )
    .await?;
    db.execute_unprepared(
        "CREATE VIEW IF NOT EXISTS tenant_identity_keys AS SELECT id FROM tenants",
    )
    .await?;

    db.execute_unprepared(
        "CREATE TABLE pages (
            id TEXT PRIMARY KEY,
            tenant_id TEXT NOT NULL,
            author_id TEXT,
            status TEXT NOT NULL,
            template TEXT NOT NULL,
            metadata TEXT NOT NULL,
            created_at TEXT NOT NULL,
            updated_at TEXT NOT NULL,
            published_at TEXT,
            archived_at TEXT,
            version INTEGER NOT NULL
        )",
    )
    .await?;

    let manager = SchemaManager::new(&db);
    rustok_outbox::SysEventsMigration.up(&manager).await?;
    let migrations = PagesModule.migrations();
    // Run the additive migrations for bodies, translations, symbols, templates, and starters
    for migration in migrations {
        if migration.name().ends_with("create_page_starters")
            || migration.name().ends_with("add_page_starter_revision")
        {
            migration.up(&manager).await?;
        } else if let Err(error) = migration.up(&manager).await {
            tracing::debug!(migration = migration.name(), %error, "ignoring pre-existing schema migration");
        }
    }
    Ok(db)
}

#[tokio::test]
async fn starter_catalog_returns_builtins_when_tenant_has_no_overrides() -> TestResult<()> {
    let tenant_id = Uuid::new_v4();
    let db = setup_db(tenant_id).await?;
    let starter_service = starter_service(db);
    let actor = SecurityContext::system();

    let all = starter_service.list(tenant_id, &actor, None).await?;
    for key in [
        "blank",
        "saas_landing",
        "ecommerce_showcase",
        "forum_home",
        "forum_category",
        "forum_topic",
        "lead_capture",
        "link_in_bio",
        "company_contact",
        "landing-product",
        "about-company",
        "contact-simple",
    ] {
        let starter = all
            .iter()
            .find(|starter| starter.key == key)
            .unwrap_or_else(|| panic!("missing built-in starter {key}"));
        assert!(starter.revision.is_none());
        assert!(
            starter_service
                .instantiate_selected(tenant_id, &actor, key, None, "en")
                .await
                .is_ok()
        );
    }

    let landing_only = starter_service
        .list(tenant_id, &actor, Some("landing"))
        .await?;
    assert!(
        landing_only
            .iter()
            .any(|starter| starter.key == "landing-product")
    );
    assert!(
        landing_only
            .iter()
            .any(|starter| starter.key == "saas_landing")
    );
    assert!(
        landing_only
            .iter()
            .all(|starter| starter.category == "landing")
    );

    let about = starter_service
        .get(tenant_id, &actor, "about-company")
        .await?;
    assert!(about.is_some());
    assert_eq!(about.unwrap().category, "about");

    Ok(())
}

#[tokio::test]
async fn starter_preview_reports_reachable_missing_keys_for_the_exact_locale() -> TestResult<()> {
    use rustok_api::Permission;
    use rustok_core::UserRole;
    use rustok_pages::{SaveSiteSymbolInput, SiteSymbolService, entities::site_symbol};
    use sea_orm::{ColumnTrait, EntityTrait, QueryFilter};

    let tenant = Uuid::new_v4();
    let db = setup_db(tenant).await?;
    let manager = SecurityContext::system();
    let service = starter_service(db.clone());
    let symbols = SiteSymbolService::new(db.clone());
    for locale in ["fr", "fr-CA"] {
        for (id, body) in [
            (
                "badge",
                json!({"id": "copy", "type": "text", "content": "Ready section"}),
            ),
            (
                "banner",
                json!({"id": "child", "type": "symbol", "symbolId": "badge"}),
            ),
            (
                "aside",
                json!({"id": "copy2", "type": "text", "content": "Other section"}),
            ),
            (
                "unused",
                json!({"id": "unused-copy", "type": "text", "content": "Unrelated"}),
            ),
            (
                "unrelated",
                json!({"id": "unrelated-child", "type": "symbol", "symbolId": "unused"}),
            ),
        ] {
            symbols
                .save(
                    tenant,
                    &manager,
                    SaveSiteSymbolInput {
                        symbol_id: id.into(),
                        locale: locale.into(),
                        name: None,
                        expected_revision: None,
                        content: json!({"id": id, "components": [body]}),
                    },
                )
                .await?;
        }
    }
    let source = service
        .save(
            tenant,
            &manager,
            SavePageStarterInput {
                key: "shared-preview".into(),
                name: "Shared preview".into(),
                category: "custom".into(),
                description: None,
                thumbnail_url: None,
                default_template_key: None,
                expected_revision: None,
                content: json!({"pages": [
                    {"id": "p1", "component": {"id": "root1", "type": "wrapper", "components": [
                        {"id": "a", "type": "symbol", "symbolId": "banner"},
                        {"id": "b", "type": "symbol", "symbolId": "banner"}
                    ]}},
                    {"id": "p2", "component": {"id": "root2", "type": "wrapper", "components": [
                        {"id": "c", "type": "symbol", "symbolId": "aside"}
                    ]}}
                ]}),
            },
        )
        .await?;
    // Simulate missing translations / stale dependencies already in the catalog.
    site_symbol::Entity::delete_many()
        .filter(site_symbol::Column::TenantId.eq(tenant))
        .filter(site_symbol::Column::Locale.eq("fr-CA"))
        .filter(site_symbol::Column::SymbolId.is_in(["badge", "aside", "unused"]))
        .exec(&db)
        .await?;
    let result = service
        .preview_selected(
            tenant,
            &manager,
            &source.key,
            source.revision,
            "fr-CA",
            None,
        )
        .await?;
    assert!(matches!(result, StarterPreview::MissingSections(keys) if keys == ["aside", "badge"]));
    let creator = SecurityContext::from_permissions(
        UserRole::Manager,
        Some(Uuid::new_v4()),
        [Permission::PAGES_READ, Permission::PAGES_CREATE],
    );
    assert!(matches!(
        service
            .preview_selected(
                tenant,
                &creator,
                &source.key,
                source.revision,
                "fr-CA",
                None
            )
            .await,
        Err(PagesError::Forbidden(_))
    ));
    let result = service
        .preview_selected(tenant, &manager, &source.key, source.revision, "fr", None)
        .await?;
    assert!(matches!(result, StarterPreview::Html(html) if html.contains("Ready section")));
    assert_eq!(
        service
            .get(tenant, &manager, &source.key)
            .await?
            .expect("starter remains")
            .revision,
        source.revision,
    );
    Ok(())
}

#[tokio::test]
async fn starter_preview_is_read_only_scoped_and_uses_the_rendered_stylesheet_hash()
-> TestResult<()> {
    use base64::{Engine as _, engine::general_purpose::STANDARD};
    use sha2::{Digest, Sha256};

    let tenant = Uuid::new_v4();
    let db = setup_db(tenant).await?;
    let service = starter_service(db.clone());
    let actor = SecurityContext::system();
    let source = service
        .copy(
            tenant,
            &actor,
            CopyPageStarterInput {
                source_key: "about-company".into(),
                expected_source_revision: None,
                key: "preview-source".into(),
                name: "Preview source".into(),
            },
        )
        .await?;
    let StarterPreview::Html(html) = service
        .preview_selected(tenant, &actor, &source.key, source.revision, "fr-CA", None)
        .await?
    else {
        panic!("built-in prose should not need shared sections");
    };
    let css = fly::document_html_stylesheet(&html).expect("canonical stylesheet");
    let hash = STANDARD.encode(Sha256::digest(css.as_bytes()));
    assert!(html.contains(&format!("default-src 'none'; style-src 'sha256-{hash}'")));
    assert!(html.contains("img-src data:; form-action 'none'; base-uri 'none'"));
    assert!(html.contains("</head><body><div inert>"));
    assert!(html.ends_with("</div></body></html>"));
    let (_, body) = html.split_once("</head><body>").expect("preview body");
    assert!(body.contains("Our Mission"));
    assert!(!body.contains("<script"));
    assert!(fly::document_html_with_style_nonce(&html, "preview-nonce").is_some());
    assert!(matches!(
        service
            .preview_selected(tenant, &actor, &source.key, None, "fr-CA", None)
            .await,
        Err(PagesError::StarterRevisionConflict)
    ));
    assert_eq!(
        service.get(tenant, &actor, &source.key).await?,
        Some(source)
    );
    assert!(
        db.query_one_raw(sea_orm::Statement::from_string(
            sea_orm::DatabaseBackend::Sqlite,
            "SELECT id FROM pages LIMIT 1"
        ))
        .await?
        .is_none()
    );
    Ok(())
}

#[tokio::test]
async fn starter_preview_composes_only_an_explicit_authorized_exact_locale_layout() -> TestResult<()>
{
    use rustok_api::Permission;
    use rustok_core::UserRole;
    use rustok_pages::{PageTemplateService, SaveSiteSymbolInput, SiteSymbolService};

    let tenant = Uuid::new_v4();
    let db = setup_db(tenant).await?;
    let manager = SecurityContext::system();
    let service = starter_service(db.clone());
    let symbols = SiteSymbolService::new(db.clone());
    for (id, text) in [
        ("starter-header", "Candidate Header"),
        ("starter-footer", "Candidate Footer"),
    ] {
        symbols
            .save(
                tenant,
                &manager,
                SaveSiteSymbolInput {
                    symbol_id: id.into(),
                    locale: "fr-CA".into(),
                    name: None,
                    expected_revision: None,
                    content: json!({"id": id, "components": [
                        {"id": format!("{id}-copy"), "type": "text", "content": text}
                    ]}),
                },
            )
            .await?;
    }
    let layout = PageTemplateService::new(db.clone())
        .with_builder_computations_host(Some(&support::builder_host(db.clone())))
        .save(
            tenant,
            &manager,
            "candidate",
            "fr-CA",
            vec!["starter-header".into()],
            vec!["starter-footer".into()],
            None,
        )
        .await?;
    let key = "about-company";
    let StarterPreview::Html(rendered) = service
        .preview_selected(tenant, &manager, key, None, "fr-CA", Some("candidate"))
        .await?
    else {
        panic!("expected preview with complete layout");
    };
    let html = rendered
        .split_once("</head><body>")
        .expect("renderer envelope")
        .1;
    let header = html.find("Candidate Header").expect("candidate header");
    let body = html.find("Our Mission").expect("starter body");
    let footer = html.find("Candidate Footer").expect("candidate footer");
    assert!(header < body && body < footer);
    assert!(matches!(
        service
            .preview_selected(tenant, &manager, key, None, "fr", Some("candidate"))
            .await,
        Err(PagesError::Validation(_))
    ));
    let creator = SecurityContext::from_permissions(
        UserRole::Manager,
        Some(Uuid::new_v4()),
        [Permission::PAGES_READ, Permission::PAGES_CREATE],
    );
    assert!(matches!(
        service
            .preview_selected(tenant, &creator, key, None, "fr-CA", Some("candidate"))
            .await,
        Err(PagesError::Forbidden(_))
    ));
    let StarterPreview::Html(default_html) = service
        .preview_selected(tenant, &creator, key, None, "fr-CA", Some("default"))
        .await?
    else {
        panic!("expected preview with default layout");
    };
    assert!(!default_html.contains("Candidate Header"));
    assert!(default_html.contains("Our Mission"));
    let after = PageTemplateService::new(db.clone())
        .with_builder_computations_host(Some(&support::builder_host(db.clone())))
        .get(tenant, &manager, "candidate", "fr-CA")
        .await?;
    assert_eq!(
        after.expect("layout is unchanged").revision,
        layout.revision
    );
    assert!(
        db.query_one_raw(sea_orm::Statement::from_string(
            sea_orm::DatabaseBackend::Sqlite,
            "SELECT id FROM pages LIMIT 1"
        ))
        .await?
        .is_none()
    );
    Ok(())
}

#[tokio::test]
async fn copies_preserve_the_observed_source_and_never_replace_a_catalog_key() -> TestResult<()> {
    let tenant = Uuid::new_v4();
    let other = Uuid::new_v4();
    let db = setup_db(tenant).await?;
    db.execute_unprepared(&format!("INSERT INTO tenants (id) VALUES ('{other}')"))
        .await?;
    let service = starter_service(db);
    let actor = SecurityContext::system();
    let builtin = service.get(tenant, &actor, "about-company").await?.unwrap();
    let from_builtin = CopyPageStarterInput {
        source_key: builtin.key.clone(),
        expected_source_revision: None,
        key: "team-starter".into(),
        name: "Team starter".into(),
    };
    let copy = service.copy(tenant, &actor, from_builtin.clone()).await?;
    assert_eq!(copy.content, builtin.content);
    assert_eq!(copy.category, builtin.category);
    assert_eq!(copy.description, builtin.description);
    assert_eq!(copy.thumbnail_url, builtin.thumbnail_url);
    assert_eq!(copy.default_template_key, builtin.default_template_key);
    assert!(copy.revision.is_some());
    assert_eq!(
        service.get(tenant, &actor, &builtin.key).await?,
        Some(builtin)
    );
    assert!(
        service
            .copy(tenant, &actor, from_builtin.clone())
            .await
            .is_err()
    );
    assert!(
        service
            .copy(
                tenant,
                &actor,
                CopyPageStarterInput {
                    key: "blank".into(),
                    ..from_builtin
                }
            )
            .await
            .is_err()
    );
    assert_eq!(
        service.get(tenant, &actor, &copy.key).await?,
        Some(copy.clone())
    );

    let from_custom = CopyPageStarterInput {
        source_key: copy.key.clone(),
        expected_source_revision: copy.revision,
        key: "team-variant".into(),
        name: "Team variant".into(),
    };
    let variant = service.copy(tenant, &actor, from_custom.clone()).await?;
    assert_ne!(variant.id, copy.id);
    assert_eq!(variant.content, copy.content);
    assert_eq!(variant.name, "Team variant");
    assert!(
        service
            .copy(other, &actor, from_custom.clone())
            .await
            .is_err()
    );
    assert!(service.get(other, &actor, &variant.key).await?.is_none());

    service
        .update_metadata(
            tenant,
            &actor,
            UpdatePageStarterMetadataInput {
                key: copy.key,
                category: copy.category,
                description: copy.description,
                thumbnail_url: None,
                default_template_key: copy.default_template_key,
                name: "Changed after selection".into(),
                expected_revision: copy.revision.unwrap(),
            },
        )
        .await?;
    assert!(matches!(
        service
            .copy(
                tenant,
                &actor,
                CopyPageStarterInput {
                    key: "stale-variant".into(),
                    ..from_custom
                }
            )
            .await,
        Err(PagesError::StarterRevisionConflict)
    ));
    assert!(
        service
            .get(tenant, &actor, "stale-variant")
            .await?
            .is_none()
    );
    assert_eq!(
        service.get(tenant, &actor, &variant.key).await?,
        Some(variant)
    );
    Ok(())
}

#[tokio::test]
async fn custom_starters_are_tenant_isolated_and_instantiate_into_clean_pages() -> TestResult<()> {
    let tenant_a = Uuid::new_v4();
    let tenant_b = Uuid::new_v4();
    let db = setup_db(tenant_a).await?;
    db.execute_unprepared(&format!("INSERT INTO tenants (id) VALUES ('{tenant_b}')"))
        .await?;

    let event_bus = TransactionalEventBus::new(Arc::new(OutboxTransport::new(db.clone())));
    let page_service = support::page_service(db.clone(), event_bus);
    let starter_service = starter_service(db);
    let actor = SecurityContext::system();

    // 1. Tenant A saves a custom starter
    let custom = starter_service
        .save(
            tenant_a,
            &actor,
            SavePageStarterInput {
                key: "custom-promo".to_string(),
                category: "marketing".to_string(),
                name: "Custom Summer Promo".to_string(),
                description: Some("Tenant-specific promotional blueprint.".to_string()),
                thumbnail_url: None,
                default_template_key: Some("default".to_string()),
                expected_revision: None,
                content: json!({
                    "flyDocumentKind": "starter_preset",
                    "pages": [{
                        "id": "p1",
                        "component": {
                            "id": "root",
                            "type": "wrapper",
                            "components": [
                                { "id": "promo-h1", "type": "heading", "tagName": "h1", "content": "Summer Deal" },
                                { "id": "promo-text", "type": "text", "content": "Limited time offer." }
                            ]
                        }
                    }]
                }),
            },
        )
        .await?;

    assert_eq!(custom.key, "custom-promo");

    // Tenant A sees its custom starter alongside the built-ins.
    let starters_a = starter_service.list(tenant_a, &actor, None).await?;
    assert!(
        starters_a
            .iter()
            .any(|starter| starter.key == "custom-promo")
    );
    assert!(
        starters_a
            .iter()
            .any(|starter| starter.key == "landing-product")
    );

    // Tenant B sees default built-ins (tenant isolation)
    let starters_b = starter_service.list(tenant_b, &actor, None).await?;
    assert!(
        starters_b.iter().all(|s| s.key != "custom-promo"),
        "Tenant B must not see Tenant A's custom starter"
    );

    // 2. Instantiate custom starter into a clean, remapped page document
    let instantiated_json = PageStarterService::instantiate_starter(&custom)?;
    let parsed: serde_json::Value = serde_json::from_str(&instantiated_json)?;

    // Remapped IDs must differ from original
    let comp_ids = parsed["pages"][0]["component"]["components"]
        .as_array()
        .unwrap()
        .iter()
        .map(|c| c["id"].as_str().unwrap().to_string())
        .collect::<Vec<_>>();
    assert!(!comp_ids.contains(&"promo-h1".to_string()));
    assert!(!comp_ids.contains(&"promo-text".to_string()));
    let second: serde_json::Value =
        serde_json::from_str(&PageStarterService::instantiate_starter(&custom)?)?;
    let second_ids = second["pages"][0]["component"]["components"]
        .as_array()
        .unwrap()
        .iter()
        .map(|c| c["id"].as_str().unwrap())
        .collect::<Vec<_>>();
    assert!(
        second_ids
            .iter()
            .all(|id| !comp_ids.iter().any(|first| first.as_str() == *id))
    );

    // 3. Create a real page using the instantiated starter
    let page = page_service
        .create(
            tenant_a,
            actor.clone(),
            CreatePageInput {
                translations: vec![PageTranslationInput {
                    locale: "en".to_string(),
                    title: "Summer Promotion Page".to_string(),
                    slug: Some("summer-promo".to_string()),
                    meta_title: None,
                    meta_description: None,
                }],
                template: Some("default".to_string()),
                body: Some(PageBodyInput {
                    locale: "en".to_string(),
                    document: parsed,
                }),
                channel_slugs: None,
                publish: false,
            },
        )
        .await?;

    assert_eq!(page.template, "default");
    assert!(page.body.is_some());
    let page_body = page.body.unwrap();
    assert!(page_body.content.contains("Summer Deal"));
    assert!(page_body.content.contains("Limited time offer."));

    Ok(())
}

#[tokio::test]
async fn overrides_are_filtered_after_merging_and_invalid_updates_are_rejected() -> TestResult<()> {
    let tenant = Uuid::new_v4();
    let service = starter_service(setup_db(tenant).await?);
    let actor = SecurityContext::system();
    let input = SavePageStarterInput {
        key: "landing-product".into(),
        category: "custom".into(),
        name: "Custom landing".into(),
        description: None,
        thumbnail_url: None,
        default_template_key: Some("default".into()),
        expected_revision: None,
        content: json!({
            "flyDocumentKind": "starter_preset",
            "pages": [{"id": "p", "component": {
                "id": "root", "type": "wrapper", "components": [
                    {"id": "heading", "type": "heading", "content": "Original"}
                ]
            }}]
        }),
    };
    let saved = service.save(tenant, &actor, input.clone()).await?;
    let landing = service.list(tenant, &actor, Some("landing")).await?;
    assert!(!landing.iter().any(|row| row.key == "landing-product"));
    let custom = service.list(tenant, &actor, Some("CUSTOM")).await?;
    assert_eq!(custom.len(), 1);
    assert_eq!(custom[0].name, "Custom landing");
    assert_eq!(
        service
            .get(tenant, &actor, "landing-product")
            .await?
            .unwrap(),
        custom[0]
    );
    assert!(
        service
            .list(tenant, &actor, None)
            .await?
            .iter()
            .any(|row| row.key == "about-company")
    );

    let mut invalid_layout = input.clone();
    invalid_layout.expected_revision = saved.revision;
    invalid_layout.default_template_key = Some("bad layout key".into());
    assert!(service.save(tenant, &actor, invalid_layout).await.is_err());

    let mut invalid = input;
    invalid.expected_revision = saved.revision;
    invalid.name = "Broken replacement".into();
    invalid.content["pages"][0]["component"]["components"] = json!([
        {"id": "duplicate", "type": "text", "content": "one"},
        {"id": "duplicate", "type": "text", "content": "two"}
    ]);
    assert!(service.save(tenant, &actor, invalid).await.is_err());
    assert_eq!(
        service
            .get(tenant, &actor, "landing-product")
            .await?
            .unwrap()
            .name,
        "Custom landing"
    );
    Ok(())
}

#[tokio::test]
async fn starter_writes_and_deletes_are_revision_guarded_and_tenant_scoped() -> TestResult<()> {
    let tenant = Uuid::new_v4();
    let other = Uuid::new_v4();
    let service = starter_service(setup_db(tenant).await?);
    let actor = SecurityContext::system();
    assert!(
        service
            .list(tenant, &SecurityContext::public_read(), None)
            .await
            .is_err()
    );
    assert!(
        service
            .get(tenant, &SecurityContext::public_read(), "landing-product")
            .await
            .is_err()
    );
    let input = SavePageStarterInput {
        key: "landing-product".into(),
        category: "custom".into(),
        name: "Override".into(),
        description: None,
        thumbnail_url: None,
        default_template_key: None,
        content: json!({"flyDocumentKind": "starter_preset", "pages": [{
            "id": "p", "component": {"id": "root", "type": "wrapper", "components": [
                {"id": "title", "type": "heading", "content": "Hello"}
            ]}
        }]}),
        expected_revision: None,
    };
    let created = service.save(tenant, &actor, input.clone()).await?;
    let first = created.revision.unwrap();
    assert!(
        service
            .instantiate_selected(tenant, &actor, &input.key, None, "en")
            .await
            .is_err()
    );
    assert!(
        service
            .instantiate_selected(tenant, &actor, &input.key, Some(first), "en")
            .await
            .is_ok()
    );
    assert!(service.save(tenant, &actor, input.clone()).await.is_err());
    assert!(
        service
            .delete(other, &actor, &input.key, first)
            .await
            .is_err()
    );
    assert!(
        service
            .delete(tenant, &actor, &input.key, Uuid::new_v4())
            .await
            .is_err()
    );

    let mut update = input.clone();
    update.expected_revision = Some(first);
    update.name = "Updated".into();
    let updated = service.save(tenant, &actor, update.clone()).await?;
    let second = updated.revision.unwrap();
    assert_ne!(first, second);
    assert!(
        service
            .instantiate_selected(tenant, &actor, &input.key, Some(first), "en")
            .await
            .is_err()
    );
    assert!(service.save(tenant, &actor, update.clone()).await.is_err());
    assert!(
        service
            .delete(tenant, &actor, &input.key, first)
            .await
            .is_err()
    );
    assert_eq!(
        service.get(tenant, &actor, &input.key).await?.unwrap().name,
        "Updated"
    );
    service.delete(tenant, &actor, &input.key, second).await?;
    let builtin = service.get(tenant, &actor, &input.key).await?.unwrap();
    assert!(builtin.revision.is_none());
    assert_ne!(builtin.name, "Updated");
    assert!(
        service
            .instantiate_selected(tenant, &actor, &input.key, None, "en")
            .await
            .is_ok()
    );

    let recreated = service.save(tenant, &actor, input.clone()).await?;
    assert_ne!(recreated.revision, Some(second));
    assert!(
        service
            .delete(tenant, &actor, &input.key, second)
            .await
            .is_err()
    );
    assert!(service.save(tenant, &actor, update).await.is_err());
    assert_eq!(
        service
            .get(tenant, &actor, &input.key)
            .await?
            .unwrap()
            .revision,
        recreated.revision
    );

    let mut left = input.clone();
    left.expected_revision = recreated.revision;
    left.name = "Left".into();
    let mut right = left.clone();
    right.name = "Right".into();
    let (left_result, right_result) = tokio::join!(
        service.save(tenant, &actor, left),
        service.save(tenant, &actor, right),
    );
    assert_ne!(left_result.is_ok(), right_result.is_ok());
    Ok(())
}

#[tokio::test]
async fn starter_revision_migration_backfills_existing_rows() -> TestResult<()> {
    let db = Database::connect("sqlite::memory:").await?;
    let manager = SchemaManager::new(&db);
    let migrations = PagesModule.migrations();
    let create = migrations
        .iter()
        .find(|migration| migration.name().ends_with("create_page_starters"))
        .unwrap();
    let revision = migrations
        .iter()
        .find(|migration| migration.name().ends_with("add_page_starter_revision"))
        .unwrap();
    create.up(&manager).await?;
    let id = Uuid::new_v4();
    let tenant = Uuid::new_v4();
    // Use the same UUID storage representation as the SeaORM SQLite owner path.
    // Quoted textual UUIDs do not match its bound UUID query on SQLite.
    db.execute_raw(Statement::from_sql_and_values(
        DbBackend::Sqlite,
        "INSERT INTO page_starters (id, tenant_id, starter_key, category, name, content) VALUES (?, ?, 'existing', 'other', 'Existing', '{\"pages\":[]}' )",
        [id.into(), tenant.into()],
    )).await?;
    revision.up(&manager).await?;
    let service = starter_service(db);
    let row = service
        .get(tenant, &SecurityContext::system(), "existing")
        .await?
        .unwrap();
    assert_eq!(row.revision, Some(id));
    Ok(())
}

#[tokio::test]
async fn starter_symbols_use_current_exact_locale_without_disclosing_catalog_to_readers()
-> TestResult<()> {
    use rustok_api::Permission;
    use rustok_core::UserRole;
    use rustok_pages::{SaveSiteSymbolInput, SiteSymbolService};

    let tenant = Uuid::new_v4();
    let db = setup_db(tenant).await?;
    let actor = SecurityContext::system();
    let service = starter_service(db.clone());
    let symbols = SiteSymbolService::new(db.clone());
    let current =
        json!({"id": "cta", "components": [{"id": "copy", "type": "text", "content": "Current"}]});
    let saved_symbol = symbols
        .save(
            tenant,
            &actor,
            SaveSiteSymbolInput {
                expected_revision: None,
                symbol_id: "cta".into(),
                locale: "en".into(),
                name: None,
                content: current.clone(),
            },
        )
        .await?;
    let starter = service.save(tenant, &actor, SavePageStarterInput {
        key: "linked".into(), category: "custom".into(), name: "Linked".into(),
        description: None, thumbnail_url: None, default_template_key: None,
        content: json!({
            "pages": [{"id": "page-1", "component": {"id": "root", "type": "wrapper", "components": [
                {"id": "slot", "type": "symbol", "symbolId": "cta"}
            ]}}],
            "flySymbols": [{"id": "cta", "components": [{"id": "copy", "type": "text", "content": "Stale"}]}],
            "flySymbolsRevision": "stale"
        }), expected_revision: None,
    }).await?;
    let read_only = SecurityContext::from_permissions(
        UserRole::Manager,
        Some(Uuid::new_v4()),
        [Permission::PAGES_READ],
    );
    assert!(
        service
            .instantiate_selected(tenant, &read_only, "linked", starter.revision, "en")
            .await
            .is_err()
    );
    assert!(
        service
            .instantiate_selected(tenant, &actor, "linked", starter.revision, "ru")
            .await
            .is_err()
    );
    let document: serde_json::Value = serde_json::from_str(
        &service
            .instantiate_selected(tenant, &actor, "linked", starter.revision, "en")
            .await?,
    )?;
    assert_eq!(document["flySymbols"][0], current);
    assert_ne!(document["flySymbolsRevision"], "stale");
    assert_eq!(
        document["pages"][0]["component"]["components"][0]["symbolId"],
        "cta"
    );

    let changed =
        json!({"id": "cta", "components": [{"id": "copy", "type": "text", "content": "Changed"}]});
    symbols
        .save(
            tenant,
            &actor,
            SaveSiteSymbolInput {
                expected_revision: Some(saved_symbol.revision),
                symbol_id: "cta".into(),
                locale: "en".into(),
                name: None,
                content: changed.clone(),
            },
        )
        .await?;
    let event_bus = TransactionalEventBus::new(Arc::new(OutboxTransport::new(db.clone())));
    let pages = support::page_service(db, event_bus);
    let create_input = |document| CreatePageInput {
        translations: vec![PageTranslationInput {
            locale: "en".into(),
            title: "Linked".into(),
            slug: Some("linked".into()),
            meta_title: None,
            meta_description: None,
        }],
        template: None,
        body: Some(PageBodyInput {
            locale: "en".into(),
            document,
        }),
        channel_slugs: None,
        publish: false,
    };
    assert!(
        pages
            .create(tenant, actor.clone(), create_input(document))
            .await
            .is_err()
    );
    assert_eq!(
        symbols.list(tenant, &actor, "en").await?[0].content,
        changed
    );
    let fresh: serde_json::Value = serde_json::from_str(
        &service
            .instantiate_selected(tenant, &actor, "linked", starter.revision, "en")
            .await?,
    )?;
    pages
        .create(tenant, actor.clone(), create_input(fresh))
        .await?;
    assert_eq!(
        symbols.list(tenant, &actor, "en").await?[0].content,
        changed
    );
    Ok(())
}

#[tokio::test]
async fn visual_starter_save_preserves_identity_and_metadata_and_checks_locale_and_revision()
-> TestResult<()> {
    use rustok_api::Permission;
    use rustok_core::UserRole;
    use rustok_pages::{SaveSiteSymbolInput, SiteSymbolService};
    let tenant = Uuid::new_v4();
    let db = setup_db(tenant).await?;
    let actor = SecurityContext::system();
    let service = starter_service(db.clone());
    let symbols = SiteSymbolService::new(db.clone());
    let definition = json!({"id": "brand", "components": [
        {"id": "brand-copy", "type": "text", "content": "Current section"}
    ]});
    let symbol = symbols
        .save(
            tenant,
            &actor,
            SaveSiteSymbolInput {
                expected_revision: None,
                symbol_id: "brand".into(),
                locale: "en".into(),
                name: None,
                content: definition.clone(),
            },
        )
        .await?;
    let starter = service.save(tenant, &actor, SavePageStarterInput {
        key: "editable".into(), category: "company".into(), name: "Original".into(),
        description: Some("Keep".into()), thumbnail_url: Some("https://example.com/card.png".into()),
        default_template_key: Some("layout".into()), expected_revision: None,
        content: json!({"pages": [{"id": "stable-page", "component": {"id": "root", "type": "wrapper", "components": [
            {"id": "stable-text", "type": "text", "content": "Original"},
            {"id": "linked", "type": "symbol", "symbolId": "brand"}
        ]}}]}),
    }).await?;
    let observed = starter.revision.unwrap();
    let read_only = SecurityContext::from_permissions(
        UserRole::Manager,
        Some(Uuid::new_v4()),
        [Permission::PAGES_READ],
    );
    assert!(matches!(
        service
            .open_editor(tenant, &read_only, "editable", Some(observed), "en")
            .await,
        Err(PagesError::Forbidden(_))
    ));
    assert!(matches!(
        service
            .open_editor(tenant, &actor, "blank", None, "en")
            .await,
        Err(PagesError::StarterRevisionConflict)
    ));
    let opened = service
        .open_editor(tenant, &actor, "editable", Some(observed), "en")
        .await?;
    assert_eq!(opened.revision, observed);
    let mut edited: serde_json::Value = serde_json::from_str(&opened.content_json)?;
    assert_eq!(edited["flyDocumentKind"], "starter_preset");
    assert_eq!(edited["pages"][0]["id"], "stable-page");
    assert_eq!(edited["flySymbols"][0], definition);
    edited["pages"][0]["component"]["components"][0]["content"] = json!("Edited in Fly");
    edited["flySymbols"][0]["components"][0]["content"] = json!("Do not install this");
    let wrong_locale = service
        .save_editor_document(tenant, &actor, "editable", observed, "ru", edited.clone())
        .await;
    assert!(matches!(wrong_locale, Err(PagesError::Validation(_))));
    let mut layout = edited.clone();
    layout["pages"][0]["component"]["components"][0]["type"] = json!("page_content_slot");
    assert!(matches!(
        service
            .save_editor_document(tenant, &actor, "editable", observed, "en", layout)
            .await,
        Err(PagesError::Validation(_))
    ));
    let revision = service
        .save_editor_document(tenant, &actor, "editable", observed, "en", edited.clone())
        .await?;
    assert_ne!(observed, revision);
    assert!(matches!(
        service
            .open_editor(tenant, &actor, "editable", Some(observed), "en")
            .await,
        Err(PagesError::StarterRevisionConflict)
    ));
    let latest = service
        .open_editor(tenant, &actor, "editable", None, "en")
        .await?;
    assert_eq!(latest.revision, revision);
    let body: serde_json::Value = serde_json::from_str(&latest.content_json)?;
    assert_eq!(
        body["pages"][0]["component"]["components"][0]["content"],
        "Edited in Fly"
    );
    assert!(matches!(
        service
            .open_editor(Uuid::new_v4(), &actor, "editable", None, "en")
            .await,
        Err(PagesError::StarterRevisionConflict)
    ));
    assert!(matches!(
        service
            .open_editor(tenant, &read_only, "editable", None, "en")
            .await,
        Err(PagesError::Forbidden(_))
    ));
    assert!(matches!(
        service
            .save_editor_document(tenant, &actor, "editable", observed, "en", edited)
            .await,
        Err(PagesError::StarterRevisionConflict)
    ));
    let saved = service.get(tenant, &actor, "editable").await?.unwrap();
    assert_eq!(saved.name, starter.name);
    assert_eq!(saved.category, starter.category);
    assert_eq!(saved.description, starter.description);
    assert_eq!(saved.thumbnail_url, starter.thumbnail_url);
    assert_eq!(saved.default_template_key, starter.default_template_key);
    assert_eq!(saved.id, starter.id);
    assert_eq!(
        saved.content["pages"][0]["component"]["components"][0]["id"],
        "stable-text"
    );
    assert_eq!(
        saved.content["pages"][0]["component"]["components"][0]["content"],
        "Edited in Fly"
    );
    assert!(saved.content.get("flySymbols").is_none());
    assert_eq!(
        symbols
            .get(tenant, &actor, "brand", "en")
            .await?
            .unwrap()
            .revision,
        symbol.revision
    );
    Ok(())
}

#[tokio::test]
async fn unlinked_starter_does_not_install_its_embedded_symbol_catalog() -> TestResult<()> {
    let tenant = Uuid::new_v4();
    let service = starter_service(setup_db(tenant).await?);
    let actor = SecurityContext::system();
    let starter = service.save(tenant, &actor, SavePageStarterInput {
        key: "unlinked".into(), category: "custom".into(), name: "Unlinked".into(),
        description: None, thumbnail_url: None, default_template_key: None,
        content: json!({"pages": [{"id": "p", "component": {"id": "root", "type": "wrapper", "components": []}}],
            "flySymbols": [{"id": "old", "components": []}], "flySymbolsRevision": "stale"}),
        expected_revision: None,
    }).await?;
    let document: serde_json::Value = serde_json::from_str(
        &service
            .instantiate_selected(tenant, &actor, "unlinked", starter.revision, "en")
            .await?,
    )?;
    assert!(document.get("flySymbols").is_none());
    assert!(document.get("flySymbolsRevision").is_none());
    Ok(())
}

#[tokio::test]
async fn saved_page_snapshot_is_exact_locale_create_only_and_strips_symbol_authority()
-> TestResult<()> {
    use rustok_api::Permission;
    use rustok_core::UserRole;
    use rustok_pages::services::page_starter::{
        ReplacePageStarterFromPageInput, SavePageStarterFromPageInput,
    };
    let tenant = Uuid::new_v4();
    let other = Uuid::new_v4();
    let db = setup_db(tenant).await?;
    db.execute_unprepared(&format!("INSERT INTO tenants (id) VALUES ('{other}')"))
        .await?;
    let actor = SecurityContext::system();
    let bus = TransactionalEventBus::new(Arc::new(OutboxTransport::new(db.clone())));
    let pages = support::page_service(db.clone(), bus);
    let page = pages.create(tenant, actor.clone(), CreatePageInput {
        translations: vec![PageTranslationInput { locale: "en".into(), title: "Source".into(), slug: Some("source".into()), meta_title: None, meta_description: None }],
        template: Some("default".into()), channel_slugs: None, publish: false,
        body: Some(PageBodyInput { locale: "en".into(), document: json!({
            "pages": [{"id": "p", "component": {"id": "root", "type": "wrapper", "components": [{"id": "text", "type": "text", "content": "Persisted"}]}}],
            "flySymbols": [{"id": "shared", "components": []}]
        }) }),
    }).await?;
    let starters = starter_service(db.clone());
    let input = || SavePageStarterFromPageInput {
        page_id: page.id,
        locale: "en".into(),
        key: "saved-source".into(),
        category: "custom".into(),
        name: "Saved".into(),
        description: None,
    };
    let reader = SecurityContext::from_permissions(
        UserRole::Manager,
        Some(Uuid::new_v4()),
        [Permission::PAGES_READ],
    );
    assert!(
        starters
            .save_from_page(tenant, &reader, input())
            .await
            .is_err()
    );
    assert!(
        starters
            .save_from_page(other, &actor, input())
            .await
            .is_err()
    );
    let mut wrong_locale = input();
    wrong_locale.locale = "ru".into();
    assert!(
        starters
            .save_from_page(tenant, &actor, wrong_locale)
            .await
            .is_err()
    );
    let mut builtin = input();
    builtin.key = "blank".into();
    assert!(
        starters
            .save_from_page(tenant, &actor, builtin)
            .await
            .is_err()
    );
    let result = starters.save_from_page(tenant, &actor, input()).await?;
    assert_eq!(result.source_locale, "en");
    assert_eq!(result.source_state, "current");
    assert!(!result.source_revision.is_empty());
    assert!(result.starter.content.to_string().contains("Persisted"));
    assert!(result.starter.content.get("flySymbols").is_none());
    assert!(result.starter.content.get("flySymbolsRevision").is_none());
    assert!(
        starters
            .save_from_page(tenant, &actor, input())
            .await
            .is_err()
    );

    // A saved draft overlays the current body, with no locale fallback.
    use sea_orm::{ActiveModelTrait, Set};
    let now = chrono::Utc::now().into();
    rustok_pages::entities::page_body_draft::ActiveModel {
        id: Set(Uuid::new_v4()), tenant_id: Set(tenant), page_id: Set(page.id), locale: Set("en".into()),
        content: Set(json!({"pages": [{"id": "p", "component": {"id": "root", "type": "wrapper", "components": [{"id": "text", "type": "text", "content": "Draft"}]}}]}).to_string()),
        format: Set(rustok_page_builder_ports::document::PAGE_BUILDER_DOCUMENT_FORMAT.into()),
        created_at: Set(now), updated_at: Set(now), created_by: Set(None),
    }.insert(&db).await?;
    let mut draft_input = input();
    draft_input.key = "saved-draft".into();
    let draft = starters.save_from_page(tenant, &actor, draft_input).await?;
    assert_eq!(draft.source_state, "draft");
    assert!(draft.starter.content.to_string().contains("Draft"));
    let replacement_target = starters
        .save(
            tenant,
            &actor,
            SavePageStarterInput {
                key: "replacement-target".into(),
                category: "original-category".into(),
                name: "Original name".into(),
                description: Some("Keep this description".into()),
                thumbnail_url: Some("https://example.com/thumbnail.png".into()),
                default_template_key: Some("different-layout".into()),
                content: result.starter.content.clone(),
                expected_revision: None,
            },
        )
        .await?;
    let replacement = ReplacePageStarterFromPageInput {
        page_id: page.id,
        locale: "en".into(),
        key: replacement_target.key.clone(),
        expected_revision: replacement_target.revision.unwrap(),
    };
    assert!(matches!(
        starters
            .replace_from_page(tenant, &reader, replacement.clone())
            .await,
        Err(PagesError::Forbidden(_))
    ));
    assert!(matches!(
        starters
            .replace_from_page(other, &actor, replacement.clone())
            .await,
        Err(PagesError::StarterRevisionConflict)
    ));
    assert!(matches!(
        starters
            .replace_from_page(
                tenant,
                &actor,
                ReplacePageStarterFromPageInput {
                    key: "blank".into(),
                    ..replacement.clone()
                }
            )
            .await,
        Err(PagesError::StarterRevisionConflict)
    ));
    assert!(matches!(
        starters
            .replace_from_page(
                tenant,
                &actor,
                ReplacePageStarterFromPageInput {
                    locale: "ru".into(),
                    ..replacement.clone()
                }
            )
            .await,
        Err(PagesError::Validation(_))
    ));
    let unchanged = starters
        .get(tenant, &actor, &replacement_target.key)
        .await?
        .unwrap();
    assert_eq!(unchanged, replacement_target);
    let revised = starters
        .replace_from_page(tenant, &actor, replacement.clone())
        .await?;
    assert_eq!(revised.source_locale, "en");
    assert_eq!(revised.source_state, "draft");
    assert_eq!(revised.source_revision, draft.source_revision);
    assert_eq!(revised.starter.content, draft.starter.content);
    assert_ne!(revised.starter.revision, replacement_target.revision);
    assert_eq!(
        revised.starter,
        rustok_pages::PageStarterRecord {
            content: draft.starter.content,
            revision: revised.starter.revision,
            ..replacement_target
        }
    );
    assert!(matches!(
        starters
            .replace_from_page(tenant, &actor, replacement)
            .await,
        Err(PagesError::StarterRevisionConflict)
    ));
    assert_eq!(
        starters.get(tenant, &actor, &revised.starter.key).await?,
        Some(revised.starter)
    );
    Ok(())
}

#[tokio::test]
async fn metadata_updates_are_cas_guarded_and_preserve_document_and_thumbnail() -> TestResult<()> {
    use rustok_api::Permission;
    use rustok_core::UserRole;
    use rustok_pages::services::page_starter::UpdatePageStarterMetadataInput;
    let tenant = Uuid::new_v4();
    let other = Uuid::new_v4();
    let service = starter_service(setup_db(tenant).await?);
    let actor = SecurityContext::system();
    let created = service.save(tenant, &actor, SavePageStarterInput {
        key: "landing-product".into(), category: "custom".into(), name: "Original".into(),
        description: Some("Old".into()), thumbnail_url: Some("https://example.com/image.png".into()),
        default_template_key: Some("default".into()), expected_revision: None,
        content: json!({"pages": [{"id": "p", "component": {"id": "root", "type": "wrapper", "components": []}}]}),
    }).await?;
    let revision = created.revision.unwrap();
    let input = UpdatePageStarterMetadataInput {
        key: created.key.clone(),
        category: "news".into(),
        name: "Updated".into(),
        description: Some("New description".into()),
        thumbnail_url: None,
        default_template_key: "new-layout".into(),
        expected_revision: revision,
    };
    let reader = SecurityContext::from_permissions(
        UserRole::Manager,
        Some(Uuid::new_v4()),
        [Permission::PAGES_READ],
    );
    assert!(
        service
            .update_metadata(tenant, &reader, input.clone())
            .await
            .is_err()
    );
    assert!(
        service
            .update_metadata(other, &actor, input.clone())
            .await
            .is_err()
    );
    let mut invalid = input.clone();
    invalid.default_template_key = "invalid layout".into();
    assert!(
        service
            .update_metadata(tenant, &actor, invalid)
            .await
            .is_err()
    );
    let mut builtin = input.clone();
    builtin.key = "blank".into();
    assert!(
        service
            .update_metadata(tenant, &actor, builtin)
            .await
            .is_err()
    );
    let new_revision = service
        .update_metadata(tenant, &actor, input.clone())
        .await?;
    assert_ne!(new_revision, revision);
    assert!(
        service
            .update_metadata(tenant, &actor, input.clone())
            .await
            .is_err()
    );
    assert!(
        service
            .delete(tenant, &actor, &input.key, revision)
            .await
            .is_err()
    );
    let updated = service.get(tenant, &actor, &input.key).await?.unwrap();
    assert_eq!(updated.name, "Updated");
    assert_eq!(updated.category, "news");
    assert_eq!(updated.default_template_key, "new-layout");
    assert_eq!(updated.description.as_deref(), Some("New description"));
    assert_eq!(updated.thumbnail_url, created.thumbnail_url);
    assert_eq!(updated.content, created.content);
    assert_eq!(updated.revision, Some(new_revision));
    let mut cover = input.clone();
    cover.expected_revision = new_revision;
    for invalid in [
        "/static/old.svg",
        "https://localhost/image.png",
        "https://name:secret@example.com/x",
        "javascript:void(0)",
    ] {
        cover.thumbnail_url = Some(Some(invalid.into()));
        assert!(matches!(
            service.update_metadata(tenant, &actor, cover.clone()).await,
            Err(PagesError::Validation(_))
        ));
    }
    cover.thumbnail_url = Some(Some(" https://cdn.example.com/new.png ".into()));
    let covered_revision = service
        .update_metadata(tenant, &actor, cover.clone())
        .await?;
    let covered = service.get(tenant, &actor, &input.key).await?.unwrap();
    assert_eq!(
        covered.thumbnail_url.as_deref(),
        Some("https://cdn.example.com/new.png")
    );
    assert_eq!(covered.content, created.content);
    cover.thumbnail_url = Some(None);
    assert!(matches!(
        service.update_metadata(tenant, &actor, cover.clone()).await,
        Err(PagesError::StarterRevisionConflict)
    ));
    cover.expected_revision = covered_revision;
    let new_revision = service.update_metadata(tenant, &actor, cover).await?;
    let cleared = service.get(tenant, &actor, &input.key).await?.unwrap();
    assert_eq!(cleared.thumbnail_url, None);
    assert_eq!(cleared.content, created.content);
    let mut left = input.clone();
    left.expected_revision = new_revision;
    left.name = "Left".into();
    let mut right = left.clone();
    right.name = "Right".into();
    let (a, b) = tokio::join!(
        service.update_metadata(tenant, &actor, left),
        service.update_metadata(tenant, &actor, right)
    );
    assert_ne!(a.is_ok(), b.is_ok());
    Ok(())
}

#[tokio::test]
async fn create_checks_the_layout_for_every_translation_and_rejects_unknown_labels()
-> TestResult<()> {
    use rustok_api::Permission;
    use rustok_core::UserRole;
    use rustok_pages::PageTemplateService;

    let tenant = Uuid::new_v4();
    let other = Uuid::new_v4();
    let db = setup_db(tenant).await?;
    db.execute_unprepared(&format!("INSERT INTO tenants (id) VALUES ('{other}')"))
        .await?;
    let pages = support::page_service(
        db.clone(),
        TransactionalEventBus::new(Arc::new(OutboxTransport::new(db.clone()))),
    );
    let catalog = PageTemplateService::new(db.clone())
        .with_builder_computations_host(Some(&support::builder_host(db.clone())));
    let actor = SecurityContext::system();
    let creator = SecurityContext::from_permissions(
        UserRole::Manager,
        Some(Uuid::new_v4()),
        [Permission::PAGES_CREATE],
    );
    let input = |key: &str, locale: &str, slug: &str| CreatePageInput {
        translations: vec![PageTranslationInput {
            locale: locale.into(),
            title: slug.into(),
            slug: Some(slug.into()),
            meta_title: None,
            meta_description: None,
        }],
        template: Some(key.into()),
        body: None,
        channel_slugs: None,
        publish: false,
    };
    let saved_layout = catalog
        .save(tenant, &actor, "site", "en", vec![], vec![], None)
        .await?;
    assert!(
        pages
            .create(other, actor.clone(), input("site", "en", "other"))
            .await
            .is_err()
    );
    assert!(
        pages
            .create(tenant, actor.clone(), input("site", "ru", "wrong-locale"))
            .await
            .is_err()
    );
    assert!(
        pages
            .create(tenant, creator, input("site", "en", "forbidden"))
            .await
            .is_err()
    );
    assert!(
        pages
            .create(tenant, actor.clone(), input("missing", "en", "missing"))
            .await
            .is_err()
    );
    let mut multiple = input("site", "en", "multiple");
    multiple.translations.push(PageTranslationInput {
        locale: "ru".into(),
        title: "Other".into(),
        slug: Some("other".into()),
        meta_title: None,
        meta_description: None,
    });
    assert!(
        pages
            .create(tenant, actor.clone(), multiple.clone())
            .await
            .is_err()
    );
    pages
        .create(tenant, actor.clone(), input("site", "en", "selected"))
        .await?;
    assert!(
        catalog
            .delete(tenant, &actor, "site", "en", saved_layout.revision)
            .await
            .is_err()
    );
    pages
        .create(
            tenant,
            actor.clone(),
            input("default", "en", "default-page"),
        )
        .await?;
    assert!(
        pages
            .create(tenant, actor.clone(), input("legacy-label", "en", "legacy"))
            .await
            .is_err()
    );
    catalog
        .save(tenant, &actor, "site", "ru", vec![], vec![], None)
        .await?;
    let multiple = pages.create(tenant, actor.clone(), multiple).await?;
    assert_eq!(multiple.template, "site");
    assert_eq!(multiple.available_locales, ["en", "ru"]);
    let copied = pages
        .duplicate_page(tenant, actor.clone(), multiple.id)
        .await?;
    assert_eq!(copied.template, "site");
    assert_eq!(copied.available_locales, ["en", "ru"]);
    let unused_layout = catalog
        .save(tenant, &actor, "deleted", "en", vec![], vec![], None)
        .await?;
    catalog
        .delete(tenant, &actor, "deleted", "en", unused_layout.revision)
        .await?;
    assert!(
        pages
            .create(tenant, actor, input("deleted", "en", "after-delete"))
            .await
            .is_err()
    );
    Ok(())
}

#[tokio::test]
async fn metadata_assignment_requires_the_layout_in_every_locale_and_does_not_replace_translations()
-> TestResult<()> {
    use rustok_api::Permission;
    use rustok_core::UserRole;
    use rustok_pages::{PageTemplateService, PatchPageMetadataInput};

    let tenant = Uuid::new_v4();
    let db = setup_db(tenant).await?;
    let pages = support::page_service(
        db.clone(),
        TransactionalEventBus::new(Arc::new(OutboxTransport::new(db.clone()))),
    );
    let layouts = PageTemplateService::new(db.clone())
        .with_builder_computations_host(Some(&support::builder_host(db)));
    let system = SecurityContext::system();
    let translation = |locale: &str, slug: &str| PageTranslationInput {
        locale: locale.into(),
        title: slug.into(),
        slug: Some(slug.into()),
        meta_title: None,
        meta_description: None,
    };
    let page = pages
        .create(
            tenant,
            system.clone(),
            CreatePageInput {
                translations: vec![translation("en", "en-page"), translation("fr", "fr-page")],
                template: None,
                channel_slugs: None,
                publish: false,
                body: None,
            },
        )
        .await?;
    let patch = |version, key: Option<&str>, translations| PatchPageMetadataInput {
        expected_version: version,
        translations,
        template: key.map(str::to_owned),
        channel_slugs: None,
    };
    let en = layouts
        .save(tenant, &system, "site", "en", vec![], vec![], None)
        .await?;
    let assign = || {
        patch(
            page.version,
            Some("site"),
            Some(vec![translation("en", "new-en-page")]),
        )
    };
    assert!(
        matches!(pages.patch_metadata(tenant, system.clone(), page.id, assign()).await,
        Err(PagesError::Validation(message)) if message.contains("locale `fr`"))
    );
    let original = pages.get(tenant, system.clone(), page.id).await?;
    assert_eq!(original.version, page.version);
    assert_eq!(original.template, "default");
    assert_eq!(
        original.translation.unwrap().slug.as_deref(),
        Some("en-page")
    );
    let fr = layouts
        .save(tenant, &system, "site", "fr", vec![], vec![], None)
        .await?;
    let editor = SecurityContext::from_permissions(
        UserRole::Manager,
        Some(Uuid::new_v4()),
        [Permission::PAGES_UPDATE],
    );
    assert!(matches!(
        pages
            .patch_metadata(tenant, editor, page.id, assign())
            .await,
        Err(PagesError::Forbidden(_))
    ));
    let assigned = pages
        .patch_metadata(tenant, system.clone(), page.id, assign())
        .await?;
    assert_eq!(assigned.template, "site");
    assert!(
        assigned
            .available_locales
            .iter()
            .any(|locale| locale == "fr")
    );

    let add_translation = || {
        patch(
            assigned.version,
            None,
            Some(vec![translation("de-DE", "de-page")]),
        )
    };
    assert!(
        matches!(pages.patch_metadata(tenant, system.clone(), page.id, add_translation()).await,
        Err(PagesError::Validation(message)) if message.contains("de-DE"))
    );
    layouts
        .save(tenant, &system, "site", "de", vec![], vec![], None)
        .await?;
    assert!(
        pages
            .patch_metadata(tenant, system.clone(), page.id, add_translation())
            .await
            .is_err()
    );
    layouts
        .save(tenant, &system, "site", "de-DE", vec![], vec![], None)
        .await?;
    let translated = pages
        .patch_metadata(tenant, system.clone(), page.id, add_translation())
        .await?;
    assert!(
        translated
            .available_locales
            .iter()
            .any(|locale| locale == "de-DE")
    );
    assert!(
        layouts
            .delete(tenant, &system, "site", "en", en.revision)
            .await
            .is_err()
    );
    assert!(
        layouts
            .delete(tenant, &system, "site", "fr", fr.revision)
            .await
            .is_err()
    );
    let reset = pages
        .patch_metadata(
            tenant,
            system.clone(),
            page.id,
            patch(translated.version, Some("default"), None),
        )
        .await?;
    assert_eq!(reset.template, "default");
    layouts
        .delete(tenant, &system, "site", "en", en.revision)
        .await?;
    Ok(())
}

#[tokio::test]
async fn layout_create_and_same_locale_delete_do_not_both_commit() -> TestResult<()> {
    use rustok_pages::PageTemplateService;
    use rustok_pages::entities::{page, page_template};
    use sea_orm::{ColumnTrait, EntityTrait, QueryFilter};

    let tenant = Uuid::new_v4();
    let db = setup_db_with_connections(tenant, 2).await?;
    let actor = SecurityContext::system();
    let pages = support::page_service(
        db.clone(),
        TransactionalEventBus::new(Arc::new(OutboxTransport::new(db.clone()))),
    );
    let catalog = PageTemplateService::new(db.clone())
        .with_builder_computations_host(Some(&support::builder_host(db.clone())));
    for index in 0..10 {
        let key = format!("race-{index}");
        let slug = format!("page-{index}");
        let layout = catalog
            .save(tenant, &actor, &key, "en", vec![], vec![], None)
            .await?;
        let input = CreatePageInput {
            translations: vec![PageTranslationInput {
                locale: "en".into(),
                title: slug.clone(),
                slug: Some(slug),
                meta_title: None,
                meta_description: None,
            }],
            template: Some(key.clone()),
            body: None,
            channel_slugs: None,
            publish: false,
        };
        // Either writer may fail on SQLite contention. Check the committed state,
        // not just the return value (a post-commit response read could also fail).
        let (created, deleted) = tokio::join!(
            pages.create(tenant, actor.clone(), input),
            catalog.delete(tenant, &actor, &key, "en", layout.revision),
        );
        assert!(!(created.is_ok() && deleted.is_ok()));
        let page_exists = page::Entity::find()
            .filter(page::Column::TenantId.eq(tenant))
            .filter(page::Column::Template.eq(&key))
            .one(&db)
            .await?
            .is_some();
        let template_exists = page_template::Entity::find_by_id((tenant, "en".to_string(), key))
            .one(&db)
            .await?
            .is_some();
        assert!(!page_exists || template_exists);
    }
    Ok(())
}

#[tokio::test]
async fn recovered_starter_is_create_only_and_never_uses_an_embedded_catalog() -> TestResult<()> {
    use rustok_pages::services::page_starter::RecoverPageStarterInput;

    let tenant = Uuid::new_v4();
    let service = starter_service(setup_db(tenant).await?);
    let actor = SecurityContext::system();
    let content = json!({
        "flyDocumentKind": "starter_preset",
        "pages": [{"id": "home", "component": {"id": "root", "type": "wrapper"}}],
        "flySymbols": [{"id": "untrusted", "components": []}],
        "flySymbolsRevision": "untrusted"
    });
    let input = |key: &str, content_json: String| RecoverPageStarterInput {
        key: key.into(),
        name: "Recovered".into(),
        category: "custom".into(),
        locale: "en".into(),
        content_json,
    };
    let recovered = service
        .recover_editor_draft(tenant, &actor, input("recovered", content.to_string()))
        .await?;
    assert_eq!(recovered.default_template_key, "default");
    assert_eq!(recovered.content["pages"], content["pages"]);
    assert!(recovered.content.get("flySymbols").is_none());
    assert!(recovered.content.get("flySymbolsRevision").is_none());
    assert!(matches!(
        service
            .recover_editor_draft(tenant, &actor, input("recovered", content.to_string()))
            .await,
        Err(PagesError::StarterRevisionConflict)
    ));
    assert_eq!(
        service
            .get(tenant, &actor, "recovered")
            .await?
            .unwrap()
            .revision,
        recovered.revision
    );
    let mut unresolved = content.clone();
    unresolved["pages"][0]["component"]["components"] =
        json!([{"id": "linked", "type": "symbol", "symbolId": "untrusted"}]);
    for (key, body) in [
        ("blank", content.to_string()),
        ("missing-section", unresolved.to_string()),
        ("too-large", " ".repeat(1024 * 1024 + 1)),
    ] {
        assert!(matches!(
            service
                .recover_editor_draft(tenant, &actor, input(key, body))
                .await,
            Err(PagesError::Validation(_))
        ));
    }
    assert!(
        service
            .get(tenant, &actor, "missing-section")
            .await?
            .is_none()
    );
    Ok(())
}

#[tokio::test]
async fn raw_starter_writes_cannot_replace_a_usable_blueprint_with_an_invalid_one() -> TestResult<()>
{
    let tenant = Uuid::new_v4();
    let service = starter_service(setup_db(tenant).await?);
    let actor = SecurityContext::system();
    let page = json!({"id": "p", "component": {"id": "root", "type": "wrapper"}});
    let valid = json!({"pages": [page.clone()]});
    let input = |content, expected_revision| SavePageStarterInput {
        key: "editable".into(),
        name: "Original".into(),
        category: "custom".into(),
        description: None,
        thumbnail_url: None,
        default_template_key: None,
        expected_revision,
        content,
    };
    let saved = service
        .save(tenant, &actor, input(valid.clone(), None))
        .await?;

    for invalid in [
        json!({"flyDocumentKind": "starter_preset", "pages": [
            page.clone(),
            {"id": "p2", "component": {"id": "root2", "type": "wrapper", "components": [
                {"id": "slot", "type": "page_content_slot"}
            ]}}
        ]}),
        json!({"flyDocumentKind": "page", "pages": [
            {"id": "p", "component": {"id": "root", "type": "wrapper", "components":
                {"type": "default", "components": [{"id": "slot", "type": "page_content_slot"}]}
            }}
        ]}),
        json!({"flyDocumentKind": "layout_template", "pages": [page.clone()]}),
        json!({"flyDocumentKind": "section_symbol", "pages": [page.clone()]}),
        json!({"flyDocumentKind": "other", "pages": [page.clone()]}),
        json!({"flyDocumentKind": null, "pages": [page.clone()]}),
        json!({"pages": []}),
        json!({"pages": [{"id": "p"}]}),
        json!({"pages": [page, {"id": "p", "component": {"id": "second", "type": "wrapper"}}]}),
    ] {
        assert!(matches!(
            service
                .save(tenant, &actor, input(invalid.clone(), saved.revision))
                .await,
            Err(PagesError::Validation(_))
        ));
        let mut legacy_row = saved.clone();
        legacy_row.content = invalid;
        assert!(matches!(
            PageStarterService::instantiate_starter(&legacy_row),
            Err(PagesError::Validation(_))
        ));
    }
    let unchanged = service.get(tenant, &actor, "editable").await?.unwrap();
    assert_eq!(unchanged.content, valid);
    assert_eq!(unchanged.revision, saved.revision);
    Ok(())
}

#[tokio::test]
async fn raw_and_copied_starters_keep_references_not_catalog_snapshots() -> TestResult<()> {
    use rustok_pages::entities::page_starter;
    use sea_orm::{ColumnTrait, EntityTrait, QueryFilter, sea_query::Expr};

    let tenant = Uuid::new_v4();
    let db = setup_db(tenant).await?;
    let service = starter_service(db.clone());
    let actor = SecurityContext::system();
    let body = json!({
        "pages": [{"id": "p", "component": {"id": "root", "type": "wrapper", "components": [
            {"id": "link", "type": "symbol", "symbolId": "brand"}
        ]}}]
    });
    let mut legacy = body.clone();
    legacy["flySymbols"] = json!([{"id": "brand", "components": []}]);
    legacy["flySymbolsRevision"] = json!("old");
    let input = |expected_revision| SavePageStarterInput {
        key: "source".into(),
        name: "Source".into(),
        category: "custom".into(),
        description: None,
        thumbnail_url: None,
        default_template_key: None,
        expected_revision,
        content: legacy.clone(),
    };
    let saved = service.save(tenant, &actor, input(None)).await?;
    let updated = service.save(tenant, &actor, input(saved.revision)).await?;
    let stored = page_starter::Entity::find_by_id(saved.id)
        .one(&db)
        .await?
        .unwrap();
    assert_eq!(saved.content, body);
    assert_eq!(updated.content, body);
    assert_eq!(stored.content, body);

    // Recreate a historical row written before the catalog stopped storing projections.
    let result = page_starter::Entity::update_many()
        .col_expr(page_starter::Column::Content, Expr::value(legacy.clone()))
        .filter(page_starter::Column::Id.eq(saved.id))
        .exec(&db)
        .await?;
    assert_eq!(result.rows_affected, 1);
    let read = service.get(tenant, &actor, "source").await?.unwrap();
    assert_eq!(read.content, body);
    assert_eq!(read.revision, updated.revision);
    let copy = service
        .copy(
            tenant,
            &actor,
            CopyPageStarterInput {
                source_key: "source".into(),
                expected_source_revision: updated.revision,
                key: "copy".into(),
                name: "Copy".into(),
            },
        )
        .await?;
    assert_eq!(copy.content, body);
    let copied = page_starter::Entity::find_by_id(copy.id)
        .one(&db)
        .await?
        .unwrap();
    assert_eq!(copied.content, body);
    assert_eq!(
        page_starter::Entity::find_by_id(saved.id)
            .one(&db)
            .await?
            .unwrap()
            .content,
        legacy
    );

    // Raw clones of even a historical model cannot carry a second catalog.
    let mut old_record = read;
    old_record.content = legacy;
    let doc: serde_json::Value =
        serde_json::from_str(&PageStarterService::instantiate_starter(&old_record)?)?;
    assert!(doc.get("flySymbols").is_none());
    assert!(doc.get("flySymbolsRevision").is_none());
    assert_eq!(
        doc["pages"][0]["component"]["components"][0]["symbolId"],
        "brand"
    );
    Ok(())
}

#[tokio::test]
async fn recovery_preview_renders_only_the_requested_page_and_creates_no_records() -> TestResult<()>
{
    use rustok_api::Permission;
    use rustok_core::UserRole;
    use rustok_pages::entities::{page, page_starter};
    use sea_orm::{EntityTrait, PaginatorTrait};

    let tenant = Uuid::new_v4();
    let db = setup_db(tenant).await?;
    let service = starter_service(db.clone());
    let actor = SecurityContext::system();
    let body = json!({
        "flyDocumentKind": "starter_preset",
        "pages": [
            {"id": "intro", "component": {"id": "root-intro", "type": "wrapper", "components": [
                {"id": "intro-text", "type": "text", "content": "Recovery first page"}
            ]}},
            {"id": "more", "component": {"id": "root-more", "type": "wrapper", "components": [
                {"id": "more-text", "type": "text", "content": "Another recovery page"}
            ]}}
        ]
    })
    .to_string();
    type Renderer =
        std::sync::Arc<dyn rustok_page_builder_ports::render::PageBuilderDocumentRenderingPort>;
    type StaticEngine =
        std::sync::Arc<dyn rustok_page_builder_ports::static_landing::PageBuilderStaticLandingPort>;
    let host = support::builder_host(db.clone());
    assert!(host.shared_get::<Renderer>().is_some());
    assert!(host.shared_get::<StaticEngine>().is_some());
    let no_renderer = host.clone().with_shared_value::<Option<Renderer>>(None);
    let no_engine = host.with_shared_value::<Option<StaticEngine>>(None);
    let missing_renderer = PageStarterService::new(db.clone())
        .with_builder_computations_host(Some(&no_renderer))
        .preview_recovery_draft(tenant, &actor, "en", &body, 0)
        .await
        .unwrap_err();
    assert!(
        matches!(missing_renderer, rustok_pages::PagesError::Rich(ref rich)
        if rich.error_code.as_deref() == Some(rustok_pages::error::PAGE_BUILDER_RENDERER_UNAVAILABLE))
    );
    let missing_engine = PageStarterService::new(db.clone())
        .with_builder_computations_host(Some(&no_engine))
        .preview_recovery_draft(tenant, &actor, "en", &body, 0)
        .await
        .unwrap_err();
    assert!(
        matches!(missing_engine, rustok_pages::PagesError::Rich(ref rich)
        if rich.error_code.as_deref() == Some(rustok_pages::error::PAGE_BUILDER_STATIC_ENGINE_UNAVAILABLE))
    );
    let first = service
        .preview_recovery_draft(tenant, &actor, "en", &body, 0)
        .await?;
    assert_eq!((first.page_index, first.page_count), (0, 2));
    assert!(first.html.contains("Recovery first page"));
    assert!(!first.html.contains("Another recovery page"));
    assert!(first.html.contains("form-action 'none'"));
    assert!(first.html.contains("<div inert>"));
    let second = service
        .preview_recovery_draft(tenant, &actor, "en", &body, 1)
        .await?;
    assert_eq!((second.page_index, second.page_count), (1, 2));
    assert!(second.html.contains("Another recovery page"));
    assert!(!second.html.contains("Recovery first page"));
    assert!(second.html.contains("form-action 'none'"));
    assert!(matches!(
        service.preview_recovery_draft(tenant, &actor, "en", &body, 2).await,
        Err(PagesError::Validation(message)) if message.contains("out of range")
    ));
    let reader = SecurityContext::from_permissions(
        UserRole::Manager,
        Some(Uuid::new_v4()),
        [Permission::PAGES_READ],
    );
    assert!(matches!(
        service
            .preview_recovery_draft(tenant, &reader, "en", &body, 1)
            .await,
        Err(PagesError::Forbidden(_))
    ));
    assert!(matches!(
        service
            .preview_recovery_draft(tenant, &actor, "en", "{}", 0)
            .await,
        Err(PagesError::Validation(_))
    ));
    assert_eq!(page_starter::Entity::find().count(&db).await?, 0);
    assert_eq!(page::Entity::find().count(&db).await?, 0);
    Ok(())
}
