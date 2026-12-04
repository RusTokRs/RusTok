use chrono::{DateTime, Duration, Utc};
use sea_orm::{ColumnTrait, ConnectionTrait, EntityTrait, QueryFilter};
use uuid::Uuid;

use rustok_core::generate_id;

use super::_entities::tenants as tenant_rows;
use super::users;

pub use super::_entities::sessions::{ActiveModel, Column, Entity, Model};

pub use rustok_auth::SESSION_ABSOLUTE_LIFETIME_DAYS;

/// Corroborate the tenant, account and session in a single owner read.
pub(crate) async fn read_live_direct_session(
    db: &impl ConnectionTrait,
    tenant_id: uuid::Uuid,
    actor_id: uuid::Uuid,
    session_id: uuid::Uuid,
    recovery_revision: i64,
    require_verified: bool,
) -> Result<Option<Model>, sea_orm::DbErr> {
    if recovery_revision < 0 {
        return Ok(None);
    }
    let mut query = Entity::find_by_id(session_id)
        .inner_join(users::Entity)
        .inner_join(tenant_rows::Entity)
        .filter(Column::TenantId.eq(tenant_id))
        .filter(Column::UserId.eq(actor_id))
        .filter(users::Column::TenantId.eq(tenant_id))
        .filter(users::Column::Status.eq(rustok_core::UserStatus::Active))
        .filter(users::Column::RecoveryRevision.eq(recovery_revision))
        .filter(tenant_rows::Column::IsActive.eq(true));
    if require_verified {
        query = query.filter(users::Column::EmailVerifiedAt.is_not_null());
    }
    query.one(db).await
}

impl Model {
    /// Absolute expiry is a second authority fence, not just a refresh-rotation
    /// constraint. Legacy rows without an explicit deadline are bounded by
    /// their original creation time rather than granted a fresh lifetime.
    pub fn absolute_deadline(&self) -> DateTime<Utc> {
        let Some(original_cap) = self
            .created_at
            .with_timezone(&Utc)
            .checked_add_signed(Duration::days(SESSION_ABSOLUTE_LIFETIME_DAYS))
        else {
            // An unrepresentable persisted timestamp must never make an
            // otherwise invalid session valid (or panic in a request).
            return DateTime::<Utc>::MIN_UTC;
        };
        self.absolute_expires_at
            .as_ref()
            .map(|deadline| deadline.with_timezone(&Utc).min(original_cap))
            .unwrap_or(original_cap)
    }

    /// Effective expiry shared by credential checks and session projections.
    /// The stored sliding expiry alone is not an authority deadline.
    pub fn effective_expires_at(&self) -> DateTime<Utc> {
        self.expires_at
            .with_timezone(&Utc)
            .min(self.absolute_deadline())
    }

    pub fn is_active(&self) -> bool {
        self.is_active_at(Utc::now())
    }

    pub fn is_active_at(&self, now: DateTime<Utc>) -> bool {
        self.revoked_at.is_none()
            && self.created_at.with_timezone(&Utc) <= now
            && self.effective_expires_at() > now
    }
}

impl ActiveModel {
    pub fn new(
        tenant_id: Uuid,
        user_id: Uuid,
        token_hash: String,
        expires_at: DateTime<Utc>,
        ip_address: Option<String>,
        user_agent: Option<String>,
    ) -> Self {
        Self {
            id: sea_orm::ActiveValue::Set(generate_id()),
            tenant_id: sea_orm::ActiveValue::Set(tenant_id),
            user_id: sea_orm::ActiveValue::Set(user_id),
            token_hash: sea_orm::ActiveValue::Set(token_hash),
            ip_address: sea_orm::ActiveValue::Set(ip_address),
            user_agent: sea_orm::ActiveValue::Set(user_agent),
            last_used_at: sea_orm::ActiveValue::NotSet,
            expires_at: sea_orm::ActiveValue::Set(expires_at.into()),
            revoked_at: sea_orm::ActiveValue::NotSet,
            previous_token_hash: sea_orm::ActiveValue::NotSet,
            previous_token_revoked_at: sea_orm::ActiveValue::NotSet,
            absolute_expires_at: sea_orm::ActiveValue::Set(Some(
                (Utc::now() + Duration::days(SESSION_ABSOLUTE_LIFETIME_DAYS)).into(),
            )),
            created_at: sea_orm::ActiveValue::NotSet,
            updated_at: sea_orm::ActiveValue::NotSet,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn session(created_at: DateTime<Utc>) -> Model {
        let now = Utc::now();
        Model {
            id: Uuid::new_v4(),
            tenant_id: Uuid::new_v4(),
            user_id: Uuid::new_v4(),
            token_hash: "redacted-session-hash".to_string(),
            ip_address: None,
            user_agent: None,
            last_used_at: None,
            expires_at: (now + Duration::days(1)).into(),
            revoked_at: None,
            previous_token_hash: None,
            previous_token_revoked_at: None,
            absolute_expires_at: None,
            created_at: created_at.into(),
            updated_at: created_at.into(),
        }
    }

    #[test]
    fn legacy_session_expires_after_original_absolute_cap() {
        let now = Utc::now();
        let legacy = session(now - Duration::days(SESSION_ABSOLUTE_LIFETIME_DAYS + 1));
        assert!(
            !legacy.is_active(),
            "a long sliding TTL must not revive an old lineage"
        );
    }

    #[test]
    fn earlier_persisted_deadline_blocks_an_otherwise_live_session() {
        let now = Utc::now();
        let mut current = session(now - Duration::days(1));
        assert!(current.is_active());

        current.absolute_expires_at = Some((now - Duration::seconds(1)).into());
        assert!(!current.is_active());
    }

    #[test]
    fn corrupted_timestamp_cannot_overflow_absolute_expiry_check() {
        let created_at = DateTime::<Utc>::MAX_UTC;
        let record = session(created_at);
        assert!(!record.is_active());
        assert_eq!(record.absolute_deadline(), DateTime::<Utc>::MIN_UTC);
    }

    #[test]
    fn effective_expiry_uses_the_earliest_of_sliding_and_absolute_deadlines() {
        let now = Utc::now();
        let created = now - Duration::days(1);
        let cap = created + Duration::days(SESSION_ABSOLUTE_LIFETIME_DAYS);
        let mut record = session(created);
        let sliding = now + Duration::days(2);
        record.expires_at = sliding.into();
        assert_eq!(record.effective_expires_at(), sliding);

        record.expires_at = (cap + Duration::days(10)).into();
        assert_eq!(record.effective_expires_at(), cap);
        record.absolute_expires_at = Some((cap + Duration::days(1)).into());
        assert_eq!(record.effective_expires_at(), cap);

        let shortened = now + Duration::hours(1);
        record.absolute_expires_at = Some(shortened.into());
        assert_eq!(record.effective_expires_at(), shortened);
        assert!(record.is_active_at(shortened - Duration::milliseconds(1)));
        assert!(!record.is_active_at(shortened));
    }

    #[test]
    fn persisted_deadline_cannot_extend_beyond_the_original_cap() {
        let now = Utc::now();
        let mut old = session(now - Duration::days(SESSION_ABSOLUTE_LIFETIME_DAYS + 1));
        old.absolute_expires_at = Some((now + Duration::days(200)).into());
        assert!(!old.is_active());
    }
}
