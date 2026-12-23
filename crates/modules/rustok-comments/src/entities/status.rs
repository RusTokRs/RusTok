//! Comments-owned storage representation. Never included in the portable contract.

use rustok_comments_ports::{CommentStatus, CommentThreadStatus};
use sea_orm::entity::prelude::*;
use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, EnumIter, DeriveActiveEnum)]
#[sea_orm(rs_type = "String", db_type = "String(StringLen::N(32))")]
#[serde(rename_all = "snake_case")]
pub enum StoredCommentStatus {
    #[sea_orm(string_value = "pending")]
    Pending,
    #[sea_orm(string_value = "approved")]
    Approved,
    #[sea_orm(string_value = "spam")]
    Spam,
    #[sea_orm(string_value = "trash")]
    Trash,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, EnumIter, DeriveActiveEnum)]
#[sea_orm(rs_type = "String", db_type = "String(StringLen::N(32))")]
#[serde(rename_all = "snake_case")]
pub enum StoredCommentThreadStatus {
    #[sea_orm(string_value = "open")]
    Open,
    #[sea_orm(string_value = "closed")]
    Closed,
}

impl From<CommentStatus> for StoredCommentStatus {
    fn from(status: CommentStatus) -> Self {
        match status {
            CommentStatus::Pending => Self::Pending,
            CommentStatus::Approved => Self::Approved,
            CommentStatus::Spam => Self::Spam,
            CommentStatus::Trash => Self::Trash,
        }
    }
}

impl From<StoredCommentStatus> for CommentStatus {
    fn from(status: StoredCommentStatus) -> Self {
        match status {
            StoredCommentStatus::Pending => Self::Pending,
            StoredCommentStatus::Approved => Self::Approved,
            StoredCommentStatus::Spam => Self::Spam,
            StoredCommentStatus::Trash => Self::Trash,
        }
    }
}

impl From<CommentThreadStatus> for StoredCommentThreadStatus {
    fn from(status: CommentThreadStatus) -> Self {
        match status {
            CommentThreadStatus::Open => Self::Open,
            CommentThreadStatus::Closed => Self::Closed,
        }
    }
}

impl From<StoredCommentThreadStatus> for CommentThreadStatus {
    fn from(status: StoredCommentThreadStatus) -> Self {
        match status {
            StoredCommentThreadStatus::Open => Self::Open,
            StoredCommentThreadStatus::Closed => Self::Closed,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn persisted_comment_statuses_preserve_public_wire_values() {
        for public in [
            CommentStatus::Pending,
            CommentStatus::Approved,
            CommentStatus::Spam,
            CommentStatus::Trash,
        ] {
            let stored = StoredCommentStatus::from(public);
            assert_eq!(stored.to_value(), public.as_str());
            assert_eq!(CommentStatus::from(stored), public);
            assert_eq!(
                serde_json::to_value(stored).unwrap(),
                serde_json::to_value(public).unwrap()
            );
            assert_eq!(
                StoredCommentStatus::try_from_value(&stored.to_value()).unwrap(),
                stored
            );
        }
        assert!(StoredCommentStatus::try_from_value(&"unknown".into()).is_err());
    }

    #[test]
    fn persisted_thread_statuses_preserve_public_wire_values() {
        for (public, wire) in [
            (CommentThreadStatus::Open, "open"),
            (CommentThreadStatus::Closed, "closed"),
        ] {
            let stored = StoredCommentThreadStatus::from(public);
            assert_eq!(stored.to_value(), wire);
            assert_eq!(CommentThreadStatus::from(stored), public);
            assert_eq!(
                serde_json::to_value(stored).unwrap(),
                serde_json::to_value(public).unwrap()
            );
            assert_eq!(
                StoredCommentThreadStatus::try_from_value(&stored.to_value()).unwrap(),
                stored
            );
        }
        assert!(StoredCommentThreadStatus::try_from_value(&"unknown".into()).is_err());
    }
}
