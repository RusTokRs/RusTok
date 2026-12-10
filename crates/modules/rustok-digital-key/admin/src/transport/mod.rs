mod graphql_adapter;
mod rest_adapter;

pub use graphql_adapter::{Scope, add_field, fields, values, write_values};
pub use rest_adapter::{ImportError, orders, receive, units};

use crate::model::JournalPage;

pub async fn journal(
    scope: Scope,
    before: Option<String>,
    number: Option<String>,
) -> Result<JournalPage, String> {
    graphql_adapter::journal(scope, before, number).await
}
