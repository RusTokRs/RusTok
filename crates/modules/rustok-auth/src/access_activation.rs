//! Optional host-operated activation. The authority to publish remains in deployment composition.
use std::sync::Arc;

use uuid::Uuid;

#[derive(Clone, Debug)]
pub struct AccessActivationSelection {
    pub generation: u64,
    pub kid: String,
}

impl AccessActivationSelection {
    pub fn parse(generation: &str, kid: String) -> Option<Self> {
        let expected = generation.parse::<u64>().ok()?;
        if expected == 0
            || expected >= i64::MAX as u64
            || expected.to_string() != generation
            || !crate::jwt_keyring::valid_kid(&kid)
        {
            return None;
        }
        Some(Self {
            generation: expected,
            kid,
        })
    }
}

/// A missing confirmation never authorizes replay.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum AccessActivationOutcome {
    LocallyActive,
    NotStarted,
    Unconfirmed,
}

impl AccessActivationOutcome {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::LocallyActive => "locally_active",
            Self::NotStarted => "not_started",
            Self::Unconfirmed => "unconfirmed",
        }
    }
}

#[async_trait::async_trait]
pub trait AccessActivationPort: Send + Sync {
    async fn prepared_for(&self, selection: &AccessActivationSelection) -> bool;

    async fn activate(
        &self,
        actor: Uuid,
        selection: AccessActivationSelection,
    ) -> AccessActivationOutcome;
}

#[derive(Clone)]
pub struct SharedAccessActivation(pub Arc<dyn AccessActivationPort>);

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn activation_selection_requires_canonical_successor_and_literal_key_id() {
        assert!(AccessActivationSelection::parse("8", "-candidate".into()).is_some());
        for (generation, key) in [
            ("0", "key"),
            ("08", "key"),
            ("9223372036854775807", "key"),
            ("8", "../key"),
            ("8", "key\n"),
        ] {
            assert!(AccessActivationSelection::parse(generation, key.into()).is_none());
        }
    }
}
