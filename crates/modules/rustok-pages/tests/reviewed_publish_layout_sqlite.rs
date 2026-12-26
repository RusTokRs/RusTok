//! Verification of reviewed publish layout template composition into immutable artifacts.
mod support;

use std::error::Error;
use std::sync::Arc;

use chrono::Utc;
use rustok_channel::ChannelModule;
use rustok_core::{MigrationSource, SecurityContext};
use rustok_outbox::{OutboxTransport, SysEventsMigration, TransactionalEventBus};
use rustok_page_builder_ports::PageBuilderReviewedPublishRuntime;
use rustok_pages::PagesModule;
use rustok_pages::dto::{
    CreatePageInput, PageBodyInput, PageBodyRevisionInput, PageTranslationInput, PublishPageInput,
    ReviewedPagePublishRuntimeInput,
};
use rustok_pages::entities::{page_static_landing_artifact, site_symbol};
use rustok_pages::services::PageTemplateService;
use sea_orm::{
    ActiveModelTrait, ColumnTrait, ConnectOptions, ConnectionTrait, Database, DatabaseConnection,
    DbBackend, EntityTrait, QueryFilter, Set, Statement,
};
use sea_orm_migration::{MigrationTrait, SchemaManager};
use serde_json::json;
use uuid::Uuid;

type TestResult<T> = Result<T, Box<dyn Error + Send + Sync>>;

async fn setup_db(tenant_id: Uuid) -> TestResult<DatabaseConnection> {
    let database_url = format!(
        "sqlite:file:pages_reviewed_publish_layout_{}?mode=memory&cache=shared",
        Uuid::new_v4()
    );
    let mut options = ConnectOptions::new(database_url);
    options
        .max_connections(1)
        .min_connections(1)
        .sqlx_logging(false);
    let db = Database::connect(options).await?;

    db.execute_raw(Statement::from_string(
        DbBackend::Sqlite,
        "CREATE TABLE tenants (id TEXT PRIMARY KEY NOT NULL)".to_string(),
    ))
    .await?;
    db.execute_raw(Statement::from_sql_and_values(
        DbBackend::Sqlite,
        "INSERT INTO tenants (id) VALUES (?)",
        [tenant_id.into()],
    ))
    .await?;
    db.execute_raw(Statement::from_string(
        DbBackend::Sqlite,
        "CREATE TABLE tenant_modules (allowed BOOLEAN NOT NULL DEFAULT TRUE, \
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
    .await?;
    db.execute_unprepared(
        "CREATE VIEW IF NOT EXISTS tenant_identity_keys AS SELECT id FROM tenants",
    )
    .await?;

    // Channel's OAuth binding migrations inspect the Auth-owned tenant key.
    db.execute_unprepared(
        "CREATE TABLE oauth_apps (
            id TEXT PRIMARY KEY NOT NULL,
            tenant_id TEXT NOT NULL REFERENCES tenants(id) ON DELETE CASCADE,
            UNIQUE (tenant_id, id)
        )",
    )
    .await?;

    let manager = SchemaManager::new(&db);
    SysEventsMigration.up(&manager).await?;
    for migration in ChannelModule.migrations() {
        migration.up(&manager).await?;
    }
    for migration in PagesModule.migrations() {
        migration.up(&manager).await?;
    }
    Ok(db)
}

async fn insert_site_symbol(
    db: &DatabaseConnection,
    tenant_id: Uuid,
    locale: &str,
    symbol_id: &str,
    text: &str,
) -> TestResult<()> {
    let now = Utc::now();
    site_symbol::ActiveModel {
        tenant_id: Set(tenant_id),
        locale: Set(locale.into()),
        symbol_id: Set(symbol_id.into()),
        name: Set(Some(symbol_id.into())),
        content: Set(json!({
            "id": symbol_id,
            "components": [
                {
                    "id": format!("{symbol_id}-content"),
                    "type": "text",
                    "content": text
                }
            ]
        })),
        created_at: Set(now.into()),
        updated_at: Set(now.into()),
    }
    .insert(db)
    .await?;
    Ok(())
}

fn valid_fly_project_json(content_text: &str) -> serde_json::Value {
    json!({
        "pages": [
            {
                "id": "landing-page",
                "flyPageMeta": {
                    "title": "Layout Test Page",
                    "description": "Verification of layout template publish composition",
                    "slug": "about-rustok"
                },
                "component": {
                    "id": "root-wrapper",
                    "type": "wrapper",
                    "components": [
                        {
                            "id": "body-heading",
                            "type": "heading",
                            "tagName": "h1",
                            "content": content_text
                        }
                    ]
                }
            }
        ]
    })
}

#[tokio::test]
async fn publish_reviewed_composes_page_template_layout_into_published_artifact() -> TestResult<()>
{
    let tenant_id = Uuid::new_v4();
    let db = setup_db(tenant_id).await?;
    let event_bus = TransactionalEventBus::new(Arc::new(OutboxTransport::new(db.clone())));
    let service = support::page_service(db.clone(), event_bus);
    let template_service = PageTemplateService::new(db.clone())
        .with_builder_computations_host(Some(&support::builder_host(db.clone())));
    let actor = SecurityContext::system();

    // 1. Create site symbols: header and footer
    insert_site_symbol(
        &db,
        tenant_id,
        "en",
        "site-header",
        "Global Header Navigation",
    )
    .await?;
    insert_site_symbol(
        &db,
        tenant_id,
        "en",
        "site-footer",
        "Global Footer Copyright",
    )
    .await?;

    // 2. Create a page template "main-layout" for "en" referencing the symbols
    template_service
        .save(
            tenant_id,
            &actor,
            "main-layout",
            "en",
            vec!["site-header".to_string()],
            vec!["site-footer".to_string()],
            None,
        )
        .await?;

    // 3. Create a page referencing template "main-layout"
    let page = service
        .create(
            tenant_id,
            actor.clone(),
            CreatePageInput {
                translations: vec![PageTranslationInput {
                    locale: "en".to_string(),
                    title: "About RusToK".to_string(),
                    slug: Some("about-rustok".to_string()),
                    meta_title: None,
                    meta_description: None,
                }],
                template: Some("main-layout".to_string()),
                body: Some(PageBodyInput {
                    locale: "en".to_string(),
                    document: valid_fly_project_json("Unique Main Body Content"),
                }),
                channel_slugs: None,
                publish: false,
            },
        )
        .await?;

    // The persisted body has no explicit symbol node; the assigned layout is the dependency.
    let affected = service
        .site_symbol_usage_pages(tenant_id, actor.clone(), "en", "site-header")
        .await?;
    assert_eq!(affected.len(), 1);
    assert_eq!(affected[0].id, page.id);
    assert_eq!(affected[0].title.as_deref(), Some("About RusToK"));
    assert_eq!(
        service
            .site_symbol_usage(tenant_id, actor.clone(), "en", "site-footer")
            .await?,
        vec![page.id],
    );

    // An exact-locale catalog can contain the same symbol and layout, but a page
    // without a saved Fly body in that locale must not appear in its report.
    insert_site_symbol(&db, tenant_id, "fr", "site-header", "En-tête").await?;
    template_service
        .save(
            tenant_id,
            &actor,
            "main-layout",
            "fr",
            vec!["site-header".into()],
            vec![],
            None,
        )
        .await?;
    assert!(
        service
            .site_symbol_usage_pages(tenant_id, actor.clone(), "fr", "site-header")
            .await?
            .is_empty()
    );

    let body_response = page
        .body
        .as_ref()
        .ok_or_else(|| std::io::Error::other("page is missing its body"))?;
    let body_revision = body_response.updated_at.clone();

    // 4. Publish reviewed
    let reviewed = PageBuilderReviewedPublishRuntime::new(
        "layout-composition-test",
        json!({ "surface": "storefront", "channel": "web" }),
    )?;

    let publish_result = service
        .publish_reviewed(
            tenant_id,
            actor.clone(),
            page.id,
            PublishPageInput {
                expected_version: page.version,
                expected_body_revisions: vec![PageBodyRevisionInput {
                    locale: "en".to_string(),
                    revision: body_revision,
                }],
                idempotency_key: "layout-publish-key-v1".to_string(),
                runtime: ReviewedPagePublishRuntimeInput {
                    format: reviewed.format.clone(),
                    scenario_id: reviewed.scenario_id.clone(),
                    context: reviewed.context.clone(),
                    review_hash: reviewed.review_hash.clone(),
                },
            },
        )
        .await?;

    assert_eq!(publish_result.page_id, page.id);
    assert!(!publish_result.replayed);

    // 5. Inspect the generated static landing artifact
    let artifact = page_static_landing_artifact::Entity::find()
        .filter(page_static_landing_artifact::Column::TenantId.eq(tenant_id))
        .filter(page_static_landing_artifact::Column::PageId.eq(page.id))
        .filter(page_static_landing_artifact::Column::Locale.eq("en"))
        .one(&db)
        .await?
        .ok_or_else(|| std::io::Error::other("published static artifact is missing"))?;

    let html = artifact.document_html;
    // Verify that Header, Body, and Footer are present in the compiled document HTML
    assert!(
        html.contains("Global Header Navigation"),
        "HTML should contain layout header symbol content. Got: {html}"
    );
    assert!(
        html.contains("Unique Main Body Content"),
        "HTML should contain page body content. Got: {html}"
    );
    assert!(
        html.contains("Global Footer Copyright"),
        "HTML should contain layout footer symbol content. Got: {html}"
    );

    // Verify ordering: Header before Body, Body before Footer
    let header_idx = html.find("Global Header Navigation").unwrap();
    let body_idx = html.find("Unique Main Body Content").unwrap();
    let footer_idx = html.find("Global Footer Copyright").unwrap();
    assert!(
        header_idx < body_idx,
        "Header must appear before Body in rendered document"
    );
    assert!(
        body_idx < footer_idx,
        "Body must appear before Footer in rendered document"
    );

    // 6. Idempotent publish replay returns replayed receipt
    let replayed = service
        .publish_reviewed(
            tenant_id,
            actor,
            page.id,
            PublishPageInput {
                expected_version: page.version,
                expected_body_revisions: vec![PageBodyRevisionInput {
                    locale: "en".to_string(),
                    revision: body_response.updated_at.clone(),
                }],
                idempotency_key: "layout-publish-key-v1".to_string(),
                runtime: ReviewedPagePublishRuntimeInput {
                    format: reviewed.format,
                    scenario_id: reviewed.scenario_id,
                    context: reviewed.context,
                    review_hash: reviewed.review_hash,
                },
            },
        )
        .await?;
    assert!(replayed.replayed);

    Ok(())
}

#[tokio::test]
async fn publish_reviewed_fails_closed_when_template_is_missing() -> TestResult<()> {
    let tenant_id = Uuid::new_v4();
    let db = setup_db(tenant_id).await?;
    let event_bus = TransactionalEventBus::new(Arc::new(OutboxTransport::new(db.clone())));
    let service = support::page_service(db.clone(), event_bus);
    let actor = SecurityContext::system();

    // Simulate an existing page created before layout validation became mandatory.
    let page = service
        .create(
            tenant_id,
            actor.clone(),
            CreatePageInput {
                translations: vec![PageTranslationInput {
                    locale: "en".to_string(),
                    title: "Missing Template Page".to_string(),
                    slug: Some("missing-template-page".to_string()),
                    meta_title: None,
                    meta_description: None,
                }],
                template: Some("default".to_string()),
                body: Some(PageBodyInput {
                    locale: "en".to_string(),
                    document: valid_fly_project_json("Orphan Page Content"),
                }),
                channel_slugs: None,
                publish: false,
            },
        )
        .await?;

    let mut legacy: rustok_pages::entities::page::ActiveModel =
        rustok_pages::entities::page::Entity::find_by_id(page.id)
            .one(&db)
            .await?
            .unwrap()
            .into();
    legacy.template = Set("non-existent-layout".into());
    legacy.update(&db).await?;
    assert!(
        service
            .duplicate_page(tenant_id, actor.clone(), page.id)
            .await
            .is_err()
    );

    let body_response = page.body.as_ref().unwrap();
    let reviewed = PageBuilderReviewedPublishRuntime::new(
        "missing-layout-test",
        json!({ "surface": "storefront", "channel": "web" }),
    )?;

    let result = service
        .publish_reviewed(
            tenant_id,
            actor,
            page.id,
            PublishPageInput {
                expected_version: page.version,
                expected_body_revisions: vec![PageBodyRevisionInput {
                    locale: "en".to_string(),
                    revision: body_response.updated_at.clone(),
                }],
                idempotency_key: "missing-template-publish-key".to_string(),
                runtime: ReviewedPagePublishRuntimeInput {
                    format: reviewed.format,
                    scenario_id: reviewed.scenario_id,
                    context: reviewed.context,
                    review_hash: reviewed.review_hash,
                },
            },
        )
        .await;

    assert!(
        result.is_err(),
        "Publishing with missing template must fail"
    );
    let err_msg = result.unwrap_err().to_string();
    assert!(
        err_msg.contains("Page template `non-existent-layout` is not defined for locale `en`"),
        "Expected missing template error, got: {err_msg}"
    );

    Ok(())
}

#[tokio::test]
async fn save_document_strips_layout_nodes_before_persistence() -> TestResult<()> {
    let tenant_id = Uuid::new_v4();
    let db = setup_db(tenant_id).await?;
    let event_bus = TransactionalEventBus::new(Arc::new(OutboxTransport::new(db.clone())));
    let service = support::page_service(db.clone(), event_bus);
    let actor = SecurityContext::system();

    PageTemplateService::new(db.clone())
        .with_builder_computations_host(Some(&support::builder_host(db.clone())))
        .save(tenant_id, &actor, "site", "en", vec![], vec![], None)
        .await?;

    let page = service
        .create(
            tenant_id,
            actor.clone(),
            CreatePageInput {
                template: Some("site".to_string()),
                translations: vec![PageTranslationInput {
                    locale: "en".to_string(),
                    title: "Test Page".to_string(),
                    slug: Some("test-page".to_string()),
                    meta_title: None,
                    meta_description: None,
                }],
                body: Some(PageBodyInput {
                    locale: "en".to_string(),
                    document: json!({
                        "pages": [{
                            "id": "p1",
                            "component": {
                                "id": "root",
                                "type": "wrapper",
                                "components": [
                                    { "id": "b1", "type": "heading", "tagName": "h1", "content": "Original Heading" }
                                ]
                            }
                        }]
                    }),
                }),
                channel_slugs: None,
                publish: false,
            },
        )
        .await?;

    let body_response = page.body.as_ref().unwrap();

    // Client sends back a document that includes composed layout slots
    let composed_content = json!({
        "pages": [{
            "id": "p1",
            "component": {
                "id": "root",
                "type": "wrapper",
                "components": [
                    {
                        "id": "layout-header-1",
                        "type": "symbol",
                        "tagName": "header",
                        "attributes": {
                            "data-fly-layout-slot": "header",
                            "data-fly-locked": "true"
                        },
                        "components": [
                            { "id": "header-text", "type": "text", "content": "Header Symbol" }
                        ]
                    },
                    { "id": "b1", "type": "heading", "tagName": "h1", "content": "Updated Heading" },
                    {
                        "id": "layout-footer-1",
                        "type": "symbol",
                        "tagName": "footer",
                        "attributes": {
                            "data-fly-layout-slot": "footer",
                            "data-fly-locked": "true"
                        },
                        "components": [
                            { "id": "footer-text", "type": "text", "content": "Footer Symbol" }
                        ]
                    }
                ]
            }
        }]
    });

    let saved = service
        .save_document(
            tenant_id,
            actor.clone(),
            page.id,
            rustok_pages::dto::SavePageDocumentInput {
                body: PageBodyInput {
                    locale: "en".to_string(),
                    document: composed_content,
                },
                expected_revision: body_response.updated_at.clone(),
            },
        )
        .await?;

    let saved_body = saved.body.as_ref().unwrap();
    assert!(
        !saved_body.content.contains("data-fly-layout-slot"),
        "Persisted body must not contain layout slot attributes"
    );
    assert!(
        !saved_body.content.contains("layout-header-1"),
        "Persisted body must strip header slot node"
    );
    assert!(
        !saved_body.content.contains("layout-footer-1"),
        "Persisted body must strip footer slot node"
    );
    assert!(
        saved_body.content.contains("Updated Heading"),
        "Persisted body must retain authored page components"
    );

    let doc: serde_json::Value = serde_json::from_str(&saved_body.content)?;
    let components = doc["pages"][0]["component"]["components"]
        .as_array()
        .unwrap();
    assert_eq!(
        components.len(),
        1,
        "Only the 1 page body component must remain"
    );
    assert_eq!(components[0]["id"], "b1");

    Ok(())
}

#[tokio::test]
async fn reviewed_publish_selects_native_scenario_evaluator_and_replays_after_withdrawal()
-> TestResult<()> {
    use rustok_api::HostRuntimeContext;
    use rustok_core::ModuleRegistry;
    use rustok_page_builder::{PageBuilderModule, capture_runtime_scenario_baseline};
    use rustok_page_builder_ports::scenario::{
        PageBuilderRuntimeScenarioReleasePort, RuntimeContextScenario,
    };
    use rustok_pages::PageBuilderScenarioBaselineService;
    use rustok_pages::entities::page_publish_operation;
    use rustok_pages::error::{PAGE_BUILDER_SCENARIO_EVALUATOR_UNAVAILABLE, PagesError};

    type Selected = Arc<dyn PageBuilderRuntimeScenarioReleasePort>;
    let tenant_id = Uuid::new_v4();
    let db = setup_db(tenant_id).await?;
    let events = TransactionalEventBus::new(Arc::new(OutboxTransport::new(db.clone())));
    let unbound = support::page_service(db.clone(), events.clone());
    let actor = SecurityContext::system();
    let project = valid_fly_project_json("Reviewed scenario artifact");
    let page = unbound
        .create(
            tenant_id,
            actor.clone(),
            CreatePageInput {
                translations: vec![PageTranslationInput {
                    locale: "en".into(),
                    title: "Scenario release".into(),
                    slug: Some("scenario-release".into()),
                    meta_title: None,
                    meta_description: None,
                }],
                template: Some("default".into()),
                body: Some(PageBodyInput {
                    locale: "en".into(),
                    document: project.clone(),
                }),
                channel_slugs: None,
                publish: false,
            },
        )
        .await?;
    let baseline_service = PageBuilderScenarioBaselineService::new(db.clone());
    assert!(
        baseline_service
            .evaluate_candidate(tenant_id, page.id, project.clone())
            .await?
            .is_none()
    );
    let context = json!({"surface": "storefront"});
    let document = fly::GrapesJsCodec::decode_value(project.clone())?;
    let baseline = capture_runtime_scenario_baseline(
        "selected-baseline",
        &document,
        &fly::PageSelection::First,
        &fly::RenderPolicy::default(),
        &[RuntimeContextScenario::new(
            "selected-scenario",
            "Selected",
            context.clone(),
        )],
    );
    // Baseline journal storage is owner-local and does not need the evaluator.
    baseline_service
        .save(tenant_id, actor.clone(), page.id, baseline.clone())
        .await?;
    let reviewed = PageBuilderReviewedPublishRuntime::new("selected-scenario", context)?;
    let input = PublishPageInput {
        expected_version: page.version,
        expected_body_revisions: vec![PageBodyRevisionInput {
            locale: "en".into(),
            revision: page.body.as_ref().unwrap().updated_at.clone(),
        }],
        idempotency_key: "selected-scenario-publish".into(),
        runtime: ReviewedPagePublishRuntimeInput {
            format: reviewed.format,
            scenario_id: reviewed.scenario_id,
            context: reviewed.context,
            review_hash: reviewed.review_hash,
        },
    };
    let assert_unavailable = |error: PagesError| match error {
        PagesError::Rich(rich) => assert_eq!(
            rich.error_code.as_deref(),
            Some(PAGE_BUILDER_SCENARIO_EVALUATOR_UNAVAILABLE)
        ),
        other => panic!("expected evaluator unavailable, got {other}"),
    };
    // Absence must not masquerade as an allowed release.
    assert_unavailable(
        baseline_service
            .evaluate_candidate(tenant_id, page.id, project.clone())
            .await
            .unwrap_err(),
    );
    assert_unavailable(
        unbound
            .publish_reviewed(tenant_id, actor.clone(), page.id, input.clone())
            .await
            .unwrap_err(),
    );

    // The actual registered module supplies its native evaluator via neutral host composition.
    let extensions = ModuleRegistry::new()
        .register(PageBuilderModule::new())
        .build_runtime_extensions()?;
    let host = extensions.apply_to_host_runtime(HostRuntimeContext::new(db.clone()));
    assert!(host.shared_get::<Selected>().is_some());
    let withdrawn = host.clone().with_shared_value::<Option<Selected>>(None);
    let withheld = support::page_service(db.clone(), events.clone())
        .with_scenario_release_host(Some(&withdrawn));
    assert_unavailable(
        withheld
            .publish_reviewed(tenant_id, actor.clone(), page.id, input.clone())
            .await
            .unwrap_err(),
    );
    assert!(
        page_publish_operation::Entity::find()
            .filter(page_publish_operation::Column::PageId.eq(page.id))
            .all(&db)
            .await?
            .is_empty()
    );
    assert!(
        page_static_landing_artifact::Entity::find()
            .filter(page_static_landing_artifact::Column::PageId.eq(page.id))
            .all(&db)
            .await?
            .is_empty()
    );

    let evaluation = PageBuilderScenarioBaselineService::new(db.clone())
        .with_scenario_release_host(Some(&host))
        .evaluate_candidate(tenant_id, page.id, project)
        .await?
        .expect("promoted baseline");
    assert!(evaluation.allowed);
    let selected =
        support::page_service(db.clone(), events).with_scenario_release_host(Some(&host));
    let published = selected
        .publish_reviewed(tenant_id, actor.clone(), page.id, input.clone())
        .await?;
    assert!(!published.replayed);
    let replay = withheld
        .publish_reviewed(tenant_id, actor, page.id, input)
        .await?;
    assert!(replay.replayed);
    assert_eq!(replay.operation_id, published.operation_id);
    let artifacts = page_static_landing_artifact::Entity::find()
        .filter(page_static_landing_artifact::Column::PageId.eq(page.id))
        .all(&db)
        .await?;
    assert_eq!(artifacts.len(), 1);
    assert!(
        artifacts[0]
            .document_html
            .contains("Reviewed scenario artifact")
    );
    Ok(())
}

#[tokio::test]
async fn owner_manifest_rejects_both_aggregate_mismatches_and_rolls_back_every_write()
-> TestResult<()> {
    use rustok_pages::entities::{
        page, page_body, page_publish_operation, page_publish_operation_artifact,
        page_publish_rebuild_source, page_published_landing_artifact,
    };
    use sea_orm::PaginatorTrait;

    let tenant_id = Uuid::new_v4();
    let db = setup_db(tenant_id).await?;
    let event_bus = TransactionalEventBus::new(Arc::new(OutboxTransport::new(db.clone())));
    let service = support::page_service(db.clone(), event_bus.clone());
    let actor = SecurityContext::system();
    let draft = service
        .create(
            tenant_id,
            actor.clone(),
            CreatePageInput {
                translations: vec![PageTranslationInput {
                    locale: "en".into(),
                    title: "Atomic manifest".into(),
                    slug: Some("atomic-manifest".into()),
                    meta_title: None,
                    meta_description: None,
                }],
                template: Some("default".into()),
                body: Some(PageBodyInput {
                    locale: "en".into(),
                    document: valid_fly_project_json("Original manifest source"),
                }),
                channel_slugs: None,
                publish: false,
            },
        )
        .await?;
    let body = page_body::Entity::find()
        .filter(page_body::Column::PageId.eq(draft.id))
        .one(&db)
        .await?
        .expect("original source body");
    let original_content = body.content.clone();
    let reviewed = PageBuilderReviewedPublishRuntime::new("atomic-manifest", json!({}))?;
    let input = PublishPageInput {
        expected_version: draft.version,
        expected_body_revisions: vec![PageBodyRevisionInput {
            locale: "en".into(),
            revision: draft.body.as_ref().unwrap().updated_at.clone(),
        }],
        idempotency_key: "atomic-manifest-receipt".into(),
        runtime: ReviewedPagePublishRuntimeInput {
            format: reviewed.format,
            scenario_id: reviewed.scenario_id,
            context: reviewed.context,
            review_hash: reviewed.review_hash,
        },
    };
    // Fixture-only triggers in the disposable SQLite database perturb the exact
    // bound artifact or source AFTER the owner stages and binds it but BEFORE
    // receipt persistence. The actual locked manifest participant must reject
    // both aggregate mismatches and roll back every publication write.
    let artifact_sql = format!(
        "CREATE TRIGGER manifest_fault AFTER INSERT ON page_published_landing_artifacts BEGIN UPDATE page_static_landing_artifacts SET artifact_hash = '{}' WHERE id = NEW.artifact_id; END",
        "f".repeat(64),
    );
    let changed_source = valid_fly_project_json("Changed retained source")
        .to_string()
        .replace('\'', "''");
    let source_sql = format!(
        "CREATE TRIGGER manifest_fault AFTER INSERT ON page_published_landing_artifacts BEGIN UPDATE page_bodies SET content = '{}' WHERE id = NEW.page_body_id; END",
        changed_source,
    );
    let events_before = rustok_outbox::SysEvents::find().count(&db).await?;
    type StaticEngine =
        Arc<dyn rustok_page_builder_ports::static_landing::PageBuilderStaticLandingPort>;
    let withheld_host =
        support::builder_host(db.clone()).with_shared_value::<Option<StaticEngine>>(None);
    let withheld = service
        .clone()
        .with_builder_computations_host(Some(&withheld_host));
    let unavailable = withheld
        .publish_reviewed(tenant_id, actor.clone(), draft.id, input.clone())
        .await
        .unwrap_err();
    assert!(
        matches!(unavailable, rustok_pages::PagesError::Rich(ref rich)
        if rich.error_code.as_deref() == Some(rustok_pages::error::PAGE_BUILDER_STATIC_ENGINE_UNAVAILABLE))
    );
    assert_eq!(page_publish_operation::Entity::find().count(&db).await?, 0);
    assert_eq!(
        page_static_landing_artifact::Entity::find()
            .count(&db)
            .await?,
        0
    );
    assert_eq!(
        rustok_outbox::SysEvents::find().count(&db).await?,
        events_before
    );
    for (sql, expected) in [
        (artifact_sql, "artifact_set_hash"),
        (source_sql, "sanitized_set_hash"),
    ] {
        db.execute_unprepared(&sql).await?;
        let failure = service
            .publish_reviewed(tenant_id, actor.clone(), draft.id, input.clone())
            .await
            .unwrap_err();
        assert!(
            matches!(failure, rustok_pages::PagesError::PublishOperationIntegrity(ref detail) if detail.contains(expected)),
            "unexpected owner failure: {failure}"
        );
        db.execute_unprepared("DROP TRIGGER manifest_fault").await?;
        assert_eq!(page_publish_operation::Entity::find().count(&db).await?, 0);
        assert_eq!(
            page_publish_operation_artifact::Entity::find()
                .count(&db)
                .await?,
            0
        );
        assert_eq!(
            page_publish_rebuild_source::Entity::find()
                .count(&db)
                .await?,
            0
        );
        assert_eq!(
            page_published_landing_artifact::Entity::find()
                .count(&db)
                .await?,
            0
        );
        assert_eq!(
            page_static_landing_artifact::Entity::find()
                .count(&db)
                .await?,
            0
        );
        assert_eq!(
            rustok_outbox::SysEvents::find().count(&db).await?,
            events_before
        );
        let persisted = page::Entity::find_by_id(draft.id).one(&db).await?.unwrap();
        assert_eq!(persisted.version, draft.version);
        assert_eq!(persisted.status, "draft");
        let persisted_body = page_body::Entity::find_by_id(body.id)
            .one(&db)
            .await?
            .unwrap();
        assert_eq!(persisted_body.content, original_content);
    }
    let published = service
        .publish_reviewed(tenant_id, actor.clone(), draft.id, input.clone())
        .await?;
    assert!(!published.replayed);
    assert_eq!(page_publish_operation::Entity::find().count(&db).await?, 1);
    assert_eq!(
        page_publish_operation_artifact::Entity::find()
            .count(&db)
            .await?,
        1
    );
    assert_eq!(
        page_publish_rebuild_source::Entity::find()
            .count(&db)
            .await?,
        1
    );
    let receipt = page_publish_operation::Entity::find_by_id(published.operation_id)
        .one(&db)
        .await?
        .unwrap();
    let mut raw: page_publish_operation::ActiveModel = receipt.into();
    raw.id = Set(Uuid::new_v4());
    raw.idempotency_key = Set("raw-receipt".into());
    assert!(
        raw.insert(&db)
            .await
            .unwrap_err()
            .to_string()
            .contains("owner reviewed publish transaction")
    );
    assert_eq!(page_publish_operation::Entity::find().count(&db).await?, 1);

    // A completed receipt remains replayable without any native computation.
    let replay = withheld
        .publish_reviewed(tenant_id, actor, draft.id, input)
        .await?;
    assert!(replay.replayed);
    assert_eq!(replay.operation_id, published.operation_id);
    Ok(())
}
