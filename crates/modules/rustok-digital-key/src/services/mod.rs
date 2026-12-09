use sea_orm::{ConnectionTrait, DatabaseConnection, Statement, Value};

mod accounting;
mod crypto;
mod import;
mod invoices;
mod stock;

pub(crate) use crypto::Crypto;
pub(crate) use import::MAX_IMPORT_BYTES;

#[derive(Clone)]
pub(crate) struct Vault {
    db: DatabaseConnection,
    crypto: Option<Crypto>,
}

impl Vault {
    pub fn new(db: DatabaseConnection, crypto: Option<Crypto>) -> Self {
        Self { db, crypto }
    }
}

pub(crate) fn statement(
    db: &impl ConnectionTrait,
    sql: &str,
    values: impl IntoIterator<Item = Value>,
) -> Statement {
    Statement::from_sql_and_values(db.get_database_backend(), sql, values)
}
