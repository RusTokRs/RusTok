use rustok_graphql::{GraphqlHttpError, GraphqlRequest, execute, graphql_url};
use serde::{Deserialize, Serialize};
use uuid::Uuid;

const CHECKOUT_RECONCILIATION_QUERY: &str = r#"
query CommerceCheckoutReconciliation($id: UUID!) {
  adminCheckoutReconciliationActions(checkoutOperationId: $id) {
    id action resultStatus amount currencyCode reason evidenceRef
    operatorId approverId refundId refundStatus createdAt writeOffActionable
  }
}"#;

#[derive(Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CheckoutReconciliationEntry {
    pub id: String,
    pub action: String,
    pub result_status: String,
    pub amount: Option<String>,
    pub currency_code: Option<String>,
    pub reason: String,
    pub evidence_ref: Option<String>,
    pub operator_id: String,
    pub approver_id: Option<String>,
    pub refund_id: Option<String>,
    pub refund_status: Option<String>,
    pub created_at: String,
    pub write_off_actionable: Option<bool>,
}

#[derive(Serialize)]
struct Variables {
    id: Uuid,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Response {
    admin_checkout_reconciliation_actions: Vec<CheckoutReconciliationEntry>,
}

pub async fn fetch_checkout_reconciliation(
    id: Uuid,
    token: String,
    tenant_slug: String,
    locale: Option<String>,
) -> Result<Vec<CheckoutReconciliationEntry>, GraphqlHttpError> {
    let response: Response = execute(
        &graphql_url(),
        GraphqlRequest::new(CHECKOUT_RECONCILIATION_QUERY, Some(Variables { id })),
        Some(token),
        Some(tenant_slug),
        locale,
    )
    .await?;
    Ok(response.admin_checkout_reconciliation_actions)
}

const CHECKOUT_RECONCILIATION_QUEUE_QUERY: &str = r#"
query CommerceCheckoutReconciliationQueue {
  adminCheckoutReconciliationQueue { id orderId updatedAt }
}"#;

#[derive(Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CheckoutReconciliationQueueItem {
    pub id: Uuid,
    pub order_id: Option<Uuid>,
    pub updated_at: String,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct QueueResponse {
    admin_checkout_reconciliation_queue: Vec<CheckoutReconciliationQueueItem>,
}

pub async fn fetch_checkout_reconciliation_queue(
    token: String,
    tenant_slug: String,
    locale: Option<String>,
) -> Result<Vec<CheckoutReconciliationQueueItem>, GraphqlHttpError> {
    let response: QueueResponse = execute(
        &graphql_url(),
        GraphqlRequest::<()>::new(CHECKOUT_RECONCILIATION_QUEUE_QUERY, None),
        Some(token),
        Some(tenant_slug),
        locale,
    )
    .await?;
    Ok(response.admin_checkout_reconciliation_queue)
}
