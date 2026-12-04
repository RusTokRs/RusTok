use uuid::Uuid;

/// Identifies one in-flight comment moderation command.
///
/// The comment and post identify the command's target; the UUID identifies this
/// particular attempt so a late completion cannot release or overwrite a newer
/// request that happens to target the same comment.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ModerationRequest {
    id: Uuid,
    post_id: Option<String>,
    comment_id: String,
}

impl ModerationRequest {
    pub fn new(post_id: Option<String>, comment_id: String) -> Self {
        Self {
            id: Uuid::new_v4(),
            post_id,
            comment_id,
        }
    }

    pub fn command_id(&self) -> String {
        self.id.to_string()
    }

    pub fn comment_id(&self) -> &str {
        &self.comment_id
    }

    pub fn can_start(current: Option<&Self>) -> bool {
        current.is_none()
    }

    pub fn matches_comment(&self, comment_id: &str) -> bool {
        self.comment_id.as_str() == comment_id
    }

    pub fn is_current(&self, current: Option<&Self>) -> bool {
        current.is_some_and(|current| current.id == self.id)
    }

    pub fn targets_post(&self, post_id: Option<&str>) -> bool {
        self.post_id.as_deref() == post_id
    }
}
