/*
 * Copyright (c) 2026 RusTokRs.
 *
 * This file is part of RusTok.
 * Licensed under the Business Source License 1.1 with RusTok Additional Use Grant.
 * See the LICENSE file in the project root for full license terms.
 *
 * You may not remove or alter this copyright notice or license header.
 */

use std::time::Duration;

use rustok_api::{PortActorKind, PortCallPolicy, PortContext, PortError};
use rustok_core::UserStatus;
use sea_orm::{
    ActiveEnum, ConnectionTrait, DatabaseConnection, DbBackend, ExprTrait,
    sea_query::{Alias, Expr, JoinType, Query},
};
use uuid::Uuid;

const MAX_READ_BUDGET_MS: u64 = 5_000;

/// Auth's exact, uncached mailbox read for a trusted outbound delivery adapter.
#[derive(Clone)]
pub struct VerifiedMailboxReader {
    db: DatabaseConnection,
}

impl VerifiedMailboxReader {
    pub fn new(db: DatabaseConnection) -> Self {
        Self { db }
    }

    /// Resolves the current verified address at read time. Missing, foreign,
    /// inactive and unverified recipients have the same result.
    pub async fn read(
        &self,
        context: &PortContext,
        recipient_id: Uuid,
    ) -> Result<Option<VerifiedMailbox>, PortError> {
        context.require_policy(PortCallPolicy::read())?;
        if context.actor.kind != PortActorKind::Service || context.actor.id.trim().is_empty() {
            return Err(PortError::forbidden(
                "auth.verified_mailbox_service_required",
                "verified mailbox lookup requires a trusted delivery service",
            ));
        }
        let tenant_id = Uuid::parse_str(&context.tenant_id)
            .ok()
            .filter(|tenant_id| !tenant_id.is_nil())
            .ok_or_else(invalid_scope)?;
        if recipient_id.is_nil() {
            return Err(invalid_scope());
        }
        if !matches!(
            self.db.get_database_backend(),
            DbBackend::Postgres | DbBackend::Sqlite
        ) {
            return Err(PortError::invariant_violation(
                "auth.verified_mailbox_database_unsupported",
                "verified mailbox lookup is unavailable on this database backend",
            ));
        }

        let users = Alias::new("users");
        let tenants = Alias::new("tenants");
        let mut query = Query::select();
        query
            .column((users.clone(), Alias::new("email")))
            .from(users.clone())
            .join(
                JoinType::InnerJoin,
                tenants.clone(),
                Expr::col((users.clone(), Alias::new("tenant_id")))
                    .equals((tenants.clone(), Alias::new("id"))),
            )
            .and_where(Expr::col((users.clone(), Alias::new("tenant_id"))).eq(tenant_id))
            .and_where(Expr::col((users.clone(), Alias::new("id"))).eq(recipient_id))
            .and_where(
                Expr::col((users.clone(), Alias::new("status"))).eq(UserStatus::Active.to_value()),
            )
            .and_where(Expr::col((users, Alias::new("email_verified_at"))).is_not_null())
            .and_where(Expr::col((tenants, Alias::new("is_active"))).eq(true));

        let budget = Duration::from_millis(std::cmp::min(
            context.deadline_ms.unwrap_or_default(),
            MAX_READ_BUDGET_MS,
        ));
        let row = tokio::time::timeout(budget, self.db.query_one(&query))
            .await
            .map_err(|_| {
                PortError::timeout(
                    "auth.verified_mailbox_deadline",
                    "verified mailbox lookup timed out",
                )
            })?
            .map_err(|_| unavailable())?;
        let Some(row) = row else { return Ok(None) };
        let address: String = row.try_get("", "email").map_err(|_| unavailable())?;
        if !crate::normalize_email(&address).is_ok_and(|canonical| canonical == address) {
            return Err(PortError::invariant_violation(
                "auth.verified_mailbox_invalid",
                "verified mailbox has an invalid persisted address",
            ));
        }
        Ok(Some(VerifiedMailbox(address)))
    }
}

/// Contact data for the delivery adapter. Debug output and transport DTOs do
/// not expose it.
pub struct VerifiedMailbox(String);

impl VerifiedMailbox {
    pub fn into_address(self) -> String {
        self.0
    }
}

impl std::fmt::Debug for VerifiedMailbox {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter.write_str("VerifiedMailbox(<redacted>)")
    }
}

fn invalid_scope() -> PortError {
    PortError::validation(
        "auth.verified_mailbox_scope_invalid",
        "verified mailbox lookup requires an exact tenant and recipient",
    )
}

fn unavailable() -> PortError {
    PortError::unavailable(
        "auth.verified_mailbox_unavailable",
        "verified mailbox lookup is unavailable",
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use rustok_api::PortActor;
    use sea_orm::Database;

    #[tokio::test]
    async fn verified_mailbox_requires_a_current_active_identity_in_the_exact_tenant() {
        let db = Database::connect("sqlite::memory:").await.unwrap();
        let tenant = Uuid::from_u128(1);
        let recipient = Uuid::from_u128(2);
        db.execute_unprepared(&format!(
            "CREATE TABLE tenants (id BLOB PRIMARY KEY, is_active BOOLEAN NOT NULL);
             CREATE TABLE users (
                 id BLOB PRIMARY KEY, tenant_id BLOB NOT NULL, email TEXT NOT NULL,
                 status TEXT NOT NULL, email_verified_at TIMESTAMP
             );
             INSERT INTO tenants VALUES (X'{tenant}', 1);
             INSERT INTO users VALUES (X'{recipient}', X'{tenant}',
                 'recipient@example.test', 'active', NULL);",
            tenant = tenant.simple(),
            recipient = recipient.simple(),
        ))
        .await
        .unwrap();
        let reader = VerifiedMailboxReader::new(db.clone());
        let ctx = PortContext::new(
            tenant.to_string(),
            PortActor::service("probe"),
            "en",
            "test",
        )
        .with_deadline(Duration::from_secs(1));
        assert!(reader.read(&ctx, recipient).await.unwrap().is_none());

        db.execute_unprepared("UPDATE users SET email_verified_at = CURRENT_TIMESTAMP")
            .await
            .unwrap();
        let mailbox = reader.read(&ctx, recipient).await.unwrap().unwrap();
        assert_eq!(format!("{mailbox:?}"), "VerifiedMailbox(<redacted>)");
        assert_eq!(mailbox.into_address(), "recipient@example.test");

        let mut foreign = ctx.clone();
        foreign.tenant_id = Uuid::from_u128(3).to_string();
        assert!(reader.read(&foreign, recipient).await.unwrap().is_none());
        let mut untrusted = ctx.clone();
        untrusted.actor = PortActor::user(recipient.to_string());
        assert_eq!(
            reader.read(&untrusted, recipient).await.unwrap_err().code,
            "auth.verified_mailbox_service_required"
        );
        assert_eq!(
            reader.read(&ctx, Uuid::nil()).await.unwrap_err().code,
            "auth.verified_mailbox_scope_invalid"
        );

        db.execute_unprepared(
            "UPDATE users SET email = 'replacement@example.test', email_verified_at = NULL",
        )
        .await
        .unwrap();
        assert!(reader.read(&ctx, recipient).await.unwrap().is_none());
        db.execute_unprepared("UPDATE users SET email_verified_at = CURRENT_TIMESTAMP")
            .await
            .unwrap();
        assert_eq!(
            reader
                .read(&ctx, recipient)
                .await
                .unwrap()
                .unwrap()
                .into_address(),
            "replacement@example.test"
        );

        db.execute_unprepared("UPDATE users SET status = 'inactive'")
            .await
            .unwrap();
        assert!(reader.read(&ctx, recipient).await.unwrap().is_none());
        db.execute_unprepared(
            "UPDATE users SET status = 'active'; UPDATE tenants SET is_active = 0",
        )
        .await
        .unwrap();
        assert!(reader.read(&ctx, recipient).await.unwrap().is_none());
    }
}
