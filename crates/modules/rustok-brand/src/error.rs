use sea_orm::DbErr;
use thiserror::Error;
use uuid::Uuid;

#[derive(Debug, Error)]
pub enum BrandError {
    #[error("Brand with ID '{0}' not found")]
    NotFound(Uuid),

    #[error("Brand with slug '{0}' not found")]
    SlugNotFound(String),

    #[error("Brand with slug '{0}' already exists")]
    SlugAlreadyExists(String),

    #[error("Invalid input: {0}")]
    InvalidInput(String),

    #[error("Choose an available public image from Media in this store for the brand logo")]
    InvalidLogo,

    #[error("The brand logo could not be checked. Try again when Media is available")]
    LogoUnavailable,

    #[error("Database error: {0}")]
    Database(#[from] DbErr),

    #[error("Brand command receipt failed")]
    Receipt(rustok_api::PortError),

    #[error("Outbox error: {0}")]
    Outbox(String),
}

pub type BrandResult<T> = Result<T, BrandError>;
