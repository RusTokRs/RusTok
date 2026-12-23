use rustok_graphql::{GraphqlHttpError, GraphqlRequest, execute as execute_graphql, graphql_url};
use serde::{Deserialize, Serialize};

use crate::model::WorkflowSummary;

pub type TransportError = GraphqlHttpError;

const WORKFLOWS_QUERY: &str =
    "query Workflows { workflows { id tenantId name status failureCount createdAt updatedAt } }";
#[derive(Debug, Deserialize)]
struct WorkflowsResponse {
    workflows: Vec<WorkflowSummary>,
}

#[derive(Debug, Serialize)]
struct EmptyVars {}

async fn request<V, T>(
    query: &str,
    variables: V,
    token: Option<String>,
    tenant_slug: Option<String>,
) -> Result<T, TransportError>
where
    V: Serialize,
    T: for<'de> Deserialize<'de>,
{
    execute_graphql(
        &graphql_url(),
        GraphqlRequest::new(query, Some(variables)),
        token,
        tenant_slug,
        None,
    )
    .await
}

pub async fn fetch_workflows(
    token: Option<String>,
    tenant_slug: Option<String>,
) -> Result<Vec<WorkflowSummary>, TransportError> {
    let response: WorkflowsResponse =
        request(WORKFLOWS_QUERY, EmptyVars {}, token, tenant_slug).await?;
    Ok(response.workflows)
}

#[cfg(test)]
mod tests {
    use rustok_graphql::graphql_endpoint_from_base;

    #[test]
    fn graphql_endpoint_from_base_is_stable_for_host_adapters() {
        assert_eq!(
            graphql_endpoint_from_base("http://localhost:5150"),
            "http://localhost:5150/api/graphql"
        );
        assert_eq!(
            graphql_endpoint_from_base("http://localhost:5150/"),
            "http://localhost:5150/api/graphql"
        );
    }
}

pub async fn journal(
    token: String,
    slug: String,
    op: crate::model::JournalRequest,
) -> Result<serde_json::Value, TransportError> {
    use crate::model::JournalRequest::*;
    use serde_json::json;
    let (query, vars) = match op {
        Inspect(id) => (
            "query InspectWorkflow($id:UUID!){workflow(id:$id){name steps{position stepType onError}} workflowExecutions(workflowId:$id){id status startedAt error stepExecutions{stepId status error}} workflowVersions(workflowId:$id){version createdAt}}",
            json!({"id":id}),
        ),
        Wait(id) => (
            "query PendingWait($id:UUID!){workflowPendingWait(executionId:$id) workflowExecutionReview(executionId:$id) me{permissions}}",
            json!({"id":id}),
        ),
        CloseInterrupted {
            execution_id,
            evidence,
            prior_worker_fenced,
        } => (
            "mutation CloseInterrupted($id:UUID!,$evidence:String!,$fenced:Boolean!){accepted:closeInterruptedWorkflow(executionId:$id,evidence:$evidence,priorWorkerFenced:$fenced)}",
            json!({"id":execution_id,"evidence":evidence,"fenced":prior_worker_fenced}),
        ),
        Cancel(id) => (
            "mutation CancelExecution($id:UUID!){accepted:cancelWorkflowExecution(executionId:$id)}",
            json!({"id":id}),
        ),
        Signal {
            execution_id,
            step_id,
            signal,
            payload,
        } => (
            "mutation SignalExecution($id:UUID!,$step:UUID!,$signal:String!,$payload:JSON!){accepted:signalWorkflow(executionId:$id,stepId:$step,signal:$signal,payload:$payload)}",
            json!({"id":execution_id,"step":step_id,"signal":signal,"payload":payload}),
        ),
    };
    request(query, vars, Some(token), Some(slug)).await
}
