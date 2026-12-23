use crate::model::Request;
use rustok_graphql::{GraphqlHttpError, GraphqlRequest, execute, graphql_url};
use serde_json::{Value, json};

pub async fn request(
    token: String,
    slug: String,
    operation: Request,
) -> Result<Value, GraphqlHttpError> {
    let (document, vars) = match operation {
        Request::List => (
            "query Scenarios { workflows { id name status isProcess } }",
            json!({}),
        ),
        Request::Templates => (
            "query WorkflowTemplates { workflowTemplates { id name description category triggerConfig } }",
            json!({}),
        ),
        Request::Detail(id) => (
            "query Scenario($id:UUID!) { workflow(id:$id) {id name status description triggerConfig webhookSlug steps {id position stepType config onError timeoutMs}} workflowVersions(workflowId:$id){version createdAt} }",
            json!({"id":id}),
        ),
        Request::Instantiate { template_id, name } => (
            "mutation CreateWorkflowFromTemplate($id:String!,$name:String!){created:createWorkflowFromTemplate(templateId:$id,name:$name)}",
            json!({"id":template_id,"name":name}),
        ),
        Request::Create(input) => (
            "mutation CreateScenario($input:GqlCreateWorkflowInput!){created:createWorkflow(input:$input)}",
            json!({"input":input}),
        ),
        Request::Update(id, input) => (
            "mutation UpdateScenario($id:UUID!,$input:GqlUpdateWorkflowInput!){accepted:updateWorkflow(id:$id,input:$input)}",
            json!({"id":id,"input":input}),
        ),
        Request::Append(id, input) => (
            "mutation AppendStep($id:UUID!,$input:GqlCreateStepInput!){step:addWorkflowStep(workflowId:$id,input:$input)}",
            json!({"id":id,"input":input}),
        ),
        Request::EditStep(id, step, input) => (
            "mutation EditStep($id:UUID!,$step:UUID!,$input:GqlUpdateStepInput!){accepted:updateWorkflowStep(workflowId:$id,stepId:$step,input:$input)}",
            json!({"id":id,"step":step,"input":input}),
        ),
        Request::Remove(id, step) => (
            "mutation RemoveStep($id:UUID!,$step:UUID!){accepted:deleteWorkflowStep(workflowId:$id,stepId:$step)}",
            json!({"id":id,"step":step}),
        ),
        Request::Restore(id, version) => (
            "mutation RestoreScenario($id:UUID!,$version:Int!){accepted:restoreWorkflowVersion(workflowId:$id,version:$version)}",
            json!({"id":id,"version":version}),
        ),
        Request::Run(id, payload) => (
            "mutation RunScenario($id:UUID!,$payload:JSON!){execution:triggerWorkflow(id:$id,payload:$payload)}",
            json!({"id":id,"payload":payload}),
        ),
    };
    execute(
        &graphql_url(),
        GraphqlRequest::new(document, Some(vars)),
        Some(token),
        Some(slug),
        None,
    )
    .await
}
