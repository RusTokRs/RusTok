//! Public GraphQL contract of a published page.
//!
//! A storefront renders the published landing of a page (`landing`): the sanitized markup and
//! stylesheet stored by the reviewed publish. The page body is the authoring document; it is
//! returned only to a principal that may save or publish it, never to public readers or
//! customers, and a persisted body mutation that was not published does not reach `landing`.
//!
//! Signing in does not make a reader an author: a customer token gets what an anonymous
//! reader gets. A `client_credentials` token is not a user: its subject id never makes it the
//! owner of a page, so it reads the document only through a grant that covers every page. The
//! landing is read through the versioned Pages artifact cache when the host provides one.

mod support;

use std::error::Error;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use async_graphql::{EmptySubscription, Request as GraphqlRequest, Schema, Variables};
use async_trait::async_trait;
use chrono::{Duration as ChronoDuration, Utc};
use rustok_api::{
    AuthContext, ChannelResolutionSource, ModuleEffectivePolicyDecisionView,
    ModuleEffectivePolicySelectionSource, ModuleEffectivePolicyView, Permission, PortContext,
    PortError, RequestContext, TenantContext,
    graphql::GraphqlRuntimeInputs,
    module_policy::{
        ModuleEffectivePolicyReader, ModuleEffectivePolicyReaderError,
        SharedModuleEffectivePolicyReader,
    },
};
use rustok_channel::ChannelModule;
use rustok_channel_ports::{
    ActiveChannelSelection, ActiveChannelSelectionPort, CHANNEL_ACTIVE_SELECTION_CLAIM,
    ChannelSelection,
};
use rustok_core::{MigrationSource, Rbac, SecurityContext, UserRole};
use rustok_outbox::{OutboxTransport, SysEventsMigration, TransactionalEventBus};
use rustok_page_builder_ports::PageBuilderReviewedPublishRuntime;
use rustok_pages::PageStatus;
use rustok_pages::dto::{
    CreatePageInput, ListPagesFilter, PageBodyInput, PageBodyRevisionInput, PageTranslationInput,
    PublishPageInput, ReviewedPagePublishRuntimeInput, SavePageDocumentInput,
};
use rustok_pages::entities::{
    page, page_body, page_published_landing_artifact, page_static_landing_artifact,
};
use rustok_pages::graphql::PagesGraphqlRuntimeData;
use rustok_pages::services::PageBuilderArtifactService;
use rustok_pages::{
    PAGES_STOREFRONT_CACHE_TTL_SECS, PageCacheError, PageCacheGenerationSnapshot,
    PageTemplateService, PagesCacheReadPort, PagesCacheReadRuntime, PagesModule, PagesMutation,
    PagesQuery, SaveSiteSymbolInput, SiteSymbolService,
};
use sea_orm::{
    ActiveModelTrait, ColumnTrait, ConnectOptions, ConnectionTrait, Database, DatabaseConnection,
    DbBackend, EntityTrait, QueryFilter, Set, Statement,
};
use sea_orm_migration::{MigrationTrait, SchemaManager};
use serde_json::{Value, json};
use uuid::Uuid;

type TestResult<T> = Result<T, Box<dyn Error + Send + Sync>>;
type PagesSchema = Schema<PagesQuery, PagesMutation, EmptySubscription>;

const PAGE_BY_SLUG_QUERY: &str = r#"
query StorefrontPage($slug: String!, $locale: String) {
  pageBySlug(slug: $slug, locale: $locale) {
    id
    status
    effectiveLocale
    translation { title slug }
    body { locale content format }
    landing { locale html css artifactHash }
  }
}
"#;

const PAGE_SOURCE_BY_SLUG_QUERY: &str = r#"
query PageSource($slug: String!, $locale: String) {
  pageBySlug(slug: $slug, locale: $locale) {
    documentReadable
    body { locale content }
    landing { artifactHash }
  }
}
"#;

const PAGE_BY_ID_QUERY: &str = r#"
query Page($id: UUID!, $locale: String) {
  page(id: $id, locale: $locale) {
    id
    savedDraftLocales
    body { locale content format }
    landing { locale html css artifactHash }
  }
}
"#;

#[derive(Clone)]
struct PublishedFixture {
    page_id: Uuid,
    body_id: Uuid,
    artifact_hash: String,
    document_html: String,
}

#[tokio::test]
async fn starter_catalog_preserves_metadata_with_aliased_document_fragments() -> TestResult<()> {
    let tenant = Uuid::new_v4();
    let db = setup_db(tenant).await?;
    enable_pages_module(&db, tenant).await?;
    let document = json!({
        "pages": [{"id": "p", "component": {"id": "root", "type": "wrapper"}}]
    });
    let starter = rustok_pages::PageStarterService::new(db.clone())
        .with_builder_computations_host(Some(&support::builder_host(db.clone())))
        .save(
            tenant,
            &SecurityContext::system(),
            rustok_pages::SavePageStarterInput {
                key: "landing-product".into(),
                name: "Tenant landing".into(),
                category: "local".into(),
                description: None,
                thumbnail_url: None,
                default_template_key: None,
                expected_revision: None,
                content: document.clone(),
            },
        )
        .await?;
    let schema = schema(
        &db,
        tenant,
        None,
        Some(auth(tenant, vec![Permission::PAGES_READ])),
    );
    let data = execute(
        &schema,
        r#"
        query Catalog {
            summaries: pageStarters(category: "LOCAL") { key name revision }
            full: pageStarters(category: "local") { ...Body }
            old: pageStarters(category: "landing") { key }
        }
        fragment Body on GqlPageStarter {
            key
            ... on GqlPageStarter { payload: contentJson }
        }
    "#,
        json!({}),
    )
    .await?;
    assert_eq!(
        data["summaries"],
        json!([{"key": "landing-product", "name": "Tenant landing", "revision": starter.revision}])
    );
    let full = data["full"].as_array().unwrap();
    assert_eq!(full.len(), 1);
    assert_eq!(full[0]["key"], "landing-product");
    assert_eq!(
        serde_json::from_str::<Value>(full[0]["payload"].as_str().unwrap())?,
        document
    );
    assert!(
        !data["old"]
            .as_array()
            .unwrap()
            .iter()
            .any(|entry| entry["key"] == "landing-product")
    );
    Ok(())
}

#[tokio::test]
async fn page_lists_apply_the_same_bounds_to_authors_and_visitors() -> TestResult<()> {
    let tenant_id = Uuid::new_v4();
    let db = setup_db(tenant_id).await?;
    enable_pages_module(&db, tenant_id).await?;
    let now = Utc::now().fixed_offset();
    // List reads do not need a published landing. Seed equal timestamps to exercise the ID tie-break.
    let rows = (1_u128..=102).map(|id| page::ActiveModel {
        id: Set(Uuid::from_u128(id)),
        tenant_id: Set(tenant_id),
        author_id: Set(None),
        status: Set(if id == 102 { "draft" } else { "published" }.to_string()),
        template: Set("default".to_string()),
        metadata: Set(json!({})),
        created_at: Set(now),
        updated_at: Set(now),
        published_at: Set((id != 102).then_some(now)),
        archived_at: Set(None),
        version: Set(1),
    });
    page::Entity::insert_many(rows).exec(&db).await?;

    for id in 1_u128..=102 {
        rustok_pages::entities::page_translation::ActiveModel {
            id: Set(Uuid::new_v4()),
            tenant_id: Set(tenant_id),
            page_id: Set(Uuid::from_u128(id)),
            locale: Set("en".into()),
            title: Set(format!("Page {id}")),
            slug: Set(format!("page-{id}")),
            meta_title: Set(None),
            meta_description: Set(None),
            revision: Set(1),
        }
        .insert(&db)
        .await?;
    }

    let author = auth(tenant_id, role_permissions(&UserRole::Manager));
    let query = r#"query Pages($page: Int!, $size: Int!) {
      pages(filter: { page: $page, perPage: $size }) { total items { id } }
    }"#;
    for (actor, total) in [(Some(author), 102), (None, 101)] {
        let schema = schema(&db, tenant_id, None, actor);
        let first = execute(&schema, query, json!({"page": 1, "size": 500})).await?;
        let second = execute(&schema, query, json!({"page": 2, "size": 500})).await?;
        let zero = execute(&schema, query, json!({"page": 0, "size": 0})).await?;
        let first_items = first["pages"]["items"].as_array().expect("first batch");
        let second_items = second["pages"]["items"].as_array().expect("second batch");
        assert_eq!(first["pages"]["total"], json!(total));
        assert_eq!(second["pages"]["total"], json!(total));
        assert_eq!(first_items.len(), 100);
        assert_eq!(second_items.len(), total - 100);
        assert_eq!(zero["pages"]["items"], json!([first_items[0].clone()]));
        assert!(
            second_items
                .iter()
                .all(|other| !first_items.contains(other))
        );
    }

    let service = support::page_service(db.clone(), event_bus(&db));
    let filter = ListPagesFilter {
        status: Some(PageStatus::Draft),
        page: 1,
        per_page: u64::MAX,
        ..Default::default()
    };
    let (items, total) = service
        .list_public_visible(tenant_id, filter.clone(), None)
        .await?;
    assert!(items.is_empty());
    assert_eq!(total, 0);

    let (items, total) = service
        .list_public_visible(
            tenant_id,
            ListPagesFilter {
                status: None,
                page: u64::MAX,
                ..filter
            },
            None,
        )
        .await?;
    assert!(items.is_empty());
    assert_eq!(total, 101);
    Ok(())
}

#[tokio::test]
async fn public_pages_list_uses_request_locale_before_tenant_fallback() -> TestResult<()> {
    let tenant_id = Uuid::new_v4();
    let db = setup_db(tenant_id).await?;
    enable_pages_module(&db, tenant_id).await?;
    let service = support::page_service(db.clone(), event_bus(&db));
    let draft = service
        .create(
            tenant_id,
            SecurityContext::system(),
            CreatePageInput {
                translations: [("en", "Home", "home"), ("ru", "Главная", "home-ru")]
                    .into_iter()
                    .map(|(locale, title, slug)| PageTranslationInput {
                        locale: locale.into(),
                        title: title.into(),
                        slug: Some(slug.into()),
                        meta_title: None,
                        meta_description: None,
                    })
                    .collect(),
                template: None,
                body: None,
                channel_slugs: None,
                publish: false,
            },
        )
        .await?;
    service
        .publish_non_builder_if_current(
            tenant_id,
            SecurityContext::system(),
            draft.id,
            Some(draft.version),
        )
        .await?;

    let schema = schema(&db, tenant_id, None, None);
    let query = r#"query Pages($filter: ListGqlPagesFilter) {
        pages(filter: $filter) {
            total
            items { id effectiveLocale title }
        }
    }"#;
    for (request_locale, filter, locale, title) in [
        ("ru", Value::Null, "ru", "Главная"),
        ("ru", json!({ "locale": " " }), "ru", "Главная"),
        ("ru", json!({ "locale": "en" }), "en", "Home"),
        ("fr", Value::Null, "en", "Home"),
    ] {
        let response = schema
            .execute(
                GraphqlRequest::new(query)
                    .variables(Variables::from_json(json!({ "filter": filter })))
                    .data(RequestContext {
                        tenant_id,
                        user_id: None,
                        channel_id: None,
                        channel_slug: None,
                        channel_resolution_source: None,
                        locale: request_locale.into(),
                        correlation_id: "pages-list-locale".into(),
                    }),
            )
            .await;
        assert!(response.errors.is_empty(), "{:?}", response.errors);
        assert_eq!(
            response.data.into_json()?["pages"],
            json!({
                "total": 1,
                "items": [{
                    "id": draft.id.to_string(),
                    "effectiveLocale": locale,
                    "title": title,
                }],
            }),
        );
    }
    Ok(())
}

#[tokio::test]
async fn public_page_by_slug_ranks_only_locales_visible_in_the_channel() -> TestResult<()> {
    let tenant_id = Uuid::new_v4();
    let db = setup_db(tenant_id).await?;
    enable_pages_module(&db, tenant_id).await?;
    let service = support::page_service(db.clone(), event_bus(&db));
    let mut pages = Vec::new();
    for (locale, channel) in [("en", "web"), ("fr", "mobile")] {
        let draft = service
            .create(
                tenant_id,
                SecurityContext::system(),
                CreatePageInput {
                    translations: vec![PageTranslationInput {
                        locale: locale.to_string(),
                        title: "Home".to_string(),
                        slug: Some("home".to_string()),
                        meta_title: None,
                        meta_description: None,
                    }],
                    template: None,
                    body: None,
                    channel_slugs: Some(vec![channel.to_string()]),
                    publish: false,
                },
            )
            .await?;
        pages.push(
            service
                .publish_non_builder_if_current(
                    tenant_id,
                    SecurityContext::system(),
                    draft.id,
                    Some(draft.version),
                )
                .await?
                .id,
        );
    }
    let query = r#"{ pageBySlug(slug: "home", locale: "fr") { id effectiveLocale } }"#;
    for (channel, page_id, locale) in [("web", pages[0], "en"), ("mobile", pages[1], "fr")] {
        let response = execute(
            &schema(&db, tenant_id, Some(channel), None),
            query,
            json!({}),
        )
        .await?;
        assert_eq!(
            response["pageBySlug"],
            json!({ "id": page_id.to_string(), "effectiveLocale": locale }),
        );
    }
    let response = execute(&schema(&db, tenant_id, None, None), query, json!({})).await?;
    assert!(response["pageBySlug"].is_null());
    Ok(())
}

#[tokio::test]
async fn public_pages_never_deliver_disabled_channel_languages() -> TestResult<()> {
    let tenant_id = Uuid::new_v4();
    let db = setup_db(tenant_id).await?;
    let fixture = create_reviewed_published_page(&db, event_bus(&db), tenant_id).await?;
    enable_pages_module(&db, tenant_id).await?;
    let schema = schema(&db, tenant_id, Some("web"), None);
    let channel_id = fixture_channel_id("web").unwrap();
    let query = r#"query($id: UUID!) {
        bySlug: pageBySlug(slug: "home", locale: "en") { id effectiveLocale landing { locale } }
        byId: page(id: $id, locale: "en") { id effectiveLocale landing { locale } }
        pages(filter: {locale: "en"}) { total items { id effectiveLocale } }
    }"#;
    let proof = fixture_language_policy(tenant_id, channel_id, "web", &["fr"], "fr");
    let response = schema
        .execute(
            GraphqlRequest::new(query)
                .variables(Variables::from_json(json!({"id":fixture.page_id})))
                .data(proof.clone()),
        )
        .await;
    assert!(response.errors.is_empty(), "{:?}", response.errors);
    let data = response.data.into_json()?;
    assert!(data["bySlug"].is_null());
    assert!(data["byId"].is_null());
    assert_eq!(data["pages"]["total"], 0);
    // A translated metadata record does not make a disabled artifact readable.
    // Real English binding remains present, even when the French metadata is selected.
    rustok_pages::entities::page_translation::ActiveModel {
        id: Set(Uuid::new_v4()),
        tenant_id: Set(tenant_id),
        page_id: Set(fixture.page_id),
        locale: Set("fr".into()),
        title: Set("Accueil".into()),
        slug: Set("home".into()),
        meta_title: Set(None),
        meta_description: Set(None),
        revision: Set(1),
    }
    .insert(&db)
    .await?;
    let response = schema
        .execute(
            GraphqlRequest::new(query)
                .variables(Variables::from_json(json!({"id":fixture.page_id})))
                .data(proof),
        )
        .await;
    assert!(response.errors.is_empty(), "{:?}", response.errors);
    let data = response.data.into_json()?;
    assert_eq!(data["bySlug"]["effectiveLocale"], "fr");
    assert_eq!(data["byId"]["effectiveLocale"], "fr");
    assert!(data["bySlug"]["landing"].is_null());
    assert!(data["byId"]["landing"].is_null());
    assert_eq!(data["pages"]["total"], 1);

    // Even with an enabled regional locale, a disabled base tag/platform seed
    // cannot be selected. The exact published English artifact stays stored.
    let proof = fixture_language_policy(tenant_id, channel_id, "web", &["en-GB"], "en-GB");
    let response = schema
        .execute(
            GraphqlRequest::new(query)
                .variables(Variables::from_json(json!({"id":fixture.page_id})))
                .data(proof),
        )
        .await;
    assert!(response.errors.is_empty(), "{:?}", response.errors);
    assert!(response.data.into_json()?["byId"].is_null());
    let mut foreign = fixture_language_policy(tenant_id, channel_id, "web", &["en"], "en");
    foreign.channel_id = Uuid::new_v4();
    let response = schema
        .execute(
            GraphqlRequest::new(query)
                .variables(Variables::from_json(json!({"id":fixture.page_id})))
                .data(foreign),
        )
        .await;
    assert!(!response.errors.is_empty());
    Ok(())
}

#[tokio::test]
async fn public_page_by_slug_returns_the_published_landing_and_no_source() -> TestResult<()> {
    let tenant_id = Uuid::new_v4();
    let db = setup_db(tenant_id).await?;
    let fixture = create_reviewed_published_page(&db, event_bus(&db), tenant_id).await?;
    enable_pages_module(&db, tenant_id).await?;
    let artifact = PageBuilderArtifactService::new(db.clone())
        .load_public_bound_artifact_with_fallback(
            tenant_id,
            fixture.page_id,
            "en",
            None,
            Some("web"),
        )
        .await?
        .ok_or_else(|| std::io::Error::other("published artifact is missing"))?;
    assert_eq!(artifact.artifact_hash, fixture.artifact_hash);
    assert_eq!(artifact.document_html, fixture.document_html);

    let page = page_by_slug(&schema(&db, tenant_id, Some("web"), None)).await?;
    assert_eq!(page["id"], json!(fixture.page_id.to_string()));
    assert_eq!(page["effectiveLocale"], json!("en"));
    assert_eq!(page["translation"]["slug"], json!("home"));
    assert_eq!(page["body"], Value::Null);

    let landing = &page["landing"];
    assert_eq!(landing["locale"], json!("en"));
    assert_eq!(landing["artifactHash"], json!(fixture.artifact_hash));
    assert_eq!(landing["html"], json!(artifact.body_html));
    assert_eq!(landing["css"], json!(artifact.css));
    let html = landing["html"]
        .as_str()
        .ok_or_else(|| std::io::Error::other("landing html is not a string"))?;
    assert!(html.contains("Published immutable artifact"));
    for document_only in ["<!doctype", "<html", "<head>", "<body", "<style"] {
        assert!(
            !html.contains(document_only),
            "landing html is body markup, not a document: found {document_only}"
        );
    }
    Ok(())
}

#[tokio::test]
async fn unpublished_body_mutation_never_reaches_public_readers() -> TestResult<()> {
    let tenant_id = Uuid::new_v4();
    let db = setup_db(tenant_id).await?;
    let fixture = create_reviewed_published_page(&db, event_bus(&db), tenant_id).await?;
    enable_pages_module(&db, tenant_id).await?;
    let public = schema(&db, tenant_id, Some("web"), None);
    let before = page_by_slug(&public).await?;

    persist_new_draft_body(&db, tenant_id, &fixture).await?;

    let after = page_by_slug(&public).await?;
    assert_eq!(after, before);
    assert!(!after.to_string().contains("Draft-only mutation"));

    let by_id = execute(
        &public,
        PAGE_BY_ID_QUERY,
        json!({ "id": fixture.page_id.to_string(), "locale": "en" }),
    )
    .await?;
    assert_eq!(by_id["page"]["body"], Value::Null);
    assert_eq!(by_id["page"].get("savedDraftLocales"), Some(&Value::Null));
    assert_eq!(by_id["page"]["landing"], before["landing"]);
    assert!(!by_id.to_string().contains("Draft-only mutation"));
    Ok(())
}

#[tokio::test]
async fn landing_follows_the_request_channel() -> TestResult<()> {
    let tenant_id = Uuid::new_v4();
    let db = setup_db(tenant_id).await?;
    let fixture = create_reviewed_published_page(&db, event_bus(&db), tenant_id).await?;
    enable_pages_module(&db, tenant_id).await?;

    for channel in [Some("mobile"), None] {
        let data = execute(
            &schema(&db, tenant_id, channel, None),
            PAGE_BY_SLUG_QUERY,
            json!({ "slug": "home", "locale": "en" }),
        )
        .await?;
        assert_eq!(data["pageBySlug"], Value::Null);
    }

    // A signed-in customer is a visitor of the request channel.
    let customer = execute(
        &schema(
            &db,
            tenant_id,
            Some("mobile"),
            Some(auth(tenant_id, role_permissions(&UserRole::Customer))),
        ),
        PAGE_BY_SLUG_QUERY,
        json!({ "slug": "home", "locale": "en" }),
    )
    .await?;
    assert_eq!(customer["pageBySlug"], Value::Null);

    // A page author resolves the page on any channel, but the landing is what a visitor of
    // the request channel gets: none where the page is not published.
    let editor = auth(tenant_id, role_permissions(&UserRole::Manager));
    let on_other_channel = page_by_slug(&schema(
        &db,
        tenant_id,
        Some("mobile"),
        Some(editor.clone()),
    ))
    .await?;
    assert_eq!(on_other_channel["id"], json!(fixture.page_id.to_string()));
    assert_eq!(on_other_channel["landing"], Value::Null);

    let on_page_channel = page_by_slug(&schema(&db, tenant_id, Some("web"), Some(editor))).await?;
    assert_eq!(
        on_page_channel["landing"]["artifactHash"],
        json!(fixture.artifact_hash)
    );
    Ok(())
}

#[tokio::test]
async fn page_source_requires_update_authority_not_a_signed_in_token() -> TestResult<()> {
    let tenant_id = Uuid::new_v4();
    let db = setup_db(tenant_id).await?;
    let fixture = create_reviewed_published_page(&db, event_bus(&db), tenant_id).await?;
    enable_pages_module(&db, tenant_id).await?;

    // The role label of a token is inferred from its permissions; the default customer set
    // must not be mistaken for staff when the source is at stake.
    let customer_permissions = role_permissions(&UserRole::Customer);
    assert!(customer_permissions.contains(&Permission::PAGES_READ));
    assert!(!customer_permissions.contains(&Permission::PAGES_UPDATE));
    let customer = page_by_slug(&schema(
        &db,
        tenant_id,
        Some("web"),
        Some(auth(tenant_id, customer_permissions)),
    ))
    .await?;
    assert_eq!(customer["body"], Value::Null);
    assert_eq!(
        customer["landing"]["artifactHash"],
        json!(fixture.artifact_hash)
    );

    let editor_permissions = role_permissions(&UserRole::Manager);
    assert!(editor_permissions.contains(&Permission::PAGES_UPDATE));
    let editor = page_by_slug(&schema(
        &db,
        tenant_id,
        Some("web"),
        Some(auth(tenant_id, editor_permissions)),
    ))
    .await?;
    assert_eq!(editor["body"]["locale"], json!("en"));
    assert!(
        editor["body"]["content"]
            .as_str()
            .is_some_and(|content| content.contains("Published immutable artifact"))
    );
    assert_eq!(
        editor["landing"]["artifactHash"],
        json!(fixture.artifact_hash)
    );
    Ok(())
}

#[tokio::test]
async fn a_service_token_never_owns_a_page_by_its_subject_id() -> TestResult<()> {
    let tenant_id = Uuid::new_v4();
    let db = setup_db(tenant_id).await?;
    let fixture = create_reviewed_published_page(&db, event_bus(&db), tenant_id).await?;
    enable_pages_module(&db, tenant_id).await?;

    // The page is authored by the subject of the tokens below.
    let subject = Uuid::new_v4();
    let mut authored: page::ActiveModel = page::Entity::find_by_id(fixture.page_id)
        .one(&db)
        .await?
        .ok_or_else(|| std::io::Error::other("published page row is missing"))?
        .into();
    authored.author_id = Set(Some(subject));
    authored.update(&db).await?;

    // `pages:update` without `pages:manage` and without a staff label reaches the caller's
    // own pages only, so who the caller is decides whether the source is returned.
    let own_pages_only = vec![
        Permission::PAGES_READ,
        Permission::PAGES_LIST,
        Permission::PAGES_UPDATE,
    ];
    let source = |grant_type: &str, permissions: Vec<Permission>| {
        let schema = schema(
            &db,
            tenant_id,
            Some("web"),
            Some(auth_with_grant(tenant_id, subject, grant_type, permissions)),
        );
        async move {
            let data = execute(
                &schema,
                PAGE_SOURCE_BY_SLUG_QUERY,
                json!({ "slug": "home", "locale": "en" }),
            )
            .await?;
            TestResult::Ok(data["pageBySlug"].clone())
        }
    };

    let user = source("direct", own_pages_only.clone()).await?;
    assert_eq!(user["documentReadable"], json!(true));
    assert!(
        user["body"]["content"]
            .as_str()
            .is_some_and(|content| content.contains("Published immutable artifact"))
    );

    // The subject of a `client_credentials` token is an application id. It equals the page
    // author here, and still it is not a user that owns the page.
    let service = source("client_credentials", own_pages_only).await?;
    assert_eq!(service["documentReadable"], json!(false));
    assert_eq!(service["body"], Value::Null);
    assert_eq!(
        service["landing"]["artifactHash"],
        json!(fixture.artifact_hash)
    );

    // A service reads the source through a grant that covers every page.
    let managing_service = source(
        "client_credentials",
        vec![Permission::PAGES_READ, Permission::PAGES_MANAGE],
    )
    .await?;
    assert_eq!(managing_service["documentReadable"], json!(true));
    assert_eq!(managing_service["body"]["locale"], json!("en"));
    Ok(())
}

#[tokio::test]
async fn symbol_graphql_mutations_require_the_observed_revision() -> TestResult<()> {
    const SAVE: &str = r#"mutation Save($input: SaveGqlSiteSymbolInput!) {
        saveSiteSymbol(input: $input) { symbolId revision }
    }"#;
    const DELETE: &str = r#"mutation Delete($revision: String!) {
        deleteSiteSymbol(symbolId: "Header.Main", locale: "en", expectedRevision: $revision)
    }"#;
    let tenant_id = Uuid::new_v4();
    let db = setup_db(tenant_id).await?;
    enable_pages_module(&db, tenant_id).await?;
    let manager = schema(
        &db,
        tenant_id,
        None,
        Some(auth(tenant_id, vec![Permission::PAGES_MANAGE])),
    );
    let input = |text, revision| {
        json!({"input": {
            "symbolId": "Header.Main",
            "locale": "en",
            "contentJson": json!({"components": [{"id": "copy", "type": "text", "content": text}]}).to_string(),
            "expectedRevision": revision,
        }})
    };
    let created = execute(&manager, SAVE, input("one", Value::Null)).await?;
    let revision = created["saveSiteSymbol"]["revision"].clone();
    assert!(revision.is_string());
    let saved = execute(&manager, SAVE, input("two", revision.clone())).await?;
    assert_ne!(saved["saveSiteSymbol"]["revision"], revision);

    for (query, variables) in [
        (SAVE, input("duplicate", Value::Null)),
        (SAVE, input("stale", revision.clone())),
        (DELETE, json!({"revision": revision})),
    ] {
        let response = manager
            .execute(GraphqlRequest::new(query).variables(Variables::from_json(variables)))
            .await;
        let error = response.errors.first().expect("stale write must fail");
        assert_eq!(
            error
                .extensions
                .as_ref()
                .and_then(|extensions| extensions.get("code")),
            Some(&async_graphql::Value::from(
                "PAGE_SITE_SYMBOL_REVISION_CONFLICT"
            ))
        );
    }
    let current = execute(
        &manager,
        r#"{ siteSymbols(locale: "en") { symbolId revision } }"#,
        json!({}),
    )
    .await?;
    assert_eq!(current["siteSymbols"], json!([saved["saveSiteSymbol"]]));
    assert_eq!(
        execute(
            &manager,
            DELETE,
            json!({"revision": saved["saveSiteSymbol"]["revision"]})
        )
        .await?,
        json!({"deleteSiteSymbol": true})
    );
    Ok(())
}

#[tokio::test]
async fn unsaved_layout_preview_renders_order_without_saving_or_crossing_locale() -> TestResult<()>
{
    const PREVIEW: &str = r#"query DraftLayout($locale: String!) {
      previewPageLayoutDraft(locale: $locale, headerSymbolIds: ["top"], footerSymbolIds: ["bottom"])
    }"#;
    let tenant_id = Uuid::new_v4();
    let db = setup_db(tenant_id).await?;
    enable_pages_module(&db, tenant_id).await?;
    let system = SecurityContext::system();
    let symbols = SiteSymbolService::new(db.clone());
    for (id, text) in [
        ("top", "Unsaved header position"),
        ("bottom", "Unsaved footer position"),
    ] {
        symbols
            .save(
                tenant_id,
                &system,
                SaveSiteSymbolInput {
                    expected_revision: None,
                    symbol_id: id.into(),
                    locale: "en".into(),
                    name: None,
                    content: json!({"components": [{"id": id, "type": "text", "content": text}]}),
                },
            )
            .await?;
    }
    let manager = schema(
        &db,
        tenant_id,
        Some("web"),
        Some(auth(tenant_id, vec![Permission::PAGES_MANAGE])),
    );
    let response = execute(&manager, PREVIEW, json!({"locale": "en"})).await?;
    let html = response["previewPageLayoutDraft"]
        .as_str()
        .expect("preview HTML");
    let header = html.find("Unsaved header position").expect("header");
    let body = html.find("<main").expect("sample body");
    let footer = html.find("Unsaved footer position").expect("footer");
    assert!(header < body && body < footer);
    assert!(
        PageTemplateService::new(db.clone())
            .with_builder_computations_host(Some(&support::builder_host(db.clone())))
            .list(tenant_id, &system, "en")
            .await?
            .is_empty()
    );

    let response = manager
        .execute(
            GraphqlRequest::new(PREVIEW)
                .variables(Variables::from_json(json!({"locale": "en-GB"}))),
        )
        .await;
    assert_eq!(response.errors.len(), 1);
    let no_manage = schema(
        &db,
        tenant_id,
        Some("web"),
        Some(auth(tenant_id, vec![Permission::PAGES_READ])),
    );
    let response = no_manage
        .execute(
            GraphqlRequest::new(PREVIEW).variables(Variables::from_json(json!({"locale": "en"}))),
        )
        .await;
    assert_eq!(response.errors.len(), 1);
    assert_eq!(
        response.data.into_json()?["previewPageLayoutDraft"],
        Value::Null
    );
    Ok(())
}

#[tokio::test]
async fn layout_usage_compares_live_composition_and_ignores_drafts_and_unused_symbols()
-> TestResult<()> {
    use rustok_pages::entities::page_body_draft;
    use rustok_pages::{SaveSiteSymbolInput, SiteSymbolService};

    const USAGE: &str = r#"query {
      pageTemplatePublishedUsage(key: "site", locale: "en") {
        items { id compositionState }
      }
    }"#;
    let tenant = Uuid::new_v4();
    let db = setup_db(tenant).await?;
    enable_pages_module(&db, tenant).await?;
    let system = SecurityContext::system();
    let symbols = SiteSymbolService::new(db.clone());
    let definition = |text| {
        json!({"id":"header", "components": [
            {"id":"copy", "type":"text", "content":text}
        ]})
    };
    let header = symbols
        .save(
            tenant,
            &system,
            SaveSiteSymbolInput {
                symbol_id: "header".into(),
                locale: "en".into(),
                name: None,
                expected_revision: None,
                content: definition("Original header"),
            },
        )
        .await?;
    let layouts = PageTemplateService::new(db.clone())
        .with_builder_computations_host(Some(&support::builder_host(db.clone())));
    let layout = layouts
        .save(
            tenant,
            &system,
            "site",
            "en",
            vec!["header".into()],
            vec![],
            None,
        )
        .await?;
    let fixture =
        create_reviewed_published_page_with_layout(&db, event_bus(&db), tenant, "site").await?;
    let manager = schema(
        &db,
        tenant,
        Some("web"),
        Some(auth(tenant, vec![Permission::PAGES_MANAGE])),
    );
    let state = || async {
        let data = execute(&manager, USAGE, json!({})).await?;
        let row = &data["pageTemplatePublishedUsage"]["items"][0];
        assert_eq!(row["id"], json!(fixture.page_id.to_string()));
        TestResult::Ok(row["compositionState"].clone())
    };
    assert_eq!(state().await?, "CURRENT");
    // An explicit withdrawal does not turn a current layout into a false
    // difference and cannot affect the already published landing bytes.
    type StaticEngine =
        Arc<dyn rustok_page_builder_ports::static_landing::PageBuilderStaticLandingPort>;
    type Renderer = Arc<dyn rustok_page_builder_ports::render::PageBuilderDocumentRenderingPort>;
    let withheld_host = support::builder_host(db.clone())
        .with_shared_value::<Option<StaticEngine>>(None)
        .with_shared_value::<Option<Renderer>>(None);
    let withheld_manager = schema_with_host(
        &db,
        tenant,
        Some("web"),
        Some(auth(tenant, vec![Permission::PAGES_MANAGE])),
        None,
        withheld_host.clone(),
    );
    let withheld_usage = execute(&withheld_manager, USAGE, json!({})).await?;
    assert_eq!(
        withheld_usage["pageTemplatePublishedUsage"]["items"][0]["id"],
        json!(fixture.page_id.to_string())
    );
    assert_eq!(
        withheld_usage["pageTemplatePublishedUsage"]["items"][0]["compositionState"],
        "UNVERIFIED"
    );
    let ordinary_public = schema(&db, tenant, Some("web"), None);
    let withheld_public = schema_with_host(&db, tenant, Some("web"), None, None, withheld_host);
    assert_eq!(
        page_by_slug(&ordinary_public).await?,
        page_by_slug(&withheld_public).await?
    );
    symbols.save(tenant, &system, SaveSiteSymbolInput {
        symbol_id: "unused".into(), locale: "en".into(), name: None, expected_revision: None,
        content: json!({"id":"unused", "components":[{"id":"other-copy","type":"text","content":"Unrelated"}]}),
    }).await?;
    let now = Utc::now().into();
    page_body_draft::ActiveModel {
        id: Set(Uuid::new_v4()),
        tenant_id: Set(tenant),
        page_id: Set(fixture.page_id),
        locale: Set("en".into()),
        format: Set(rustok_page_builder_ports::document::PAGE_BUILDER_DOCUMENT_FORMAT.into()),
        content: Set(
            json!({"pages":[{"component":{"id":"root", "type":"wrapper", "components":[
                {"id":"draft-only", "type":"text", "content":"Unpublished"}
            ]}}]})
            .to_string(),
        ),
        created_at: Set(now),
        updated_at: Set(now),
        created_by: Set(None),
    }
    .insert(&db)
    .await?;
    assert_eq!(state().await?, "CURRENT");
    let changed = symbols
        .save(
            tenant,
            &system,
            SaveSiteSymbolInput {
                symbol_id: "header".into(),
                locale: "en".into(),
                name: None,
                expected_revision: Some(header.revision),
                content: definition("Changed header"),
            },
        )
        .await?;
    assert_eq!(state().await?, "DIFFERENT");
    symbols
        .save(
            tenant,
            &system,
            SaveSiteSymbolInput {
                symbol_id: "header".into(),
                locale: "en".into(),
                name: None,
                expected_revision: Some(changed.revision),
                content: definition("Original header"),
            },
        )
        .await?;
    assert_eq!(state().await?, "CURRENT");
    layouts
        .save(
            tenant,
            &system,
            "site",
            "en",
            vec![],
            vec!["header".into()],
            Some(layout.revision),
        )
        .await?;
    assert_eq!(state().await?, "DIFFERENT");
    persist_new_draft_body(&db, tenant, &fixture).await?;
    assert_eq!(state().await?, "UNVERIFIED");
    Ok(())
}

#[tokio::test]
async fn layout_assignment_options_are_page_scoped_and_intersect_exact_locales() -> TestResult<()> {
    const OPTIONS: &str = r#"query Assignment($id: UUID!) {
        pageLayoutAssignmentOptions(pageId: $id) { pageId version currentLayout locales layoutKeys }
    }"#;
    let tenant = Uuid::new_v4();
    let db = setup_db(tenant).await?;
    enable_pages_module(&db, tenant).await?;
    let actor = Uuid::new_v4();
    let service = support::page_service(db.clone(), event_bus(&db));
    let layout = PageTemplateService::new(db.clone())
        .with_builder_computations_host(Some(&support::builder_host(db.clone())));
    let system = SecurityContext::system();
    for (key, locale) in [
        ("bilingual", "en"),
        ("bilingual", "fr-CA"),
        ("only-en", "en"),
        ("base-fr", "en"),
        ("base-fr", "fr"),
    ] {
        layout
            .save(tenant, &system, key, locale, vec![], vec![], None)
            .await?;
    }
    let page = service
        .create(
            tenant,
            SecurityContext::new(UserRole::Admin, Some(actor)),
            CreatePageInput {
                translations: ["en", "fr-CA"]
                    .into_iter()
                    .map(|locale| PageTranslationInput {
                        locale: locale.into(),
                        title: "Two languages".into(),
                        slug: None,
                        meta_title: None,
                        meta_description: None,
                    })
                    .collect(),
                template: None,
                body: None,
                channel_slugs: None,
                publish: false,
            },
        )
        .await?;
    let manager = schema(
        &db,
        tenant,
        Some("web"),
        Some(auth(tenant, vec![Permission::PAGES_MANAGE])),
    );
    let manager_result = execute(&manager, OPTIONS, json!({"id": page.id})).await?;
    let selection = &manager_result["pageLayoutAssignmentOptions"];
    assert_eq!(selection["pageId"], json!(page.id.to_string()));
    assert_eq!(selection["version"], page.version);
    assert_eq!(selection["currentLayout"], "default");
    assert_eq!(selection["locales"], json!(["en", "fr-CA"]));
    assert_eq!(selection["layoutKeys"], json!(["default", "bilingual"]));

    let writer = schema(
        &db,
        tenant,
        Some("web"),
        Some(auth_with_grant(
            tenant,
            actor,
            "direct",
            vec![Permission::PAGES_UPDATE],
        )),
    );
    let writer_result = execute(&writer, OPTIONS, json!({"id": page.id})).await?;
    assert_eq!(
        writer_result["pageLayoutAssignmentOptions"]["layoutKeys"],
        json!(["default"])
    );

    let published = create_reviewed_published_page(&db, event_bus(&db), tenant).await?;
    let rejected = writer
        .execute(
            GraphqlRequest::new(OPTIONS)
                .variables(Variables::from_json(json!({"id": published.page_id}))),
        )
        .await;
    assert!(!rejected.errors.is_empty());
    let reader = schema(
        &db,
        tenant,
        Some("web"),
        Some(auth(tenant, vec![Permission::PAGES_READ])),
    );
    let rejected = reader
        .execute(
            GraphqlRequest::new(OPTIONS).variables(Variables::from_json(json!({"id": page.id}))),
        )
        .await;
    assert!(!rejected.errors.is_empty());
    Ok(())
}

#[tokio::test]
async fn proposed_layout_previews_the_exact_saved_draft_without_changing_live_content()
-> TestResult<()> {
    use rustok_pages::entities::page_body_draft;

    const PREVIEW: &str = r#"query AssignmentPreview($id: UUID!, $key: String!, $locale: String!, $version: Int!) {
        previewPageLayoutAssignment(pageId: $id, key: $key, locale: $locale, expectedVersion: $version)
    }"#;
    let tenant = Uuid::new_v4();
    let db = setup_db(tenant).await?;
    enable_pages_module(&db, tenant).await?;
    let system = SecurityContext::system();
    let fixture = create_reviewed_published_page(&db, event_bus(&db), tenant).await?;
    let service = support::page_service(db.clone(), event_bus(&db));
    let before = service.get(tenant, system.clone(), fixture.page_id).await?;
    SiteSymbolService::new(db.clone())
        .save(
            tenant,
            &system,
            SaveSiteSymbolInput {
                symbol_id: "new-header".into(),
                locale: "en".into(),
                name: None,
                expected_revision: None,
                content: json!({"id":"new-header", "components":[
                    {"id":"copy","type":"text","content":"Candidate header"}
                ]}),
            },
        )
        .await?;
    PageTemplateService::new(db.clone())
        .with_builder_computations_host(Some(&support::builder_host(db.clone())))
        .save(
            tenant,
            &system,
            "candidate",
            "en",
            vec!["new-header".into()],
            vec![],
            None,
        )
        .await?;
    let now = Utc::now().into();
    let draft = page_body_draft::ActiveModel {
        id: Set(Uuid::new_v4()),
        tenant_id: Set(tenant),
        page_id: Set(fixture.page_id),
        locale: Set("en".into()),
        format: Set(rustok_page_builder_ports::document::PAGE_BUILDER_DOCUMENT_FORMAT.into()),
        content: Set(
            json!({"pages":[{"component":{"id":"root", "type":"wrapper", "components":[
                {"id":"working","type":"text","content":"Saved working body"}
            ]}}]})
            .to_string(),
        ),
        created_at: Set(now),
        updated_at: Set(now),
        created_by: Set(None),
    }
    .insert(&db)
    .await?;
    let manager = schema(
        &db,
        tenant,
        Some("web"),
        Some(auth(tenant, vec![Permission::PAGES_MANAGE])),
    );
    let public = schema(&db, tenant, Some("web"), None);
    let live_before = page_by_slug(&public).await?;
    let variables = |locale: &str, version| json!({"id": fixture.page_id, "key": "candidate", "locale": locale, "version": version});
    let data = execute(&manager, PREVIEW, variables("en", before.version)).await?;
    let html = data["previewPageLayoutAssignment"]
        .as_str()
        .expect("preview HTML");
    let header = html.find("Candidate header").expect("candidate header");
    let body = html.find("Saved working body").expect("saved draft body");
    assert!(header < body);
    assert!(!html.contains("Published immutable artifact"));

    for vars in [
        variables("en-GB", before.version),
        variables("en", before.version + 1),
    ] {
        let response = manager
            .execute(GraphqlRequest::new(PREVIEW).variables(Variables::from_json(vars)))
            .await;
        assert!(!response.errors.is_empty());
    }
    let writer = schema(
        &db,
        tenant,
        Some("web"),
        Some(auth(
            tenant,
            vec![
                Permission::PAGES_READ,
                Permission::PAGES_UPDATE,
                Permission::new(rustok_api::Resource::Pages, rustok_api::Action::Publish),
            ],
        )),
    );
    let wrong_tenant = schema(
        &db,
        tenant,
        Some("web"),
        Some(auth(Uuid::new_v4(), vec![Permission::PAGES_MANAGE])),
    );
    for caller in [&writer, &wrong_tenant, &public] {
        let rejected = caller
            .execute(
                GraphqlRequest::new(PREVIEW)
                    .variables(Variables::from_json(variables("en", before.version))),
            )
            .await;
        assert!(!rejected.errors.is_empty());
    }
    let after = service.get(tenant, system, fixture.page_id).await?;
    assert_eq!(after.version, before.version);
    assert_eq!(after.template, "default");
    assert_eq!(page_by_slug(&public).await?, live_before);
    assert_eq!(
        page_body_draft::Entity::find_by_id(draft.id)
            .one(&db)
            .await?,
        Some(draft)
    );
    Ok(())
}

#[tokio::test]
async fn layout_usage_is_manage_only_and_lists_exact_published_translations() -> TestResult<()> {
    const USAGE: &str = r#"query Usage($locale: String!, $after: UUID) {
      pageTemplatePublishedUsage(key: "site", locale: $locale, after: $after) {
        locale items { id title } nextAfter
      }
    }"#;
    let tenant_id = Uuid::new_v4();
    let db = setup_db(tenant_id).await?;
    enable_pages_module(&db, tenant_id).await?;
    let fixture = create_reviewed_published_page(&db, event_bus(&db), tenant_id).await?;
    let manager = schema(
        &db,
        tenant_id,
        Some("web"),
        Some(auth(tenant_id, vec![Permission::PAGES_MANAGE])),
    );
    let default_usage = execute(
        &manager,
        &USAGE.replace("site", "default"),
        json!({ "locale": "en" }),
    )
    .await?;
    assert_eq!(
        default_usage["pageTemplatePublishedUsage"]["items"][0]["id"],
        json!(fixture.page_id.to_string())
    );
    assert_eq!(
        default_usage["pageTemplatePublishedUsage"]["items"]
            .as_array()
            .unwrap()
            .len(),
        1
    );
    let service = support::page_service(db.clone(), event_bus(&db));
    let system = SecurityContext::system();
    PageTemplateService::new(db.clone())
        .with_builder_computations_host(Some(&support::builder_host(db.clone())))
        .save(tenant_id, &system, "site", "en", vec![], vec![], None)
        .await?;
    let published = service
        .get(tenant_id, system.clone(), fixture.page_id)
        .await?;
    service
        .patch_metadata(
            tenant_id,
            system.clone(),
            fixture.page_id,
            rustok_pages::PatchPageMetadataInput {
                expected_version: published.version,
                translations: None,
                template: Some("site".into()),
                channel_slugs: None,
            },
        )
        .await?;
    service
        .create(
            tenant_id,
            system,
            CreatePageInput {
                translations: vec![PageTranslationInput {
                    locale: "en".into(),
                    title: "Not published".into(),
                    slug: Some("not-published".into()),
                    meta_title: None,
                    meta_description: None,
                }],
                body: None,
                template: Some("site".into()),
                channel_slugs: None,
                publish: false,
            },
        )
        .await?;

    let page = execute(&manager, USAGE, json!({ "locale": "en" })).await?;
    let report = &page["pageTemplatePublishedUsage"];
    assert_eq!(report["locale"], json!("en"));
    assert_eq!(report["items"].as_array().expect("usage rows").len(), 1);
    assert_eq!(report["items"][0]["id"], json!(fixture.page_id.to_string()));
    assert_eq!(report["nextAfter"], Value::Null);

    for variables in [
        json!({ "locale": "en-GB" }),
        json!({ "locale": "en", "after": fixture.page_id }),
    ] {
        let next = execute(&manager, USAGE, variables).await?;
        assert_eq!(next["pageTemplatePublishedUsage"]["items"], json!([]));
    }
    for unauthorized in [None, Some(auth(tenant_id, vec![Permission::PAGES_READ]))] {
        let response = schema(&db, tenant_id, Some("web"), unauthorized)
            .execute(
                GraphqlRequest::new(USAGE)
                    .variables(Variables::from_json(json!({ "locale": "en" }))),
            )
            .await;
        assert_eq!(response.errors.len(), 1, "{response:?}");
    }
    Ok(())
}

#[tokio::test]
async fn layout_deletion_report_includes_drafts_and_archives_once_across_locales() -> TestResult<()>
{
    const REPORT: &str = r#"query Blockers($after: UUID) {
      pageTemplateDeletionBlockers(key: "Site:Main", preferredLocale: "fr-ca", after: $after) {
        preferredLocale items { id title locale status } nextAfter
      }
    }"#;
    let tenant = Uuid::new_v4();
    let other = Uuid::new_v4();
    let db = setup_db(tenant).await?;
    enable_pages_module(&db, tenant).await?;
    db.execute_raw(Statement::from_sql_and_values(
        DbBackend::Sqlite,
        "INSERT INTO tenants (id) VALUES (?)",
        [other.into()],
    ))
    .await?;
    // IDs sort deterministically. Row 1 has two translations; row 2 has only a
    // different language; row 3 has no translation but still blocks deletion.
    for index in 1..=28_u128 {
        let owner = if index == 28 { other } else { tenant };
        let key = if index == 27 {
            "site:main"
        } else {
            "Site:Main"
        };
        let status = match index {
            2 => "archived",
            3 => "published",
            _ => "draft",
        };
        let id = Uuid::from_u128(index);
        page::ActiveModel {
            id: Set(id),
            tenant_id: Set(owner),
            author_id: Set(None),
            status: Set(status.into()),
            template: Set(key.into()),
            metadata: Set(json!({})),
            created_at: Set(Utc::now().into()),
            updated_at: Set(Utc::now().into()),
            published_at: Set(None),
            archived_at: Set(None),
            version: Set(1),
        }
        .insert(&db)
        .await?;
        let locales: &[&str] = match index {
            1 => &["en", "fr-CA"],
            2 => &["it"],
            _ => &[],
        };
        for &locale in locales {
            rustok_pages::entities::page_translation::ActiveModel {
                id: Set(Uuid::new_v4()),
                page_id: Set(id),
                tenant_id: Set(owner),
                locale: Set(locale.into()),
                title: Set(format!("Page {index} {locale}")),
                slug: Set(format!("page-{index}")),
                meta_title: Set(None),
                meta_description: Set(None),
                revision: Set(1),
            }
            .insert(&db)
            .await?;
        }
    }

    let layouts = PageTemplateService::new(db.clone())
        .with_builder_computations_host(Some(&support::builder_host(db.clone())));
    let system = SecurityContext::system();
    let layout = layouts
        .save(tenant, &system, "Site:Main", "fr-CA", vec![], vec![], None)
        .await?;
    let denied = layouts
        .delete(tenant, &system, "Site:Main", "fr-CA", layout.revision)
        .await
        .expect_err("the same assignments must block deletion");
    assert!(matches!(denied, rustok_pages::PagesError::Rich(rich)
        if rich.error_code.as_deref() == Some("PAGE_LAYOUT_IN_USE")));

    let manager = schema(
        &db,
        tenant,
        None,
        Some(auth(tenant, vec![Permission::PAGES_MANAGE])),
    );
    let first = execute(&manager, REPORT, json!({})).await?;
    let first = &first["pageTemplateDeletionBlockers"];
    let rows = first["items"].as_array().expect("blocker rows");
    assert_eq!(first["preferredLocale"], "fr-CA");
    assert_eq!(rows.len(), 25);
    assert_eq!(
        rows[0],
        json!({"id":Uuid::from_u128(1), "title":"Page 1 fr-CA", "locale":"fr-CA", "status":"draft"})
    );
    assert_eq!(
        rows[1],
        json!({"id":Uuid::from_u128(2), "title":"Page 2 it", "locale":"it", "status":"archived"})
    );
    assert_eq!(
        rows[2],
        json!({"id":Uuid::from_u128(3), "title":null, "locale":null, "status":"published"})
    );
    assert_eq!(first["nextAfter"], json!(Uuid::from_u128(25)));
    let last = execute(&manager, REPORT, json!({"after":first["nextAfter"]})).await?;
    let last = &last["pageTemplateDeletionBlockers"];
    assert_eq!(
        last["items"],
        json!([{"id":Uuid::from_u128(26), "title":null, "locale":null, "status":"draft"}])
    );
    assert_eq!(last["nextAfter"], Value::Null);

    for unauthorized in [
        None,
        Some(auth(tenant, vec![Permission::PAGES_READ])),
        Some(auth(other, vec![Permission::PAGES_MANAGE])),
    ] {
        let response = schema(&db, tenant, None, unauthorized)
            .execute(REPORT)
            .await;
        assert_eq!(response.errors.len(), 1, "{response:?}");
    }
    Ok(())
}

#[tokio::test]
async fn saved_preview_is_exact_scoped_and_read_only_without_template_manage() -> TestResult<()> {
    const PREVIEW: &str = "query Review($id: UUID!, $locale: String!) {
      savedPagePreview(id: $id, locale: $locale) { document page { id body { locale state } } }
    }";

    const ASSIGNED: &str = "query Assigned($id: UUID!, $locale: String!, $document: String!) {
      previewAssignedPageLayout(id: $id, locale: $locale, document: $document)
    }";

    let tenant_id = Uuid::new_v4();
    let db = setup_db(tenant_id).await?;
    let fixture = create_reviewed_published_page(&db, event_bus(&db), tenant_id).await?;
    enable_pages_module(&db, tenant_id).await?;
    let owner = Uuid::new_v4();
    let system = SecurityContext::system();
    let service = support::page_service(db.clone(), event_bus(&db));
    let body = service
        .get(tenant_id, system.clone(), fixture.page_id)
        .await?
        .body
        .expect("working body");
    let mut project: Value = serde_json::from_str(&body.content)?;
    project["pages"][0]["component"]["components"][0]["content"] = json!("Unpublished edit");
    let mut transient = project.clone();
    transient["pages"][0]["component"]["components"][0]["content"] = json!("Unsaved preview text");
    let transient = transient.to_string();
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
    let revision = saved.body.expect("saved working body").updated_at;

    SiteSymbolService::new(db.clone())
        .save(
            tenant_id,
            &system,
            SaveSiteSymbolInput {
                expected_revision: None,
                symbol_id: "review-header".into(),
                locale: "en".into(),
                name: None,
                content: json!({
                    "components": [{ "id": "header-copy", "type": "text", "content": "Review header" }]
                }),
            },
        )
        .await?;
    PageTemplateService::new(db.clone())
        .with_builder_computations_host(Some(&support::builder_host(db.clone())))
        .save(
            tenant_id,
            &system,
            "review-layout",
            "en",
            vec!["review-header".into()],
            vec![],
            None,
        )
        .await?;
    // Simulate a layout already assigned by a tenant manager. The reviewer
    // cannot choose another layout or supply their own document on this query.
    let mut page: page::ActiveModel = page::Entity::find_by_id(fixture.page_id)
        .one(&db)
        .await?
        .expect("published page")
        .into();
    page.template = Set("review-layout".into());
    page.author_id = Set(Some(owner));
    page.update(&db).await?;

    let variables = |locale: &str| json!({ "id": fixture.page_id.to_string(), "locale": locale });
    let grants = vec![Permission::PAGES_READ, Permission::PAGES_UPDATE];
    let editor = schema(
        &db,
        tenant_id,
        Some("web"),
        Some(auth_with_grant(tenant_id, owner, "direct", grants.clone())),
    );
    let data = execute(&editor, PREVIEW, variables("en")).await?;
    let preview = &data["savedPagePreview"];
    assert_eq!(preview["page"]["id"], json!(fixture.page_id.to_string()));
    assert_eq!(preview["page"]["body"]["locale"], json!("en"));
    assert_eq!(preview["page"]["body"]["state"], json!("draft"));
    let document = preview["document"].as_str().expect("composed document");
    assert!(document.contains("Unpublished edit"));
    assert!(document.contains("Review header"));
    for missing in ["en-GB", "fr"] {
        let data = execute(&editor, PREVIEW, variables(missing)).await?;
        assert_eq!(data["savedPagePreview"], Value::Null);
    }

    let assigned_variables = |locale: &str, document: &str| json!({ "id": fixture.page_id.to_string(), "locale": locale, "document": document });
    let assigned = execute(&editor, ASSIGNED, assigned_variables("en", &transient)).await?;
    let assigned_document = assigned["previewAssignedPageLayout"]
        .as_str()
        .expect("assigned preview contains the transient document");
    assert!(assigned_document.contains("Unsaved preview text"));
    assert!(assigned_document.contains("Review header"));
    let repeated = execute(
        &editor,
        ASSIGNED,
        assigned_variables("en", assigned_document),
    )
    .await?;
    assert_eq!(
        repeated["previewAssignedPageLayout"],
        json!(assigned_document)
    );
    let missing = execute(&editor, ASSIGNED, assigned_variables("en-GB", &transient)).await?;
    assert_eq!(missing["previewAssignedPageLayout"], Value::Null);

    let arbitrary_preview = editor.execute(
        r#"query { previewPageTemplateDocument(key: "review-layout", locale: "en", document: "{}") }"#,
    ).await;
    assert_eq!(arbitrary_preview.errors[0].message, "Permission denied");

    for forbidden in [
        None,
        Some(auth(tenant_id, vec![Permission::PAGES_READ])),
        Some(auth(tenant_id, grants.clone())),
        Some(auth_with_grant(
            tenant_id,
            owner,
            "client_credentials",
            grants.clone(),
        )),
        Some(auth_with_grant(Uuid::new_v4(), owner, "direct", grants)),
    ] {
        let client = schema(&db, tenant_id, Some("web"), forbidden);
        let response = client
            .execute(GraphqlRequest::new(PREVIEW).variables(Variables::from_json(variables("en"))))
            .await;
        assert_eq!(response.errors.len(), 1, "{response:?}");
        assert_eq!(response.data.into_json()?["savedPagePreview"], Value::Null);
        let response = client
            .execute(
                GraphqlRequest::new(ASSIGNED)
                    .variables(Variables::from_json(assigned_variables("en", &transient))),
            )
            .await;
        assert_eq!(response.errors.len(), 1, "{response:?}");
        assert_eq!(
            response.data.into_json()?["previewAssignedPageLayout"],
            Value::Null
        );
    }

    let unchanged = service.get(tenant_id, system, fixture.page_id).await?;
    assert_eq!(
        unchanged.body.expect("working copy remains").updated_at,
        revision
    );
    let storefront = page_by_slug(&schema(&db, tenant_id, Some("web"), None)).await?;
    assert_eq!(
        storefront["landing"]["artifactHash"],
        json!(fixture.artifact_hash)
    );
    Ok(())
}

#[tokio::test]
async fn an_unpublished_page_does_not_exist_for_visitors() -> TestResult<()> {
    let tenant_id = Uuid::new_v4();
    let db = setup_db(tenant_id).await?;
    enable_pages_module(&db, tenant_id).await?;
    let page_id = create_unpublished_page(&db, tenant_id).await?;
    let by_id = json!({ "id": page_id.to_string(), "locale": "en" });

    // Neither an anonymous reader nor a signed-in customer learns that the id is taken: the
    // read answers `null`, not a permission error.
    let customer = auth(tenant_id, role_permissions(&UserRole::Customer));
    for visitor in [None, Some(customer)] {
        let visitor_schema = schema(&db, tenant_id, Some("web"), visitor);
        let data = execute(&visitor_schema, PAGE_BY_ID_QUERY, by_id.clone()).await?;
        assert_eq!(data["page"], Value::Null);
        let data = execute(
            &visitor_schema,
            PAGE_BY_SLUG_QUERY,
            json!({ "slug": "upcoming", "locale": "en" }),
        )
        .await?;
        assert_eq!(data["pageBySlug"], Value::Null);
    }

    let author = auth(tenant_id, role_permissions(&UserRole::Manager));
    let author_schema = schema(&db, tenant_id, Some("web"), Some(author));
    let data = execute(&author_schema, PAGE_BY_ID_QUERY, by_id).await?;
    assert_eq!(data["page"]["id"], json!(page_id.to_string()));
    assert_eq!(data["page"]["savedDraftLocales"], json!([]));
    assert_eq!(data["page"]["landing"], Value::Null);

    // The by-slug read is the storefront route lookup: it resolves published pages only,
    // for an author too. An unpublished page is read by id.
    let data = execute(
        &author_schema,
        PAGE_BY_SLUG_QUERY,
        json!({ "slug": "upcoming", "locale": "en" }),
    )
    .await?;
    assert_eq!(data["pageBySlug"], Value::Null);
    Ok(())
}

#[tokio::test]
async fn a_warm_landing_cache_still_observes_the_current_binding() -> TestResult<()> {
    let tenant_id = Uuid::new_v4();
    let db = setup_db(tenant_id).await?;
    let fixture = create_reviewed_published_page(&db, event_bus(&db), tenant_id).await?;
    enable_pages_module(&db, tenant_id).await?;
    let port = Arc::new(RecordingCachePort::default());
    let cache = PagesCacheReadRuntime::new(port.clone());
    let public = schema_with_cache(&db, tenant_id, Some("web"), None, Some(cache.clone()));

    let miss = page_by_slug(&public).await?;
    assert_eq!(
        miss["landing"]["artifactHash"],
        json!(fixture.artifact_hash)
    );
    assert_eq!(
        port.put_ttls(),
        vec![Duration::from_secs(PAGES_STOREFRONT_CACHE_TTL_SECS)]
    );

    // The entry belongs to one channel: an author on another channel gets no landing and
    // leaves no entry ("no landing" is never stored).
    let author = auth(tenant_id, role_permissions(&UserRole::Manager));
    let on_other_channel = page_by_slug(&schema_with_cache(
        &db,
        tenant_id,
        Some("mobile"),
        Some(author),
        Some(cache),
    ))
    .await?;
    assert_eq!(on_other_channel["landing"], Value::Null);
    assert_eq!(port.put_ttls().len(), 1);

    let hit = page_by_slug(&public).await?;
    assert_eq!(hit["landing"], miss["landing"]);
    assert_eq!(port.put_ttls().len(), 1);

    port.fail_reads(true);
    let degraded = page_by_slug(&public).await?;
    assert_eq!(degraded["landing"], miss["landing"]);
    port.fail_reads(false);

    page_published_landing_artifact::Entity::delete_by_id(fixture.body_id)
        .exec(&db)
        .await?;
    let after_removal = page_by_slug(&public).await?;
    assert_eq!(after_removal["landing"], Value::Null);
    assert_eq!(port.put_ttls().len(), 2);
    Ok(())
}

#[derive(Default)]
struct CacheState {
    values: std::collections::HashMap<String, Vec<u8>>,
    put_ttls: Vec<Duration>,
    fail_reads: bool,
}

#[derive(Default)]
struct RecordingCachePort {
    state: Mutex<CacheState>,
}

impl RecordingCachePort {
    fn state(&self) -> std::sync::MutexGuard<'_, CacheState> {
        self.state
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
    }

    fn put_ttls(&self) -> Vec<Duration> {
        self.state().put_ttls.clone()
    }

    fn fail_reads(&self, fail: bool) {
        self.state().fail_reads = fail;
    }
}

#[async_trait]
impl PagesCacheReadPort for RecordingCachePort {
    async fn generation_snapshot(
        &self,
        _tenant_id: Uuid,
    ) -> Result<PageCacheGenerationSnapshot, PageCacheError> {
        Err(PageCacheError::Provider(
            "Public reads must use the owner binding".into(),
        ))
    }

    async fn get(&self, key: &str) -> Result<Option<Vec<u8>>, PageCacheError> {
        let state = self.state();
        if state.fail_reads {
            return Err(PageCacheError::InvalidRequest(
                "injected cache read failure".to_string(),
            ));
        }
        Ok(state.values.get(key).cloned())
    }

    async fn put(&self, key: String, value: Vec<u8>, ttl: Duration) -> Result<(), PageCacheError> {
        let mut state = self.state();
        state.put_ttls.push(ttl);
        state.values.insert(key, value);
        Ok(())
    }
}

fn event_bus(db: &DatabaseConnection) -> TransactionalEventBus {
    TransactionalEventBus::new(Arc::new(OutboxTransport::new(db.clone())))
}

fn role_permissions(role: &UserRole) -> Vec<Permission> {
    Rbac::permissions_for_role(role).iter().copied().collect()
}

fn auth(tenant_id: Uuid, permissions: Vec<Permission>) -> AuthContext {
    auth_with_grant(tenant_id, Uuid::new_v4(), "direct", permissions)
}

fn auth_with_grant(
    tenant_id: Uuid,
    subject_id: Uuid,
    grant_type: &str,
    permissions: Vec<Permission>,
) -> AuthContext {
    AuthContext {
        user_id: subject_id,
        session_id: Uuid::new_v4(),
        tenant_id,
        permissions,
        client_id: None,
        scopes: Vec::new(),
        grant_type: grant_type.to_string(),
    }
}

// The fixture tests Pages' visibility, not Channel persistence or Modules policy.
// Supply both authoritative host ports so only a verified exact Channel reaches Pages.
struct LandingFixtureHost(Uuid);

fn fixture_channel_id(slug: &str) -> Option<Uuid> {
    match slug {
        "web" => Some(Uuid::from_u128(1)),
        "mobile" => Some(Uuid::from_u128(2)),
        _ => None,
    }
}

#[async_trait]
impl ActiveChannelSelectionPort for LandingFixtureHost {
    async fn resolve_active_selection(
        &self,
        context: PortContext,
        selector: ChannelSelection,
    ) -> Result<ActiveChannelSelection, PortError> {
        assert_eq!(context.tenant_id, self.0.to_string());
        assert!(
            context
                .claims
                .iter()
                .any(|claim| claim == CHANNEL_ACTIVE_SELECTION_CLAIM)
        );
        assert_eq!(context.deadline_ms, Some(2000));
        let ChannelSelection::IdAndSlug { id, slug } = selector else {
            panic!("Pages must verify the exact resolved channel identity");
        };
        if fixture_channel_id(&slug) != Some(id) {
            return Err(PortError::validation(
                "fixture.channel_invalid",
                "Unknown fixture channel",
            ));
        }
        Ok(ActiveChannelSelection {
            tenant_id: self.0,
            id,
            slug,
        })
    }
}

#[async_trait]
impl ModuleEffectivePolicyReader for LandingFixtureHost {
    async fn resolve(
        &self,
        tenant_id: Uuid,
    ) -> Result<ModuleEffectivePolicyView, ModuleEffectivePolicyReaderError> {
        assert_eq!(tenant_id, self.0);
        Ok(ModuleEffectivePolicyView {
            policy_revision: "landing-fixture".into(),
            decisions: vec![ModuleEffectivePolicyDecisionView {
                module_slug: "pages".into(),
                enabled: true,
                selection_source: ModuleEffectivePolicySelectionSource::TenantOverride,
                policy_revision: "landing-fixture".into(),
                denial_reasons: vec![],
            }],
        })
    }
}

fn schema(
    db: &DatabaseConnection,
    tenant_id: Uuid,
    channel_slug: Option<&str>,
    auth: Option<AuthContext>,
) -> PagesSchema {
    schema_with_cache(db, tenant_id, channel_slug, auth, None)
}

fn schema_with_cache(
    db: &DatabaseConnection,
    tenant_id: Uuid,
    channel_slug: Option<&str>,
    auth: Option<AuthContext>,
    cache: Option<PagesCacheReadRuntime>,
) -> PagesSchema {
    schema_with_host(
        db,
        tenant_id,
        channel_slug,
        auth,
        cache,
        support::builder_host(db.clone()),
    )
}

fn schema_with_host(
    db: &DatabaseConnection,
    tenant_id: Uuid,
    channel_slug: Option<&str>,
    auth: Option<AuthContext>,
    cache: Option<PagesCacheReadRuntime>,
    host: rustok_api::HostRuntimeContext,
) -> PagesSchema {
    let selected = Arc::new(LandingFixtureHost(tenant_id));
    let channel_provider: Arc<dyn ActiveChannelSelectionPort> = selected.clone();
    let host = host
        .with_shared_value(channel_provider)
        .with_shared_value(SharedModuleEffectivePolicyReader(selected));
    let builder = Schema::build(
        PagesQuery::default(),
        PagesMutation::default(),
        EmptySubscription,
    )
    .data(db.clone())
    .data(GraphqlRuntimeInputs::new(host))
    .data(event_bus(db))
    .data(TenantContext {
        id: tenant_id,
        name: "Pages public landing".to_string(),
        slug: format!("pages-landing-{tenant_id}"),
        domain: None,
        settings: json!({}),
        default_locale: "en".to_string(),
        is_active: true,
    })
    .data(RequestContext {
        tenant_id,
        user_id: auth.as_ref().map(|auth| auth.user_id),
        channel_id: channel_slug.and_then(fixture_channel_id),
        channel_slug: channel_slug.map(ToOwned::to_owned),
        channel_resolution_source: channel_slug.map(|_| ChannelResolutionSource::Host),
        locale: "en".to_string(),
        correlation_id: "pages-public-landing".to_string(),
    });
    let builder = if let Some((slug, id)) =
        channel_slug.and_then(|slug| fixture_channel_id(slug).map(|id| (slug, id)))
    {
        builder.data(fixture_language_policy(
            tenant_id,
            id,
            slug,
            &["en", "fr", "en-GB"],
            "en",
        ))
    } else {
        builder
    };
    let builder = match cache {
        Some(cache) => {
            builder.data(PagesGraphqlRuntimeData::default().with_cache_read_runtime(cache))
        }
        None => builder,
    };
    match auth {
        Some(auth) => builder.data(auth).finish(),
        None => builder.finish(),
    }
}

fn fixture_language_policy(
    tenant_id: Uuid,
    channel_id: Uuid,
    slug: &str,
    locales: &[&str],
    default: &str,
) -> rustok_channel_ports::ChannelLocaleProjection {
    rustok_channel_ports::ChannelLocaleProjection {
        tenant_id,
        channel_id,
        slug: slug.into(),
        is_active: true,
        configuration: rustok_channel_ports::ChannelLocaleConfiguration {
            revision: 1,
            policy: rustok_channel_ports::ChannelLocalePolicy {
                locales: locales
                    .iter()
                    .map(|tag| rustok_api::RuntimeLocale::new(tag).unwrap())
                    .collect(),
                default_locale: rustok_api::RuntimeLocale::new(default).unwrap(),
                fallbacks: Default::default(),
            },
        },
    }
}

async fn execute(schema: &PagesSchema, query: &str, variables: Value) -> TestResult<Value> {
    let response = schema
        .execute(GraphqlRequest::new(query).variables(Variables::from_json(variables)))
        .await;
    if !response.errors.is_empty() {
        return Err(std::io::Error::other(format!("GraphQL errors: {:?}", response.errors)).into());
    }
    Ok(response.data.into_json()?)
}

async fn page_by_slug(schema: &PagesSchema) -> TestResult<Value> {
    let data = execute(
        schema,
        PAGE_BY_SLUG_QUERY,
        json!({ "slug": "home", "locale": "en" }),
    )
    .await?;
    let page = data["pageBySlug"].clone();
    if page.is_null() {
        return Err(std::io::Error::other("pageBySlug did not resolve the published page").into());
    }
    Ok(page)
}

/// Enables the Pages module for the tenant, as the tenant module registry does in a host.
async fn enable_pages_module(db: &DatabaseConnection, tenant_id: Uuid) -> TestResult<()> {
    let now = Utc::now().to_rfc3339();
    db.execute_raw(Statement::from_sql_and_values(
        DbBackend::Sqlite,
        "INSERT INTO tenant_modules \
            (id, tenant_id, module_slug, enabled, settings, created_at, updated_at) \
            VALUES (?, ?, ?, ?, ?, ?, ?)",
        [
            Uuid::new_v4().to_string().into(),
            tenant_id.into(),
            "pages".into(),
            true.into(),
            "{}".into(),
            now.clone().into(),
            now.into(),
        ],
    ))
    .await?;
    Ok(())
}

async fn create_unpublished_page(db: &DatabaseConnection, tenant_id: Uuid) -> TestResult<Uuid> {
    let page = support::page_service(db.clone(), event_bus(db))
        .create(
            tenant_id,
            SecurityContext::system(),
            CreatePageInput {
                translations: vec![PageTranslationInput {
                    locale: "en".to_string(),
                    title: "Upcoming".to_string(),
                    slug: Some("upcoming".to_string()),
                    meta_title: None,
                    meta_description: None,
                }],
                template: Some("default".to_string()),
                body: None,
                channel_slugs: None,
                publish: false,
            },
        )
        .await?;
    Ok(page.id)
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
    create_reviewed_published_page_with_layout(db, event_bus, tenant_id, "default").await
}

async fn create_reviewed_published_page_with_layout(
    db: &DatabaseConnection,
    event_bus: TransactionalEventBus,
    tenant_id: Uuid,
    template: &str,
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
                template: Some(template.to_string()),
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
        "public-landing-graphql",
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
                idempotency_key: "public-landing-graphql-v1".to_string(),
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
        artifact_hash: artifact.artifact_hash,
        document_html: artifact.document_html,
    })
}

async fn setup_db(tenant_id: Uuid) -> TestResult<DatabaseConnection> {
    let database_url = format!(
        "sqlite:file:pages_public_landing_graphql_{}?mode=memory&cache=shared",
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
