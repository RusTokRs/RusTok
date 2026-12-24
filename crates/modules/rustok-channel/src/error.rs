use sea_orm::DbErr;
use serde_json::Error as SerdeJsonError;
use thiserror::Error;
use uuid::Uuid;

pub type ChannelResult<T> = Result<T, ChannelError>;

#[derive(Debug, Error)]
pub enum ChannelError {
    #[error("channel validation error: {0}")]
    Validation(String),
    #[error("channel `{0}` already exists for this tenant")]
    SlugAlreadyExists(String),
    #[error("channel {0} not found")]
    NotFound(Uuid),
    #[error("channel {0} is not active")]
    InactiveChannel(Uuid),
    #[error("target type `{0}` is invalid")]
    InvalidTargetType(String),
    #[error("target value `{0}` is invalid")]
    InvalidTargetValue(String),
    #[error("channel resolution policy definition is invalid: {0}")]
    InvalidPolicyDefinition(String),
    #[error("target `{1}` already exists for target type `{0}` in its allowed scope")]
    TargetAlreadyExists(String, String),
    #[error("channel resolution policy set `{0}` already exists for this tenant")]
    PolicySetSlugAlreadyExists(String),
    #[error("channel resolution policy operation is invalid: {0}")]
    InvalidPolicyOperation(String),
    /// A concurrent writer won a race the owner could not resolve by itself.
    /// Transports map this to `409 Conflict`; the operation is safe to retry.
    #[error("channel write conflict: {0}")]
    Conflict(String),
    #[error("OAuth application reference provider is unavailable")]
    OAuthReferenceUnavailable,
    #[error("OAuth application reference proof is inconsistent")]
    OAuthReferenceInvalid,
    #[error(transparent)]
    Database(#[from] DbErr),
    #[error(transparent)]
    Serialization(#[from] SerdeJsonError),
}

impl ChannelError {
    const STALE_RULE_FIELD_PREFIX: &str = "The rule field ";

    pub(crate) fn stale_rule_field(field: &'static str) -> Self {
        Self::Conflict(format!(
            "{}`{field}` changed. Reload the policy set before saving.",
            Self::STALE_RULE_FIELD_PREFIX
        ))
    }

    pub fn is_stale_rule_field(&self) -> bool {
        matches!(self, Self::Conflict(message) if message.starts_with(Self::STALE_RULE_FIELD_PREFIX))
    }

    const STALE_RULE_ORDER: &str =
        "The rule order changed. Reload the policy set before reordering.";

    pub fn stale_rule_order() -> Self {
        Self::Conflict(Self::STALE_RULE_ORDER.into())
    }

    pub fn is_stale_rule_order(&self) -> bool {
        matches!(self, Self::Conflict(message) if message == Self::STALE_RULE_ORDER)
    }

    const STALE_TARGET_EDIT: &str =
        "The target or primary selection changed. Reload the channel before saving.";

    pub fn stale_target_edit() -> Self {
        Self::Conflict(Self::STALE_TARGET_EDIT.into())
    }

    pub fn is_stale_target_edit(&self) -> bool {
        matches!(self, Self::Conflict(message) if message == Self::STALE_TARGET_EDIT)
    }

    const STALE_BINDING_EDIT: &str = "The binding changed. Reload the channel before saving.";

    pub fn stale_binding_edit() -> Self {
        Self::Conflict(Self::STALE_BINDING_EDIT.into())
    }

    pub fn is_stale_binding_edit(&self) -> bool {
        matches!(self, Self::Conflict(message) if message == Self::STALE_BINDING_EDIT)
    }

    const STALE_NAME_EDIT: &str =
        "The name or its editing language changed. Reload the Channel editor before saving.";

    pub fn stale_name_edit() -> Self {
        Self::Conflict(Self::STALE_NAME_EDIT.into())
    }

    pub fn is_stale_name_edit(&self) -> bool {
        matches!(self, Self::Conflict(message) if message == Self::STALE_NAME_EDIT)
    }
}
