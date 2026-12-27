use rustok_api::{
    StorageScope,
    bound_table::{PARTITION, partition_filter},
};
use sea_orm::entity::prelude::*;
use sea_orm::{
    DatabaseTransaction, FromQueryResult,
    sea_query::{Alias, Expr, ExprTrait, Query},
};
use serde::{Deserialize, Serialize};

use crate::subscription::ForumSubscriptionLevel;

#[derive(Clone, Debug, PartialEq, FromQueryResult, Serialize, Deserialize)]
pub struct Model {
    pub auto_subscribe_topic_authors: bool,
    pub topic_author_level: ForumSubscriptionLevel,
    pub auto_subscribe_reply_participants: bool,
    pub reply_participant_level: ForumSubscriptionLevel,
    pub revision: i64,
    pub created_at: DateTimeWithTimeZone,
    pub updated_at: DateTimeWithTimeZone,
}

// The physical partition is the only key. A singleton projection has no
// business primary key and must never be saved through an unbound ActiveModel.
const TABLE: &str = "forum_subscription_policies";

impl Model {
    pub(crate) async fn load(
        db: &impl ConnectionTrait,
        storage: StorageScope,
    ) -> Result<Option<Self>, DbErr> {
        let query = Query::select()
            .columns(
                [
                    "auto_subscribe_topic_authors",
                    "topic_author_level",
                    "auto_subscribe_reply_participants",
                    "reply_participant_level",
                    "revision",
                    "created_at",
                    "updated_at",
                ]
                .map(Alias::new),
            )
            .from(Alias::new(TABLE))
            .and_where(partition_filter(storage.for_adapter()))
            .to_owned();
        db.query_one(&query)
            .await?
            .map(|row| Self::from_query_result(&row, ""))
            .transpose()
    }

    pub(crate) async fn insert(
        &self,
        tx: &DatabaseTransaction,
        storage: StorageScope,
    ) -> Result<(), DbErr> {
        let query = Query::insert()
            .into_table(Alias::new(TABLE))
            .columns(
                [
                    PARTITION,
                    "auto_subscribe_topic_authors",
                    "topic_author_level",
                    "auto_subscribe_reply_participants",
                    "reply_participant_level",
                    "revision",
                    "created_at",
                    "updated_at",
                ]
                .map(Alias::new),
            )
            .values([
                Expr::val(storage.for_adapter()),
                Expr::val(self.auto_subscribe_topic_authors),
                Expr::val(self.topic_author_level.as_str()),
                Expr::val(self.auto_subscribe_reply_participants),
                Expr::val(self.reply_participant_level.as_str()),
                Expr::val(self.revision),
                Expr::val(self.created_at),
                Expr::val(self.updated_at),
            ])
            .map_err(|error| DbErr::Custom(error.to_string()))?
            .to_owned();
        if tx.execute(&query).await?.rows_affected() != 1 {
            return Err(DbErr::RecordNotInserted);
        }
        Ok(())
    }

    pub(crate) async fn replace(
        &self,
        tx: &DatabaseTransaction,
        storage: StorageScope,
        expected_revision: i64,
    ) -> Result<u64, DbErr> {
        let query = Query::update()
            .table(Alias::new(TABLE))
            .values([
                (
                    Alias::new("auto_subscribe_topic_authors"),
                    Expr::val(self.auto_subscribe_topic_authors),
                ),
                (
                    Alias::new("topic_author_level"),
                    Expr::val(self.topic_author_level.as_str()),
                ),
                (
                    Alias::new("auto_subscribe_reply_participants"),
                    Expr::val(self.auto_subscribe_reply_participants),
                ),
                (
                    Alias::new("reply_participant_level"),
                    Expr::val(self.reply_participant_level.as_str()),
                ),
                (Alias::new("revision"), Expr::val(self.revision)),
                (Alias::new("updated_at"), Expr::val(self.updated_at)),
            ])
            .and_where(partition_filter(storage.for_adapter()))
            .and_where(Expr::col(Alias::new("revision")).eq(expected_revision))
            .to_owned();
        Ok(tx.execute(&query).await?.rows_affected())
    }
}
