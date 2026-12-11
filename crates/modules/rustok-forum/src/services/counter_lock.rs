use sea_orm::{ConnectionTrait, DatabaseBackend, DatabaseTransaction, Statement};
use uuid::Uuid;

use crate::error::{ForumError, ForumResult};

/// Match the database counter-trigger ordering. Acquire every category scope
/// before every topic scope, and do so before taking owner row locks.
pub(super) async fn lock_counter_scopes_in_tx(
    txn: &DatabaseTransaction,
    tenant_id: Uuid,
    category_ids: &[Uuid],
    topic_ids: &[Uuid],
) -> ForumResult<()> {
    match txn.get_database_backend() {
        DatabaseBackend::Postgres => {
            let mut categories = category_ids.to_vec();
            categories.sort_unstable();
            categories.dedup();
            let mut topics = topic_ids.to_vec();
            topics.sort_unstable();
            topics.dedup();
            let scopes = categories
                .into_iter()
                .map(|id| format!("forum:category:{tenant_id}:{id}"))
                .chain(
                    topics
                        .into_iter()
                        .map(|id| format!("forum:topic:{tenant_id}:{id}")),
                );
            for scope in scopes {
                txn.execute_raw(Statement::from_sql_and_values(
                    DatabaseBackend::Postgres,
                    "SELECT forum_counter_lock($1)",
                    vec![scope.into()],
                ))
                .await?;
            }
            Ok(())
        }
        // Each lifecycle command already reserves SQLite's writer transaction.
        DatabaseBackend::Sqlite => Ok(()),
        backend => Err(ForumError::Validation(format!(
            "Forum counter scope locking does not support {backend:?}"
        ))),
    }
}
