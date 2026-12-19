mod graphql_adapter;
mod rest_adapter;

pub use graphql_adapter::{
    Scope, actor_name, add_field, fields, stock_journal_links, values, write_values,
};
pub use rest_adapter::{
    ImportError, decide, import_template, order_details, orders, post_movement, receive,
    reveal_unit, units, workspace,
};

use crate::model::JournalPage;

pub async fn journal(
    scope: Scope,
    before: Option<String>,
    number: Option<String>,
    document_id: Option<String>,
) -> Result<JournalPage, String> {
    graphql_adapter::journal(scope, before, number, document_id).await
}
