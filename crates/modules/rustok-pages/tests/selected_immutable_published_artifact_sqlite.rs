mod support;

use std::error::Error;
use std::sync::Arc;

use chrono::{Duration as ChronoDuration, Utc};
use rustok_api::{HostRuntimeContext, PortContext, PortError};
use rustok_channel::ChannelModule;
use rustok_channel_ports::{
    ChannelHomepageAssignment, ChannelHomepageReadPort, ChannelHomepageSelection,
    ChannelHomepageSlot,
};
use rustok_core::{MigrationSource, SecurityContext};
use rustok_outbox::{OutboxTransport, SysEventsMigration, TransactionalEventBus};
use rustok_page_builder_ports::PageBuilderReviewedPublishRuntime;
use rustok_page_builder_ports::forum_workspace_slot::ForumWorkspaceSlot;
use rustok_pages::PagesModule;
use rustok_pages::dto::{
    CreatePageInput, PageBodyInput, PageBodyRevisionInput, PageTranslationInput, PublishPageInput,
    ReviewedPagePublishRuntimeInput, SavePageDocumentInput,
};
use rustok_pages::entities::{
    page_body, page_published_landing_artifact, page_static_landing_artifact,
};
use rustok_pages::services::{PageBuilderArtifactService, PageService, StorefrontSection};
use sea_orm::{
    ActiveModelTrait, ColumnTrait, ConnectOptions, ConnectionTrait, Database, DatabaseConnection,
    DbBackend, EntityTrait, QueryFilter, Set, Statement,
};
use sea_orm_migration::{MigrationTrait, SchemaManager};
use serde_json::json;
use uuid::Uuid;

type TestResult<T> = Result<T, Box<dyn Error + Send + Sync>>;

#[derive(Clone)]
struct PublishedFixture {
    page_id: Uuid,
    body_id: Uuid,
    artifact_id: Uuid,
    artifact_hash: String,
    document_html: String,
}

#[tokio::test]
async fn storefront_reads_selected_immutable_artifact_after_persisted_draft_mutation()
-> TestResult<()> {
    let tenant_id = Uuid::new_v4();
    let db = setup_db(tenant_id).await?;
    let event_bus = TransactionalEventBus::new(Arc::new(OutboxTransport::new(db.clone())));
    let fixture = create_reviewed_published_page(&db, event_bus, tenant_id).await?;
    let artifacts = PageBuilderArtifactService::new(db.clone());

    let exact_before = artifacts
        .load_public_bound_artifact_with_fallback(
            tenant_id,
            fixture.page_id,
            "en",
            None,
            Some("web"),
        )
        .await?
        .ok_or_else(|| std::io::Error::other("published artifact is missing before draft edit"))?;
    let fallback_before = artifacts
        .load_public_bound_artifact_with_fallback(
            tenant_id,
            fixture.page_id,
            "fr",
            Some("en"),
            Some("web"),
        )
        .await?
        .ok_or_else(|| std::io::Error::other("published fallback artifact is missing"))?;

    assert_eq!(exact_before.artifact_hash, fixture.artifact_hash);
    assert_eq!(exact_before.document_html, fixture.document_html);
    assert_eq!(fallback_before.artifact_hash, fixture.artifact_hash);
    assert_eq!(fallback_before.locale, "en");
    assert!(
        exact_before
            .document_html
            .contains("Published immutable artifact")
    );
    assert!(!exact_before.document_html.contains("Draft-only mutation"));

    persist_new_draft_body(&db, tenant_id, &fixture).await?;

    let persisted_body = page_body::Entity::find_by_id(fixture.body_id)
        .filter(page_body::Column::TenantId.eq(tenant_id))
        .one(&db)
        .await?
        .ok_or_else(|| std::io::Error::other("mutated page body disappeared"))?;
    assert!(persisted_body.content.contains("Draft-only mutation"));

    let binding = page_published_landing_artifact::Entity::find_by_id(fixture.body_id)
        .filter(page_published_landing_artifact::Column::TenantId.eq(tenant_id))
        .filter(page_published_landing_artifact::Column::PageId.eq(fixture.page_id))
        .filter(page_published_landing_artifact::Column::Locale.eq("en"))
        .one(&db)
        .await?
        .ok_or_else(|| std::io::Error::other("published artifact binding disappeared"))?;
    assert_eq!(binding.artifact_id, fixture.artifact_id);

    let exact_after = artifacts
        .load_public_bound_artifact_with_fallback(
            tenant_id,
            fixture.page_id,
            "en",
            None,
            Some("web"),
        )
        .await?
        .ok_or_else(|| std::io::Error::other("published artifact is missing after draft edit"))?;
    let fallback_after = artifacts
        .load_public_bound_artifact_with_fallback(
            tenant_id,
            fixture.page_id,
            "fr",
            Some("en"),
            Some("web"),
        )
        .await?
        .ok_or_else(|| std::io::Error::other("published fallback disappeared after draft edit"))?;

    assert_eq!(exact_after.artifact_hash, exact_before.artifact_hash);
    assert_eq!(exact_after.document_html, exact_before.document_html);
    assert_eq!(fallback_after.artifact_hash, fallback_before.artifact_hash);
    assert_eq!(fallback_after.document_html, fallback_before.document_html);
    assert!(
        exact_after
            .document_html
            .contains("Published immutable artifact")
    );
    assert!(!exact_after.document_html.contains("Draft-only mutation"));
    assert!(!fallback_after.document_html.contains("Draft-only mutation"));

    Ok(())
}

struct FixedForumAssignment {
    tenant_id: Uuid,
    page_id: Uuid,
    channel_id: Uuid,
}

#[async_trait::async_trait]
impl ChannelHomepageReadPort for FixedForumAssignment {
    async fn read_homepage(
        &self,
        context: PortContext,
        selected: Option<&ChannelHomepageSelection>,
        slot: ChannelHomepageSlot,
    ) -> Result<ChannelHomepageAssignment, PortError> {
        assert_eq!(context.tenant_id, self.tenant_id.to_string());
        assert_eq!(selected.map(|channel| channel.id), Some(self.channel_id));
        assert!(matches!(
            slot,
            ChannelHomepageSlot::Forum
                | ChannelHomepageSlot::ForumCategory
                | ChannelHomepageSlot::ForumTopic
                | ChannelHomepageSlot::Blog
        ));
        Ok(ChannelHomepageAssignment::Assigned {
            page_id: self.page_id,
            allow_locale_fallback: true,
        })
    }
}

#[tokio::test]
async fn forum_assignment_revalidates_republished_artifact_without_changing_binding()
-> TestResult<()> {
    let tenant_id = Uuid::new_v4();
    let db = setup_db(tenant_id).await?;
    let event_bus = TransactionalEventBus::new(Arc::new(OutboxTransport::new(db.clone())));
    let fixture = create_reviewed_published_page(&db, event_bus.clone(), tenant_id).await?;
    let selection = ChannelHomepageSelection {
        id: Uuid::new_v4(),
        slug: "web".into(),
        web_domain: None,
    };
    let owner: Arc<dyn ChannelHomepageReadPort> = Arc::new(FixedForumAssignment {
        tenant_id,
        page_id: fixture.page_id,
        channel_id: selection.id,
    });
    let reader = Arc::new(rustok_modules::DatabaseStaticModuleSettingsReader::new(
        db.clone(),
    ));
    let host = HostRuntimeContext::new(db.clone())
        .with_shared_value(owner)
        .with_shared_value(rustok_api::SharedStaticModuleSettingsReader(reader.clone()))
        .with_shared_value(rustok_api::SharedStaticModuleSettingsTransactionReader(
            reader,
        ));
    let builder_host = support::builder_host(db.clone());
    let service = PageService::new(db, event_bus).with_homepage_channel_host(Some(&host));
    // Storefront reads keep the Channel-only host; only the explicit republish
    // fixture receives the selected native static computation.
    let publisher = service
        .clone()
        .with_builder_computations_host(Some(&builder_host));

    // Decoration-only layouts are valid on every Forum surface.
    let original = service
        .storefront_section_home(
            tenant_id,
            StorefrontSection::ForumCategory,
            "en",
            "en",
            Some(&selection),
        )
        .await?
        .expect("original category decoration");
    assert_eq!(original.artifact_hash, fixture.artifact_hash);

    for (slot, allowed, denied) in [
        (
            ForumWorkspaceSlot::Replies,
            StorefrontSection::ForumTopic,
            StorefrontSection::ForumCategory,
        ),
        (
            ForumWorkspaceSlot::Topics,
            StorefrontSection::ForumCategory,
            StorefrontSection::ForumTopic,
        ),
    ] {
        let system = SecurityContext::system();
        let page = service
            .get(tenant_id, system.clone(), fixture.page_id)
            .await?;
        let body = page.body.expect("current working body");
        let mut project: serde_json::Value = serde_json::from_str(&body.content)?;
        let mut node = json!(slot.component());
        node["id"] = json!(format!("forum-{}", slot.marker()));
        // Preserve the authored H1: this tests route compatibility of an
        // otherwise publishable layout, not the independent landing SEO gate.
        let heading = project["pages"][0]["component"]["components"][0].clone();
        assert_eq!(heading["tagName"], "h1");
        project["pages"][0]["component"]["components"] = json!([heading, node]);
        let saved = service
            .save_document(
                tenant_id,
                system.clone(),
                fixture.page_id,
                SavePageDocumentInput {
                    expected_revision: body.updated_at,
                    body: PageBodyInput {
                        locale: "en".into(),
                        document: project,
                    },
                },
            )
            .await?;
        // Saving the draft must not change the previous public layout.
        if slot == ForumWorkspaceSlot::Replies {
            assert_eq!(
                service
                    .storefront_section_home(tenant_id, denied, "en", "en", Some(&selection),)
                    .await?
                    .expect("draft is not public")
                    .artifact_hash,
                original.artifact_hash
            );
        }
        let reviewed = PageBuilderReviewedPublishRuntime::new(
            "selected-immutable-artifact",
            json!({ "surface": "storefront", "channel": "web" }),
        )?;
        publisher
            .publish_reviewed(
                tenant_id,
                system,
                fixture.page_id,
                PublishPageInput {
                    expected_version: saved.version,
                    expected_body_revisions: vec![PageBodyRevisionInput {
                        locale: "en".into(),
                        revision: saved.body.expect("saved working body").updated_at,
                    }],
                    idempotency_key: format!("forum-republish-{}", slot.marker()),
                    runtime: ReviewedPagePublishRuntimeInput {
                        format: reviewed.format,
                        scenario_id: reviewed.scenario_id,
                        context: reviewed.context,
                        review_hash: reviewed.review_hash,
                    },
                },
            )
            .await?;

        for locale in ["en", "fr"] {
            let landing = service
                .storefront_section_home(tenant_id, allowed, locale, "en", Some(&selection))
                .await?
                .expect("compatible released layout");
            assert_eq!(landing.page_id, fixture.page_id);
            assert_eq!(landing.locale, "en");
            assert_ne!(landing.artifact_hash, original.artifact_hash);
            assert!(landing.body_html.contains(slot.marker()));
            assert!(
                service
                    .storefront_section_home(tenant_id, denied, locale, "en", Some(&selection))
                    .await?
                    .is_none()
            );
            let home = service
                .storefront_section_home(
                    tenant_id,
                    StorefrontSection::Forum,
                    locale,
                    "en",
                    Some(&selection),
                )
                .await?;
            assert_eq!(
                home.as_ref().map(|entry| entry.artifact_hash.as_str()),
                (slot == ForumWorkspaceSlot::Topics).then_some(landing.artifact_hash.as_str()),
            );
            // The same public artifact and assignment remain available to
            // non-Forum sections; no Channel or page lifecycle write occurred.
            assert_eq!(
                service
                    .storefront_section_home(
                        tenant_id,
                        StorefrontSection::Blog,
                        locale,
                        "en",
                        Some(&selection),
                    )
                    .await?
                    .expect("blog decoration is unaffected")
                    .artifact_hash,
                landing.artifact_hash
            );
        }
    }

    Ok(())
}

async fn persist_new_draft_body(
    db: &DatabaseConnection,
    tenant_id: Uuid,
    fixture: &PublishedFixture,
) -> TestResult<()> {
    let body = page_body::Entity::find_by_id(fixture.body_id)
        .filter(page_body::Column::TenantId.eq(tenant_id))
        .filter(page_body::Column::PageId.eq(fixture.page_id))
        .one(db)
        .await?
        .ok_or_else(|| std::io::Error::other("published page body is missing"))?;
    let mut active: page_body::ActiveModel = body.into();
    active.content = Set(serde_json::to_string(&json!({
        "pages": [{
            "id": "home",
            "flyPageMeta": {
                "title": "Draft-only mutation",
                "description": "This persisted draft must not replace the selected artifact",
                "slug": "home"
            },
            "component": {
                "id": "root",
                "type": "wrapper",
                "components": [{
                    "id": "draft-heading",
                    "type": "heading",
                    "tagName": "h1",
                    "content": "Draft-only mutation"
                }]
            }
        }]
    }))?);
    active.updated_at = Set((Utc::now() + ChronoDuration::seconds(1)).into());
    active.update(db).await?;
    Ok(())
}

async fn create_reviewed_published_page(
    db: &DatabaseConnection,
    event_bus: TransactionalEventBus,
    tenant_id: Uuid,
) -> TestResult<PublishedFixture> {
    let project = json!({
        "pages": [{
            "id": "home",
            "flyPageMeta": {
                "title": "Published immutable artifact",
                "description": "Selected immutable artifact owner regression",
                "slug": "home"
            },
            "component": {
                "id": "root",
                "type": "wrapper",
                "components": [{
                    "id": "published-heading",
                    "type": "heading",
                    "tagName": "h1",
                    "content": "Published immutable artifact"
                }]
            }
        }]
    });
    let service = support::page_service(db.clone(), event_bus);
    let draft = service
        .create(
            tenant_id,
            SecurityContext::system(),
            CreatePageInput {
                translations: vec![PageTranslationInput {
                    locale: "en".to_string(),
                    title: "Published immutable artifact".to_string(),
                    slug: Some("home".to_string()),
                    meta_title: Some("Published immutable artifact".to_string()),
                    meta_description: Some(
                        "Selected immutable artifact owner regression".to_string(),
                    ),
                }],
                template: Some("default".to_string()),
                body: Some(PageBodyInput {
                    locale: "en".to_string(),
                    document: project.clone(),
                }),
                channel_slugs: Some(vec!["web".to_string()]),
                publish: false,
            },
        )
        .await?;
    let body_response = draft
        .body
        .as_ref()
        .ok_or_else(|| std::io::Error::other("reviewed draft is missing its body"))?;
    let body_revision = body_response.updated_at.clone();
    let body = page_body::Entity::find()
        .filter(page_body::Column::TenantId.eq(tenant_id))
        .filter(page_body::Column::PageId.eq(draft.id))
        .filter(page_body::Column::Locale.eq("en"))
        .one(db)
        .await?
        .ok_or_else(|| {
            std::io::Error::other("reviewed draft body is missing from owner storage")
        })?;
    let body_id = body.id;
    let reviewed = PageBuilderReviewedPublishRuntime::new(
        "selected-immutable-artifact",
        json!({ "surface": "storefront", "channel": "web" }),
    )?;
    let publish = service
        .publish_reviewed(
            tenant_id,
            SecurityContext::system(),
            draft.id,
            PublishPageInput {
                expected_version: draft.version,
                expected_body_revisions: vec![PageBodyRevisionInput {
                    locale: "en".to_string(),
                    revision: body_revision,
                }],
                idempotency_key: "selected-immutable-artifact-v1".to_string(),
                runtime: ReviewedPagePublishRuntimeInput {
                    format: reviewed.format,
                    scenario_id: reviewed.scenario_id,
                    context: reviewed.context,
                    review_hash: reviewed.review_hash,
                },
            },
        )
        .await?;
    assert_eq!(publish.page_id, draft.id);
    assert!(!publish.replayed);

    let artifact = page_static_landing_artifact::Entity::find()
        .filter(page_static_landing_artifact::Column::TenantId.eq(tenant_id))
        .filter(page_static_landing_artifact::Column::PageId.eq(draft.id))
        .filter(page_static_landing_artifact::Column::Locale.eq("en"))
        .one(db)
        .await?
        .ok_or_else(|| std::io::Error::other("reviewed publish did not retain an artifact"))?;
    assert!(artifact.materialization_hash.is_some());
    assert!(artifact.materialization_identity.is_some());
    assert!(artifact.runtime_snapshots.is_some());

    let binding = page_published_landing_artifact::Entity::find_by_id(body_id)
        .filter(page_published_landing_artifact::Column::TenantId.eq(tenant_id))
        .filter(page_published_landing_artifact::Column::PageId.eq(draft.id))
        .filter(page_published_landing_artifact::Column::Locale.eq("en"))
        .one(db)
        .await?
        .ok_or_else(|| std::io::Error::other("reviewed publish did not retain a binding"))?;
    assert_eq!(binding.artifact_id, artifact.id);

    Ok(PublishedFixture {
        page_id: draft.id,
        body_id,
        artifact_id: artifact.id,
        artifact_hash: artifact.artifact_hash,
        document_html: artifact.document_html,
    })
}

async fn setup_db(tenant_id: Uuid) -> TestResult<DatabaseConnection> {
    let database_url = format!(
        "sqlite:file:pages_selected_immutable_artifact_{}?mode=memory&cache=shared",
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
