//! Channel-owned native active identity reader. Composition selects this
//! adapter; portable contracts and domain consumers do not depend on storage.

use std::{sync::Arc, time::Duration};

use async_trait::async_trait;
use rustok_api::{PortActorKind, PortContext, PortError};
use rustok_channel_ports::{
    ActiveChannelSelection, ActiveChannelSelectionPort, CHANNEL_ACTIVE_SELECTION_CLAIM,
    ChannelSelection, normalize_channel_selection_slug,
    postgres_projection::POSTGRES_ACTIVE_CHANNEL_SELECTORS,
};
use sea_orm::{ConnectionTrait, DatabaseBackend, DatabaseConnection, Statement};
use uuid::Uuid;

pub fn in_process_active_selection_port(
    db: DatabaseConnection,
) -> Arc<dyn ActiveChannelSelectionPort> {
    Arc::new(EmbeddedActiveSelection { db })
}

struct EmbeddedActiveSelection {
    db: DatabaseConnection,
}

#[async_trait]
impl ActiveChannelSelectionPort for EmbeddedActiveSelection {
    async fn resolve_active_selection(
        &self,
        context: PortContext,
        selector: ChannelSelection,
    ) -> Result<ActiveChannelSelection, PortError> {
        resolve_active_selection(&self.db, context, selector).await
    }
}

/// The single native implementation, also used by the legacy ChannelService
/// trait implementation. No caller supplies SQL or receives an owner entity.
pub async fn resolve_active_selection(
    db: &DatabaseConnection,
    context: PortContext,
    selector: ChannelSelection,
) -> Result<ActiveChannelSelection, PortError> {
    context.require_read_semantics()?;
    if context.actor.kind != PortActorKind::Service
        || context.actor.id.trim().is_empty()
        || !context
            .claims
            .iter()
            .any(|claim| claim == CHANNEL_ACTIVE_SELECTION_CLAIM)
    {
        return Err(PortError::forbidden(
            "channel.active_selection_forbidden",
            "Active Channel selection requires the dedicated service grant",
        ));
    }
    let tenant_id = context.tenant_id.parse::<Uuid>().map_err(|_| {
        PortError::validation(
            "channel.tenant_id_invalid",
            "channel read port requires a UUID tenant_id in context",
        )
    })?;
    if tenant_id.is_nil() {
        return Err(PortError::validation(
            "channel.tenant_id_nil",
            "channel read port requires a non-nil UUID tenant_id in context",
        ));
    }
    let budget = Duration::from_millis(context.deadline_ms.unwrap_or_default());
    let (id, slug) = match selector {
        ChannelSelection::Id(id) => (Some(id), None),
        ChannelSelection::Slug(slug) => (None, Some(normalize_channel_selection_slug(&slug)?)),
        ChannelSelection::IdAndSlug { id, slug } => {
            (Some(id), Some(normalize_channel_selection_slug(&slug)?))
        }
    };
    if id.is_some_and(|id| id.is_nil()) || budget > Duration::from_secs(30) {
        return Err(PortError::validation(
            "channel.active_selection_invalid",
            "Active Channel selection requires a non-nil ID and a deadline within 30 seconds",
        ));
    }
    // Bind values, not SQL. The PostgreSQL relation also rejects schema
    // shadowing, while SQLite is the local native fixture profile.
    let (predicate, value) = match (id, slug.as_ref()) {
        (Some(id), _) => ("channel_id", id.into()),
        (None, Some(slug)) => ("slug", slug.clone().into()),
        (None, None) => {
            return Err(PortError::validation(
                "channel.active_selection_invalid",
                "Channel selector is required",
            ));
        }
    };
    let backend = db.get_database_backend();
    let sql = match backend {
        DatabaseBackend::Postgres => format!(
            "SELECT channel_id, slug FROM ({POSTGRES_ACTIVE_CHANNEL_SELECTORS}) AS selected \
             WHERE tenant_id = $1 AND {predicate} = $2 LIMIT 2"
        ),
        DatabaseBackend::Sqlite => format!(
            "SELECT channel_id, slug FROM (SELECT tenant_id, id AS channel_id, slug FROM channels WHERE is_active = TRUE) AS selected \
             WHERE tenant_id = ? AND {predicate} = ? LIMIT 2"
        ),
        _ => {
            return Err(PortError::unavailable(
                "channel.read_failed",
                "channel storage is temporarily unavailable",
            ));
        }
    };
    let query = Statement::from_sql_and_values(backend, sql, [tenant_id.into(), value]);
    let read_failed = |_| {
        PortError::unavailable(
            "channel.read_failed",
            "channel storage is temporarily unavailable",
        )
    };
    let rows = tokio::time::timeout(budget, db.query_all_raw(query))
        .await
        .map_err(|_| {
            PortError::timeout(
                "port.deadline_exceeded",
                "channel read port call exceeded the caller's deadline budget",
            )
        })?
        .map_err(read_failed)?;
    let invalid = || {
        PortError::invariant_violation(
            "channel.projection_invalid",
            "The Channel owner returned an invalid or ambiguous identity",
        )
    };
    let row = match rows.as_slice() {
        [row] => row,
        [] => {
            return Err(PortError::not_found(
                "channel.not_found",
                "The selected channel is not available in this tenant",
            ));
        }
        _ => return Err(invalid()),
    };
    let id: Uuid = row.try_get("", "channel_id").map_err(read_failed)?;
    let stored_slug: String = row.try_get("", "slug").map_err(read_failed)?;
    if id.is_nil() {
        return Err(invalid());
    }
    let canonical_slug = normalize_channel_selection_slug(&stored_slug).map_err(|_| invalid())?;
    if slug
        .as_ref()
        .is_some_and(|requested| requested != &canonical_slug)
    {
        return Err(PortError::validation(
            "channel.selector_mismatch",
            "Channel ID and slug must identify the same channel",
        ));
    }
    Ok(ActiveChannelSelection {
        tenant_id,
        id,
        slug: canonical_slug,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use rustok_api::{PortActor, PortErrorKind};
    use sea_orm::Database;

    fn context(tenant: Uuid) -> PortContext {
        PortContext::new(
            tenant.to_string(),
            PortActor::service("pricing"),
            "en",
            "test",
        )
        .with_claim(CHANNEL_ACTIVE_SELECTION_CLAIM)
        .with_deadline(Duration::from_secs(2))
    }

    async fn exercise(db: DatabaseConnection) {
        let backend = db.get_database_backend();
        let uuid_type = if backend == DatabaseBackend::Postgres {
            "uuid"
        } else {
            "text"
        };
        db.execute_unprepared(&format!(
            "CREATE TABLE channels (id {uuid_type} PRIMARY KEY, tenant_id {uuid_type} NOT NULL, slug TEXT NOT NULL, is_active BOOLEAN NOT NULL)"
        )).await.unwrap();
        let (tenant, foreign, web, inactive, foreign_web) = (
            Uuid::new_v4(),
            Uuid::new_v4(),
            Uuid::new_v4(),
            Uuid::new_v4(),
            Uuid::new_v4(),
        );
        let insert_sql = if backend == DatabaseBackend::Postgres {
            "INSERT INTO channels VALUES ($1, $2, $3, $4)"
        } else {
            "INSERT INTO channels VALUES (?, ?, ?, ?)"
        };
        for (id, owner, slug, active) in [
            (web, tenant, "web", true),
            (inactive, tenant, "hidden", false),
            (foreign_web, foreign, "web", true),
        ] {
            db.execute_raw(Statement::from_sql_and_values(
                backend,
                insert_sql,
                [id.into(), owner.into(), slug.into(), active.into()],
            ))
            .await
            .unwrap();
        }

        let port = in_process_active_selection_port(db.clone());
        for selector in [
            ChannelSelection::Id(web),
            ChannelSelection::Slug(" WEB ".into()),
            ChannelSelection::IdAndSlug {
                id: web,
                slug: "web".into(),
            },
        ] {
            assert_eq!(
                port.resolve_active_selection(context(tenant), selector)
                    .await
                    .unwrap(),
                ActiveChannelSelection {
                    tenant_id: tenant,
                    id: web,
                    slug: "web".into()
                }
            );
        }
        assert_eq!(
            port.resolve_active_selection(context(foreign), ChannelSelection::Slug("web".into()))
                .await
                .unwrap()
                .id,
            foreign_web
        );
        for selector in [
            ChannelSelection::Id(inactive),
            ChannelSelection::Id(foreign_web),
            ChannelSelection::Id(Uuid::new_v4()),
            ChannelSelection::Slug("hidden".into()),
        ] {
            assert_eq!(
                port.resolve_active_selection(context(tenant), selector)
                    .await
                    .unwrap_err()
                    .kind,
                PortErrorKind::NotFound
            );
        }
        assert_eq!(
            port.resolve_active_selection(
                context(tenant),
                ChannelSelection::IdAndSlug {
                    id: web,
                    slug: "different".into()
                }
            )
            .await
            .unwrap_err()
            .code,
            "channel.selector_mismatch"
        );
        let mut denied = context(tenant);
        denied.claims.clear();
        let mut blank = context(tenant);
        blank.actor = PortActor::service(" ");
        let mut user = context(tenant);
        user.actor = PortActor::user(Uuid::new_v4().to_string());
        for ctx in [denied, blank, user] {
            assert_eq!(
                port.resolve_active_selection(ctx, ChannelSelection::Id(web))
                    .await
                    .unwrap_err()
                    .kind,
                PortErrorKind::Forbidden
            );
        }
        for ctx in [
            context(Uuid::nil()),
            context(tenant).with_deadline(Duration::from_secs(31)),
        ] {
            assert_eq!(
                port.resolve_active_selection(ctx, ChannelSelection::Id(web))
                    .await
                    .unwrap_err()
                    .kind,
                PortErrorKind::Validation
            );
        }
        assert_eq!(
            port.resolve_active_selection(
                context(tenant).with_deadline(Duration::ZERO),
                ChannelSelection::Id(web)
            )
            .await
            .unwrap_err()
            .kind,
            PortErrorKind::Timeout
        );
        if backend == DatabaseBackend::Postgres {
            // One connection keeps the temporary shadow in the adapter's session.
            // The owner relation must refuse a lookalike table in pg_temp.
            db.execute_unprepared(
                "CREATE TEMP TABLE channels (id uuid, tenant_id uuid, slug text, is_active boolean)"
            ).await.unwrap();
            db.execute_raw(Statement::from_sql_and_values(
                backend,
                insert_sql,
                [
                    Uuid::new_v4().into(),
                    tenant.into(),
                    "web".into(),
                    true.into(),
                ],
            ))
            .await
            .unwrap();
            assert_eq!(
                port.resolve_active_selection(
                    context(tenant),
                    ChannelSelection::Slug("web".into())
                )
                .await
                .unwrap_err()
                .kind,
                PortErrorKind::NotFound
            );
            db.execute_unprepared("DROP TABLE pg_temp.channels")
                .await
                .unwrap();
            assert_eq!(
                port.resolve_active_selection(
                    context(tenant),
                    ChannelSelection::Slug("web".into())
                )
                .await
                .unwrap()
                .id,
                web
            );
        }
        // Corrupt legacy data must not silently pick one matching identity.
        db.execute_raw(Statement::from_sql_and_values(
            backend,
            insert_sql,
            [
                Uuid::new_v4().into(),
                tenant.into(),
                "web".into(),
                true.into(),
            ],
        ))
        .await
        .unwrap();
        assert_eq!(
            port.resolve_active_selection(context(tenant), ChannelSelection::Slug("web".into()))
                .await
                .unwrap_err()
                .kind,
            PortErrorKind::InvariantViolation
        );
        db.execute_unprepared("DROP TABLE channels").await.unwrap();
        let error = port
            .resolve_active_selection(context(tenant), ChannelSelection::Id(web))
            .await
            .unwrap_err();
        assert_eq!(error.kind, PortErrorKind::Unavailable);
        assert_eq!(error.code, "channel.read_failed");
        assert!(error.retryable);
        db.close().await.unwrap();
    }

    #[tokio::test]
    async fn sqlite_native_active_selection() {
        exercise(Database::connect("sqlite::memory:").await.unwrap()).await;
    }

    #[tokio::test]
    #[ignore = "requires a dedicated empty disposable PostgreSQL database"]
    async fn postgres_native_active_selection() {
        let url = std::env::var("RUSTOK_CHANNEL_EMBEDDED_EVIDENCE_DATABASE_URL").unwrap();
        let mut options = sea_orm::ConnectOptions::new(url);
        options.max_connections(1);
        exercise(Database::connect(options).await.unwrap()).await;
    }
}
