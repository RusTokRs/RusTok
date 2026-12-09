#[derive(Debug, thiserror::Error)]
pub enum DigitalKeyError {
    #[error("{0}")]
    Invalid(&'static str),
    #[error("request conflicts with existing digital key records")]
    Conflict,
    #[error("available stock is insufficient for the invoice")]
    InsufficientStock,
    #[error("digital key receipt was not found")]
    NotFound,
    #[error("digital key receipt has not been approved")]
    Pending,
    #[error("digital key encryption is unavailable")]
    Crypto,
    #[error("digital key storage is unavailable")]
    Storage,
}

impl From<sea_orm::DbErr> for DigitalKeyError {
    fn from(_: sea_orm::DbErr) -> Self {
        Self::Storage
    }
}
