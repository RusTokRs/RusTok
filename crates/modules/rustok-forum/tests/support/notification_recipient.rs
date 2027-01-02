use std::sync::Arc;

use async_trait::async_trait;
use rustok_api::{Permission, PortActor, PortCallPolicy, PortContext, PortError};
use rustok_forum::{
    ForumNotificationRecipientContextPort, ForumNotificationRecipientContextRequest,
    SharedForumNotificationRecipientContextPort,
};

struct RecipientFixture {
    role: &'static str,
}

#[async_trait]
impl ForumNotificationRecipientContextPort for RecipientFixture {
    async fn resolve_forum_notification_recipient_context(
        &self,
        context: PortContext,
        request: ForumNotificationRecipientContextRequest,
    ) -> Result<PortContext, PortError> {
        context.require_policy(PortCallPolicy::read())?;
        if context.tenant_id != request.tenant_id.to_string() {
            return Err(PortError::validation(
                "forum.test.scope",
                "Recipient scope mismatch",
            ));
        }
        let mut recipient = PortContext::new(
            context.tenant_id,
            PortActor::user(request.recipient_id.to_string()),
            context.locale,
            context.correlation_id,
        )
        .with_role(self.role)
        .with_claim(Permission::FORUM_TOPICS_READ.to_string())
        .with_claim(Permission::FORUM_REPLIES_READ.to_string());
        recipient.channel = context.channel;
        recipient.causation_id = context.causation_id;
        recipient.traceparent = context.traceparent;
        recipient.deadline_ms = context.deadline_ms;
        Ok(recipient)
    }
}

pub fn recipient_port(role: &'static str) -> SharedForumNotificationRecipientContextPort {
    Arc::new(RecipientFixture { role })
}
