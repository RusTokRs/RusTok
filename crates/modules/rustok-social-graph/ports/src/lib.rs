//! Published Social Graph privacy reads. No owner runtime, database or transport.

use std::sync::Arc;

use async_trait::async_trait;
use serde::{Deserialize, Serialize};
use uuid::Uuid;

pub use rustok_api::{PortContext, PortError};

pub const MAX_SOCIAL_GRAPH_FOLLOW_TARGETS: usize = 100;

#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub struct SocialGraphPairRequest {
    pub source_user_id: Uuid,
    pub target_user_id: Uuid,
}

impl SocialGraphPairRequest {
    pub fn new(source_user_id: Uuid, target_user_id: Uuid) -> Result<Self, PortError> {
        let request = Self {
            source_user_id,
            target_user_id,
        };
        request.validate()?;
        Ok(request)
    }

    pub fn validate(&self) -> Result<(), PortError> {
        if self.source_user_id.is_nil() {
            return Err(PortError::validation(
                "social_graph.source_user_id_invalid",
                "social graph source user identifier must not be nil",
            ));
        }
        if self.target_user_id.is_nil() {
            return Err(PortError::validation(
                "social_graph.target_user_id_invalid",
                "social graph target user identifier must not be nil",
            ));
        }
        if self.source_user_id == self.target_user_id {
            return Err(PortError::validation(
                "social_graph.self_relation",
                "social graph relation cannot target the source user",
            ));
        }
        Ok(())
    }
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub struct SocialGraphFollowBatchRequest {
    pub source_user_id: Uuid,
    pub target_user_ids: Vec<Uuid>,
}

impl SocialGraphFollowBatchRequest {
    pub fn new(source_user_id: Uuid, target_user_ids: Vec<Uuid>) -> Result<Self, PortError> {
        let request = Self {
            source_user_id,
            target_user_ids,
        };
        request.validate()?;
        Ok(request)
    }

    pub fn validate(&self) -> Result<(), PortError> {
        if self.source_user_id.is_nil() {
            return Err(PortError::validation(
                "social_graph.source_user_id_invalid",
                "social graph source user identifier must not be nil",
            ));
        }
        if self.target_user_ids.len() > MAX_SOCIAL_GRAPH_FOLLOW_TARGETS {
            return Err(PortError::validation(
                "social_graph.follow_batch_too_large",
                "social graph follow reads accept at most 100 target users",
            ));
        }
        for target_user_id in &self.target_user_ids {
            if target_user_id.is_nil() {
                return Err(PortError::validation(
                    "social_graph.target_user_id_invalid",
                    "social graph target user identifier must not be nil",
                ));
            }
            if *target_user_id == self.source_user_id {
                return Err(PortError::validation(
                    "social_graph.self_relation",
                    "social graph relation cannot target the source user",
                ));
            }
        }
        Ok(())
    }
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub struct SocialGraphFollowBatchResult {
    pub followed_target_user_ids: Vec<Uuid>,
}

#[async_trait]
pub trait SocialGraphPrivacyReadPort: Send + Sync {
    async fn blocks_between(
        &self,
        context: PortContext,
        request: SocialGraphPairRequest,
    ) -> Result<bool, PortError>;

    async fn source_mutes_target(
        &self,
        context: PortContext,
        request: SocialGraphPairRequest,
    ) -> Result<bool, PortError>;

    async fn source_follows_target(
        &self,
        context: PortContext,
        request: SocialGraphPairRequest,
    ) -> Result<bool, PortError>;

    async fn source_follows_targets(
        &self,
        context: PortContext,
        request: SocialGraphFollowBatchRequest,
    ) -> Result<SocialGraphFollowBatchResult, PortError>;
}

#[derive(Clone)]
pub struct SocialGraphPrivacyRuntime {
    port: Arc<dyn SocialGraphPrivacyReadPort>,
}

impl SocialGraphPrivacyRuntime {
    pub fn new(port: Arc<dyn SocialGraphPrivacyReadPort>) -> Self {
        Self { port }
    }

    pub fn port(&self) -> &dyn SocialGraphPrivacyReadPort {
        self.port.as_ref()
    }

    /// Keep the same selected provider when composing a comparison-only adapter.
    pub fn shared_port(&self) -> Arc<dyn SocialGraphPrivacyReadPort> {
        self.port.clone()
    }
}

impl std::fmt::Debug for SocialGraphPrivacyRuntime {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter
            .debug_struct("SocialGraphPrivacyRuntime")
            .finish_non_exhaustive()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn pair_and_batch_validate_the_public_scope() {
        let source = Uuid::new_v4();
        let target = Uuid::new_v4();
        assert!(SocialGraphPairRequest::new(source, target).is_ok());
        assert!(SocialGraphPairRequest::new(source, source).is_err());
        assert!(SocialGraphPairRequest::new(Uuid::nil(), target).is_err());
        assert!(SocialGraphFollowBatchRequest::new(source, vec![]).is_ok());
        assert!(
            SocialGraphFollowBatchRequest::new(
                source,
                vec![target; MAX_SOCIAL_GRAPH_FOLLOW_TARGETS]
            )
            .is_ok()
        );
        assert!(
            SocialGraphFollowBatchRequest::new(
                source,
                vec![target; MAX_SOCIAL_GRAPH_FOLLOW_TARGETS + 1]
            )
            .is_err()
        );
        assert!(SocialGraphFollowBatchRequest::new(source, vec![Uuid::nil()]).is_err());
        assert!(SocialGraphFollowBatchRequest::new(source, vec![source]).is_err());
    }
}
