//! Stable SQLite tenant UUID keyset, independent of UUID storage class.

use sea_orm::{DbBackend, Statement, Value};
use uuid::Uuid;

// Keep this expression stable: the owner migration indexes this exact query key.
// The tenant UUID witness enforces uniqueness across these representations.
pub(crate) const UUID_KEY: &str = "CASE typeof(id) WHEN 'blob' THEN lower(hex(id)) WHEN 'text' THEN lower(replace(id, '-', '')) END";
pub(crate) const ACTIVE_PREDICATE: &str = "is_active = 1";

pub(crate) fn page_statement(after: Option<Uuid>, limit: u64) -> Statement {
    tenant_cursor_page(after, limit, true)
}

pub(crate) fn status_page_statement(after: Option<Uuid>, limit: u64) -> Statement {
    tenant_cursor_page(after, limit, false)
}

fn tenant_cursor_page(after: Option<Uuid>, limit: u64, active_only: bool) -> Statement {
    let (projection, predicate, resume_predicate) = if active_only {
        ("", format!(" WHERE {ACTIVE_PREDICATE}"), "AND")
    } else {
        (", is_active", String::new(), "WHERE")
    };
    let (suffix, values): (String, Vec<Value>) = match after {
        Some(cursor) => (
            format!("{resume_predicate} ({UUID_KEY}) > ?1 ORDER BY cursor_key LIMIT ?2"),
            vec![cursor.simple().to_string().into(), limit.into()],
        ),
        None => ("ORDER BY cursor_key LIMIT ?1".into(), vec![limit.into()]),
    };
    Statement::from_sql_and_values(
        DbBackend::Sqlite,
        format!("SELECT ({UUID_KEY}) AS cursor_key{projection} FROM tenants{predicate} {suffix}"),
        values,
    )
}
