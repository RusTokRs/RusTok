mod graphql_adapter;

pub use graphql_adapter::{Scope, add_field, fields, values, write_values};

use crate::model::JournalPage;

pub async fn journal(
    scope: Scope,
    before: Option<String>,
    number: Option<String>,
) -> Result<JournalPage, String> {
    graphql_adapter::journal(scope, before, number).await
}
