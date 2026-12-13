use std::sync::OnceLock;

use serde::{Deserialize, de::DeserializeOwned};

use super::Scope;
use crate::model::{
    Decision, OrderDetails, OrderFilter, ReceiptInput, SaleOrder, UnitFilter, UnitsPage, Workspace,
};

#[derive(Clone, Copy)]
pub enum ImportError {
    Invalid,
    Denied,
    Conflict,
    Insufficient,
    TooLarge,
    Unavailable,
}

#[derive(Deserialize)]
struct Receipt {
    id: uuid::Uuid,
}

fn request(
    scope: &Scope,
    method: reqwest::Method,
    path: &str,
) -> Result<reqwest::RequestBuilder, ImportError> {
    static CLIENT: OnceLock<Result<reqwest::Client, reqwest::Error>> = OnceLock::new();
    let client = CLIENT
        .get_or_init(|| {
            let builder = reqwest::Client::builder();
            #[cfg(not(target_arch = "wasm32"))]
            let builder = builder
                .redirect(reqwest::redirect::Policy::none())
                .timeout(rustok_graphql::DEFAULT_TIMEOUT);
            builder.build()
        })
        .as_ref()
        .map_err(|_| ImportError::Unavailable)?;
    let url = reqwest::Url::parse(&rustok_graphql::graphql_url())
        .and_then(|base| base.join(path))
        .map_err(|_| ImportError::Unavailable)?;
    Ok(client
        .request(method, url)
        .bearer_auth(&scope.token)
        .header(rustok_graphql::TENANT_HEADER, &scope.tenant)
        .header(rustok_graphql::ACCEPT_LANGUAGE_HEADER, &scope.locale))
}

async fn send(request: reqwest::RequestBuilder) -> Result<reqwest::Response, ImportError> {
    let response = request.send().await.map_err(|_| ImportError::Unavailable)?;
    match response.status().as_u16() {
        200 => Ok(response),
        400 | 404 | 422 => Err(ImportError::Invalid),
        401 | 403 => Err(ImportError::Denied),
        409 => {
            #[derive(Deserialize)]
            struct Failure {
                code: String,
            }
            if response
                .json::<Failure>()
                .await
                .is_ok_and(|failure| failure.code == "DIGITAL_KEYS_INSUFFICIENT_STOCK")
            {
                Err(ImportError::Insufficient)
            } else {
                Err(ImportError::Conflict)
            }
        }
        413 => Err(ImportError::TooLarge),
        _ => Err(ImportError::Unavailable),
    }
}

async fn execute<T: DeserializeOwned>(request: reqwest::RequestBuilder) -> Result<T, ImportError> {
    send(request)
        .await?
        .json()
        .await
        .map_err(|_| ImportError::Unavailable)
}

pub async fn import_template(scope: &Scope, format: &str) -> Result<Vec<u8>, ImportError> {
    let path = format!("/api/digital-keys/imports/template/{format}");
    send(request(scope, reqwest::Method::GET, &path)?)
        .await?
        .bytes()
        .await
        .map(|bytes| bytes.to_vec())
        .map_err(|_| ImportError::Unavailable)
}

pub async fn units(scope: &Scope, filter: &UnitFilter) -> Result<UnitsPage, ImportError> {
    let mut request = request(scope, reqwest::Method::GET, "/api/digital-keys/units")?;
    if !filter.pool.is_empty() {
        request = request.query(&[("pool", filter.pool.as_str())]);
    }
    if let Some(id) = &filter.batch_id {
        request = request.query(&[("batch_id", id)]);
    }
    if let Some(cursor) = filter.cursors.last() {
        request = request.query(&[("before_id", cursor)]);
    }
    if !filter.sales_channel.is_empty() {
        request = request.query(&[("sales_channel", filter.sales_channel.as_str())]);
    }
    if let Some(from) = filter.issued_from_ms {
        request = request.query(&[("issued_from_ms", from)]);
    }
    if let Some(until) = filter.issued_until_ms {
        request = request.query(&[("issued_until_ms", until)]);
    }
    execute(request).await
}

pub async fn orders(scope: &Scope, filter: &OrderFilter) -> Result<Vec<SaleOrder>, ImportError> {
    execute(request(scope, reqwest::Method::GET, "/api/digital-keys/invoices")?.query(filter)).await
}

pub async fn reveal_unit(scope: &Scope, id: uuid::Uuid) -> Result<String, ImportError> {
    #[derive(Deserialize)]
    struct UnitSecret {
        id: uuid::Uuid,
        product_key: String,
    }
    let path = format!("/api/digital-keys/units/{id}/reveal");
    let secret: UnitSecret = execute(request(scope, reqwest::Method::POST, &path)?).await?;
    if secret.id != id || secret.product_key.is_empty() {
        return Err(ImportError::Unavailable);
    }
    Ok(secret.product_key)
}

pub async fn post_movement(
    scope: &Scope,
    operation: &str,
    id: uuid::Uuid,
) -> Result<uuid::Uuid, ImportError> {
    if !matches!(operation, "receive" | "issue") || id.is_nil() {
        return Err(ImportError::Invalid);
    }
    let path = format!("/api/digital-keys/accounting/{operation}/{id}");
    let receipt: Receipt = execute(request(scope, reqwest::Method::POST, &path)?).await?;
    Ok(receipt.id)
}

pub async fn receive(
    scope: &Scope,
    input: &ReceiptInput,
    format: &str,
    bytes: Vec<u8>,
) -> Result<(), ImportError> {
    let receipt: Receipt = execute(
        request(scope, reqwest::Method::POST, "/api/digital-keys/imports")?
            .query(input)
            .query(&[("format", format)])
            .header(reqwest::header::CONTENT_TYPE, "application/octet-stream")
            .body(bytes),
    )
    .await?;
    if receipt.id != input.id {
        return Err(ImportError::Unavailable);
    }
    Ok(())
}

pub async fn workspace(scope: &Scope) -> Result<Workspace, ImportError> {
    execute(request(
        scope,
        reqwest::Method::GET,
        "/api/digital-keys/workspace",
    )?)
    .await
}

pub async fn order_details(scope: &Scope, id: uuid::Uuid) -> Result<OrderDetails, ImportError> {
    let path = format!("/api/digital-keys/invoices/{id}");
    let detail: OrderDetails = execute(request(scope, reqwest::Method::GET, &path)?).await?;
    if detail.order.id != id.to_string() || detail.lines.is_empty() {
        return Err(ImportError::Unavailable);
    }
    Ok(detail)
}

pub async fn decide(scope: &Scope, id: uuid::Uuid, decision: Decision) -> Result<(), ImportError> {
    let action = match decision {
        Decision::Approve => "approve",
        Decision::Reject => "reject",
    };
    let path = format!("/api/digital-keys/invoices/{id}/{action}");
    let receipt: Receipt = execute(request(scope, reqwest::Method::POST, &path)?).await?;
    if receipt.id != id {
        return Err(ImportError::Unavailable);
    }
    Ok(())
}
