use sea_orm::{ConnectionTrait, DatabaseConnection, Statement, Value};

mod accounting;
pub(crate) mod chargeback_recoveries;
pub(crate) mod chargebacks;
mod crypto;
pub(crate) mod financial_evidence;
mod import;
mod invoices;
pub(crate) mod posting_queue;
pub(crate) mod settlements;
mod stock;
pub(crate) use accounting::AccountingPostingError;

pub(crate) use crypto::Crypto;
pub(crate) use import::MAX_IMPORT_BYTES;

#[derive(Clone)]
pub(crate) struct Vault {
    db: DatabaseConnection,
    crypto: Option<Crypto>,
    posting_settings: Option<rustok_api::SharedStaticModuleSettingsTransactionReader>,
}

impl Vault {
    pub fn new(db: DatabaseConnection, crypto: Option<Crypto>) -> Self {
        Self {
            db,
            crypto,
            posting_settings: None,
        }
    }
    pub fn with_posting_settings(
        mut self,
        settings: Option<rustok_api::SharedStaticModuleSettingsTransactionReader>,
    ) -> Self {
        self.posting_settings = settings;
        self
    }
}

pub(crate) fn statement(
    db: &impl ConnectionTrait,
    sql: &str,
    values: impl IntoIterator<Item = Value>,
) -> Statement {
    Statement::from_sql_and_values(db.get_database_backend(), sql, values)
}
