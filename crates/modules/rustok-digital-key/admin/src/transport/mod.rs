mod graphql_adapter;
mod rest_adapter;

pub use graphql_adapter::{
    Scope, actor_name, add_field, annotation_editor, fields, values, write_values,
};
pub use rest_adapter::{
    ImportError, import_template, orders, post_movement, receive, reveal_unit, units,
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
