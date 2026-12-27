use crate::{ApplyModerationDecisionCommand, ModerationDecisionApplication, ModerationSubjectKind};
use async_trait::async_trait;
use rustok_api::{PortContext, PortError};
use thiserror::Error;

#[derive(Debug, Error, Clone, Copy, Eq, PartialEq)]
pub enum ModerationSubjectAdapterKeyError {
    #[error("moderation subject adapter module is invalid")]
    InvalidModule,
}

#[derive(Clone, Debug, Eq, PartialEq, Ord, PartialOrd)]
pub struct ModerationSubjectAdapterKey {
    module: String,
    kind: ModerationSubjectKind,
}

impl ModerationSubjectAdapterKey {
    pub fn new(
        module: impl Into<String>,
        kind: ModerationSubjectKind,
    ) -> Result<Self, ModerationSubjectAdapterKeyError> {
        let module = module.into();
        let valid = !module.is_empty()
            && module.len() <= 100
            && module.bytes().all(|byte| {
                byte.is_ascii_lowercase() || byte.is_ascii_digit() || matches!(byte, b'_' | b'-')
            })
            && !module.starts_with('_')
            && !module.starts_with('-')
            && !module.ends_with('_')
            && !module.ends_with('-');
        if !valid {
            return Err(ModerationSubjectAdapterKeyError::InvalidModule);
        }
        Ok(Self { module, kind })
    }

    pub fn module(&self) -> &str {
        self.module.as_str()
    }

    pub const fn kind(&self) -> ModerationSubjectKind {
        self.kind
    }
}

#[async_trait]
pub trait ModerationSubjectCommandPort: Send + Sync {
    fn key(&self) -> ModerationSubjectAdapterKey;

    async fn apply_moderation_decision(
        &self,
        context: PortContext,
        command: ApplyModerationDecisionCommand,
    ) -> Result<ModerationDecisionApplication, PortError>;
}
