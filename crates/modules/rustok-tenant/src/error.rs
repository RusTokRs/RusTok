use thiserror::Error;

#[derive(Debug, Error)]
pub enum TenantError {
    #[error("tenant not found")]
    NotFound,
    #[error("tenant slug '{0}' already exists")]
    SlugAlreadyExists(String),
    #[error("tenant domain '{0}' is already assigned to another tenant")]
    DomainAlreadyExists(String),
    #[error("tenant slug '{0}' already exists with a different domain")]
    ProvisioningDomainMismatch(String),
    #[error("invalid tenant settings schema: {0}")]
    InvalidSettingsSchema(String),
    #[error("invalid tenant locale policy: {0}")]
    InvalidLocalePolicy(String),
    #[error("invalid tenant input: {0}")]
    Validation(String),
    #[error("tenant locale policy revision conflict: expected {expected}, actual {actual}")]
    LocalePolicyConflict { expected: i64, actual: i64 },
    #[error("tenant locale policy idempotency key conflicts with a previous request")]
    LocalePolicyIdempotencyConflict,
    #[error("tenant locale policy invariant violated: {0}")]
    LocalePolicyInvariant(String),
    #[error("failed to publish tenant event: {0}")]
    EventPublish(String),
    #[error("tenant module settings are being changed")]
    ModuleSettingsBusy,
    #[error("database error: {0}")]
    Database(#[from] sea_orm::DbErr),
}
