//! Exercise the selected provider and both GraphQL owners in one detached schema.
use async_graphql::{EmptySubscription, MergedObject, Request, Schema};
use rustok_api::{AuthContext, Permission, TenantContext};
use rustok_automation::{
    AutomationModule,
    graphql::{AutomationMutation, AutomationQuery},
};
use rustok_core::ModuleRegistry;
use rustok_workflow::{WorkflowModule, WorkflowMutation, WorkflowQuery};
use sea_orm::{ConnectionTrait, Database, Statement};
use sea_orm_migration::SchemaManager;
use serde_json::{Value, json};
use std::sync::Arc;
use uuid::Uuid;

#[derive(Default, MergedObject)]
struct Query(WorkflowQuery, AutomationQuery);
#[derive(Default, MergedObject)]
struct Mutation(WorkflowMutation, AutomationMutation);

fn request(tenant: Uuid, doc: &str) -> Request {
    Request::new(doc)
        .data(TenantContext {
            id: tenant,
            name: "Scenario tenant".into(),
            slug: "scenario".into(),
            domain: None,
            settings: json!({}),
            default_locale: "en".into(),
            is_active: true,
        })
        .data(AuthContext {
            tenant_id: tenant,
            user_id: Uuid::new_v4(),
            session_id: Uuid::new_v4(),
            grant_type: "direct".into(),
            client_id: None,
            scopes: Vec::new(),
            permissions: vec![
                Permission::WORKFLOWS_READ,
                Permission::WORKFLOWS_CREATE,
                Permission::WORKFLOWS_EXECUTE,
                Permission::WORKFLOWS_UPDATE,
                Permission::WORKFLOW_EXECUTIONS_READ,
            ],
        })
}

#[tokio::test]
async fn template_uses_one_journal_and_withdrawal_is_tenant_local() {
    let db = Database::connect("sqlite::memory:").await.unwrap();
    for migration in rustok_workflow::migrations::migrations() {
        migration.up(&SchemaManager::new(&db)).await.unwrap();
    }
    db.execute_unprepared(
        "CREATE TABLE tenant_modules(allowed BOOLEAN NOT NULL DEFAULT TRUE, tenant_id text, module_slug text, enabled integer)",
    )
    .await
    .unwrap();
    let tenant = Uuid::new_v4();
    let other = Uuid::new_v4();
    for id in [tenant, other] {
        db.execute_raw(Statement::from_sql_and_values(
            db.get_database_backend(),
            "INSERT INTO tenant_modules (tenant_id, module_slug, enabled) VALUES (?1, 'workflow', 1), (?1, 'automation', 1)",
            [id.to_string().into()],
        ))
        .await
        .unwrap();
    }
    let registry = ModuleRegistry::new()
        .register(WorkflowModule)
        .register(AutomationModule);
    let schema = Schema::build(Query::default(), Mutation::default(), EmptySubscription)
        .data(Arc::new(registry.build_runtime_extensions().unwrap()))
        .data(db.clone())
        .finish();
    let run = async |doc: String| -> Value {
        let result = schema.execute(request(tenant, &doc)).await;
        assert!(result.errors.is_empty(), "{:?}", result.errors);
        result.data.into_json().unwrap()
    };
    let draft = run(
        r#"mutation { id:createWorkflowFromTemplate(templateId:"manual-approval",name:"Review") }"#
            .into(),
    )
    .await;
    let id = draft["id"].as_str().unwrap();
    let plan = run(format!(r#"{{workflow(id:"{id}"){{steps{{stepType}}}}}}"#)).await;
    assert_eq!(
        plan["workflow"]["steps"],
        json!([{"stepType":"CONDITION"},{"stepType":"EMIT_EVENT"}])
    );
    let generator = schema
        .execute(request(
            tenant,
            r#"mutation { generateWorkflowFromDescription(description:"Review orders") }"#,
        ))
        .await;
    assert!(
        generator
            .errors
            .iter()
            .any(|error| error.message.contains("generator unavailable"))
    );
    // Provider config reaches the installed owner before a definition write.
    for (kind, config) in [
        ("CONDITION", r#"{field:"payload.approved",operator:"eq"}"#),
        ("HTTP", r#"{url:"https://127.0.0.1/"}"#),
        ("TRANSFORM", r#"{from:"/payload/~2",to:"result"}"#),
        ("ALLOY_SCRIPT", r#"{script_name:"not-installed"}"#),
    ] {
        let edit = format!(
            r#"mutation {{ addWorkflowStep(workflowId:"{id}",input:{{position:30,stepType:{kind},config:{config},onError:STOP}}) }}"#
        );
        assert!(
            !schema
                .execute(request(tenant, &edit))
                .await
                .errors
                .is_empty(),
            "{kind}"
        );
    }
    assert_eq!(
        run(format!(r#"{{workflow(id:"{id}"){{steps{{stepType}}}}}}"#)).await,
        plan
    );
    let trigger = format!(
        r#"mutation {{ run:triggerWorkflow(id:"{id}",force:true,payload:{{approved:false}}) }}"#
    );
    let result = run(trigger.clone()).await;
    let execution = result["run"].as_str().unwrap();
    let inspect = format!(
        r#"{{run:workflowExecution(executionId:"{execution}"){{status stepExecutions{{status}}}}}}"#
    );
    assert_eq!(
        run(inspect.clone()).await["run"],
        json!({"status":"COMPLETED","stepExecutions":[{"status":"COMPLETED"}]})
    );
    db.execute_raw(Statement::from_sql_and_values(
        db.get_database_backend(),
        "UPDATE tenant_modules SET enabled=0 WHERE tenant_id=?1 AND module_slug='automation'",
        [tenant.to_string().into()],
    ))
    .await
    .unwrap();
    assert!(
        !schema
            .execute(request(tenant, &trigger))
            .await
            .errors
            .is_empty()
    );
    let catalog = "{workflowTemplates{id}}";
    assert!(
        !schema
            .execute(request(tenant, catalog))
            .await
            .errors
            .is_empty()
    );
    assert!(
        schema
            .execute(request(other, catalog))
            .await
            .errors
            .is_empty()
    );
    assert_eq!(run(inspect.clone()).await["run"]["status"], "COMPLETED");
    // A journal reader can inspect a review after Automation withdrawal,
    // but cannot make an operator decision, even on their own tenant.
    let review = format!(r#"{{review:workflowExecutionReview(executionId:"{execution}")}}"#);
    assert!(run(review).await["review"].is_null());
    let close = format!(
        r#"mutation {{closeInterruptedWorkflow(executionId:"{execution}", evidence:"Prior worker stopped and owner confirmed reversal", priorWorkerFenced:true)}}"#
    );
    let denied = schema.execute(request(tenant, &close)).await;
    assert_eq!(denied.errors.len(), 1, "{:?}", denied.errors);
    assert!(
        denied.errors[0].message.contains("permission")
            || denied.errors[0].message.contains("Permission"),
        "{:?}",
        denied.errors
    );
    let foreign = schema.execute(request(other, &inspect)).await;
    assert!(foreign.data.into_json().unwrap()["run"].is_null());
}
