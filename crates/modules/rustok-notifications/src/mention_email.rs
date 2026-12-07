use rustok_api::PortError;
use sea_orm::{
    ColumnTrait, ConnectionTrait, DatabaseConnection, EntityTrait, QueryFilter,
    entity::prelude::DateTimeWithTimeZone,
    sea_query::{Expr, OnConflict, Query},
};
use serde::{Deserialize, Serialize};
use uuid::Uuid;

use crate::inbox_storefront_port::notification_error_to_port_error;

#[derive(Clone, Copy, Debug, Default, Eq, PartialEq, Serialize, Deserialize)]
pub struct MentionEmailConsent {
    pub enabled: bool,
    pub revision: i64,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub struct SetMentionEmailConsent {
    pub enabled: bool,
    pub expected_revision: i64,
}

#[derive(Clone)]
pub(crate) struct MentionEmailConsentService {
    db: DatabaseConnection,
}

impl MentionEmailConsentService {
    pub(crate) fn new(db: DatabaseConnection) -> Self {
        Self { db }
    }

    pub(crate) async fn read(
        &self,
        tenant_id: Uuid,
        recipient_id: Uuid,
    ) -> Result<MentionEmailConsent, PortError> {
        let row = enrollment::Entity::find_by_id((tenant_id, recipient_id))
            .one(&self.db)
            .await
            .map_err(map_database_error)?;
        Ok(row.map_or_else(MentionEmailConsent::default, consent_from_row))
    }

    pub(crate) async fn set(
        &self,
        tenant_id: Uuid,
        recipient_id: Uuid,
        request: SetMentionEmailConsent,
    ) -> Result<MentionEmailConsent, PortError> {
        if request.expected_revision < 0 {
            return Err(PortError::validation(
                "notifications.mention_email.revision_invalid",
                "consent revision must be non-negative",
            ));
        }
        let current = self.read(tenant_id, recipient_id).await?;
        if request.expected_revision != current.revision {
            return Err(stale_consent());
        }
        if request.enabled == current.enabled {
            return Ok(current);
        }
        if current.revision == 0 {
            return self.enroll(tenant_id, recipient_id).await;
        }

        let next_revision = current.revision.checked_add(1).ok_or_else(|| {
            PortError::invariant_violation(
                "notifications.mention_email.revision_exhausted",
                "consent revision cannot advance",
            )
        })?;
        let enrolled_at = if request.enabled {
            Expr::current_timestamp()
        } else {
            Expr::value(None::<DateTimeWithTimeZone>)
        };
        let result = enrollment::Entity::update_many()
            .filter(enrollment::Column::TenantId.eq(tenant_id))
            .filter(enrollment::Column::RecipientId.eq(recipient_id))
            .filter(enrollment::Column::Revision.eq(current.revision))
            .col_expr(enrollment::Column::Revision, Expr::value(next_revision))
            .col_expr(enrollment::Column::EnrolledAt, enrolled_at)
            .exec(&self.db)
            .await
            .map_err(map_database_error)?;
        if result.rows_affected == 0 {
            return Err(stale_consent());
        }
        Ok(MentionEmailConsent {
            enabled: request.enabled,
            revision: next_revision,
        })
    }

    async fn enroll(
        &self,
        tenant_id: Uuid,
        recipient_id: Uuid,
    ) -> Result<MentionEmailConsent, PortError> {
        use enrollment::Column;

        let mut insert = Query::insert();
        insert
            .into_table(enrollment::Entity)
            .columns([
                Column::TenantId,
                Column::RecipientId,
                Column::Revision,
                Column::EnrolledAt,
            ])
            .on_conflict(
                OnConflict::columns([Column::TenantId, Column::RecipientId])
                    .do_nothing()
                    .to_owned(),
            )
            .values([
                Expr::value(tenant_id),
                Expr::value(recipient_id),
                Expr::value(1_i64),
                Expr::current_timestamp(),
            ])
            .map_err(|_| {
                PortError::invariant_violation(
                    "notifications.mention_email.enrollment_invalid",
                    "consent enrollment could not be constructed",
                )
            })?;
        let result = self.db.execute(&insert).await.map_err(map_database_error)?;
        if result.rows_affected() == 0 {
            return Err(stale_consent());
        }
        Ok(MentionEmailConsent {
            enabled: true,
            revision: 1,
        })
    }
}

fn consent_from_row(row: enrollment::Model) -> MentionEmailConsent {
    MentionEmailConsent {
        enabled: row.enrolled_at.is_some(),
        revision: row.revision,
    }
}

fn stale_consent() -> PortError {
    PortError::conflict(
        "notifications.mention_email.revision_conflict",
        "consent changed, reload it before applying your change",
    )
}

fn map_database_error(error: sea_orm::DbErr) -> PortError {
    notification_error_to_port_error(error.into())
}

pub(crate) mod enrollment {
    use sea_orm::entity::prelude::*;

    #[derive(Clone, Debug, PartialEq, DeriveEntityModel)]
    #[sea_orm(table_name = "notification_mention_email_enrollments")]
    pub struct Model {
        #[sea_orm(primary_key, auto_increment = false)]
        pub tenant_id: Uuid,
        #[sea_orm(primary_key, auto_increment = false)]
        pub recipient_id: Uuid,
        pub revision: i64,
        pub enrolled_at: Option<DateTimeWithTimeZone>,
    }

    #[derive(Copy, Clone, Debug, EnumIter, DeriveRelation)]
    pub enum Relation {}

    impl ActiveModelBehavior for ActiveModel {}
}
