use super::*;
use rustok_api::module_policy::{
    ModuleEffectivePolicyReader, ModuleEffectivePolicyReaderError,
    SharedModuleEffectivePolicyReader,
};
use rustok_api::{
    ModuleEffectivePolicyDecisionView, ModuleEffectivePolicySelectionSource,
    ModuleEffectivePolicyView,
};
use rustok_events::{DomainEvent, EventEnvelope};

use async_graphql::{EmptySubscription, Request, Schema, Variables};
use axum::{body::Body, http::StatusCode};
use rustok_api::{
    Action, AuthContext, AuthContextExtension, Permission, Resource, TenantContext,
    TenantContextExtension, graphql::GraphqlRuntimeInputs,
};
use rustok_pages::{PagesMutation, PagesQuery};
use rustok_test_utils::response::{GraphqlCheck, axum::collect};
use serde_json::Value;
use tower::ServiceExt;

struct FixturePolicy(DatabaseConnection);
#[async_trait::async_trait]
impl ModuleEffectivePolicyReader for FixturePolicy {
    async fn resolve(
        &self,
        id: Uuid,
    ) -> Result<ModuleEffectivePolicyView, ModuleEffectivePolicyReaderError> {
        let enabled = rustok_api::is_tenant_module_enabled(&self.0, id, "pages")
            .await
            .map_err(|_| ModuleEffectivePolicyReaderError::Unavailable)?;
        Ok(ModuleEffectivePolicyView {
            policy_revision: "repair".into(),
            decisions: vec![ModuleEffectivePolicyDecisionView {
                module_slug: "pages".into(),
                enabled,
                selection_source: ModuleEffectivePolicySelectionSource::TenantOverride,
                policy_revision: "repair".into(),
                denial_reasons: vec![],
            }],
        })
    }
}

#[derive(Clone, Copy)]
enum Wire {
    Rest,
    Graphql,
}
use Wire::*;

#[derive(Clone, Copy)]
enum Command {
    Rebuild,
    Activate,
}
use Command::*;

struct Fixture {
    db: DatabaseConnection,
    tenant: TenantContext,
    auth: AuthContext,
    page: PublishedFixture,
    rebuild: Option<Uuid>,
    app: axum::Router,
    schema: Schema<PagesQuery, PagesMutation, EmptySubscription>,
}

fn tenant(id: Uuid) -> TenantContext {
    TenantContext {
        id,
        name: "Repair".into(),
        slug: format!("repair-{id}"),
        domain: None,
        settings: json!({}),
        default_locale: "en".into(),
        is_active: true,
    }
}

impl Fixture {
    async fn new(command: Command) -> TestResult<Self> {
        let id = Uuid::new_v4();
        let db = setup_db(id).await?;
        let service = page_service(&db);
        let (page, rebuild) = match command {
            Rebuild => (publish_fixture(&service, &db, id).await?, None),
            Activate => {
                let f = rebuild_fixture(&service, &db, id).await?;
                (f.published, Some(f.rebuilt.operation_id))
            }
        };
        let bus = TransactionalEventBus::new(Arc::new(OutboxTransport::new(db.clone())));
        let host = support::builder_host(db.clone())
            .with_shared_value(bus.clone())
            .with_shared_value(SharedModuleEffectivePolicyReader(Arc::new(FixturePolicy(
                db.clone(),
            ))));
        let app = rustok_pages::http::axum_router(&host)?;
        let schema = Schema::build(
            PagesQuery::default(),
            PagesMutation::default(),
            EmptySubscription,
        )
        .data(db.clone())
        .data(bus)
        .data(GraphqlRuntimeInputs::new(host))
        .finish();
        let auth = AuthContext {
            tenant_id: id,
            user_id: Uuid::new_v4(),
            session_id: Uuid::new_v4(),
            permissions: vec![Permission::new(Resource::Pages, Action::Manage)],
            client_id: None,
            scopes: vec![],
            grant_type: "direct".into(),
        };
        let f = Self {
            db,
            tenant: tenant(id),
            auth,
            page,
            rebuild,
            app,
            schema,
        };
        f.enable(id).await?;
        Ok(f)
    }
    async fn enable(&self, id: Uuid) -> TestResult<()> {
        self.db.execute_raw(Statement::from_sql_and_values(DbBackend::Sqlite,
     "INSERT INTO tenant_modules (id,tenant_id,module_slug,enabled,settings,created_at,updated_at) VALUES (?,?,'pages',1,'{}',CURRENT_TIMESTAMP,CURRENT_TIMESTAMP)",
     [Uuid::new_v4().into(),id.into()])).await?;
        Ok(())
    }
    async fn state(&self) -> TestResult<RepairState> {
        repair_state(&self.db, self.tenant.id, self.page.page_id).await
    }
    fn input(&self) -> Value {
        match self.rebuild {
            Some(id) => {
                json!({"rebuild_operation_id":id,"expected_version":self.page.page_version,"expected_current_artifact_id":self.page.original_artifact_id,"idempotency_key":"activate-transport"})
            }
            None => {
                json!({"source_id":self.page.source.id,"expected_provenance_hash":self.page.source.provenance_hash,"runtime":reviewed_input(&self.page.reviewed),"idempotency_key":"rebuild-transport"})
            }
        }
    }
    async fn request(
        &self,
        wire: Wire,
        actor: &AuthContext,
        body: Value,
        expected: Option<(StatusCode, &str)>,
    ) -> TestResult<Value> {
        let id = self.page.page_id;
        let scope = tenant(actor.tenant_id);
        let (route, field, query) = if self.rebuild.is_some() {
            (
                "activate",
                "activateRebuiltPageArtifact",
                r#"mutation($id: UUID!, $input: ActivateGqlRebuiltPageArtifactInput!){
       activateRebuiltPageArtifact(id:$id,input:$input){operation_id:operationId page_id:pageId locale version rebuild_operation_id:rebuildOperationId
         previous_artifact_id:previousArtifactId replacement_artifact_id:replacementArtifactId replacement_artifact_hash:replacementArtifactHash
         replacement_materialization_hash:replacementMaterializationHash replayed replaced_at:replacedAt}}"#,
            )
        } else {
            (
                "rebuild",
                "rebuildPageArtifact",
                r#"mutation($id: UUID!, $input: RebuildGqlPageArtifactInput!){
       rebuildPageArtifact(id:$id,input:$input){operation_id:operationId page_id:pageId locale source_artifact_id:sourceArtifactId
         rebuilt_artifact_id:rebuiltArtifactId artifact_hash:artifactHash materialization_hash:materializationHash replayed rebuilt_at:rebuiltAt}}"#,
            )
        };
        match wire {
            Rest => {
                let mut request =
                    axum::http::Request::post(format!("/api/admin/pages/{id}/artifacts/{route}"))
                        .header("content-type", "application/json")
                        .body(Body::from(serde_json::to_vec(&body)?))?;
                request
                    .extensions_mut()
                    .insert(TenantContextExtension(scope));
                request
                    .extensions_mut()
                    .insert(AuthContextExtension(actor.clone()));
                let response = self.app.clone().oneshot(request).await?;
                let response = collect(
                    "pages repair",
                    expected.map_or(StatusCode::OK, |e| e.0),
                    response,
                    8192,
                )
                .await?;
                let value: Value = response.check().json()?;
                if let Some((_, code)) = expected {
                    assert_eq!(
                        value["code"],
                        if code == "PERMISSION_DENIED" {
                            "PAGES_PERMISSION_DENIED"
                        } else {
                            code
                        }
                    );
                    assert_eq!(value.as_object().unwrap().len(), 2);
                    assert!(
                        value["message"]
                            .as_str()
                            .is_some_and(|s| !s.is_empty() && s.len() < 160)
                    );
                }
                Ok(value)
            }
            Graphql => {
                let input = if self.rebuild.is_some() {
                    json!({"expectedVersion":body["expected_version"],"rebuildOperationId":body["rebuild_operation_id"],"expectedCurrentArtifactId":body["expected_current_artifact_id"],"idempotencyKey":body["idempotency_key"]})
                } else {
                    let rt = &body["runtime"];
                    json!({"sourceId":body["source_id"],"expectedProvenanceHash":body["expected_provenance_hash"],"idempotencyKey":body["idempotency_key"],
          "runtime":{"format":rt["format"],"scenarioId":rt["scenario_id"],"reviewHash":rt["review_hash"],"context":rt["context"]}})
                };
                let request = Request::new(query)
                    .variables(Variables::from_json(json!({"id":id,"input":input})))
                    .data(scope)
                    .data(actor.clone());
                let value = serde_json::to_value(self.schema.execute(request).await)?;
                assert!(!value.to_string().contains("private receipt fault"));
                let check = GraphqlCheck::new("pages repair", &value)?;
                if let Some((_, code)) = expected {
                    check.assert_error_count(1)?;
                    check.error_code(0, code)?;
                    check.error_path(0, &[json!(field)])?;
                    assert_eq!(value.get("data"), Some(&Value::Null));
                } else {
                    check.assert_no_errors()?;
                }
                Ok(value["data"][field].clone())
            }
        }
    }
}

async fn scenario(command: Command, writer: Wire, reader: Wire) -> TestResult<Value> {
    let f = Fixture::new(command).await?;
    let before = f.state().await?;
    let mut denied = f.auth.clone();
    denied.permissions.clear();
    let mut foreign = f.auth.clone();
    foreign.tenant_id = Uuid::new_v4();
    f.db.execute_raw(Statement::from_sql_and_values(
        DbBackend::Sqlite,
        "INSERT INTO tenants (id) VALUES (?)",
        [foreign.tenant_id.into()],
    ))
    .await?;
    f.enable(foreign.tenant_id).await?;
    let mut bad = f.input();
    bad["idempotency_key"] = json!("");
    f.request(
        writer,
        &f.auth,
        bad,
        Some((
            StatusCode::BAD_REQUEST,
            "PAGE_ARTIFACT_REPAIR_INVALID_INPUT",
        )),
    )
    .await?;
    f.request(
        writer,
        &denied,
        f.input(),
        Some((StatusCode::FORBIDDEN, "PERMISSION_DENIED")),
    )
    .await?;
    f.request(
        writer,
        &foreign,
        f.input(),
        Some((StatusCode::NOT_FOUND, "PAGE_NOT_FOUND")),
    )
    .await?;
    assert_eq!(f.state().await?, before);
    // Fail after the owner has staged its changes, then retry the same intent.
    let (table, code) = match command {
        Rebuild => (
            "page_artifact_rebuild_operations",
            "PAGE_ARTIFACT_REBUILD_FAILED",
        ),
        Activate => (
            "page_artifact_binding_replacement_operations",
            "PAGE_ARTIFACT_BINDING_REPLACEMENT_FAILED",
        ),
    };
    f.db.execute_unprepared(&format!("CREATE TRIGGER reject_receipt BEFORE INSERT ON {table} BEGIN SELECT RAISE(ABORT,'private receipt fault'); END")).await?;
    let refusal = f
        .request(
            writer,
            &f.auth,
            f.input(),
            Some((StatusCode::INTERNAL_SERVER_ERROR, code)),
        )
        .await?;
    assert!(!refusal.to_string().contains("private receipt fault"));
    assert_eq!(f.state().await?, before);
    f.db.execute_unprepared("DROP TRIGGER reject_receipt")
        .await?;
    let prior_events = SysEvents::find()
        .all(&f.db)
        .await?
        .into_iter()
        .map(|row| row.id)
        .collect::<std::collections::HashSet<_>>();
    let receipt = f.request(writer, &f.auth, f.input(), None).await?;
    let id: Uuid = serde_json::from_value(receipt["operation_id"].clone())?;
    assert!(!id.is_nil());
    let mut after = before.clone();
    let page = &f.page;
    let source = &page.source;
    let mut expected =
        json!({"operation_id":id,"page_id":page.page_id,"locale":"en","replayed":false});
    match command {
        Rebuild => {
            let row = page_artifact_rebuild_operation::Entity::find_by_id(id)
                .one(&f.db)
                .await?
                .unwrap();
            assert_eq!(
                (row.tenant_id, row.page_id, row.source_id),
                (f.tenant.id, page.page_id, source.id)
            );
            assert_ne!(row.rebuilt_artifact_id, page.original_artifact_id);
            after.artifact_count += 1;
            after.rebuild_receipts += 1;
            expected["source_artifact_id"] = json!(page.original_artifact_id);
            expected["rebuilt_artifact_id"] = json!(row.rebuilt_artifact_id);
            expected["artifact_hash"] = json!(source.artifact_hash);
            expected["materialization_hash"] = json!(source.materialization_hash);
            expected["rebuilt_at"] = json!(row.created_at.to_string());
        }
        Activate => {
            let row = page_artifact_binding_replacement_operation::Entity::find_by_id(id)
                .one(&f.db)
                .await?
                .unwrap();
            let rebuild = page_artifact_rebuild_operation::Entity::find_by_id(f.rebuild.unwrap())
                .one(&f.db)
                .await?
                .unwrap();
            assert_eq!(
                (row.tenant_id, row.page_id, row.rebuild_operation_id),
                (f.tenant.id, page.page_id, rebuild.id)
            );
            after.page_version += 1;
            after.activation_receipts += 1;
            after.event_count += 2;
            after.binding_artifact_id = rebuild.rebuilt_artifact_id;
            expected["version"] = json!(after.page_version);
            expected["rebuild_operation_id"] = json!(rebuild.id);
            expected["previous_artifact_id"] = json!(page.original_artifact_id);
            expected["replacement_artifact_id"] = json!(rebuild.rebuilt_artifact_id);
            expected["replacement_artifact_hash"] = json!(source.artifact_hash);
            expected["replacement_materialization_hash"] = json!(source.materialization_hash);
            expected["replaced_at"] = json!(row.replaced_at.to_string());
        }
    }
    assert_eq!(receipt, expected, "rustok-api:response-field");
    let mut updates = 0;
    let mut publications = 0;
    for event in SysEvents::find()
        .all(&f.db)
        .await?
        .into_iter()
        .filter(|e| !prior_events.contains(&e.id))
    {
        let envelope: EventEnvelope = serde_json::from_value(event.payload)?;
        assert_eq!(envelope.tenant_id, f.tenant.id);
        assert_eq!(envelope.actor_id, Some(f.auth.user_id));
        let (id, kind) = match envelope.event {
            DomainEvent::NodeUpdated { node_id, kind } => {
                updates += 1;
                (node_id, kind)
            }
            DomainEvent::NodePublished { node_id, kind } => {
                publications += 1;
                (node_id, kind)
            }
            _ => panic!("unexpected repair event"),
        };
        assert_eq!(id, page.page_id);
        assert_eq!(kind, rustok_pages::PAGES_CACHE_ENTITY_KIND);
    }
    assert_eq!(
        (updates, publications),
        if f.rebuild.is_some() { (1, 1) } else { (0, 0) }
    );
    let observed = f.state().await?;
    println!(
        "rustok-api-count events {} {}",
        after.event_count - before.event_count,
        observed.event_count - before.event_count
    );
    println!(
        "rustok-api-count receipts 1 {}",
        observed.rebuild_receipts + observed.activation_receipts
            - before.rebuild_receipts
            - before.activation_receipts
    );
    assert_eq!(observed, after);
    f.request(
        reader,
        &denied,
        f.input(),
        Some((StatusCode::FORBIDDEN, "PERMISSION_DENIED")),
    )
    .await?;
    let replay = f.request(reader, &f.auth, f.input(), None).await?;
    expected["replayed"] = json!(true);
    assert_eq!(replay, expected, "rustok-api:response-field");
    if f.rebuild.is_some() {
        let mut stale = f.input();
        stale["idempotency_key"] = json!("new-activation");
        f.request(
            reader,
            &f.auth,
            stale,
            Some((
                StatusCode::CONFLICT,
                "PAGE_ARTIFACT_BINDING_REPLACEMENT_VERSION_CONFLICT",
            )),
        )
        .await?;
    }
    let mut changed = f.input();
    let code = match command {
        Rebuild => {
            changed["source_id"] = json!(Uuid::new_v4());
            "PAGE_ARTIFACT_REBUILD_IDEMPOTENCY_CONFLICT"
        }
        Activate => {
            changed["expected_version"] = json!(before.page_version + 1);
            "PAGE_ARTIFACT_BINDING_REPLACEMENT_IDEMPOTENCY_CONFLICT"
        }
    };
    f.request(reader, &f.auth, changed, Some((StatusCode::CONFLICT, code)))
        .await?;
    assert_eq!(f.state().await?, after);
    Ok(
        json!({"locale":receipt["locale"],"version":receipt.get("version"),"replay":replay["replayed"],"events":observed.event_count-before.event_count,"artifacts":observed.artifact_count-before.artifact_count,"status":observed.page_status}),
    )
}
macro_rules! cases {
    ($name:ident,$command:ident) => {
        mod $name {
            use super::*;
            #[tokio::test]
            async fn rest() -> TestResult<()> {
                scenario($command, Rest, Rest).await?;
                Ok(())
            }
            #[tokio::test]
            async fn graphql() -> TestResult<()> {
                scenario($command, Graphql, Graphql).await?;
                Ok(())
            }
            #[tokio::test]
            async fn parity() -> TestResult<()> {
                assert_eq!(
                    scenario($command, Rest, Rest).await?,
                    scenario($command, Graphql, Graphql).await?
                );
                Ok(())
            }
            #[tokio::test]
            async fn rest_to_graphql() -> TestResult<()> {
                scenario($command, Rest, Graphql).await?;
                Ok(())
            }
            #[tokio::test]
            async fn graphql_to_rest() -> TestResult<()> {
                scenario($command, Graphql, Rest).await?;
                Ok(())
            }
        }
    };
}
cases!(rebuild_artifact, Rebuild);
cases!(activate_artifact, Activate);
